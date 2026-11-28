use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde_json::{Value, json};
use solver_core::eval::{Limits, Objective, Placement, State, evaluate, validate};
use solver_core::model::{
    BasePoint, Instance, Metadata, Microzone, PlanRequest, PlanResponse, Preset, Region,
    TravelPbToCell, UnitSpec, ZoneTier,
};
use solver_core::solvers::{Algo, Budget, sweep};
use solver_core::{Problem, SolveError, T_PEN, plan};

fn small() -> &'static Instance {
    static INSTANCE: OnceLock<Instance> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/processed/instance.small.json");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        serde_json::from_str(&text).unwrap()
    })
}

fn request(v: Value) -> PlanRequest {
    let mut base = json!({ "schema": 1, "instance_ref": "x", "solver": { "budget_ms": 20 } });
    for (k, val) in v.as_object().unwrap() {
        base[k] = val.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn strip_elapsed(mut r: PlanResponse) -> PlanResponse {
    r.meta.elapsed_ms = 0;
    r
}

/// Re-derives every hard constraint from the raw instance and the response.
fn check_response(instance: &Instance, req: &PlanRequest, resp: &PlanResponse) {
    let p_busy = req.busy_units.len() as u32;
    let p_start = p_busy.max(1);
    assert_eq!(resp.schema, 1);
    assert_eq!(
        resp.sizing_curve.iter().map(|s| s.p).collect::<Vec<_>>(),
        (p_start..=req.p_max).collect::<Vec<_>>()
    );
    for w in resp.sizing_curve.windows(2) {
        assert!(
            w[1].pct_risk_covered >= w[0].pct_risk_covered,
            "curve not monotone at p={}",
            w[1].p
        );
        assert!(
            (w[1].marginal_risk_gain_pct - (w[1].pct_risk_covered - w[0].pct_risk_covered)).abs()
                < 1e-3
        );
    }
    for s in &resp.sizing_curve {
        assert!((0.0..=100.0).contains(&s.pct_risk_covered));
        assert!(s.mean_response_time_min > 0.0 && s.mean_response_time_min <= T_PEN);
        assert!(s.worst_region_coverage_pct <= s.pct_risk_covered + 1e-6);
    }
    assert!((p_start..=req.p_max).contains(&resp.recommended_p));
    assert!((p_start..=req.p_max).contains(&resp.elbow_p));
    let rec_point = resp
        .sizing_curve
        .iter()
        .find(|s| s.p == resp.recommended_p)
        .unwrap();
    match resp.recommendation_basis.as_str() {
        "sla_target_met" => {
            assert!(rec_point.sla_met);
            assert!(
                resp.sizing_curve
                    .iter()
                    .all(|s| s.p >= resp.recommended_p || !s.sla_met)
            );
        }
        "diminishing_returns_elbow" => {
            assert!(resp.sizing_curve.iter().all(|s| !s.sla_met));
            assert_eq!(resp.recommended_p, resp.elbow_p);
        }
        other => panic!("unexpected basis {other}"),
    }
    assert!(!resp.summary_banner.is_empty());

    let alloc = &resp.recommended_allocation;
    assert_eq!(alloc.p, resp.recommended_p);
    assert!(alloc.assignments.len() as u32 + p_busy <= resp.recommended_p);
    assert_eq!(alloc.per_region.len(), instance.regions.len());

    let pbs: HashMap<u32, &BasePoint> = instance.base_points.iter().map(|b| (b.pb_id, b)).collect();
    let catalog: HashMap<&str, &UnitSpec> = instance
        .unit_catalog
        .iter()
        .map(|u| (u.unit_type.as_str(), u))
        .collect();
    let mut per_pb: HashMap<u32, u32> = HashMap::new();
    let mut per_pb_type: HashMap<(u32, &str), u32> = HashMap::new();
    let mut per_region: HashMap<&str, u32> = HashMap::new();
    let mut per_type: HashMap<&str, u32> = HashMap::new();
    let mut ids = std::collections::HashSet::new();
    for b in &req.busy_units {
        *per_type.entry(b.unit_type.as_str()).or_default() += 1;
        ids.insert(b.unit_id.clone());
    }
    for a in &alloc.assignments {
        assert!(
            ids.insert(a.unit_id.clone()),
            "duplicate unit id {}",
            a.unit_id
        );
        let pb = pbs[&a.pb_id];
        let spec = catalog[a.unit_type.as_str()];
        assert!(
            pb.allowed_unit_types.contains(&a.unit_type),
            "{} placed at pb {} which disallows it",
            a.unit_type,
            a.pb_id
        );
        assert!(
            spec.allowed_zone_tiers.contains(&pb.zone_tier) || pb.is_perimeter_access,
            "{} placed in forbidden tier at pb {}",
            a.unit_type,
            a.pb_id
        );
        *per_pb.entry(a.pb_id).or_default() += 1;
        *per_pb_type
            .entry((a.pb_id, a.unit_type.as_str()))
            .or_default() += 1;
        *per_region.entry(pb.region_id.as_str()).or_default() += 1;
        *per_type.entry(a.unit_type.as_str()).or_default() += 1;
    }
    for (pb_id, n) in &per_pb {
        assert!(*n <= pbs[pb_id].max_units, "pb {pb_id} over max_units");
    }
    for ((pb_id, ty), n) in &per_pb_type {
        let pb = pbs[pb_id];
        let mut need = pb.min_paired_units;
        if pb.zone_tier == ZoneTier::HighArmedRisk && !pb.is_perimeter_access {
            need = need.max(catalog[ty].high_risk_min_paired.unwrap_or(1));
        }
        assert!(*n >= need, "pb {pb_id} has {n} {ty}, pairing needs {need}");
    }
    for r in &instance.regions {
        let n = per_region.get(r.region_id.as_str()).copied().unwrap_or(0);
        assert!(n <= r.max_units, "region {} over max_units", r.region_id);
    }
    if let Some(pool) = &req.fleet_pool {
        for (ty, n) in &per_type {
            assert!(*n <= pool.get(*ty).copied().unwrap_or(0), "{ty} over pool");
        }
    }
}

#[test]
fn presets_respect_constraints_on_small_instance() {
    let instance = small();
    for preset in Preset::ALL {
        for algo in ["greedy", "swap", "ils"] {
            let req = request(json!({
                "preset": preset.as_str(),
                "p_max": 20,
                "solver": { "algo": algo, "budget_ms": 20, "seed": 7 }
            }));
            let resp = plan(instance, &req).unwrap();
            check_response(instance, &req, &resp);
            assert_eq!(resp.meta.algo, algo);
            assert_eq!(resp.meta.seed, 7);
            assert_eq!(resp.sizing_curve.len(), 20);
            assert!(resp.sizing_curve[19].pct_risk_covered > 20.0);
        }
    }
}

#[test]
fn reported_metrics_match_from_scratch_evaluation() {
    let instance = small();
    let req = request(json!({ "p_max": 12 }));
    let resp = plan(instance, &req).unwrap();
    let params = req.resolved_params().unwrap();
    let problem = Problem::build(instance, &params).unwrap();
    let mut counts: HashMap<(u32, u32), u32> = HashMap::new();
    for a in &resp.recommended_allocation.assignments {
        let key = (
            problem.pb_index(a.pb_id).unwrap() as u32,
            problem.unit_type_index(&a.unit_type).unwrap() as u32,
        );
        *counts.entry(key).or_default() += 1;
    }
    let placements: Vec<Placement> = counts
        .into_iter()
        .map(|((pb, unit_type), count)| Placement {
            pb,
            unit_type,
            count,
        })
        .collect();
    let m = evaluate(&problem, &Objective::from_params(&params), &placements);
    let pt = resp
        .sizing_curve
        .iter()
        .find(|s| s.p == resp.recommended_p)
        .unwrap();
    assert!((pt.pct_risk_covered - 100.0 * m.coverage).abs() < 1e-3);
    assert!((pt.mean_response_time_min - m.mean_response_min).abs() < 1e-3);
    assert!((pt.worst_region_coverage_pct - 100.0 * m.worst_region_coverage).abs() < 1e-3);
    assert_eq!(pt.equity_floors_met, m.floors_met);
    let objective = resp.meta.extra["objective"].as_f64().unwrap();
    assert!((objective - m.objective).abs() < 1e-9);
    for (r, stats) in resp.recommended_allocation.per_region.iter().enumerate() {
        assert_eq!(stats.region_id, problem.region_ids[r]);
        assert!((stats.coverage_pct - 100.0 * m.region_coverage[r]).abs() < 1e-3);
        assert_eq!(stats.floor_met, m.region_floor_met[r]);
    }
}

#[test]
fn same_seed_gives_identical_response() {
    let instance = small();
    for algo in ["greedy", "ils"] {
        let req = request(
            json!({ "p_max": 20, "solver": { "algo": algo, "seed": 42, "budget_ms": 20 } }),
        );
        let a = strip_elapsed(plan(instance, &req).unwrap());
        let b = strip_elapsed(plan(instance, &req).unwrap());
        assert_eq!(a, b);
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
    }
}

#[test]
fn improvement_never_hurts_the_objective() {
    let instance = small();
    let params = Preset::Balanced.params();
    let problem = Problem::build(instance, &params).unwrap();
    let obj = Objective::from_params(&params);
    let pool = vec![u32::MAX / 2; problem.n_unit_types()];
    let run = |algo| {
        let mut budget = Budget::from_work(20_000_000);
        sweep(&problem, obj, &|_| pool.clone(), 12, algo, 1, &mut budget)
    };
    let greedy = run(Algo::Greedy);
    let swap = run(Algo::Swap);
    let ils = run(Algo::Ils);
    for a in 1..=12usize {
        // Sizes 1..: each polished point is at least its own greedy warm start;
        // at a = 1 the warm starts coincide across algorithms.
        assert!(swap.states[a].coverage() >= swap.states[a - 1].coverage());
        assert!(ils.states[a].coverage() >= ils.states[a - 1].coverage());
    }
    assert!(swap.states[1].objective() >= greedy.states[1].objective() - 1e-12);
    assert!(ils.states[1].objective() >= greedy.states[1].objective() - 1e-12);
    for a in 1..=12usize {
        let g = greedy.states[a].objective();
        // Unless the monotone-coverage envelope overrode the point, polishing
        // dominates plain greedy at every size.
        for polished in [&swap, &ils] {
            let st = &polished.states[a];
            assert!(
                st.objective() >= g - 1e-9 || st.coverage() >= greedy.states[a].coverage(),
                "polished frontier worse than greedy at a={a}"
            );
        }
    }
    assert!(ils.states[12].objective() >= greedy.states[12].objective() - 1e-9);
}

#[test]
fn incremental_state_matches_from_scratch() {
    let instance = small();
    let params = Preset::Balanced.params();
    let problem = Problem::build(instance, &params).unwrap();
    let obj = Objective::from_params(&params);
    let limits = Limits {
        budget: 25,
        pool: vec![u32::MAX / 2; problem.n_unit_types()],
    };
    let mut rng = ChaCha8Rng::seed_from_u64(99);
    let mut st = State::new(&problem, obj);
    let mut checks = 0;
    for step in 0..600 {
        let placed = st.placements();
        let remove = !placed.is_empty() && (st.total() >= limits.budget || rng.random_bool(0.4));
        if remove {
            let pl = placed[rng.random_range(0..placed.len())];
            st.remove(pl.pb as usize, pl.unit_type as usize, pl.count);
        } else {
            let pb = rng.random_range(0..problem.n_pbs());
            let t = rng.random_range(0..problem.n_unit_types());
            let g = st.group_size(pb, t);
            if !st.can_add(pb, t, g, &limits) {
                continue;
            }
            let predicted = st.eval_add(pb, t, g);
            st.add(pb, t, g);
            assert!(
                (predicted - st.objective()).abs() < 1e-9,
                "delta eval drift at {step}"
            );
        }
        let placements = st.placements();
        validate(&problem, &placements, &limits).unwrap();
        let truth = evaluate(&problem, &obj, &placements);
        let inc = st.metrics();
        assert!((truth.coverage - inc.coverage).abs() < 1e-9);
        assert!((truth.coverage - st.coverage()).abs() < 1e-9);
        assert!((truth.mean_response_min - inc.mean_response_min).abs() < 1e-9);
        assert!((truth.worst_region_coverage - inc.worst_region_coverage).abs() < 1e-9);
        assert!((truth.objective - st.objective()).abs() < 1e-9);
        assert!((truth.objective - inc.objective).abs() < 1e-9);
        assert_eq!(truth.floors_met, inc.floors_met);
        checks += 1;
    }
    assert!(checks > 300);
}

#[test]
fn busy_units_consume_budget_without_coverage() {
    let instance = small();
    let cell = instance.microzones[0].cell_id;
    let busy = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| json!({ "unit_id": format!("U-{:03}", i + 1), "unit_type": "StandardPatrol", "incident_cell_id": cell, "release_eta_min": 20.0 }))
            .collect()
    };
    let greedy = json!({ "algo": "greedy" });
    let free = plan(instance, &request(json!({ "p_max": 8, "solver": greedy }))).unwrap();
    let req = request(json!({ "p_max": 8, "busy_units": busy(3), "solver": greedy }));
    let resp = plan(instance, &req).unwrap();
    check_response(instance, &req, &resp);
    assert_eq!(resp.sizing_curve[0].p, 3);
    assert_eq!(resp.sizing_curve[0].pct_risk_covered, 0.0);
    assert_eq!(resp.sizing_curve[0].marginal_risk_gain_pct, 0.0);
    assert_eq!(resp.sizing_curve[0].mean_response_time_min, T_PEN);
    assert_eq!(resp.sizing_curve.len(), 6);
    assert!(resp.recommended_allocation.assignments.len() as u32 <= resp.recommended_p - 3);
    assert!(resp.recommended_p > 3);
    // 8 total with 3 busy leaves 5 on the street: same as an unconstrained P = 5.
    let last = resp.sizing_curve.last().unwrap();
    assert!((last.pct_risk_covered - free.sizing_curve[4].pct_risk_covered).abs() < 1e-9);
    assert!(last.pct_risk_covered < free.sizing_curve[7].pct_risk_covered);

    let all_busy = request(json!({ "p_max": 3, "busy_units": busy(3) }));
    let resp = plan(instance, &all_busy).unwrap();
    assert_eq!(resp.recommended_p, 3);
    assert!(resp.recommended_allocation.assignments.is_empty());
    assert_eq!(resp.sizing_curve.len(), 1);

    let err = plan(
        instance,
        &request(json!({ "p_max": 2, "busy_units": busy(3) })),
    )
    .unwrap_err();
    assert!(matches!(err, SolveError::InvalidFleetBudget(_)));
    let err = plan(instance, &request(json!({ "p_max": 0 }))).unwrap_err();
    assert!(matches!(err, SolveError::InvalidFleetBudget(_)));
    let err = plan(
        instance,
        &request(json!({ "p_max": 5, "busy_units": [{ "unit_id": "X", "unit_type": "Helicopter", "incident_cell_id": cell, "release_eta_min": 1.0 }] })),
    )
    .unwrap_err();
    assert!(matches!(err, SolveError::InvalidRequest(_)));
    let err = plan(
        instance,
        &request(json!({ "p_max": 5, "busy_units": [{ "unit_id": "X", "unit_type": "MotoPatrol", "incident_cell_id": 4_000_000_000u32, "release_eta_min": 1.0 }] })),
    )
    .unwrap_err();
    assert!(matches!(err, SolveError::InvalidRequest(_)));
    let err = plan(
        instance,
        &request(json!({ "p_max": 8, "busy_units": busy(3), "fleet_pool": { "StandardPatrol": 2, "MotoPatrol": 9 } })),
    )
    .unwrap_err();
    assert!(matches!(err, SolveError::FleetPoolExceeded(_)));
    let err = plan(
        instance,
        &request(json!({ "p_max": 5, "solver": { "algo": "magic" } })),
    )
    .unwrap_err();
    assert!(matches!(err, SolveError::InvalidRequest(_)));
}

