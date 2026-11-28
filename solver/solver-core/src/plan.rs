//! Shift planning & fleet sizing entry point (`POST /plan`, specs/04).

use std::collections::HashSet;
use std::time::Instant;

use serde_json::{Map, Value, json};

use crate::error::SolveError;
use crate::eval::State;
use crate::eval::{Limits, Metrics, Objective, validate};
use crate::model::{
    Assignment, Instance, PlanMeta, PlanRequest, PlanResponse, RecommendedAllocation, RegionStats,
    SCHEMA_VERSION, SizingPoint,
};
use crate::problem::{Problem, T_PEN};
use crate::reach;
use crate::solvers::{Algo, Budget, COV_EPS, DEFAULT_BUDGET_MS, sweep};

/// Every deployable unit is placed.
pub const BASIS_FULL_FLEET: &str = "full_fleet_deployed";
/// Units remain because no feasible placement adds coverage (saturation,
/// doctrine / site / region caps, or an incomplete tactical pair).
pub const BASIS_SATURATED: &str = "coverage_saturated";

/// Composition schedule for legacy instances: neither a request `fleet_pool`
/// nor `unit_catalog[].available_units` (specs/04 §2 baseline roster 70 / 20 / 10): with `a` deployable units a
/// listed type may field at most `ceil(share * a)`; unlisted types are
/// uncapped. Without it the strongest unit type would fill the whole fleet.
pub const DEFAULT_ROSTER_SHARES: [(&str, f64); 2] = [("MotoPatrol", 0.20), ("TacticalUnit", 0.10)];

