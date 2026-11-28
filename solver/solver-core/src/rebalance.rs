//! Dynamic mid-shift redeployment entry point (`POST /rebalance`, specs/05).
//!
//! Greedy best-improvement over `J_rebal = UncoveredRisk + EquityPenalty +
//! move costs`, working in demand units. The evaluator is private to this
//! module: only `Available` units contribute coverage.

use std::collections::HashSet;
use std::time::Instant;

use serde_json::{Map, json};

use crate::error::SolveError;
use crate::model::{
    Instance, RebalanceMeta, RebalanceMetrics, RebalanceRequest, RebalanceResponse, Relocation,
    SCHEMA_VERSION, UnitState,
};
use crate::problem::{Problem, T_PEN};
use crate::reach;

const ALGO: &str = "greedy_best_improvement";
/// Below this `q = 1 - p` the incremental division is abandoned for a full recompute.
const Q_EPS: f64 = 1e-9;
/// Relative tolerance (fraction of total demand) for "strictly improves".
const REL_EPS: f64 = 1e-9;

struct Unit {
    id: String,
    t: usize,
    /// `Some` for `Available` units (current PB index), `None` for busy ones.
    pb: Option<usize>,
    moved: bool,
}

/// Coverage state induced by per-`(pb, t)` counts of `Available` units.
#[derive(Clone)]
struct State {
    /// `pb * n_types + t`.
    cnt: Vec<u32>,
    pb_cnt: Vec<u32>,
    reg_cnt: Vec<u32>,
    /// `prod (1 - p)` per cell.
    uncov: Vec<f64>,
    /// `sum_{i in r} D_i * uncov_i`.
    reg_unc: Vec<f64>,
    total_unc: f64,
}

impl State {
    fn from_counts(p: &Problem, cnt: Vec<u32>) -> State {
        let nt = p.n_unit_types();
        let mut pb_cnt = vec![0u32; p.n_pbs()];
        let mut reg_cnt = vec![0u32; p.n_regions()];
        let mut uncov = vec![1.0f64; p.n_cells()];
        for pb in 0..p.n_pbs() {
            for t in 0..nt {
                let c = cnt[pb * nt + t];
                if c == 0 {
                    continue;
                }
                pb_cnt[pb] += c;
                if let Some(r) = p.pb_region[pb] {
                    reg_cnt[r as usize] += c;
                }
                for e in p.coverage(t, pb) {
                    uncov[e.cell as usize] *= e.q.powi(c as i32);
                }
            }
        }
        let mut reg_unc = vec![0.0; p.n_regions()];
        let mut total_unc = 0.0;
        for (i, u) in uncov.iter().enumerate() {
            let w = p.demand[i] * u;
            reg_unc[p.cell_region[i] as usize] += w;
            total_unc += w;
        }
        State {
            cnt,
            pb_cnt,
            reg_cnt,
            uncov,
            reg_unc,
            total_unc,
        }
    }

    fn coverage_pct(&self, p: &Problem) -> f64 {
        100.0 * (1.0 - self.total_unc / p.total_demand)
    }

    fn mean_response(&self, p: &Problem) -> f64 {
        let nt = p.n_unit_types();
        let mut best = vec![T_PEN; p.n_cells()];
        for pb in 0..p.n_pbs() {
            for t in 0..nt {
                if self.cnt[pb * nt + t] == 0 {
                    continue;
                }
                for e in p.coverage(t, pb) {
                    let b = &mut best[e.cell as usize];
                    if e.t < *b {
                        *b = e.t;
                    }
                }
            }
        }
        best.iter().zip(&p.demand).map(|(t, d)| t * d).sum::<f64>() / p.total_demand
    }
}

/// `(min_r c_r, EquityPenalty)` for per-region uncovered sums; regions without
/// demand are skipped.
fn equity(p: &Problem, reg_unc: &[f64]) -> (f64, f64) {
    let mut worst = f64::INFINITY;
    let mut deficit = 0.0;
    for (r, &unc) in reg_unc.iter().enumerate() {
        let d = p.region_demand[r];
        if d <= 0.0 {
            continue;
        }
        let c = 1.0 - unc / d;
        worst = worst.min(c);
        deficit += d * (p.region_floor[r] - c).max(0.0);
    }
    if !worst.is_finite() {
        worst = 0.0;
    }
    (
        worst,
        -p.params.lambda1 * p.total_demand * worst + p.params.lambda2 * deficit,
    )
}

