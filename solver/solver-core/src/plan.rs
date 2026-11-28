//! Shift planning & fleet sizing entry point (`POST /plan`, specs/04).

use std::collections::HashSet;
use std::time::Instant;

use serde_json::{Map, Value, json};

use crate::error::SolveError;
use crate::eval::{Limits, Metrics, Objective, validate};
use crate::model::{
    Assignment, Instance, PlanMeta, PlanRequest, PlanResponse, RecommendedAllocation, RegionStats,
    SCHEMA_VERSION, SizingPoint,
};
use crate::problem::{Problem, T_PEN};
use crate::solvers::{Algo, Budget, DEFAULT_BUDGET_MS, sweep};

pub const BASIS_SLA: &str = "sla_target_met";
pub const BASIS_ELBOW: &str = "diminishing_returns_elbow";

/// Default composition schedule when the request has no `fleet_pool`
/// (specs/04 §2 baseline roster 70 / 20 / 10): with `a` deployable units a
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

/// Computes the sizing curve `P = max(1, P_busy) ..= p_max`, the recommended
/// `P*` and its allocation. `instance` is the resolved artefact (the API layer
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

    let problem = Problem::build(instance, &params)?;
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
    let mut pool = vec![UNCAPPED; n_types];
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
    // The roster only makes sense when some type is left to absorb the rest.
    let use_roster = request.fleet_pool.is_none()
        && roster.iter().any(Option::is_some)
        && roster.iter().any(Option::is_none);
    if let Some(fleet_pool) = &request.fleet_pool {
        pool = vec![0; n_types];
        for (name, &n) in fleet_pool {
            let t = problem.unit_type_index(name).ok_or_else(|| {
                SolveError::InvalidRequest(format!("fleet_pool has unknown unit_type '{name}'"))
            })?;
            pool[t] = n;
        }
        for t in 0..n_types {
            if busy_by_type[t] > pool[t] {
                return Err(SolveError::FleetPoolExceeded(format!(
                    "{} busy '{}' units exceed fleet_pool = {}",
                    busy_by_type[t], problem.unit_types[t].name, pool[t]
                )));
            }
            pool[t] -= busy_by_type[t];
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
    let mut budget = Budget::from_ms(budget_ms);
    let result = sweep(
        &problem,
        obj,
        &pool_at,
        max_avail,
        algo,
        seed as u64,
        &mut budget,
    );
    let metrics: Vec<Metrics> = result.states.iter().map(|s| s.metrics()).collect();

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
    let sla_p = curve.iter().find(|pt| pt.sla_met).map(|pt| pt.p);
    let (recommended_p, basis) = match sla_p {
        Some(p) => (p, BASIS_SLA),
        None => (elbow_p, BASIS_ELBOW),
    };

    let rec_avail = recommended_p - p_busy;
    let rec_state = &result.states[rec_avail as usize];
    let rec = &metrics[rec_avail as usize];
    let placements = rec_state.placements();
    validate(
        &problem,
        &placements,
        &Limits {
            budget: rec_avail,
            pool: pool_at(rec_avail),
        },
    )?;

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

    let placed = rec_state.total();
    let mut banner = format!(
        "Recommended fleet for this shift: {recommended_p} units ({placed} available at Base Points + {p_busy} pre-committed busy); covers {:.1}% of weighted risk at {:.1} min mean response time",
        100.0 * rec.coverage,
        rec.mean_response_min
    );
    if basis == BASIS_SLA {
        banner.push_str(&format!(
            "; smallest fleet meeting the SLA (>= {:.1}% coverage, <= {:.1} min, regional floors met)",
            params.sla_min_coverage_pct, params.sla_max_mean_response_min
        ));
        if elbow_p != recommended_p {
            banner.push_str(&format!(
                "; diminishing returns start at {elbow_p} units (< {:.1}% per additional unit)",
                params.elbow_min_marginal_gain_pct
            ));
        }
    } else {
        let regions_short = rec.region_floor_met.iter().filter(|&&ok| !ok).count();
        banner.push_str(&format!(
            "; SLA (>= {:.1}% coverage, <= {:.1} min, regional floors) is not reachable within p_max = {p_max} ({regions_short} region(s) below floor); above {recommended_p} units marginal gain drops below {:.1}% per additional unit",
            params.sla_min_coverage_pct,
            params.sla_max_mean_response_min,
            params.elbow_min_marginal_gain_pct
        ));
    }
    banner.push('.');

    let mut extra = Map::new();
    extra.insert("instance_id".into(), json!(problem.instance_id));
    extra.insert("warnings".into(), json!(problem.warnings));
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
    extra.insert(
        "composition".into(),
        json!(if request.fleet_pool.is_some() {
            "fleet_pool"
        } else if use_roster {
            "default_roster_70_20_10"
        } else {
            "unconstrained"
        }),
    );
    extra.insert("p_busy".into(), json!(p_busy));
    extra.insert("placed_units".into(), json!(placed));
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
            extra,
        },
    })
}