fn round4(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

fn override_f64(request: &PlanRequest, key: &str) -> Result<Option<f64>, SolveError> {
    match request.overrides.as_ref().and_then(|o| o.get(key)) {
        None => Ok(None),
        Some(v) => match v.as_f64() {
            Some(x) if x.is_finite() && x >= 0.0 => Ok(Some(x)),
            _ => Err(SolveError::InvalidRequest(format!(
                "override '{key}' must be a finite number >= 0, got {v}"
            ))),
        },
    }
}

/// Why units of `limits` stay off the street in `st` (which holds every
/// placement the solver found useful).
fn unplaced_reason(st: &State, limits: &Limits) -> String {
    let problem = st.problem();
    let mut st = st.clone();
    let mut parts = Vec::new();
    for (t, u) in problem.unit_types.iter().enumerate() {
        let left = limits.pool[t].saturating_sub(st.type_count(t));
        if left == 0 {
            continue;
        }
        let roomy = Limits {
            budget: u32::MAX,
            pool: vec![u32::MAX; problem.n_unit_types()],
        };
        let (mut feasible, mut useful, mut needs_pair) = (false, false, false);
        for pb in 0..problem.n_pbs() {
            if !problem.is_allowed(pb, t) {
                continue;
            }
            let g = st.group_size(pb, t);
            if st.can_add(pb, t, g, limits) {
                feasible = true;
                useful |= st.eval_add_cov(pb, t, g).1 > COV_EPS;
            } else if st.can_add(pb, t, g, &roomy) {
                needs_pair = true;
            }
        }
        if useful {
            parts.push(format!(
                "{} could still add coverage but the search did not place it",
                u.name
            ));
        } else if feasible {
            parts.push(format!(
                "no remaining {} placement adds coverage (reachable demand is saturated)",
                u.name
            ));
        } else if needs_pair {
            parts.push(format!(
                "the remaining {} cannot form the group required by tactical pairing",
                u.name
            ));
        } else {
            parts.push(format!(
                "doctrine, site or region caps block every remaining {} placement",
                u.name
            ));
        }
    }
    if parts.is_empty() {
        "no feasible placement remains".into()
    } else {
        parts.join("; ")
    }
}

/// Total shift fleet used for the reach scale: deployable + busy units, at
/// least 1. Mirrors the fleet resolution in `plan` (request pool > instance
/// counts > `p_max` only) from the raw catalog, because the scale is needed
/// before the `Problem` exists; malformed requests are rejected by `plan`.
fn fleet_for_reach(instance: &Instance, request: &PlanRequest) -> u32 {
    let p_busy = u32::try_from(request.busy_units.len()).unwrap_or(u32::MAX);
    let max_avail = request.p_max.saturating_sub(p_busy);
    let busy_of = |name: &str| {
        request
            .busy_units
            .iter()
            .filter(|b| b.unit_type == name)
            .count() as u64
    };
    let catalog = &instance.unit_catalog;
    let pool_sum: Option<u64> = if let Some(pool) = &request.fleet_pool {
        Some(
            catalog
                .iter()
                .map(|u| {
                    let n = pool.get(&u.unit_type).copied().unwrap_or(0);
                    u64::from(n).saturating_sub(busy_of(&u.unit_type))
                })
                .sum(),
        )
    } else if catalog.iter().any(|u| u.available_units.is_some()) {
        Some(
            catalog
                .iter()
                .map(|u| {
                    u64::from(u.available_units.unwrap_or(0)).saturating_sub(busy_of(&u.unit_type))
                })
                .sum(),
        )
    } else {
        None
    };
    let deployable = pool_sum.map_or(max_avail, |s| s.min(u64::from(max_avail)) as u32);
    deployable.saturating_add(p_busy).max(1)
}

/// Computes the sizing curve `P = max(1, P_busy) ..= p_max` and the
/// recommended allocation, which deploys every unit that still adds coverage. `instance` is the resolved artefact (the API layer
/// resolves `instance_ref` / inline `instance`). Deterministic given
/// `(instance, request)` including `request.solver.seed`.
pub fn plan(instance: &Instance, request: &PlanRequest) -> Result<PlanResponse, SolveError> {
    let started = Instant::now();
    if request.schema != SCHEMA_VERSION {
        return Err(SolveError::InvalidRequest(format!(
            "unsupported schema version {}, expected {SCHEMA_VERSION}",
            request.schema
        )));
    }
    let params = request.resolved_params()?;
    let solver = request.solver.clone().unwrap_or_default();
    let algo = Algo::parse(solver.algo.as_deref())?;
    let seed = solver.seed.unwrap_or(1);
    let budget_ms = solver.budget_ms.unwrap_or(DEFAULT_BUDGET_MS);
    let mut obj = Objective::from_params(&params);
    if let Some(v) = override_f64(request, "pmedian_weight")? {
        obj.pmedian_weight = v;
    }
    if let Some(v) = override_f64(request, "mu_cost")? {
        obj.mu_cost = v;
    }

    let window =
        instance.resolve_time_window(request.time_window.as_deref(), request.hour_of_day)?;
    // One reach scale for the whole request, from the total shift fleet
    // (deployable + busy): every point of the sizing curve is evaluated with
    // that same kernel, so the curve answers "what do fewer of *these* units
    // cover", not "what would a smaller fleet with wider beats cover".
    let reference = reach::reference_fleet_size(instance, request.overrides.as_ref())?;
    let reach_fleet = fleet_for_reach(instance, request);
    let scale = reach::reach_scale(reference, reach_fleet, &params);
    let problem = Problem::build_scaled(instance, &params, window, scale)?;
    let n_types = problem.n_unit_types();
    let p_max = request.p_max;
    if p_max == 0 {
        return Err(SolveError::InvalidFleetBudget(
            "p_max must be at least 1".into(),
        ));
    }

    let mut busy_by_type = vec![0u32; n_types];
    for b in &request.busy_units {
        let t = problem.unit_type_index(&b.unit_type).ok_or_else(|| {
            SolveError::InvalidRequest(format!(
                "busy unit '{}' has unknown unit_type '{}'",
                b.unit_id, b.unit_type
            ))
        })?;
        if problem.cell_index(b.incident_cell_id).is_none() {
            return Err(SolveError::InvalidRequest(format!(
                "busy unit '{}' references unknown incident_cell_id {}",
                b.unit_id, b.incident_cell_id
            )));
        }
        busy_by_type[t] += 1;
    }
    let p_busy = request.busy_units.len() as u64;
    if p_busy > p_max as u64 {
        return Err(SolveError::InvalidFleetBudget(format!(
            "{p_busy} busy units exceed p_max = {p_max}"
        )));
    }
    let p_busy = p_busy as u32;

    const UNCAPPED: u32 = u32::MAX / 2;
    let mut warnings = problem.warnings.clone();
    let roster: Vec<Option<f64>> = problem
        .unit_types
        .iter()
        .map(|u| {
            DEFAULT_ROSTER_SHARES
                .iter()
                .find(|(name, _)| *name == u.name)
                .map(|&(_, share)| share)
        })
        .collect();
    let instance_counts = problem
        .unit_types
        .iter()
        .any(|u| u.available_units.is_some());
    // Fleet resolution: request pool > instance counts > legacy default roster.
    let (pool_total, composition): (Option<Vec<u32>>, &str) = if let Some(fleet_pool) =
        &request.fleet_pool
    {
        let mut pool = vec![0; n_types];
        for (name, &n) in fleet_pool {
            let t = problem.unit_type_index(name).ok_or_else(|| {
                SolveError::InvalidRequest(format!("fleet_pool has unknown unit_type '{name}'"))
            })?;
            pool[t] = n;
        }
        (Some(pool), "fleet_pool")
    } else if instance_counts {
        let missing: Vec<&str> = problem
            .unit_types
            .iter()
            .filter(|u| u.available_units.is_none())
            .map(|u| u.name.as_str())
            .collect();
        if !missing.is_empty() {
            warnings.push(format!(
                    "unit_catalog declares available_units for some types only; treating {} as 0 available",
                    missing.join(", ")
                ));
        }
        let pool = problem
            .unit_types
            .iter()
            .map(|u| u.available_units.unwrap_or(0))
            .collect();
        (Some(pool), "instance_available_units")
    } else {
        // The roster only makes sense when some type is left to absorb the rest.
        let use_roster = roster.iter().any(Option::is_some) && roster.iter().any(Option::is_none);
        warnings.push(format!(
                "instance declares no fleet counts (unit_catalog[].available_units) and the request has no fleet_pool: p_max is the only fleet limit{}",
                if use_roster {
                    ", composition follows the default 70/20/10 roster"
                } else {
                    ""
                }
            ));
        (
            None,
            if use_roster {
                "default_roster_70_20_10"
            } else {
                "unconstrained"
            },
        )
    };
    let use_roster = composition == "default_roster_70_20_10";
    let mut pool = vec![UNCAPPED; n_types];
    if let Some(total) = &pool_total {
        for t in 0..n_types {
            if busy_by_type[t] > total[t] {
                return Err(SolveError::FleetPoolExceeded(format!(
                    "{} busy '{}' units exceed the {} available",
                    busy_by_type[t], problem.unit_types[t].name, total[t]
                )));
            }
            pool[t] = total[t] - busy_by_type[t];
        }
    }

    let pool_at = |a: u32| -> Vec<u32> {
        if !use_roster {
            return pool.clone();
        }
        roster
            .iter()
            .map(|share| share.map_or(UNCAPPED, |s| (s * f64::from(a)).ceil() as u32))
            .collect()
    };
    let max_avail = p_max - p_busy;
    let deployable = if pool_total.is_some() {
        let sum: u64 = pool.iter().map(|&n| u64::from(n)).sum();
        sum.min(u64::from(max_avail)) as u32
    } else {
        max_avail
    };
    debug_assert_eq!(reach_fleet, (deployable + p_busy).max(1));
    let mut budget = Budget::from_ms(budget_ms);
    let result = sweep(
        &problem,
        obj,
        &pool_at,
        deployable,
        algo,
        seed as u64,
        &mut budget,
    );

    // Deploy everything useful: the smallest size reaching the largest number
    // of placed units. Later sizes add no unit, only polish, so the frontier
    // is flat from there on and reuses the most polished such allocation.
    let most_placed = result.states[deployable as usize].total();
    let rec_avail = (0..=deployable)
        .find(|&a| result.states[a as usize].total() == most_placed)
        .unwrap_or(deployable);
    let rec_limits = Limits {
        budget: rec_avail,
        pool: pool_at(rec_avail),
    };
    let final_idx = if validate(
        &problem,
        &result.states[deployable as usize].placements(),
        &rec_limits,
    )
    .is_ok()
    {
        deployable
    } else {
        rec_avail
    };
    let state_idx = |a: u32| -> usize {
        if a >= rec_avail {
            final_idx as usize
        } else {
            a as usize
        }
    };
    let metrics: Vec<Metrics> = (0..=max_avail)
        .map(|a| result.states[state_idx(a)].metrics())
        .collect();

    // Curve over P = p_start..=p_max; `metrics[a]` is indexed by available units.
    let p_start = p_busy.max(1);
    let mut curve = Vec::with_capacity((p_max - p_start + 1) as usize);
    let mut prev_pct = 0.0;
    for p in p_start..=p_max {
        let m = &metrics[(p - p_busy) as usize];
        let pct = 100.0 * m.coverage;
        let sla_met = pct >= params.sla_min_coverage_pct
            && m.mean_response_min <= params.sla_max_mean_response_min
            && m.floors_met;
        curve.push(SizingPoint {
            p,
            pct_risk_covered: round4(pct),
            marginal_risk_gain_pct: round4(pct - prev_pct),
            mean_response_time_min: round4(m.mean_response_min),
            worst_region_coverage_pct: round4(100.0 * m.worst_region_coverage),
            equity_floors_met: m.floors_met,
            sla_met,
        });
        prev_pct = pct;
    }

    let pct_at = |p: u32| 100.0 * metrics[(p - p_busy) as usize].coverage;
    let elbow_from = if p_max > p_busy { p_busy + 1 } else { p_start };
    let elbow_p = (elbow_from..p_max)
        .find(|&p| {
            let q = (p + 2).min(p_max);
            (pct_at(q) - pct_at(p)) / f64::from(q - p) < params.elbow_min_marginal_gain_pct
        })
        .unwrap_or(p_max);
    let min_p_meeting_sla = curve.iter().find(|pt| pt.sla_met).map(|pt| pt.p);

    let rec_state = &result.states[state_idx(rec_avail)];
    let rec = &metrics[rec_avail as usize];
    let placements = rec_state.placements();
    validate(&problem, &placements, &rec_limits)?;
    let placed = rec_state.total();
    let recommended_p = (p_busy + rec_avail).max(p_start);
    let unplaced = deployable - placed;
    let basis = if unplaced == 0 {
        BASIS_FULL_FLEET
    } else {
        BASIS_SATURATED
    };
    let unplaced_reason = (unplaced > 0).then(|| {
        unplaced_reason(
            rec_state,
            &Limits {
                budget: deployable,
                pool: pool_at(deployable),
            },
        )
    });

    let busy_ids: HashSet<&str> = request
        .busy_units
        .iter()
        .map(|b| b.unit_id.as_str())
        .collect();
    let mut assignments = Vec::with_capacity(rec_state.total() as usize);
    let mut next_id = 0u32;
    let mut unit_counts = Map::new();
    for (t, u) in problem.unit_types.iter().enumerate() {
        unit_counts.insert(
            u.name.clone(),
            json!(rec_state.type_count(t) + busy_by_type[t]),
        );
    }
    for pl in &placements {
        for _ in 0..pl.count {
            let unit_id = loop {
                next_id += 1;
                let id = format!("U-{next_id:03}");
                if !busy_ids.contains(id.as_str()) {
                    break id;
                }
            };
            assignments.push(Assignment {
                unit_id,
                unit_type: problem.unit_types[pl.unit_type as usize].name.clone(),
                pb_id: problem.pb_ids[pl.pb as usize],
            });
        }
    }
    let per_region = (0..problem.n_regions())
        .map(|r| RegionStats {
            region_id: problem.region_ids[r].clone(),
            coverage_pct: round4(100.0 * rec.region_coverage[r]),
            floor_pct: round4(100.0 * problem.region_floor[r]),
            mean_response_min: round4(rec.region_response_min[r]),
            floor_met: rec.region_floor_met[r],
        })
        .collect();

    let composition_text = problem
        .unit_types
        .iter()
        .enumerate()
        .map(|(t, u)| format!("{} {}", rec_state.type_count(t), u.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut banner = if unplaced == 0 {
        format!("Deploying all {placed} available units ({composition_text})")
    } else {
        format!("Deploying {placed} of {deployable} available units ({composition_text})")
    };
    if p_busy > 0 {
        banner.push_str(&format!(" plus {p_busy} busy on incidents"));
    }
    if let Some(label) = &problem.time_window_label {
        banner.push_str(&format!(" for {label}"));
    }
    banner.push_str(&format!(
        ": covers {:.1}% of weighted risk at {:.1} min mean response.",
        100.0 * rec.coverage,
        rec.mean_response_min
    ));
    if let Some(reason) = &unplaced_reason {
        banner.push_str(&format!(" {unplaced} unit(s) stay in reserve: {reason}."));
    }
    let rec_sla_met = curve
        .iter()
        .find(|pt| pt.p == recommended_p)
        .is_some_and(|pt| pt.sla_met);
    if rec_sla_met {
        banner.push_str(&format!(
            " SLA met (>= {:.1}% coverage, <= {:.1} min, regional floors).",
            params.sla_min_coverage_pct, params.sla_max_mean_response_min
        ));
    } else {
        let regions_short = rec.region_floor_met.iter().filter(|&&ok| !ok).count();
        banner.push_str(&format!(
            " SLA not met ({regions_short} region(s) below floor; target >= {:.1}% coverage, <= {:.1} min).",
            params.sla_min_coverage_pct, params.sla_max_mean_response_min
        ));
    }
    banner.push_str(&format!(" Diminishing returns start at {elbow_p} units."));
    if let Some(note) = reach::banner_note(scale, reference, reach_fleet) {
        banner.push(' ');
        banner.push_str(&note);
    }

    let mut extra = Map::new();
    extra.insert("instance_id".into(), json!(problem.instance_id));
    reach::insert_meta(&mut extra, &problem, reference, reach_fleet);
    extra.insert("warnings".into(), json!(warnings));
    extra.insert("objective".into(), json!(rec.objective));
    extra.insert(
        "objective_weights".into(),
        json!({
            "lambda1": obj.lambda1,
            "lambda2": obj.lambda2,
            "pmedian_weight": obj.pmedian_weight,
            "mu_cost": obj.mu_cost,
            "t_pen_min": T_PEN,
        }),
    );
    extra.insert("composition".into(), json!(composition));
    extra.insert("min_p_meeting_sla".into(), json!(min_p_meeting_sla));
    extra.insert("deployable_units".into(), json!(deployable));
    let mut pool_used = Map::new();
    for (t, u) in problem.unit_types.iter().enumerate() {
        // `null` = no per-type limit (legacy instance without fleet counts).
        pool_used.insert(
            u.name.clone(),
            match &pool_total {
                Some(total) => json!(total[t]),
                None => match roster[t] {
                    Some(_) if use_roster => json!(pool_at(deployable)[t]),
                    _ => Value::Null,
                },
            },
        );
    }
    extra.insert("fleet_pool_used".into(), Value::Object(pool_used));
    extra.insert("unplaced_units".into(), json!(unplaced));
    if let Some(reason) = &unplaced_reason {
        extra.insert("unplaced_reason".into(), json!(reason));
    }
    extra.insert("p_busy".into(), json!(p_busy));
    extra.insert("placed_units".into(), json!(placed));
    // Per-cell coverage of the recommended allocation, in instance microzone
    // order, so clients can draw the solver's own numbers.
    let mut uncovered = vec![1.0_f64; problem.n_cells()];
    for pl in &placements {
        for edge in problem.coverage(pl.unit_type as usize, pl.pb as usize) {
            uncovered[edge.cell as usize] *= edge.q.powi(pl.count as i32);
        }
    }
    let cell_coverage: Vec<f64> = uncovered
        .iter()
        .map(|u| ((1.0 - u) * 1e4).round() / 1e4)
        .collect();
    extra.insert("cell_coverage".into(), json!(cell_coverage));
    extra.insert("unit_counts".into(), Value::Object(unit_counts));
    extra.insert("budget_ms".into(), json!(budget_ms));
    extra.insert("work_used".into(), json!(budget.used()));
    extra.insert("ils_iterations".into(), json!(result.ils_iterations));
    if budget.wall_clock_hit() {
        extra.insert("wall_clock_cutoff".into(), json!(true));
    }

    Ok(PlanResponse {
        schema: SCHEMA_VERSION,
        recommended_p,
        recommendation_basis: basis.into(),
        elbow_p,
        summary_banner: banner,
        sizing_curve: curve,
        recommended_allocation: RecommendedAllocation {
            p: recommended_p,
            assignments,
            per_region,
        },
        meta: PlanMeta {
            algo: algo.as_str().into(),
            seed,
            elapsed_ms: started.elapsed().as_millis() as u64,
            time_window: problem.time_window.clone(),
            extra,
        },
    })
}