#[derive(Clone, Copy)]
struct Cand {
    from: usize,
    to: usize,
    t: usize,
    k: u32,
    minutes: f64,
    /// Change in total uncovered demand (negative = coverage gained).
    d_unc: f64,
    /// Change in `J_rebal` including move costs (negative = better).
    d_j: f64,
    /// Region whose uncovered demand drops the most.
    top_region: usize,
}

struct Scratch {
    factor: Vec<f64>,
    touched: Vec<u32>,
    reg_unc: Vec<f64>,
}

/// Delta of moving `k` type-`t` units `from -> to`:
/// `(d_unc, new EquityPenalty, top_region)`.
fn eval_move(
    p: &Problem,
    s: &State,
    sc: &mut Scratch,
    from: usize,
    to: usize,
    t: usize,
    k: u32,
) -> (f64, f64, usize) {
    let mut exact = true;
    let mut d_unc = 0.0;
    for e in p.coverage(t, from) {
        if e.q < Q_EPS {
            exact = false;
            break;
        }
        let f = &mut sc.factor[e.cell as usize];
        if *f == 1.0 {
            sc.touched.push(e.cell);
        }
        *f /= e.q.powi(k as i32);
    }
    if exact {
        for e in p.coverage(t, to) {
            let f = &mut sc.factor[e.cell as usize];
            if *f == 1.0 {
                sc.touched.push(e.cell);
            }
            *f *= e.q.powi(k as i32);
        }
        sc.reg_unc.copy_from_slice(&s.reg_unc);
        for &c in &sc.touched {
            let i = c as usize;
            let d = p.demand[i] * s.uncov[i] * (sc.factor[i] - 1.0);
            sc.reg_unc[p.cell_region[i] as usize] += d;
            d_unc += d;
        }
    }
    for &c in &sc.touched {
        sc.factor[c as usize] = 1.0;
    }
    sc.touched.clear();
    if !exact {
        let nt = p.n_unit_types();
        let mut cnt = s.cnt.clone();
        cnt[from * nt + t] -= k;
        cnt[to * nt + t] += k;
        let ns = State::from_counts(p, cnt);
        sc.reg_unc.copy_from_slice(&ns.reg_unc);
        d_unc = ns.total_unc - s.total_unc;
    }
    let mut top_region = p.pb_region[to].map_or(0, |r| r as usize);
    let mut top = 0.0;
    for (r, (a, b)) in sc.reg_unc.iter().zip(&s.reg_unc).enumerate() {
        if a - b < top {
            top = a - b;
            top_region = r;
        }
    }
    (d_unc, equity(p, &sc.reg_unc).1, top_region)
}

struct Search<'a> {
    p: &'a Problem,
    units: Vec<Unit>,
    state: State,
    /// Demand-unit cost of one minute of transit / one moved unit.
    c_dist: f64,
    c_switch: f64,
    sc: Scratch,
}

