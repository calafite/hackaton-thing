//! Demand-driven workload (`workload_beta`) and fleet-dependent reach
//! (`reference_fleet_size`, `reach_scale_{min,max}`).

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use solver_core::eval::{Limits, Objective, Placement, evaluate, validate};
use solver_core::model::{
    BasePoint, Instance, Metadata, Microzone, PlanRequest, PlanResponse, Preset, PresetParams,
    RebalanceRequest, Region, TravelPbToCell, UnitSpec, UnitState, UnitStatus, ZoneTier,
};
use solver_core::reach::{reach_scale, reference_fleet_size};
use solver_core::{Problem, SolveError, T_PEN, plan, rebalance};

const STD: &str = "StandardPatrol";

fn unit(tau: f64, cutoff: f64) -> UnitSpec {
    UnitSpec {
        unit_type: STD.into(),
        unit_cost: 1.0,
        p_max: 0.88,
        tau_sla_min: tau,
        kappa: 1.0,
        t_cutoff_min: cutoff,
        allowed_zone_tiers: vec![ZoneTier::RegularUrban],
        high_risk_min_paired: None,
        available_units: None,
    }
}

fn region(id: &str) -> Region {
    Region {
        region_id: id.into(),
        name: id.to_uppercase(),
        coverage_floor: 0.0,
        max_response_min: 6.0,
        max_units: 10,
        pop_density: None,
        pop_age_index: None,
    }
}

fn cell(id: u32, region: &str, crimes: f64) -> Microzone {
    Microzone {
        by_time_window: None,
        cell_id: id,
        h3_index: format!("h3_{id}"),
        lat: -23.5,
        lon: -46.6,
        region_id: region.into(),
        zone_tier: ZoneTier::RegularUrban,
        weighted_crimes: crimes,
        pop_density_norm: 0.4,
        pop_age_norm: None,
        circulation_poi_norm: 0.5,
        vulnerability_norm: 0.2,
    }
}

fn pb(id: u32, max_units: u32) -> BasePoint {
    BasePoint {
        pb_id: id,
        external_id: format!("pb_{id}"),
        name: format!("PB {id}"),
        lat: -23.5,
        lon: -46.6,
        region_id: "a".into(),
        zone_tier: ZoneTier::RegularUrban,
        is_perimeter_access: false,
        allowed_unit_types: vec![STD.into()],
        min_paired_units: 1,
        max_units,
    }
}

fn edge(pb_id: u32, cell_id: u32, minutes: f64) -> TravelPbToCell {
    TravelPbToCell {
        congestion_by_window: None,
        pb_id,
        cell_id,
        car_minutes: minutes,
        moto_minutes: minutes,
        perimeter_factor: 1.0,
    }
}

fn metadata(reference: Option<u32>) -> Metadata {
    Metadata {
        default_time_window: None,
        reference_fleet_size: reference,
        instance_id: "hand".into(),
        region_name: "test".into(),
        data_source: "unit-test".into(),
        synthetic_fallback_used: true,
        demand_epsilon_base: 0.05,
    }
}

/// One very hot cell (1) served only by PB 100 (room for 3 units) and four
/// lukewarm cells (2..=5), each served only by its own single-slot PB.
fn hot_instance() -> Instance {
    let mut microzones = vec![cell(1, "a", 2000.0)];
    let mut base_points = vec![pb(100, 3)];
    let mut travel = vec![edge(100, 1, 1.0)];
    for k in 2..=5 {
        microzones.push(cell(k, "a", 3.0));
        base_points.push(pb(100 + k, 1));
        travel.push(edge(100 + k, k, 1.0));
    }
    Instance {
        time_windows: None,
        schema: 1,
        metadata: metadata(None),
        unit_catalog: vec![unit(5.0, 12.0)],
        regions: vec![region("a")],
        microzones,
        base_points,
        travel_pb_to_cell: travel,
        travel_pb_to_pb: vec![],
    }
}

/// Cell 1 (region a) is 2 min from PB 100; cell 2 (region b) is 10 min away,
/// beyond the 6 min catalog cutoff. PB 101 reaches nothing.
fn reach_instance(reference: Option<u32>) -> Instance {
    Instance {
        time_windows: None,
        schema: 1,
        metadata: metadata(reference),
        unit_catalog: vec![unit(3.0, 6.0)],
        regions: vec![region("a"), region("b")],
        microzones: vec![cell(1, "a", 9.0), cell(2, "b", 9.0)],
        base_points: vec![pb(100, 4), pb(101, 4)],
        travel_pb_to_cell: vec![edge(100, 1, 2.0), edge(100, 2, 10.0)],
        travel_pb_to_pb: vec![],
    }
}

