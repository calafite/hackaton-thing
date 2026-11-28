//! Objective evaluation for the MCLP + p-median positioning model.
//!
//! `evaluate` is the from-scratch ground truth; `State` is the incremental
//! evaluator the solvers search on. Both score with the same `score` function:
//!
//! ```text
//! F = cov + lambda1 * min_r c_r - lambda2 * sum_r (D_r / D) * max(0, f_r - c_r)
//!       - pmedian_weight * (mean_response / T_PEN) - mu_cost * sum_units unit_cost
//! ```
//! (maximised), where `cov = sum_i D_i C_i / D` and `C_i = 1 - prod (1 - p_ij)`.

use crate::error::SolveError;
use crate::model::PresetParams;
use crate::problem::{Problem, T_PEN};

/// Default weight of the normalised p-median (mean response) term.
pub const PMEDIAN_WEIGHT: f64 = 0.15;
/// Default per-unit-cost penalty (specs/04 §3 `mu_cost`). Zero: the fleet
/// already exists, so cost must not discourage deploying it; still
/// overridable per request.
pub const MU_COST: f64 = 0.0;
const FLOOR_EPS: f64 = 1e-12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Objective {
    pub lambda1: f64,
    pub lambda2: f64,
    pub pmedian_weight: f64,
    pub mu_cost: f64,
}

impl Objective {
    pub fn from_params(params: &PresetParams) -> Self {
        Self {
            lambda1: params.lambda1,
            lambda2: params.lambda2,
            pmedian_weight: PMEDIAN_WEIGHT,
            mu_cost: MU_COST,
        }
    }
}

/// `count` units of one type stationed at one base point (indices, not ids).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Placement {
    pub pb: u32,
    pub unit_type: u32,
    pub count: u32,
}

/// Fleet limits for the available (non-busy) units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Maximum number of units placed at base points.
    pub budget: u32,
    /// Per-unit-type cap, catalog order (`u32::MAX` = uncapped).
    pub pool: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    /// Demand-weighted coverage fraction in `[0, 1]`.
    pub coverage: f64,
    pub mean_response_min: f64,
    /// `min_r c_r` over regions with demand; `0` if none.
    pub worst_region_coverage: f64,
    /// `sum_r (D_r / D) * max(0, f_r - c_r)`.
    pub floor_deficit: f64,
    pub floors_met: bool,
    pub unit_cost: f64,
    pub objective: f64,
    pub region_coverage: Vec<f64>,
    pub region_response_min: Vec<f64>,
    pub region_floor_met: Vec<bool>,
}

struct Score {
    coverage: f64,
    worst: f64,
    deficit: f64,
    floors_met: bool,
    objective: f64,
}

#[inline]
fn score(
    problem: &Problem,
    obj: &Objective,
    region_cov: impl Fn(usize) -> f64,
    resp_sum: f64,
    cost: f64,
) -> Score {
    let total = problem.total_demand;
    let mut cov = 0.0;
    let mut worst = f64::INFINITY;
    let mut deficit = 0.0;
    let mut floors_met = true;
    for r in 0..problem.region_demand.len() {
        let d = problem.region_demand[r];
        let s = region_cov(r);
        cov += s;
        if d > 0.0 {
            let c = s / d;
            if c < worst {
                worst = c;
            }
            let gap = problem.region_floor[r] - c;
            if gap > FLOOR_EPS {
                floors_met = false;
                deficit += gap * d / total;
            }
        }
    }
    if !worst.is_finite() {
        worst = 0.0;
    }
    let coverage = cov / total;
    let objective = coverage + obj.lambda1 * worst
        - obj.lambda2 * deficit
        - obj.pmedian_weight * (resp_sum / total / T_PEN)
        - obj.mu_cost * cost;
    Score {
        coverage,
        worst,
        deficit,
        floors_met,
        objective,
    }
}

#[inline]
fn pow_q(q: f64, g: u32) -> f64 {
    match g {
        1 => q,
        2 => q * q,
        _ => q.powi(g as i32),
    }
}