#[test]
fn fleet_pool_is_respected() {
    let instance = small();
    let cell = instance.microzones[0].cell_id;
    let req = request(json!({
        "p_max": 12,
        "fleet_pool": { "StandardPatrol": 4, "MotoPatrol": 3 },
        "busy_units": [{ "unit_id": "B-1", "unit_type": "MotoPatrol", "incident_cell_id": cell, "release_eta_min": 5.0 }],
        "sla": { "min_coverage_pct": 100.0 }
    }));
    let resp = plan(instance, &req).unwrap();
    check_response(instance, &req, &resp);
    let count = |ty: &str| {
        resp.recommended_allocation
            .assignments
            .iter()
            .filter(|a| a.unit_type == ty)
            .count()
    };
    assert_eq!(count("TacticalUnit"), 0);
    assert!(count("StandardPatrol") <= 4);
    assert!(count("MotoPatrol") <= 2);
    // Only 6 deployable units exist: from P = 7 on only re-arrangement can gain.
    let at = |p: u32| {
        resp.sizing_curve
            .iter()
            .find(|s| s.p == p)
            .unwrap()
            .pct_risk_covered
    };
    assert!(at(7) > at(6));
    assert!(at(12) - at(7) < 2.0);
    assert_eq!(resp.recommendation_basis, "diminishing_returns_elbow");
}