fn plan_request(v: Value) -> PlanRequest {
    let mut base = json!({ "schema": 1, "instance_ref": "x", "solver": { "budget_ms": 20 } });
    for (k, val) in v.as_object().unwrap() {
        base[k] = val.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn extra_f64(extra: &serde_json::Map<String, Value>, key: &str) -> f64 {
    extra[key]
        .as_f64()
        .unwrap_or_else(|| panic!("meta.{key} missing"))
}

fn pb_counts(resp: &PlanResponse) -> HashMap<u32, u32> {
    let mut counts = HashMap::new();
    for a in &resp.recommended_allocation.assignments {
        *counts.entry(a.pb_id).or_default() += 1;
    }
    counts
}

fn params_with(v: Value) -> PresetParams {
    Preset::Balanced
        .params()
        .with_overrides(v.as_object())
        .unwrap()
}

fn all_edges(p: &Problem) -> Vec<(usize, usize, u32, f64, f64)> {
    let mut out = Vec::new();
    for t in 0..p.n_unit_types() {
        for j in 0..p.n_pbs() {
            for e in p.coverage(t, j) {
                out.push((t, j, e.cell, e.p, e.t));
            }
        }
    }
    out
}

fn small_value() -> Value {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/processed/instance.small.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The small instance with `metadata.reference_fleet_size` forced to
/// `reference` (stripped when `None`), whatever the data file declares.
fn small(reference: Option<u32>) -> Instance {
    let mut v = small_value();
    let meta = v["metadata"].as_object_mut().unwrap();
    meta.remove("reference_fleet_size");
    if let Some(n) = reference {
        meta.insert("reference_fleet_size".into(), json!(n));
    }
    serde_json::from_value(v).unwrap()
}

// ---------------------------------------------------------------- workload

#[test]
fn defaults_and_validation() {
    for preset in Preset::ALL {
        let p = preset.params();
        assert_eq!(
            (p.workload_beta, p.reach_scale_min, p.reach_scale_max),
            (0.5, 0.5, 2.0)
        );
    }
    let p =
        params_with(json!({"workload_beta": 1.5, "reach_scale_min": 0.25, "reach_scale_max": 3}));
    assert_eq!(
        (p.workload_beta, p.reach_scale_min, p.reach_scale_max),
        (1.5, 0.25, 3.0)
    );
    p.validate().unwrap();
    for bad in [
        json!({"workload_beta": -0.1}),
        json!({"reach_scale_min": 0}),
        json!({"reach_scale_min": 3}),
    ] {
        assert!(matches!(
            params_with(bad.clone()).validate(),
            Err(SolveError::InvalidRequest(_))
        ));
        assert!(
            plan(
                &hot_instance(),
                &plan_request(json!({"p_max": 1, "overrides": bad}))
            )
            .is_err()
        );
    }
}

#[test]
fn beta_zero_is_the_plain_kernel() {
    for instance in [hot_instance(), small(None)] {
        let p = Problem::build(&instance, &params_with(json!({"workload_beta": 0}))).unwrap();
        assert!(p.cell_avail.iter().all(|&a| a == 1.0));
        let cells: HashMap<u32, usize> = instance
            .microzones
            .iter()
            .enumerate()
            .map(|(i, c)| (c.cell_id, i))
            .collect();
        let mut n = 0;
        for e in &instance.travel_pb_to_cell {
            let j = p.pb_index(e.pb_id).unwrap();
            let i = cells[&e.cell_id];
            for (t, u) in instance.unit_catalog.iter().enumerate() {
                let Some(got) = p.coverage(t, j).iter().find(|c| c.cell as usize == i) else {
                    continue;
                };
                let minutes = if u.unit_type == "MotoPatrol" {
                    e.moto_minutes
                } else {
                    e.car_minutes
                };
                let want = u.p_max * e.perimeter_factor
                    / (1.0 + (u.kappa * (minutes - u.tau_sla_min)).exp());
                assert_eq!(got.p, want);
                assert_eq!(got.t, minutes);
                n += 1;
            }
        }
        assert_eq!(n, p.n_coverage_edges());
    }
}

#[test]
fn hot_cells_get_lower_single_unit_coverage() {
    let instance = hot_instance();
    let off = Problem::build(&instance, &params_with(json!({"workload_beta": 0}))).unwrap();
    let on = Problem::build(&instance, &Preset::Balanced.params()).unwrap();
    assert_eq!(off.demand, on.demand);
    let positive: Vec<f64> = on.demand.iter().copied().filter(|&d| d > 0.0).collect();
    let mean = positive.iter().sum::<f64>() / positive.len() as f64;
    for (i, &a) in on.cell_avail.iter().enumerate() {
        assert!(a > 0.0 && a <= 1.0);
        let want = (1.5 / (1.0 + 0.5 * on.demand[i] / mean)).min(1.0);
        assert!((a - want).abs() < 1e-12);
    }
    // Hot cell: attenuated; below-average cells: untouched.
    assert!(on.cell_avail[0] < 0.75);
    assert!(on.cell_avail[1..].iter().all(|&a| a == 1.0));
    let (hot_off, hot_on) = (off.coverage(0, 0)[0], on.coverage(0, 0)[0]);
    assert!((hot_on.p - hot_off.p * on.cell_avail[0]).abs() < 1e-12);
    assert!(hot_on.p < hot_off.p && hot_on.p > 0.0 && hot_on.q < 1.0);
    assert_eq!(hot_on.t, hot_off.t);
    assert_eq!(on.coverage(0, 1)[0], off.coverage(0, 1)[0]);
    assert_eq!(off.n_coverage_edges(), on.n_coverage_edges());

    // More demand never means more availability, on real data too.
    let small = Problem::build(&small(None), &Preset::Balanced.params()).unwrap();
    assert!(small.cell_avail.iter().all(|&a| a > 0.0 && a <= 1.0));
    assert!(small.cell_avail.iter().any(|&a| a < 1.0));
    let mut order: Vec<usize> = (0..small.n_cells()).collect();
    order.sort_by(|&a, &b| small.demand[a].total_cmp(&small.demand[b]));
    for w in order.windows(2) {
        assert!(small.cell_avail[w[0]] >= small.cell_avail[w[1]]);
    }
}

#[test]
fn workload_makes_the_solver_stack_units_on_the_hot_cell() {
    let instance = hot_instance();
    for algo in ["greedy", "swap", "ils"] {
        let run = |beta: f64| {
            let req = plan_request(json!({
                "p_max": 3,
                "overrides": {"workload_beta": beta},
                "solver": {"algo": algo, "budget_ms": 20, "seed": 3},
            }));
            let resp = plan(&instance, &req).unwrap();
            assert_eq!(resp.recommended_allocation.assignments.len(), 3);
            assert_eq!(extra_f64(&resp.meta.extra, "workload_beta"), beta);
            resp
        };
        let spread = run(0.0);
        assert_eq!(pb_counts(&spread)[&100], 1, "{algo}: beta = 0 spreads");
        assert_eq!(pb_counts(&spread).len(), 3);
        for beta in [0.5, 2.0] {
            let stacked = run(beta);
            let at_hot = pb_counts(&stacked)[&100];
            assert!(
                at_hot >= 2,
                "{algo}: beta = {beta} put {at_hot} at the hot PB"
            );
            assert!(at_hot <= 3);
        }
    }
}

// ------------------------------------------------------------------- reach

#[test]
fn scale_formula_and_clamping() {
    let params = Preset::Balanced.params();
    assert_eq!(reach_scale(None, 1, &params), 1.0);
    assert_eq!(reach_scale(None, 500, &params), 1.0);
    assert_eq!(reach_scale(Some(67), 67, &params), 1.0);
    assert!((reach_scale(Some(67), 20, &params) - (67.0f64 / 20.0).sqrt()).abs() < 1e-12);
    assert!((reach_scale(Some(67), 100, &params) - 0.67f64.sqrt()).abs() < 1e-12);
    assert_eq!(reach_scale(Some(4), 1, &params), 2.0);
    assert_eq!(reach_scale(Some(400), 1, &params), 2.0);
    assert_eq!(reach_scale(Some(1), 400, &params), 0.5);
    // A fleet of 0 counts as 1.
    assert_eq!(reach_scale(Some(1), 0, &params), 1.0);
    let wide = params_with(json!({"reach_scale_min": 0.1, "reach_scale_max": 5}));
    assert_eq!(reach_scale(Some(400), 1, &wide), 5.0);
    assert!((reach_scale(Some(1), 25, &wide) - 0.2).abs() < 1e-12);
    // Strictly decreasing in the fleet inside the clamp.
    let mut prev = f64::INFINITY;
    for fleet in 20..=200 {
        let s = reach_scale(Some(67), fleet, &params);
        assert!(s < prev);
        prev = s;
    }
}

#[test]
fn reference_resolution_and_override() {
    let inst = reach_instance(Some(4));
    assert_eq!(reference_fleet_size(&inst, None).unwrap(), Some(4));
    let o = json!({"reference_fleet_size": 9, "w1": 0.3});
    assert_eq!(reference_fleet_size(&inst, o.as_object()).unwrap(), Some(9));
    assert_eq!(
        reference_fleet_size(&reach_instance(None), o.as_object()).unwrap(),
        Some(9)
    );
    assert_eq!(
        reference_fleet_size(&reach_instance(None), None).unwrap(),
        None
    );
    for bad in [json!(0), json!(1.5), json!(-3), json!("many"), json!(null)] {
        let o = json!({"reference_fleet_size": bad});
        assert!(matches!(
            reference_fleet_size(&inst, o.as_object()),
            Err(SolveError::InvalidRequest(_))
        ));
        let req = plan_request(json!({"p_max": 1, "overrides": o}));
        assert!(matches!(
            plan(&inst, &req),
            Err(SolveError::InvalidRequest(_))
        ));
    }
    assert!(matches!(
        Problem::build(&reach_instance(Some(0)), &Preset::Balanced.params()),
        Err(SolveError::InvalidInstance(_))
    ));

    // Serde: optional, omitted when absent, round-trips when present.
    let v = serde_json::to_value(reach_instance(None)).unwrap();
    assert!(v["metadata"].get("reference_fleet_size").is_none());
    let v = serde_json::to_value(reach_instance(Some(4))).unwrap();
    assert_eq!(v["metadata"]["reference_fleet_size"], json!(4));
    let back: Instance = serde_json::from_value(v).unwrap();
    assert_eq!(back, reach_instance(Some(4)));
}

#[test]
fn scale_one_is_the_legacy_problem() {
    let params = Preset::Balanced.params();
    for instance in [
        reach_instance(None),
        reach_instance(Some(4)),
        small(Some(67)),
    ] {
        let a = Problem::build(&instance, &params).unwrap();
        let b = Problem::build_for_window(&instance, &params, None).unwrap();
        let c = Problem::build_scaled(&instance, &params, None, 1.0).unwrap();
        assert_eq!(a.reach_scale, 1.0);
        assert_eq!(all_edges(&a), all_edges(&b));
        assert_eq!(all_edges(&a), all_edges(&c));
        assert_eq!(a.unit_types, c.unit_types);
        assert_eq!(a.warnings, c.warnings);
        for (u, spec) in a.unit_types.iter().zip(&instance.unit_catalog) {
            assert_eq!(
                (u.tau_sla_min, u.kappa, u.t_cutoff_min),
                (spec.tau_sla_min, spec.kappa, spec.t_cutoff_min)
            );
        }
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(Problem::build_scaled(&reach_instance(None), &params, None, bad).is_err());
    }
}

#[test]
fn wider_reach_adds_edges_at_longer_response() {
    let instance = reach_instance(None);
    let params = params_with(json!({"workload_beta": 0}));
    let obj = Objective::from_params(&params);
    let one_at_100 = [Placement {
        pb: 0,
        unit_type: 0,
        count: 1,
    }];

    let base = Problem::build_scaled(&instance, &params, None, 1.0).unwrap();
    assert_eq!(base.coverage(0, 0).len(), 1);
    let m1 = evaluate(&base, &obj, &one_at_100);
    assert_eq!(m1.region_coverage[1], 0.0);
    assert_eq!(m1.region_response_min[1], T_PEN);

    let wide = Problem::build_scaled(&instance, &params, None, 2.0).unwrap();
    let u = &wide.unit_types[0];
    assert_eq!(
        (u.tau_sla_min, u.kappa, u.t_cutoff_min, u.p_max),
        (6.0, 0.5, 12.0, 0.88)
    );
    assert_eq!(wide.coverage(0, 0).len(), 2);
    assert!(wide.n_coverage_edges() > base.n_coverage_edges());
    let far = wide.coverage(0, 0)[1];
    assert_eq!((far.cell, far.t), (1, 10.0));
    // Same curve shape on a stretched time axis: p'(t) = p(t / s).
    assert!((far.p - 0.88 / (1.0 + (1.0f64 * (5.0 - 3.0)).exp())).abs() < 1e-12);
    let near = wide.coverage(0, 0)[0];
    assert!((near.p - 0.88 / (1.0 + (1.0f64 * (1.0 - 3.0)).exp())).abs() < 1e-12);
    assert!(near.p > base.coverage(0, 0)[0].p && near.p < 0.88);
    let m2 = evaluate(&wide, &obj, &one_at_100);
    assert!(m2.region_coverage[1] > 0.0);
    assert!((m2.region_response_min[1] - 10.0).abs() < 1e-9);
    assert!(m2.coverage > m1.coverage);
    assert!(m2.mean_response_min < m1.mean_response_min);

    // Narrower reach loses edges and never gains any.
    let narrow = Problem::build_scaled(&instance, &params, None, 0.25).unwrap();
    assert_eq!(narrow.unit_types[0].t_cutoff_min, 1.5);
    assert_eq!(narrow.n_coverage_edges(), 0);

    // A cutoff beyond the instance's travel horizon (10 min) warns; within it, not.
    let within = Problem::build_scaled(&instance, &params, None, 1.5).unwrap();
    assert!(within.warnings.is_empty(), "{:?}", within.warnings);
    assert!(base.warnings.is_empty(), "{:?}", base.warnings);
    let over = Problem::build_scaled(&instance, &params, None, 2.5).unwrap();
    assert!(
        over.warnings
            .iter()
            .any(|w| w.contains(STD) && w.contains("travel horizon")),
        "{:?}",
        over.warnings
    );

    // Edge count is monotone in the scale on real data.
    let small = small(None);
    let mut prev = 0;
    for s in [0.5, 0.75, 1.0, 1.5, 2.0] {
        let p = Problem::build_scaled(&small, &Preset::Balanced.params(), None, s).unwrap();
        assert!(p.n_coverage_edges() >= prev);
        assert!(all_edges(&p).iter().all(|e| e.3 > 0.0 && e.3 < 1.0));
        prev = p.n_coverage_edges();
    }
}

#[test]
fn plan_scales_reach_with_the_fleet() {
    let far_region = |resp: &PlanResponse| {
        let r = &resp.recommended_allocation.per_region[1];
        (r.coverage_pct, r.mean_response_min)
    };
    let scale = |resp: &PlanResponse| extra_f64(&resp.meta.extra, "reach_scale");

    // No reference: legacy behaviour, far cell out of reach.
    let legacy = plan(&reach_instance(None), &plan_request(json!({"p_max": 1}))).unwrap();
    assert_eq!(scale(&legacy), 1.0);
    assert_eq!(legacy.meta.extra["reference_fleet_size"], Value::Null);
    assert_eq!(legacy.meta.extra["fleet_size_for_reach"], json!(1));
    assert_eq!(far_region(&legacy), (0.0, T_PEN));
    assert!(!legacy.summary_banner.contains("Reach per vehicle"));
    assert_eq!(
        legacy.meta.extra["effective_reach"][STD],
        json!({"tau_sla_min": 3.0, "t_cutoff_min": 6.0})
    );

    // One vehicle against a reference of four: s = 2, the far cell is covered
    // at its (longer) 10 min travel time.
    let inst = reach_instance(Some(4));
    let few = plan(&inst, &plan_request(json!({"p_max": 1}))).unwrap();
    assert_eq!(scale(&few), 2.0);
    assert_eq!(few.meta.extra["reference_fleet_size"], json!(4));
    assert_eq!(
        few.meta.extra["effective_reach"][STD],
        json!({"tau_sla_min": 6.0, "t_cutoff_min": 12.0})
    );
    let (cov, resp_min) = far_region(&few);
    assert!(cov > 0.0);
    assert_eq!(resp_min, 10.0);
    assert!(
        few.summary_banner.contains(
            "Reach per vehicle widened 2.0x because the fleet (1) is smaller than the reference fleet (4)."
        ),
        "{}",
        few.summary_banner
    );
    let pt = few.sizing_curve.last().unwrap();
    assert!(pt.pct_risk_covered > legacy.sizing_curve.last().unwrap().pct_risk_covered);

    // Fleet == reference: s = 1 and identical to the legacy allocation.
    let same = plan(&inst, &plan_request(json!({"p_max": 4}))).unwrap();
    assert_eq!(scale(&same), 1.0);
    assert_eq!(far_region(&same), (0.0, T_PEN));
    assert!(!same.summary_banner.contains("Reach per vehicle"));

    // More vehicles than the reference: s < 1, clamped at reach_scale_min.
    let many = plan(&inst, &plan_request(json!({"p_max": 8}))).unwrap();
    assert!((scale(&many) - 0.5f64.sqrt()).abs() < 1e-12);
    assert!(
        many.summary_banner
            .contains("Reach per vehicle narrowed to 0.7x")
    );
    let crowd = plan(&inst, &plan_request(json!({"p_max": 100}))).unwrap();
    assert_eq!(scale(&crowd), 0.5);

    // The fleet is deployable + busy, not p_max.
    let pooled = plan(
        &inst,
        &plan_request(json!({"p_max": 50, "fleet_pool": {STD: 2}})),
    )
    .unwrap();
    assert_eq!(pooled.meta.extra["fleet_size_for_reach"], json!(2));
    assert!((scale(&pooled) - 2f64.sqrt()).abs() < 1e-12);
    let busy = json!([{"unit_id": "B-1", "unit_type": STD, "incident_cell_id": 1, "release_eta_min": 9.0}]);
    let with_busy = plan(
        &inst,
        &plan_request(json!({"p_max": 50, "fleet_pool": {STD: 2}, "busy_units": busy})),
    )
    .unwrap();
    assert_eq!(with_busy.meta.extra["fleet_size_for_reach"], json!(2));
    assert_eq!(with_busy.meta.extra["deployable_units"], json!(1));
    let mut counted = reach_instance(Some(4));
    counted.unit_catalog[0].available_units = Some(1);
    let by_instance = plan(&counted, &plan_request(json!({"p_max": 50}))).unwrap();
    assert_eq!(by_instance.meta.extra["fleet_size_for_reach"], json!(1));
    assert_eq!(scale(&by_instance), 2.0);

    // Override keys.
    let o = plan_request(json!({"p_max": 1, "overrides": {"reference_fleet_size": 9}}));
    let r = plan(&reach_instance(None), &o).unwrap();
    assert_eq!(scale(&r), 2.0);
    assert_eq!(r.meta.extra["reference_fleet_size"], json!(9));
    let o = plan_request(json!({
        "p_max": 1,
        "overrides": {"reference_fleet_size": 9, "reach_scale_max": 4},
    }));
    let r = plan(&inst, &o).unwrap();
    assert_eq!(scale(&r), 3.0);
    let warnings: Vec<String> = serde_json::from_value(r.meta.extra["warnings"].clone()).unwrap();
    assert!(
        warnings.iter().any(|w| w.contains("travel horizon")),
        "{warnings:?}"
    );
    let o = plan_request(json!({"p_max": 100, "overrides": {"reach_scale_min": 0.2}}));
    assert_eq!(scale(&plan(&inst, &o).unwrap()), 0.2);
    let o = plan_request(json!({"p_max": 1, "overrides": {"reach_scale_max": 1.5}}));
    assert_eq!(scale(&plan(&inst, &o).unwrap()), 1.5);
}

fn unit_at(id: usize, pb: u32) -> UnitStatus {
    UnitStatus {
        unit_id: format!("U-{id:03}"),
        unit_type: STD.into(),
        state: UnitState::Available,
        incident_cell_id: None,
        release_eta_min: None,
        prior_pb_id: None,
        current_pb_id: Some(pb),
    }
}

fn rebalance_request(units: Vec<UnitStatus>, overrides: Option<Value>) -> RebalanceRequest {
    RebalanceRequest {
        time_window: None,
        hour_of_day: None,
        schema: 1,
        instance_ref: Some("x".into()),
        instance: None,
        preset: Some(Preset::Balanced),
        units,
        overrides: overrides.map(|v| v.as_object().unwrap().clone()),
        solver: None,
    }
}

#[test]
fn rebalance_scales_reach_with_the_unit_count() {
    let inst = reach_instance(Some(4));
    let fleet = |n: usize| (0..n).map(|k| unit_at(k, 100)).collect::<Vec<_>>();

    let one = rebalance(&inst, &rebalance_request(fleet(1), None)).unwrap();
    assert_eq!(extra_f64(&one.meta.extra, "reach_scale"), 2.0);
    assert_eq!(one.meta.extra["fleet_size_for_reach"], json!(1));
    assert_eq!(one.meta.extra["reference_fleet_size"], json!(4));
    assert_eq!(extra_f64(&one.meta.extra, "workload_beta"), 0.5);
    assert_eq!(
        one.meta.extra["effective_reach"][STD],
        json!({"tau_sla_min": 6.0, "t_cutoff_min": 12.0})
    );
    assert!(
        one.meta.extra["summary"]
            .as_str()
            .unwrap()
            .contains("widened 2.0x")
    );

    // Busy units count towards the fleet.
    let mut two = fleet(2);
    two[1].state = UnitState::BusyOnIncident;
    two[1].current_pb_id = None;
    two[1].incident_cell_id = Some(1);
    two[1].release_eta_min = Some(10.0);
    let two = rebalance(&inst, &rebalance_request(two, None)).unwrap();
    assert_eq!(two.meta.extra["fleet_size_for_reach"], json!(2));
    assert!((extra_f64(&two.meta.extra, "reach_scale") - 2f64.sqrt()).abs() < 1e-12);

    let four = rebalance(&inst, &rebalance_request(fleet(4), None)).unwrap();
    assert_eq!(extra_f64(&four.meta.extra, "reach_scale"), 1.0);
    assert!(
        !four.meta.extra["summary"]
            .as_str()
            .unwrap()
            .contains("Reach per vehicle")
    );
    // Wider reach covers the far cell: one unit beats the s = 1 kernel's ceiling.
    let legacy = rebalance(&reach_instance(None), &rebalance_request(fleet(1), None)).unwrap();
    assert_eq!(extra_f64(&legacy.meta.extra, "reach_scale"), 1.0);
    assert_eq!(legacy.meta.extra["reference_fleet_size"], Value::Null);
    assert!(one.metrics.post_rebalance_coverage_pct > legacy.metrics.post_rebalance_coverage_pct);

    let o = json!({"reference_fleet_size": 16, "reach_scale_max": 3});
    let r = rebalance(&reach_instance(None), &rebalance_request(fleet(4), Some(o))).unwrap();
    assert_eq!(extra_f64(&r.meta.extra, "reach_scale"), 2.0);
    let o = json!({"reference_fleet_size": 0});
    assert!(matches!(
        rebalance(&inst, &rebalance_request(fleet(1), Some(o))),
        Err(SolveError::InvalidRequest(_))
    ));
}

// ---------------------------------------------------- small-instance invariants

/// Hard constraints of a plan response, re-derived under the reported scale.
fn check_plan(instance: &Instance, req: &PlanRequest, resp: &PlanResponse) -> Problem {
    let params = req.resolved_params().unwrap();
    let scale = extra_f64(&resp.meta.extra, "reach_scale");
    assert!(scale >= params.reach_scale_min && scale <= params.reach_scale_max || scale == 1.0);
    let problem = Problem::build_scaled(instance, &params, None, scale).unwrap();
    let mut counts: HashMap<(u32, u32), u32> = HashMap::new();
    for a in &resp.recommended_allocation.assignments {
        let pb = problem.pb_index(a.pb_id).expect("known pb");
        let t = problem.unit_type_index(&a.unit_type).expect("known type");
        assert!(
            problem.is_allowed(pb, t),
            "{} not allowed at {}",
            a.unit_type,
            a.pb_id
        );
        *counts.entry((pb as u32, t as u32)).or_default() += 1;
    }
    let mut per_pb = vec![0u32; problem.n_pbs()];
    let mut per_region = vec![0u32; problem.n_regions()];
    for (&(pb, t), &n) in &counts {
        assert!(n >= problem.min_group(pb as usize, t as usize), "pairing");
        per_pb[pb as usize] += n;
        if let Some(r) = problem.pb_region[pb as usize] {
            per_region[r as usize] += n;
        }
    }
    for (j, &n) in per_pb.iter().enumerate() {
        assert!(n <= problem.pb_max_units[j], "site cap");
    }
    for (r, &n) in per_region.iter().enumerate() {
        assert!(n <= problem.region_max_units[r], "region cap");
    }
    let placed = resp.recommended_allocation.assignments.len() as u32;
    assert!(placed + req.busy_units.len() as u32 <= req.p_max);
    let placements: Vec<Placement> = counts
        .into_iter()
        .map(|((pb, unit_type), count)| Placement {
            pb,
            unit_type,
            count,
        })
        .collect();
    let limits = Limits {
        budget: req.p_max,
        pool: vec![u32::MAX; problem.n_unit_types()],
    };
    validate(&problem, &placements, &limits).unwrap();

    let m = evaluate(&problem, &Objective::from_params(&params), &placements);
    let pt = resp
        .sizing_curve
        .iter()
        .find(|s| s.p == resp.recommended_p)
        .unwrap();
    assert!((pt.pct_risk_covered - 100.0 * m.coverage).abs() < 1e-3);
    assert!((pt.mean_response_time_min - m.mean_response_min).abs() < 1e-3);
    for w in resp.sizing_curve.windows(2) {
        assert!(w[1].pct_risk_covered >= w[0].pct_risk_covered - 1e-9);
    }
    for a in problem.cell_avail.iter() {
        assert!(*a > 0.0 && *a <= 1.0);
    }
    problem
}

fn strip_elapsed(mut r: PlanResponse) -> PlanResponse {
    r.meta.elapsed_ms = 0;
    r
}

#[test]
fn small_instance_invariants_and_determinism() {
    let legacy = small(None);
    let scaled = small(Some(67));
    let pool = json!({"StandardPatrol": 14, "MotoPatrol": 4, "TacticalUnit": 2});
    for overrides in [
        json!({}),
        json!({"workload_beta": 0}),
        json!({"workload_beta": 2.0, "reach_scale_max": 3}),
    ] {
        let req = plan_request(json!({
            "p_max": 20,
            "fleet_pool": pool,
            "overrides": overrides,
            "solver": {"budget_ms": 20, "seed": 7},
        }));

        let a = plan(&legacy, &req).unwrap();
        assert_eq!(extra_f64(&a.meta.extra, "reach_scale"), 1.0);
        let base = check_plan(&legacy, &req, &a);
        assert_eq!(
            strip_elapsed(a.clone()),
            strip_elapsed(plan(&legacy, &req).unwrap())
        );

        let b = plan(&scaled, &req).unwrap();
        let s = extra_f64(&b.meta.extra, "reach_scale");
        assert!((s - (67.0f64 / 20.0).sqrt()).abs() < 1e-12);
        let wide = check_plan(&scaled, &req, &b);
        assert_eq!(
            strip_elapsed(b.clone()),
            strip_elapsed(plan(&scaled, &req).unwrap())
        );
        assert!(wide.n_coverage_edges() >= base.n_coverage_edges());
        assert!(b.summary_banner.contains("Reach per vehicle widened 1.8x"));

        // A fleet above the reference narrows the reach.
        let req = plan_request(json!({
            "p_max": 20,
            "fleet_pool": pool,
            "overrides": {"reference_fleet_size": 10},
            "solver": {"budget_ms": 20, "seed": 7},
        }));
        let c = plan(&legacy, &req).unwrap();
        assert!((extra_f64(&c.meta.extra, "reach_scale") - 0.5f64.sqrt()).abs() < 1e-12);
        let narrow = check_plan(&legacy, &req, &c);
        assert!(narrow.n_coverage_edges() <= base.n_coverage_edges());
    }

    // Rebalance from the planned positions: same unit count, same scale.
    let req = plan_request(json!({"p_max": 20, "fleet_pool": pool, "solver": {"seed": 7}}));
    let planned = plan(&scaled, &req).unwrap();
    let units: Vec<UnitStatus> = planned
        .recommended_allocation
        .assignments
        .iter()
        .map(|a| UnitStatus {
            unit_id: a.unit_id.clone(),
            unit_type: a.unit_type.clone(),
            state: UnitState::Available,
            incident_cell_id: None,
            release_eta_min: None,
            prior_pb_id: None,
            current_pb_id: Some(a.pb_id),
        })
        .collect();
    let n = units.len() as u32;
    let r1 = rebalance(&scaled, &rebalance_request(units.clone(), None)).unwrap();
    let mut r2 = rebalance(&scaled, &rebalance_request(units, None)).unwrap();
    assert_eq!(r1.meta.extra["fleet_size_for_reach"], json!(n));
    let want = (67.0 / f64::from(n)).sqrt().clamp(0.5, 2.0);
    assert!((extra_f64(&r1.meta.extra, "reach_scale") - want).abs() < 1e-12);
    r2.meta.elapsed_ms = r1.meta.elapsed_ms;
    r2.meta
        .extra
        .insert("search_ms".into(), r1.meta.extra["search_ms"].clone());
    assert_eq!(r1, r2);
    assert!(r1.metrics.post_rebalance_coverage_pct >= r1.metrics.degraded_coverage_pct - 1e-9);
}

#[test]
fn plan_reports_per_cell_coverage_matching_the_headline() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/processed/instance.small.json"
    );
    let instance: solver_core::model::Instance =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let request: solver_core::model::PlanRequest = serde_json::from_value(
        serde_json::json!({ "schema": 1, "instance_ref": "x", "p_max": 12 }),
    )
    .unwrap();
    let plan = solver_core::plan(&instance, &request).unwrap();
    let cells = plan.meta.extra["cell_coverage"].as_array().unwrap();
    assert_eq!(cells.len(), instance.microzones.len());
    assert!(
        cells
            .iter()
            .all(|c| (0.0..=1.0).contains(&c.as_f64().unwrap()))
    );
    assert!(cells.iter().any(|c| c.as_f64().unwrap() > 0.0));
}