fn build_metrics(
    problem: &Problem,
    obj: &Objective,
    unc: &[f64],
    best: &[f64],
    cost: f64,
) -> Metrics {
    let n_regions = problem.n_regions();
    let mut region_cov = vec![0.0; n_regions];
    let mut region_resp = vec![0.0; n_regions];
    let mut region_resp_plain = vec![0.0; n_regions];
    let mut resp_sum = 0.0;
    for c in 0..problem.n_cells() {
        let r = problem.cell_region[c] as usize;
        let d = problem.demand[c];
        region_cov[r] += d * (1.0 - unc[c]);
        region_resp[r] += d * best[c];
        region_resp_plain[r] += best[c];
        resp_sum += d * best[c];
    }
    let s = score(problem, obj, |r| region_cov[r], resp_sum, cost);
    let mut region_coverage = Vec::with_capacity(n_regions);
    let mut region_response_min = Vec::with_capacity(n_regions);
    let mut region_floor_met = Vec::with_capacity(n_regions);
    for r in 0..n_regions {
        let d = problem.region_demand[r];
        let n = problem.region_cells[r].len();
        if d > 0.0 {
            let c = region_cov[r] / d;
            region_coverage.push(c);
            region_response_min.push(region_resp[r] / d);
            region_floor_met.push(problem.region_floor[r] - c <= FLOOR_EPS);
        } else {
            region_coverage.push(0.0);
            region_response_min.push(if n > 0 {
                region_resp_plain[r] / n as f64
            } else {
                T_PEN
            });
            region_floor_met.push(true);
        }
    }
    Metrics {
        coverage: s.coverage,
        mean_response_min: resp_sum / problem.total_demand,
        worst_region_coverage: s.worst,
        floor_deficit: s.deficit,
        floors_met: s.floors_met,
        unit_cost: cost,
        objective: s.objective,
        region_coverage,
        region_response_min,
        region_floor_met,
    }
}

/// From-scratch evaluation of a set of placements (no feasibility checks).
pub fn evaluate(problem: &Problem, obj: &Objective, placements: &[Placement]) -> Metrics {
    let mut unc = vec![1.0; problem.n_cells()];
    let mut best = vec![T_PEN; problem.n_cells()];
    let mut cost = 0.0;
    for pl in placements {
        if pl.count == 0 {
            continue;
        }
        cost += pl.count as f64 * problem.unit_types[pl.unit_type as usize].unit_cost;
        for e in problem.coverage(pl.unit_type as usize, pl.pb as usize) {
            let c = e.cell as usize;
            unc[c] *= pow_q(e.q, pl.count);
            if e.t < best[c] {
                best[c] = e.t;
            }
        }
    }
    build_metrics(problem, obj, &unc, &best, cost)
}

/// Checks every hard constraint of the positioning model.
pub fn validate(
    problem: &Problem,
    placements: &[Placement],
    limits: &Limits,
) -> Result<(), SolveError> {
    let bad = |m: String| Err(SolveError::DoctrineViolation(m));
    let n_types = problem.n_unit_types();
    let mut counts = vec![0u32; problem.n_pbs() * n_types];
    let mut pb_count = vec![0u32; problem.n_pbs()];
    let mut region_count = vec![0u32; problem.n_regions()];
    let mut type_count = vec![0u32; n_types];
    let mut total = 0u32;
    for pl in placements {
        let (pb, t) = (pl.pb as usize, pl.unit_type as usize);
        if pb >= problem.n_pbs() || t >= n_types {
            return bad(format!("placement ({pb}, {t}) out of range"));
        }
        if pl.count > 0 && !problem.is_allowed(pb, t) {
            return bad(format!(
                "unit type '{}' is not allowed at pb_id {}",
                problem.unit_types[t].name, problem.pb_ids[pb]
            ));
        }
        counts[pb * n_types + t] += pl.count;
        pb_count[pb] += pl.count;
        if let Some(r) = problem.pb_region[pb] {
            region_count[r as usize] += pl.count;
        }
        type_count[t] += pl.count;
        total += pl.count;
    }
    for pb in 0..problem.n_pbs() {
        if pb_count[pb] > problem.pb_max_units[pb] {
            return bad(format!(
                "pb_id {} holds {} units, max_units is {}",
                problem.pb_ids[pb], pb_count[pb], problem.pb_max_units[pb]
            ));
        }
        for t in 0..n_types {
            let n = counts[pb * n_types + t];
            if n > 0 && n < problem.min_group(pb, t) {
                return bad(format!(
                    "pb_id {} holds {} '{}' unit(s), pairing requires {}",
                    problem.pb_ids[pb],
                    n,
                    problem.unit_types[t].name,
                    problem.min_group(pb, t)
                ));
            }
        }
    }
    for (r, &n) in region_count.iter().enumerate() {
        if n > problem.region_max_units[r] {
            return bad(format!(
                "region '{}' holds {} units, max_units is {}",
                problem.region_ids[r], n, problem.region_max_units[r]
            ));
        }
    }
    for (t, &n) in type_count.iter().enumerate() {
        let cap = limits.pool.get(t).copied().unwrap_or(u32::MAX);
        if n > cap {
            return bad(format!(
                "{} '{}' units placed, fleet pool allows {}",
                n, problem.unit_types[t].name, cap
            ));
        }
    }
    if total > limits.budget {
        return bad(format!("{total} units placed, budget is {}", limits.budget));
    }
    Ok(())
}