fn unit(name: &str, cost: f64, tiers: &[ZoneTier], pair: Option<u32>) -> UnitSpec {
    UnitSpec {
        unit_type: name.into(),
        unit_cost: cost,
        p_max: 0.9,
        tau_sla_min: 5.0,
        kappa: 1.0,
        t_cutoff_min: 12.0,
        allowed_zone_tiers: tiers.to_vec(),
        high_risk_min_paired: pair,
    }
}

fn region(id: &str, max_units: u32) -> Region {
    Region {
        region_id: id.into(),
        name: id.into(),
        coverage_floor: 0.5,
        max_response_min: 6.0,
        max_units,
        pop_density: None,
        pop_age_index: None,
    }
}

fn cell(id: u32, region: &str, tier: ZoneTier, crimes: f64) -> Microzone {
    Microzone {
        cell_id: id,
        h3_index: format!("h3_{id}"),
        lat: -23.5,
        lon: -46.6,
        region_id: region.into(),
        zone_tier: tier,
        weighted_crimes: crimes,
        pop_density_norm: 0.4,
        pop_age_norm: None,
        circulation_poi_norm: 0.5,
        vulnerability_norm: 0.2,
    }
}

fn pb(id: u32, region: &str, tier: ZoneTier, allowed: &[&str], max_units: u32) -> BasePoint {
    BasePoint {
        pb_id: id,
        external_id: format!("pb_{id}"),
        name: format!("PB {id}"),
        lat: -23.5,
        lon: -46.6,
        region_id: region.into(),
        zone_tier: tier,
        is_perimeter_access: false,
        allowed_unit_types: allowed.iter().map(|s| s.to_string()).collect(),
        min_paired_units: 1,
        max_units,
    }
}

