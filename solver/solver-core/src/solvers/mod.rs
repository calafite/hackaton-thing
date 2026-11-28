//! Solvers for the MCLP + p-median positioning model: greedy construction,
//! Teitz-Bart relocate/retype local search, and an ILS (ruin & recreate)
//! wrapper, warm-started across the fleet-size sweep (specs/04 §5).
//!
//! Effort is bounded by a deterministic work counter (coverage-edge
//! operations) derived from `budget_ms`, so results depend only on
//! `(instance, request, seed)`; the wall clock is only a safety cutoff.

use std::time::{Duration, Instant};

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::error::SolveError;
pub use crate::eval::Limits;
use crate::eval::{Objective, State};
use crate::problem::Problem;

/// Edge operations granted per millisecond of `budget_ms`.
pub const WORK_PER_MS: u64 = 250_000;
pub const DEFAULT_BUDGET_MS: u64 = 200;
const EPS: f64 = 1e-10;
/// Minimum coverage-fraction gain for an insertion to count as useful.
pub const COV_EPS: f64 = 1e-9;
const MAX_LS_PASSES: usize = 50;
const ILS_MAX_ITERS: usize = 24;
const ILS_MAX_STALE: usize = 8;
const ILS_MAX_RUIN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    Greedy,
    Swap,
    Ils,
}