/// Incremental evaluator. Invariants (up to float rounding):
/// `unc[i] = prod (1 - p_ij)` over placed units, `best[i]` = min travel time of
/// a placed unit with an edge to `i` (else `T_PEN`), `region_cov[r] = sum_{i in r}
/// D_i (1 - unc[i])`, `resp_sum = sum_i D_i best[i]`.
#[derive(Debug, Clone)]
pub struct State<'a> {
    problem: &'a Problem,
    obj: Objective,
    unc: Vec<f64>,
    best: Vec<f64>,
    counts: Vec<u32>,
    pb_count: Vec<u32>,
    region_count: Vec<u32>,
    type_count: Vec<u32>,
    total: u32,
    /// `(pb, t)` keys with a non-zero count, unordered.
    placed: Vec<(u32, u32)>,
    region_cov: Vec<f64>,
    resp_sum: f64,
    cost: f64,
    scratch: Vec<f64>,
    /// Edge operations since the last `take_work` (deterministic effort measure).
    work: u64,
}

impl<'a> State<'a> {
    pub fn new(problem: &'a Problem, obj: Objective) -> Self {
        let n_types = problem.n_unit_types();
        Self {
            problem,
            obj,
            unc: vec![1.0; problem.n_cells()],
            best: vec![T_PEN; problem.n_cells()],
            counts: vec![0; problem.n_pbs() * n_types],
            pb_count: vec![0; problem.n_pbs()],
            region_count: vec![0; problem.n_regions()],
            type_count: vec![0; n_types],
            total: 0,
            placed: Vec::new(),
            region_cov: vec![0.0; problem.n_regions()],
            resp_sum: problem.total_demand * T_PEN,
            cost: 0.0,
            scratch: vec![0.0; problem.n_regions()],
            work: 0,
        }
    }

    pub fn from_placements(problem: &'a Problem, obj: Objective, placements: &[Placement]) -> Self {
        let mut st = Self::new(problem, obj);
        for pl in placements {
            if pl.count > 0 {
                st.add(pl.pb as usize, pl.unit_type as usize, pl.count);
            }
        }
        st
    }