impl Search<'_> {
    fn violations(&self) -> Vec<(usize, usize)> {
        let nt = self.p.n_unit_types();
        let mut v = Vec::new();
        for pb in 0..self.p.n_pbs() {
            for t in 0..nt {
                let c = self.state.cnt[pb * nt + t];
                if c > 0 && (c < self.p.min_group(pb, t) || !self.p.is_allowed(pb, t)) {
                    v.push((pb, t));
                }
            }
        }
        v
    }

    /// Unmoved available units at `(pb, t)`, ascending by unit id.
    fn movable(&self, pb: usize, t: usize) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.units.len())
            .filter(|&u| {
                let x = &self.units[u];
                x.pb == Some(pb) && x.t == t && !x.moved
            })
            .collect();
        v.sort_by(|&a, &b| self.units[a].id.cmp(&self.units[b].id));
        v
    }

    /// All feasible group moves with at most `budget` units, in deterministic
    /// `(from, t, k, to)` index order.
    fn candidates(&mut self, budget: u32) -> Vec<Cand> {
        let p = self.p;
        let nt = p.n_unit_types();
        let mut movable = vec![0u32; p.n_pbs() * nt];
        for u in &self.units {
            if let (Some(pb), false) = (u.pb, u.moved) {
                movable[pb * nt + u.t] += 1;
            }
        }
        let eq_now = equity(p, &self.state.reg_unc).1;
        let t_max = p.params.max_reposition_minutes;
        let mut out = Vec::new();
        for from in 0..p.n_pbs() {
            for t in 0..nt {
                let m = movable[from * nt + t];
                if m == 0 {
                    continue;
                }
                let c_from = self.state.cnt[from * nt + t];
                for k in 1..=m.min(budget) {
                    let left = c_from - k;
                    if left != 0 && left < p.min_group(from, t) {
                        continue;
                    }
                    for link in p.pb_links(from) {
                        let to = link.to as usize;
                        if to == from || !p.is_allowed(to, t) {
                            continue;
                        }
                        let Some(minutes) = p.pb_travel_minutes(from, to, t) else {
                            continue;
                        };
                        if minutes > t_max
                            || self.state.pb_cnt[to] + k > p.pb_max_units[to]
                            || self.state.cnt[to * nt + t] + k < p.min_group(to, t)
                        {
                            continue;
                        }
                        if let Some(r) = p.pb_region[to]
                            && p.pb_region[from] != Some(r)
                            && self.state.reg_cnt[r as usize] + k > p.region_max_units[r as usize]
                        {
                            continue;
                        }
                        let (d_unc, eq_new, top_region) =
                            eval_move(p, &self.state, &mut self.sc, from, to, t, k);
                        let cost = k as f64 * (self.c_dist * minutes + self.c_switch);
                        out.push(Cand {
                            from,
                            to,
                            t,
                            k,
                            minutes,
                            d_unc,
                            d_j: d_unc + eq_new - eq_now + cost,
                            top_region,
                        });
                    }
                }
            }
        }
        out
    }

    /// Applies `c`, returning the moved unit indices (ascending unit id).
    fn apply(&mut self, c: &Cand) -> Vec<usize> {
        let nt = self.p.n_unit_types();
        let picked: Vec<usize> = self
            .movable(c.from, c.t)
            .into_iter()
            .take(c.k as usize)
            .collect();
        for &u in &picked {
            self.units[u].pb = Some(c.to);
            self.units[u].moved = true;
        }
        let mut cnt = self.state.cnt.clone();
        cnt[c.from * nt + c.t] -= c.k;
        cnt[c.to * nt + c.t] += c.k;
        // Full recompute after each accepted move keeps products drift-free.
        self.state = State::from_counts(self.p, cnt);
        picked
    }

    /// Deterministic tie-break key: lowest unit id, then destination PB id.
    fn key(&self, c: &Cand) -> (String, u32) {
        let first = self.movable(c.from, c.t)[0];
        (self.units[first].id.clone(), self.p.pb_ids[c.to])
    }

    fn best<F: Fn(&Cand) -> bool>(&self, cands: &[Cand], keep: F) -> Option<Cand> {
        let tol = REL_EPS * self.p.total_demand;
        let mut best: Option<(Cand, (String, u32))> = None;
        for c in cands.iter().filter(|c| keep(c)) {
            let better = match &best {
                None => true,
                Some((b, bk)) => c.d_j < b.d_j - tol || (c.d_j <= b.d_j + tol && self.key(c) < *bk),
            };
            if better {
                best = Some((*c, self.key(c)));
            }
        }
        best.map(|(c, _)| c)
    }
}

struct Move {
    cand: Cand,
    units: Vec<usize>,
    safety: bool,
}

fn bad(msg: String) -> SolveError {
    SolveError::InvalidRequest(msg)
}