fn edge(pb_id: u32, cell_id: u32, minutes: f64) -> TravelPbToCell {
    TravelPbToCell {
        pb_id,
        cell_id,
        car_minutes: minutes,
        moto_minutes: minutes * 0.8,
        perimeter_factor: 1.0,
    }
}

/// 6 cells x 4 PBs, two regions. PB 3 sits in a HighArmedRisk pocket that only
/// a TacticalUnit pair may enter; PB 2 rejects TacticalUnit.
fn tiny() -> Instance {
    use ZoneTier::*;
    let minutes = [
        [2.0, 3.0, 6.0, 9.0, 11.5, 30.0],
        [6.0, 2.5, 2.0, 5.0, 8.0, 11.0],
        [11.0, 7.0, 4.0, 2.0, 3.0, 9.0],
        [30.0, 11.0, 8.0, 5.0, 2.5, 1.5],
    ];
    let mut travel = Vec::new();
    for (j, row) in minutes.iter().enumerate() {
        for (i, &m) in row.iter().enumerate() {
            if m < 20.0 {
                travel.push(edge(j as u32, i as u32, m));
            }
        }
    }
    Instance {
        schema: 1,
        metadata: Metadata {
            instance_id: "tiny-plan".into(),
            region_name: "test".into(),
            data_source: "unit-test".into(),
            synthetic_fallback_used: true,
            demand_epsilon_base: 0.05,
        },
        unit_catalog: vec![
            unit("StandardPatrol", 1.0, &[RegularUrban], None),
            unit(
                "TacticalUnit",
                2.2,
                &[RegularUrban, RestrictedRoad, HighArmedRisk],
                Some(2),
            ),
        ],
        regions: vec![region("a", 3), region("b", 3)],
        microzones: vec![
            cell(0, "a", RegularUrban, 5.0),
            cell(1, "a", RegularUrban, 9.0),
            cell(2, "a", RegularUrban, 4.0),
            cell(3, "b", RegularUrban, 7.0),
            cell(4, "b", RegularUrban, 3.0),
            cell(5, "b", HighArmedRisk, 8.0),
        ],
        base_points: vec![
            pb(0, "a", RegularUrban, &["StandardPatrol", "TacticalUnit"], 2),
            pb(1, "a", RegularUrban, &["StandardPatrol", "TacticalUnit"], 2),
            pb(2, "b", RegularUrban, &["StandardPatrol"], 2),
            pb(
                3,
                "b",
                HighArmedRisk,
                &["StandardPatrol", "TacticalUnit"],
                2,
            ),
        ],
        travel_pb_to_cell: travel,
        travel_pb_to_pb: vec![],
    }
}