    pub fn problem(&self) -> &'a Problem {
        self.problem
    }

    pub fn total(&self) -> u32 {
        self.total
    }

    pub fn count(&self, pb: usize, t: usize) -> u32 {
        self.counts[pb * self.problem.n_unit_types() + t]
    }

    pub fn type_count(&self, t: usize) -> u32 {
        self.type_count[t]
    }

    pub fn take_work(&mut self) -> u64 {
        std::mem::take(&mut self.work)
    }

    /// Placements sorted by `(pb, unit_type)`.
    pub fn placements(&self) -> Vec<Placement> {
        let mut out: Vec<Placement> = self
            .placed
            .iter()
            .map(|&(pb, t)| Placement {
                pb,
                unit_type: t,
                count: self.count(pb as usize, t as usize),
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Size of the atomic group a new insertion of type `t` at `pb` must have.
    #[inline]
    pub fn group_size(&self, pb: usize, t: usize) -> u32 {
        if self.count(pb, t) == 0 {
            self.problem.min_group(pb, t).max(1)
        } else {
            1
        }
    }

    /// Would adding `g` units of type `t` at `pb` keep every hard constraint?
    /// (Pairing is the caller's duty: use `group_size`.)
    #[inline]
    pub fn can_add(&self, pb: usize, t: usize, g: u32, limits: &Limits) -> bool {
        let p = self.problem;
        p.is_allowed(pb, t)
            && self.total + g <= limits.budget
            && self.type_count[t] + g <= limits.pool[t]
            && self.pb_count[pb] + g <= p.pb_max_units[pb]
            && p.pb_region[pb]
                .is_none_or(|r| self.region_count[r as usize] + g <= p.region_max_units[r as usize])
    }

    pub fn objective(&self) -> f64 {
        score(
            self.problem,
            &self.obj,
            |r| self.region_cov[r],
            self.resp_sum,
            self.cost,
        )
        .objective
    }

    pub fn coverage(&self) -> f64 {
        self.region_cov.iter().sum::<f64>() / self.problem.total_demand
    }

    pub fn metrics(&self) -> Metrics {
        build_metrics(self.problem, &self.obj, &self.unc, &self.best, self.cost)
    }

    /// Objective value after hypothetically adding `g` units of `t` at `pb`;
    /// O(edges of (t, pb) + regions), state unchanged.
    pub fn eval_add(&mut self, pb: usize, t: usize, g: u32) -> f64 {
        self.eval_add_cov(pb, t, g).0
    }

    /// `eval_add` plus the demand-weighted coverage fraction the insertion gains.
    pub fn eval_add_cov(&mut self, pb: usize, t: usize, g: u32) -> (f64, f64) {
        let p = self.problem;
        let edges = p.coverage(t, pb);
        let mut dresp = 0.0;
        for e in edges {
            let c = e.cell as usize;
            let d = p.demand[c];
            self.scratch[p.cell_region[c] as usize] += d * self.unc[c] * (1.0 - pow_q(e.q, g));
            let b = self.best[c];
            if e.t < b {
                dresp += d * (e.t - b);
            }
        }
        self.work += edges.len() as u64 + self.scratch.len() as u64;
        let cov_gain = self.scratch.iter().sum::<f64>() / p.total_demand;
        let f = score(
            p,
            &self.obj,
            |r| self.region_cov[r] + self.scratch[r],
            self.resp_sum + dresp,
            self.cost + g as f64 * p.unit_types[t].unit_cost,
        )
        .objective;
        self.scratch.fill(0.0);
        (f, cov_gain)
    }

    pub fn add(&mut self, pb: usize, t: usize, g: u32) {
        let p = self.problem;
        let edges = p.coverage(t, pb);
        for e in edges {
            let c = e.cell as usize;
            let d = p.demand[c];
            let old = self.unc[c];
            let new = old * pow_q(e.q, g);
            self.unc[c] = new;
            self.region_cov[p.cell_region[c] as usize] += d * (old - new);
            if e.t < self.best[c] {
                self.resp_sum += d * (e.t - self.best[c]);
                self.best[c] = e.t;
            }
        }
        self.work += edges.len() as u64;
        let k = pb * p.n_unit_types() + t;
        if self.counts[k] == 0 {
            self.placed.push((pb as u32, t as u32));
        }
        self.counts[k] += g;
        self.pb_count[pb] += g;
        if let Some(r) = p.pb_region[pb] {
            self.region_count[r as usize] += g;
        }
        self.type_count[t] += g;
        self.total += g;
        self.cost += g as f64 * p.unit_types[t].unit_cost;
    }

    /// Removes `g` units of `t` from `pb`. Panics if fewer are placed there.
    pub fn remove(&mut self, pb: usize, t: usize, g: u32) {
        let p = self.problem;
        let k = pb * p.n_unit_types() + t;
        assert!(self.counts[k] >= g, "removing more units than placed");
        self.counts[k] -= g;
        if self.counts[k] == 0 {
            let pos = self
                .placed
                .iter()
                .position(|&x| x == (pb as u32, t as u32))
                .expect("placed list out of sync");
            self.placed.swap_remove(pos);
        }
        self.pb_count[pb] -= g;
        if let Some(r) = p.pb_region[pb] {
            self.region_count[r as usize] -= g;
        }
        self.type_count[t] -= g;
        self.total -= g;
        self.cost -= g as f64 * p.unit_types[t].unit_cost;
        if self.total == 0 {
            self.cost = 0.0;
        }

        let still_here = self.counts[k] > 0;
        let edges = p.coverage(t, pb);
        let mut work = edges.len() as u64;
        for e in edges {
            let c = e.cell as usize;
            let d = p.demand[c];
            let old = self.unc[c];
            let new = (old / pow_q(e.q, g)).min(1.0);
            self.unc[c] = new;
            self.region_cov[p.cell_region[c] as usize] += d * (old - new);
            if !still_here && e.t <= self.best[c] {
                // The removed unit may have been the closest: rescan the placed set.
                let mut b = T_PEN;
                for &(pb2, t2) in &self.placed {
                    let es = p.coverage(t2 as usize, pb2 as usize);
                    if let Ok(i) = es.binary_search_by_key(&e.cell, |x| x.cell) {
                        b = b.min(es[i].t);
                    }
                }
                work += 4 * self.placed.len() as u64;
                self.resp_sum += d * (b - self.best[c]);
                self.best[c] = b;
            }
        }
        self.work += work;
    }
}