/// Recommends at most `max_relocations` hysteresis-gated moves of `Available`
/// units. `instance` is the resolved artefact. Deterministic given
/// `(instance, request)` including `request.solver.seed` (the greedy itself
/// uses no randomness; only `meta.elapsed_ms` varies between runs).
pub fn rebalance(
    instance: &Instance,
    request: &RebalanceRequest,
) -> Result<RebalanceResponse, SolveError> {
    let started = Instant::now();
    if request.schema != SCHEMA_VERSION {
        return Err(bad(format!(
            "unsupported schema version {}, expected {SCHEMA_VERSION}",
            request.schema
        )));
    }
    let params = request.resolved_params()?;
    let window =
        instance.resolve_time_window(request.time_window.as_deref(), request.hour_of_day)?;
    // Reach scales with the whole fleet in the request state (available + busy).
    let reference = reach::reference_fleet_size(instance, request.overrides.as_ref())?;
    let fleet = u32::try_from(request.units.len())
        .unwrap_or(u32::MAX)
        .max(1);
    let scale = reach::reach_scale(reference, fleet, &params);
    let problem = Problem::build_scaled(instance, &params, window, scale)?;
    let p = &problem;
    let built = Instant::now();
    let nt = p.n_unit_types();
    let mut warnings = p.warnings.clone();

    if request.units.is_empty() {
        return Err(bad("units must not be empty".into()));
    }
    let mut seen = HashSet::new();
    let mut units = Vec::with_capacity(request.units.len());
    let mut cnt = vec![0u32; p.n_pbs() * nt];
    let mut pre_cnt = vec![0u32; p.n_pbs() * nt];
    let mut n_busy = 0u32;
    for u in &request.units {
        let id = &u.unit_id;
        if !seen.insert(id.as_str()) {
            return Err(bad(format!("duplicate unit_id '{id}'")));
        }
        let t = p
            .unit_type_index(&u.unit_type)
            .ok_or_else(|| bad(format!("unit '{id}': unknown unit_type '{}'", u.unit_type)))?;
        let pb = match u.state {
            UnitState::Available => {
                let pb_id = u
                    .current_pb_id
                    .ok_or_else(|| bad(format!("available unit '{id}' requires current_pb_id")))?;
                let pb = p
                    .pb_index(pb_id)
                    .ok_or_else(|| bad(format!("unit '{id}': unknown current_pb_id {pb_id}")))?;
                if p.is_allowed(pb, t) {
                    pre_cnt[pb * nt + t] += 1;
                } else if p.time_window.is_some()
                    && instance.base_points[pb]
                        .allowed_unit_types
                        .contains(&u.unit_type)
                {
                    // Statically eligible but excluded by the active window's
                    // tier override: the unit covers nothing where it stands and
                    // its withdrawal is a mandatory safety move (specs/05 §5).
                    warnings.push(format!(
                        "unit '{id}' ({}) at base point pb_id={pb_id} is ineligible there during time window '{}' ({:?}); scheduling a mandatory safety relocation",
                        u.unit_type,
                        p.time_window.as_deref().unwrap_or_default(),
                        p.pb_tier[pb]
                    ));
                } else {
                    return Err(SolveError::DoctrineViolation(format!(
                        "unit '{id}' ({}) is stationed at base point pb_id={pb_id} ({:?}), which does not allow that unit type",
                        u.unit_type, p.pb_tier[pb]
                    )));
                }
                cnt[pb * nt + t] += 1;
                Some(pb)
            }
            UnitState::BusyOnIncident => {
                n_busy += 1;
                let cell = u
                    .incident_cell_id
                    .ok_or_else(|| bad(format!("busy unit '{id}' requires incident_cell_id")))?;
                if p.cell_index(cell).is_none() {
                    return Err(bad(format!("unit '{id}': unknown incident_cell_id {cell}")));
                }
                if let Some(eta) = u.release_eta_min
                    && !(eta.is_finite() && eta >= 0.0)
                {
                    return Err(bad(format!(
                        "unit '{id}': release_eta_min must be finite and >= 0, got {eta}"
                    )));
                }
                if let Some(prior) = u.prior_pb_id {
                    let pb = p
                        .pb_index(prior)
                        .ok_or_else(|| bad(format!("unit '{id}': unknown prior_pb_id {prior}")))?;
                    if p.is_allowed(pb, t) {
                        pre_cnt[pb * nt + t] += 1;
                    } else {
                        warnings.push(format!(
                            "busy unit '{id}': prior_pb_id {prior} does not allow {}; ignored for pre-incident coverage",
                            u.unit_type
                        ));
                    }
                } else {
                    warnings.push(format!(
                        "busy unit '{id}' has no prior_pb_id; pre-incident coverage excludes it"
                    ));
                }
                None
            }
        };
        units.push(Unit {
            id: id.clone(),
            t,
            pb,
            moved: false,
        });
    }

    let state = State::from_counts(p, cnt);
    for pb in 0..p.n_pbs() {
        if state.pb_cnt[pb] > p.pb_max_units[pb] {
            warnings.push(format!(
                "base point pb_id={} holds {} available units, above max_units={}",
                p.pb_ids[pb], state.pb_cnt[pb], p.pb_max_units[pb]
            ));
        }
    }
    for r in 0..p.n_regions() {
        if state.reg_cnt[r] > p.region_max_units[r] {
            warnings.push(format!(
                "region '{}' holds {} available units, above max_units={}",
                p.region_ids[r], state.reg_cnt[r], p.region_max_units[r]
            ));
        }
    }

    let pre_cov = State::from_counts(p, pre_cnt).coverage_pct(p);
    let degraded_unc = state.total_unc;
    let degraded_cov = state.coverage_pct(p);
    let before_resp = state.mean_response(p);
    let before_worst = 100.0 * equity(p, &state.reg_unc).0;

    // specs/05 §3: lambdas are scaled by the mean per-unit demand share.
    let d_unit = p.total_demand / request.units.len().max(1) as f64;
    let mut search = Search {
        p,
        units,
        state,
        c_dist: params.lambda_dist * d_unit,
        c_switch: params.lambda_switch * d_unit,
        sc: Scratch {
            factor: vec![1.0; p.n_cells()],
            touched: Vec::new(),
            reg_unc: vec![0.0; p.n_regions()],
        },
    };
    let tol = REL_EPS * p.total_demand;
    let mut remaining = params.max_relocations;
    let mut moves: Vec<Move> = Vec::new();

    // Mandatory pairing repair (specs/05 §5): exempt from the gain threshold
    // and from the J-improvement test, but not from the hard move limits.
    loop {
        let viol = search.violations();
        if viol.is_empty() {
            break;
        }
        let cands = if remaining > 0 {
            search.candidates(remaining)
        } else {
            Vec::new()
        };
        let fix = search.best(&cands, |c| {
            viol.contains(&(c.from, c.t)) || viol.contains(&(c.to, c.t))
        });
        let Some(c) = fix else {
            for (pb, t) in viol {
                warnings.push(if p.is_allowed(pb, t) {
                    format!(
                        "unpaired {} at base point pb_id={} (min group {}) could not be repaired within the move limits",
                        p.unit_types[t].name,
                        p.pb_ids[pb],
                        p.min_group(pb, t)
                    )
                } else {
                    format!(
                        "{} at base point pb_id={} is ineligible there in the active time window and could not be withdrawn within the move limits",
                        p.unit_types[t].name, p.pb_ids[pb]
                    )
                });
            }
            break;
        };
        remaining -= c.k;
        let picked = search.apply(&c);
        moves.push(Move {
            cand: c,
            units: picked,
            safety: true,
        });
    }
    let n_safety = moves.len();
    let after_safety_unc = search.state.total_unc;
    let snapshot: (Vec<(Option<usize>, bool)>, State) = (
        search.units.iter().map(|u| (u.pb, u.moved)).collect(),
        search.state.clone(),
    );

    let mut best_raw_gain = 0.0f64;
    let mut first = true;
    while remaining > 0 {
        let cands = search.candidates(remaining);
        if first {
            best_raw_gain = cands.iter().map(|c| -c.d_unc).fold(0.0, f64::max);
            first = false;
        }
        let Some(c) = search.best(&cands, |c| c.d_unc < -tol && c.d_j < -tol) else {
            break;
        };
        remaining -= c.k;
        let picked = search.apply(&c);
        moves.push(Move {
            cand: c,
            units: picked,
            safety: false,
        });
    }

    // Hysteresis gate on the optional moves as a whole (specs/05 §4 constraint 3).
    let optional_gain_pct = 100.0 * (after_safety_unc - search.state.total_unc) / p.total_demand;
    let mut gated = false;
    if moves.len() > n_safety && optional_gain_pct < params.min_gain_threshold_pct {
        gated = true;
        moves.truncate(n_safety);
        for (u, (pb, moved)) in search.units.iter_mut().zip(&snapshot.0) {
            u.pb = *pb;
            u.moved = *moved;
        }
        search.state = snapshot.1;
    }

    let mut relocations = Vec::new();
    let mut total_transit = 0.0;
    for m in &moves {
        let c = &m.cand;
        let gain_pct = -100.0 * c.d_unc / p.total_demand;
        let reason = if m.safety {
            format!(
                "Mandatory safety move: restores {} {} doctrine ({:+.2} pp city risk covered)",
                p.unit_types[c.t].name,
                if p.is_allowed(c.from, c.t) {
                    "pairing"
                } else {
                    "time-window eligibility"
                },
                gain_pct
            )
        } else {
            format!(
                "Backfills coverage gap in {} (+{:.2} pp city risk covered{})",
                p.region_names[c.top_region],
                gain_pct,
                if c.k > 1 { ", moved as a group" } else { "" }
            )
        };
        for &u in &m.units {
            total_transit += c.minutes;
            relocations.push(Relocation {
                unit_id: search.units[u].id.clone(),
                unit_type: p.unit_types[c.t].name.clone(),
                from_pb_id: p.pb_ids[c.from],
                to_pb_id: p.pb_ids[c.to],
                transit_minutes: c.minutes,
                reason: reason.clone(),
            });
        }
    }

    let post_cov = search.state.coverage_pct(p);
    let recovered = degraded_unc - search.state.total_unc;
    let hole = 100.0 * degraded_unc / p.total_demand - (100.0 - pre_cov);
    let recovered_pct = 100.0 * recovered / p.total_demand;
    let hole_recovered_pct = if recovered_pct <= 0.0 {
        0.0
    } else if hole <= 1e-9 {
        100.0
    } else {
        (100.0 * recovered_pct / hole).min(100.0)
    };

    let triggered = !relocations.is_empty();
    let trigger_reason = if moves.len() > n_safety {
        "coverage_hole_exceeded_hysteresis"
    } else if n_safety > 0 {
        "mandatory_safety_move"
    } else if gated {
        "gain_below_hysteresis_threshold"
    } else if params.max_relocations == 0 {
        "movement_budget_exhausted"
    } else if best_raw_gain > tol {
        "move_cost_exceeds_gain"
    } else {
        "no_improving_move"
    };
    let mut summary = if triggered {
        format!(
            "Rebalance: move {} unit(s) ({:.1} min total transit) to lift risk coverage from {:.1}% to {:.1}% ({} busy, pre-incident {:.1}%).",
            relocations.len(),
            total_transit,
            degraded_cov,
            post_cov,
            n_busy,
            pre_cov
        )
    } else {
        format!(
            "No move worth it: coverage stays at {:.1}% ({} busy, pre-incident {:.1}%); {}.",
            degraded_cov,
            n_busy,
            pre_cov,
            trigger_reason.replace('_', " ")
        )
    };
    if let Some(note) = reach::banner_note(scale, reference, fleet) {
        summary.push(' ');
        summary.push_str(&note);
    }

    let mut extra = Map::new();
    reach::insert_meta(&mut extra, p, reference, fleet);
    extra.insert("algo".into(), json!(ALGO));
    extra.insert("summary".into(), json!(summary));
    extra.insert("warnings".into(), json!(warnings));
    extra.insert("coverage_gain_pct".into(), json!(post_cov - degraded_cov));
    extra.insert(
        "search_ms".into(),
        json!(built.elapsed().as_secs_f64() * 1e3),
    );
    extra.insert("safety_moves".into(), json!(n_safety));
    extra.insert(
        "units_available".into(),
        json!(request.units.len() as u32 - n_busy),
    );
    extra.insert("units_busy".into(), json!(n_busy));
    extra.insert("mean_response_min_before".into(), json!(before_resp));
    extra.insert(
        "mean_response_min_after".into(),
        json!(search.state.mean_response(p)),
    );
    extra.insert(
        "worst_region_coverage_pct_before".into(),
        json!(before_worst),
    );
    extra.insert(
        "worst_region_coverage_pct_after".into(),
        json!(100.0 * equity(p, &search.state.reg_unc).0),
    );

    Ok(RebalanceResponse {
        schema: SCHEMA_VERSION,
        rebalance_triggered: triggered,
        trigger_reason: trigger_reason.into(),
        metrics: RebalanceMetrics {
            pre_incident_coverage_pct: pre_cov,
            degraded_coverage_pct: degraded_cov,
            post_rebalance_coverage_pct: post_cov,
            hole_recovered_pct,
            units_moved: relocations.len() as u32,
            total_transit_minutes: total_transit,
        },
        relocations,
        meta: RebalanceMeta {
            seed: request.solver.as_ref().and_then(|s| s.seed).unwrap_or(0),
            elapsed_ms: started.elapsed().as_millis() as u64,
            time_window: p.time_window.clone(),
            extra,
        },
    })
}