/// Every feasible multiset of exactly `p` units (or fewer when `exact` is false).
fn enumerate(problem: &Problem, limits: &Limits, p: u32) -> Vec<Vec<Placement>> {
    let slots: Vec<(u32, u32)> = (0..problem.n_pbs() as u32)
        .flat_map(|pb| (0..problem.n_unit_types() as u32).map(move |t| (pb, t)))
        .collect();
    let mut out = Vec::new();
    let mut counts = vec![0u32; slots.len()];
    fn rec(
        k: usize,
        left: u32,
        slots: &[(u32, u32)],
        counts: &mut Vec<u32>,
        problem: &Problem,
        limits: &Limits,
        out: &mut Vec<Vec<Placement>>,
    ) {
        if k == slots.len() {
            if left == 0 {
                let pls: Vec<Placement> = slots
                    .iter()
                    .zip(counts.iter())
                    .filter(|(_, c)| **c > 0)
                    .map(|(&(pb, unit_type), &count)| Placement {
                        pb,
                        unit_type,
                        count,
                    })
                    .collect();
                if validate(problem, &pls, limits).is_ok() {
                    out.push(pls);
                }
            }
            return;
        }
        for c in 0..=left {
            counts[k] = c;
            rec(k + 1, left - c, slots, counts, problem, limits, out);
        }
        counts[k] = 0;
    }
    rec(0, p, &slots, &mut counts, problem, limits, &mut out);
    out
}