impl Algo {
    pub fn parse(name: Option<&str>) -> Result<Self, SolveError> {
        match name.unwrap_or("ils") {
            "greedy" => Ok(Self::Greedy),
            "swap" | "teitz_bart" => Ok(Self::Swap),
            "ils" => Ok(Self::Ils),
            other => Err(SolveError::InvalidRequest(format!(
                "unknown solver.algo '{other}', expected greedy | swap | teitz_bart | ils"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Greedy => "greedy",
            Self::Swap => "swap",
            Self::Ils => "ils",
        }
    }
}

/// Improvement-phase effort budget.
#[derive(Debug, Clone)]
pub struct Budget {
    max_work: u64,
    limit: u64,
    used: u64,
    deadline: Option<Instant>,
    wall_clock_hit: bool,
}

impl Budget {
    pub fn from_ms(budget_ms: u64) -> Self {
        let mut b = Self::from_work(budget_ms.saturating_mul(WORK_PER_MS));
        let safety = Duration::from_millis(budget_ms.saturating_mul(10).max(3000));
        b.deadline = Some(Instant::now() + safety);
        b
    }

    /// Purely deterministic budget (no wall-clock cutoff).
    pub fn from_work(max_work: u64) -> Self {
        Self {
            max_work,
            limit: max_work,
            used: 0,
            deadline: None,
            wall_clock_hit: false,
        }
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn wall_clock_hit(&self) -> bool {
        self.wall_clock_hit
    }

    fn charge(&mut self, work: u64) {
        self.used += work;
    }

    fn exhausted(&mut self) -> bool {
        if self.used >= self.limit {
            return true;
        }
        if let Some(d) = self.deadline
            && (self.wall_clock_hit || Instant::now() >= d)
        {
            self.wall_clock_hit = true;
            return true;
        }
        false
    }
}

/// Best feasible atomic insertion that gains coverage (`> COV_EPS`):
/// `(pb, t, group, objective_after)`. Ranked by objective gain per unit; when
/// no such insertion improves the objective the one with the largest coverage
/// gain per unit is taken instead, so a useful unit is never refused because
/// of the cost, equity or p-median terms. Ties keep the lowest `(pb, t)`.
pub fn best_add(st: &mut State, limits: &Limits) -> Option<(usize, usize, u32, f64)> {
    best_group_add(st, limits, 1)
}

/// `best_add` restricted to atomic groups of at least `min_group` units.
pub fn best_group_add(
    st: &mut State,
    limits: &Limits,
    min_group: u32,
) -> Option<(usize, usize, u32, f64)> {
    let problem = st.problem();
    let f0 = st.objective();
    let mut best = None;
    let mut best_rate = f64::NEG_INFINITY;
    let mut best_cov = None;
    let mut best_cov_rate = f64::NEG_INFINITY;
    for pb in 0..problem.n_pbs() {
        for &t in &problem.pb_allowed_types[pb] {
            let g = st.group_size(pb, t);
            if g < min_group || !st.can_add(pb, t, g, limits) {
                continue;
            }
            let (f, cov_gain) = st.eval_add_cov(pb, t, g);
            if cov_gain <= COV_EPS {
                continue;
            }
            let rate = (f - f0) / g as f64;
            if rate > best_rate {
                best_rate = rate;
                best = Some((pb, t, g, f));
            }
            let cov_rate = cov_gain / g as f64;
            if cov_rate > best_cov_rate {
                best_cov_rate = cov_rate;
                best_cov = Some((pb, t, g, f));
            }
        }
    }
    if best_rate > 0.0 { best } else { best_cov }
}

/// Greedy constructive: inserts the best group until `limits.budget` units
/// are placed or no feasible insertion gains coverage.
pub fn greedy_fill(st: &mut State, limits: &Limits) {
    while st.total() < limits.budget {
        match best_add(st, limits) {
            Some((pb, t, g, _)) => st.add(pb, t, g),
            None => break,
        }
    }
}

/// `a` beats `b`: more units on the street first, then the objective.
fn better(a: &State, b: &State) -> bool {
    a.total() > b.total() || (a.total() == b.total() && a.objective() > b.objective() + EPS)
}

/// Teitz-Bart vertex substitution: each placed group in turn is lifted and
/// re-inserted at its best alternative `(pb, type)`; the move is kept only on
/// strict improvement. Repeats until a full pass finds nothing. Returns whether
/// the objective improved.
pub fn local_search(st: &mut State, limits: &Limits, budget: &mut Budget) -> bool {
    let problem = st.problem();
    let mut improved_any = false;
    for _ in 0..MAX_LS_PASSES {
        let mut improved = false;
        for pl in st.placements() {
            if budget.exhausted() {
                return improved_any;
            }
            let (pb, t) = (pl.pb as usize, pl.unit_type as usize);
            let cnt = st.count(pb, t);
            if cnt == 0 {
                continue;
            }
            let k = if cnt > problem.min_group(pb, t) {
                1
            } else {
                cnt
            };
            let f0 = st.objective();
            let saved = st.clone();
            st.remove(pb, t, k);
            let mut best = None;
            let mut best_f = f0 + EPS;
            for pb2 in 0..problem.n_pbs() {
                for &t2 in &problem.pb_allowed_types[pb2] {
                    if (pb2, t2) == (pb, t)
                        || st.group_size(pb2, t2) != k
                        || !st.can_add(pb2, t2, k, limits)
                    {
                        continue;
                    }
                    let f = st.eval_add(pb2, t2, k);
                    if f > best_f {
                        best_f = f;
                        best = Some((pb2, t2));
                    }
                }
            }
            budget.charge(st.take_work());
            match best {
                Some((pb2, t2)) => {
                    st.add(pb2, t2, k);
                    improved = true;
                    improved_any = true;
                }
                None => *st = saved,
            }
            st.take_work();
        }
        if !improved {
            break;
        }
    }
    improved_any
}

/// Iterated local search: ruin 1..=3 random groups, greedy recreate, local
/// search; accept strict improvements only and never with fewer units placed.
/// Returns the iterations run.
pub fn ils(st: &mut State, limits: &Limits, rng: &mut ChaCha8Rng, budget: &mut Budget) -> usize {
    let problem = st.problem();
    let has_groups = (0..problem.n_pbs()).any(|pb| {
        problem.pb_allowed_types[pb]
            .iter()
            .any(|&t| problem.min_group(pb, t) > 1)
    });
    local_search(st, limits, budget);
    let mut best_f = st.objective();
    let mut stale = 0;
    let mut iters = 0;
    while iters < ILS_MAX_ITERS && stale < ILS_MAX_STALE && !budget.exhausted() {
        let mut groups = st.placements();
        if groups.len() < 2 {
            break;
        }
        iters += 1;
        let saved = st.clone();
        let target = st.total();
        let k = 1 + rng.random_range(0..groups.len().min(ILS_MAX_RUIN));
        for i in 0..k {
            let j = rng.random_range(i..groups.len());
            groups.swap(i, j);
            let pl = groups[i];
            st.remove(pl.pb as usize, pl.unit_type as usize, pl.count);
        }
        // Single-unit greedy rarely prefers an atomic pair on gain per unit:
        // half of the time seed the rebuild with the best multi-unit group.
        if has_groups
            && rng.random_bool(0.5)
            && let Some((pb, t, g, _)) = best_group_add(st, limits, 2)
        {
            st.add(pb, t, g);
        }
        greedy_fill(st, limits);
        budget.charge(st.take_work());
        local_search(st, limits, budget);
        let f = st.objective();
        if f > best_f + EPS && st.total() >= target {
            best_f = f;
            stale = 0;
        } else {
            *st = saved;
            stale += 1;
        }
    }
    iters
}

#[derive(Debug, Clone)]
pub struct Sweep<'a> {
    /// `states[a]` is the allocation for `a` available units, `a = 0..=max_avail`.
    /// Coverage is non-decreasing in `a`.
    pub states: Vec<State<'a>>,
    pub ils_iterations: usize,
}

/// Solves the whole frontier `a = 0..=max_avail`, warm-starting each size from
/// the previous polished allocation plus the best greedy insertion.
/// `pool_at(a)` gives the per-type caps at size `a`; it must be non-decreasing
/// in `a` so that warm starts stay feasible.
pub fn sweep<'a>(
    problem: &'a Problem,
    obj: Objective,
    pool_at: &dyn Fn(u32) -> Vec<u32>,
    max_avail: u32,
    algo: Algo,
    seed: u64,
    budget: &mut Budget,
) -> Sweep<'a> {
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let mut lookback = 1u32;
    for pb in 0..problem.n_pbs() {
        for &t in &problem.pb_allowed_types[pb] {
            lookback = lookback.max(problem.min_group(pb, t));
        }
    }
    let lookback = lookback.min(4);
    let max_work = budget.max_work;
    let mut states: Vec<State<'a>> = Vec::with_capacity(max_avail as usize + 1);
    states.push(State::new(problem, obj));
    let mut ils_iterations = 0;
    // Pure greedy chain, kept alongside so a polished frontier point is never
    // worse than plain greedy at the same size.
    let mut greedy_chain = State::new(problem, obj);
    for a in 1..=max_avail {
        let limits = Limits {
            budget: a,
            pool: pool_at(a),
        };
        // Superset of states[a - 1]: its coverage can only be >=, which makes
        // it the monotonicity fallback.
        let mut fallback = states[a as usize - 1].clone();
        greedy_fill(&mut fallback, &limits);
        fallback.take_work();
        let mut cands = vec![fallback.clone()];
        // Atomic groups (tactical pairs) never fit a one-unit step: also grow
        // from older frontier points, forcing a group of that size in first.
        for back in 2..=lookback.min(a) {
            let mut alt = states[(a - back) as usize].clone();
            let Some((pb, t, g, _)) = best_group_add(&mut alt, &limits, back) else {
                continue;
            };
            alt.add(pb, t, g);
            greedy_fill(&mut alt, &limits);
            alt.take_work();
            cands.push(alt);
        }
        budget.limit = (max_work as u128 * a as u128 / max_avail as u128) as u64;
        let mut cand: Option<State<'a>> = None;
        for mut c in cands {
            match algo {
                Algo::Greedy => {}
                Algo::Swap => {
                    local_search(&mut c, &limits, budget);
                }
                Algo::Ils => ils_iterations += ils(&mut c, &limits, &mut rng, budget),
            }
            if cand.as_ref().is_none_or(|best| better(&c, best)) {
                cand = Some(c);
            }
        }
        let mut cand = cand.expect("at least the fallback candidate");
        if algo != Algo::Greedy {
            greedy_fill(&mut greedy_chain, &limits);
            greedy_chain.take_work();
            if better(&greedy_chain, &cand) {
                cand = greedy_chain.clone();
            }
        }
        if cand.coverage() < states[a as usize - 1].coverage() {
            cand = fallback;
        }
        // Never leave a unit off the street while some placement gains coverage.
        greedy_fill(&mut cand, &limits);
        cand.take_work();
        states.push(cand);
    }
    budget.limit = max_work;
    Sweep {
        states,
        ils_iterations,
    }
}