#[test]
fn tiny_instance_matches_brute_force() {
    let instance = tiny();
    for preset in Preset::ALL {
        let params = preset.params();
        let problem = Problem::build(&instance, &params).unwrap();
        let obj = Objective::from_params(&params);
        let pool = vec![u32::MAX / 2; problem.n_unit_types()];
        for algo in [Algo::Swap, Algo::Ils] {
            let mut budget = Budget::from_work(5_000_000);
            let result = sweep(&problem, obj, &|_| pool.clone(), 4, algo, 1, &mut budget);
            for p in 1..=4u32 {
                let limits = Limits {
                    budget: p,
                    pool: pool.clone(),
                };
                let all = enumerate(&problem, &limits, p);
                assert!(!all.is_empty());
                let best = all
                    .iter()
                    .map(|pls| evaluate(&problem, &obj, pls).objective)
                    .fold(f64::NEG_INFINITY, f64::max);
                let st = &result.states[p as usize];
                validate(&problem, &st.placements(), &limits).unwrap();
                let got = evaluate(&problem, &obj, &st.placements()).objective;
                assert!(got <= best + 1e-9);
                assert!(
                    (got - best).abs() < 1e-9,
                    "{preset:?} {algo:?} p={p}: heuristic {got} vs exhaustive {best}"
                );
            }
        }
    }
}

#[test]
fn doctrine_is_enforced_on_tiny_instance() {
    let instance = tiny();
    // Standard patrols may not enter the HighArmedRisk PB; tactical units may
    // only do so as a pair and never at PB 2.
    for p_max in 1..=6 {
        let req = request(
            json!({ "p_max": p_max, "overrides": { "mu_cost": 0.0 }, "fleet_pool": { "StandardPatrol": 6, "TacticalUnit": 6 } }),
        );
        let resp = plan(&instance, &req).unwrap();
        check_response(&instance, &req, &resp);
        let at3: Vec<_> = resp
            .recommended_allocation
            .assignments
            .iter()
            .filter(|a| a.pb_id == 3)
            .collect();
        assert!(at3.iter().all(|a| a.unit_type == "TacticalUnit"));
        assert!(at3.is_empty() || at3.len() == 2);
        assert!(
            resp.recommended_allocation
                .assignments
                .iter()
                .all(|a| a.pb_id != 2 || a.unit_type == "StandardPatrol")
        );
    }
    // With the cost penalty off and room for it, the pair goes into the pocket.
    let req = request(
        json!({ "p_max": 4, "overrides": { "mu_cost": 0.0 }, "fleet_pool": { "StandardPatrol": 4, "TacticalUnit": 4 }, "sla": { "min_coverage_pct": 100.0, "elbow_min_marginal_gain_pct": 0.0 } }),
    );
    let resp = plan(&instance, &req).unwrap();
    assert_eq!(resp.recommended_p, 4);
    let tactical_at_3 = resp
        .recommended_allocation
        .assignments
        .iter()
        .filter(|a| a.pb_id == 3 && a.unit_type == "TacticalUnit")
        .count();
    assert_eq!(tactical_at_3, 2);

    // A pool without tactical units keeps the pocket PB empty.
    let req = request(json!({ "p_max": 4, "fleet_pool": { "StandardPatrol": 4 } }));
    let resp = plan(&instance, &req).unwrap();
    check_response(&instance, &req, &resp);
    assert!(
        resp.recommended_allocation
            .assignments
            .iter()
            .all(|a| a.pb_id != 3)
    );
}

#[test]
fn default_roster_caps_composition_without_fleet_pool() {
    let instance = small();
    let req = request(
        json!({ "p_max": 20, "sla": { "min_coverage_pct": 100.0, "elbow_min_marginal_gain_pct": 0.0 } }),
    );
    let resp = plan(instance, &req).unwrap();
    check_response(instance, &req, &resp);
    assert_eq!(resp.recommended_p, 20);
    assert_eq!(resp.meta.extra["composition"], "default_roster_70_20_10");
    let n = resp.recommended_allocation.assignments.len() as f64;
    let count = |ty: &str| {
        resp.recommended_allocation
            .assignments
            .iter()
            .filter(|a| a.unit_type == ty)
            .count() as f64
    };
    assert!(count("MotoPatrol") <= (0.2 * n).ceil());
    assert!(count("TacticalUnit") <= (0.1 * n).ceil());
    assert!(count("StandardPatrol") >= 1.0);
}

/// Benchmark report, not an assertion suite:
/// `cargo test --release -p solver-core --test plan -- --ignored --nocapture`.
#[test]
#[ignore]
fn report_numbers() {
    for file in ["instance.small.json", "instance.json"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/processed")
            .join(file);
        let Ok(text) = std::fs::read_to_string(&path) else {
            eprintln!("{file}: missing, skipped");
            continue;
        };
        let instance: Instance = serde_json::from_str(&text).unwrap();
        for (p_max, algo, budget_ms) in [
            (20, "greedy", 200),
            (20, "swap", 200),
            (20, "ils", 200),
            (30, "greedy", 200),
            (30, "ils", 200),
            (30, "ils", 2000),
        ] {
            let req = request(json!({
                "p_max": p_max,
                "solver": { "algo": algo, "budget_ms": budget_ms, "seed": 1 }
            }));
            let resp = plan(&instance, &req).unwrap();
            check_response(&instance, &req, &resp);
            let rec = resp
                .sizing_curve
                .iter()
                .find(|s| s.p == resp.recommended_p)
                .unwrap();
            let last = resp.sizing_curve.last().unwrap();
            eprintln!(
                "{file} p_max={p_max} {algo} budget={budget_ms}ms: P*={} ({}) elbow={} cov={:.2}% resp={:.2}min worst={:.2}% | at p_max: cov={:.2}% resp={:.2}min obj={:.5} | {} ms, counts {}",
                resp.recommended_p,
                resp.recommendation_basis,
                resp.elbow_p,
                rec.pct_risk_covered,
                rec.mean_response_time_min,
                rec.worst_region_coverage_pct,
                last.pct_risk_covered,
                last.mean_response_time_min,
                resp.meta.extra["objective"],
                resp.meta.elapsed_ms,
                resp.meta.extra["unit_counts"],
            );
            if algo == "ils" && budget_ms == 200 {
                eprintln!("  {}", resp.summary_banner);
            }
        }
    }
}
