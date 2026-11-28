use std::path::PathBuf;

use serde_json::{Value, json};
use solver_core::model::{
    BasePoint, Instance, Metadata, Microzone, PlanRequest, PlanResponse, Preset, PresetParams,
    RebalanceRequest, RebalanceResponse, Region, TravelPbToCell, TravelPbToPb, UnitSpec, UnitState,
    ZoneTier,
};
use solver_core::{Problem, T_PEN};

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/processed")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

fn spec_code_blocks() -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../specs/06-engine-api-and-ui-presets.md");
    let text = std::fs::read_to_string(path).unwrap();
    text.split("```json")
        .skip(1)
        .map(|chunk| serde_json::from_str(chunk.split("```").next().unwrap()).unwrap())
        .collect()
}

fn unit(
    name: &str,
    p_max: f64,
    tau: f64,
    cutoff: f64,
    tiers: &[ZoneTier],
    pair: Option<u32>,
) -> UnitSpec {
    UnitSpec {
        unit_type: name.into(),
        unit_cost: 1.0,
        p_max,
        tau_sla_min: tau,
        kappa: 1.0,
        t_cutoff_min: cutoff,
        allowed_zone_tiers: tiers.to_vec(),
        high_risk_min_paired: pair,
        available_units: None,
    }
}

fn cell(id: u32, region: &str, tier: ZoneTier, crimes: f64) -> Microzone {
    Microzone {
        by_time_window: None,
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

fn pb(
    id: u32,
    tier: ZoneTier,
    perimeter: bool,
    allowed: &[&str],
    min_paired: u32,
    max_units: u32,
) -> BasePoint {
    BasePoint {
        pb_id: id,
        external_id: format!("pb_{id}"),
        name: format!("PB {id}"),
        lat: -23.5,
        lon: -46.6,
        region_id: "a".into(),
        zone_tier: tier,
        is_perimeter_access: perimeter,
        allowed_unit_types: allowed.iter().map(|s| s.to_string()).collect(),
        min_paired_units: min_paired,
        max_units,
    }
}

fn edge(pb_id: u32, cell_id: u32, car: f64, gamma: f64) -> TravelPbToCell {
    TravelPbToCell {
        congestion_by_window: None,
        pb_id,
        cell_id,
        car_minutes: car,
        moto_minutes: car * 0.8,
        perimeter_factor: gamma,
    }
}

/// Cells 10 (urban), 11 (high-risk border), 12 (high-risk deep) and PBs
/// 100 (urban), 101 (perimeter throat), 102 (high-risk interior, tactical pair).
fn tiny() -> Instance {
    use ZoneTier::*;
    let all = ["StandardPatrol", "MotoPatrol", "TacticalUnit"];
    Instance {
        time_windows: None,
        schema: 1,
        metadata: Metadata {
            default_time_window: None,
            reference_fleet_size: None,
            instance_id: "tiny".into(),
            region_name: "test".into(),
            data_source: "unit-test".into(),
            synthetic_fallback_used: true,
            demand_epsilon_base: 0.05,
        },
        unit_catalog: vec![
            unit("StandardPatrol", 0.88, 5.0, 12.0, &[RegularUrban], None),
            unit(
                "MotoPatrol",
                0.85,
                4.0,
                10.0,
                &[RegularUrban, RestrictedRoad],
                None,
            ),
            unit(
                "TacticalUnit",
                0.92,
                6.0,
                14.0,
                &[RegularUrban, RestrictedRoad, HighArmedRisk],
                Some(2),
            ),
        ],
        regions: vec![
            Region {
                region_id: "a".into(),
                name: "A".into(),
                coverage_floor: 0.5,
                max_response_min: 6.0,
                max_units: 4,
                pop_density: None,
                pop_age_index: None,
            },
            Region {
                region_id: "b".into(),
                name: "B".into(),
                coverage_floor: 0.6,
                max_response_min: 6.0,
                max_units: 2,
                pop_density: Some(100.0),
                pop_age_index: Some(0.8),
            },
        ],
        microzones: vec![
            cell(10, "a", RegularUrban, 9.0),
            cell(11, "b", HighArmedRisk, 20.0),
            cell(12, "b", HighArmedRisk, 5.0),
        ],
        base_points: vec![
            pb(100, RegularUrban, false, &all, 1, 1),
            pb(101, RegularUrban, true, &all, 1, 2),
            pb(102, HighArmedRisk, false, &["TacticalUnit"], 2, 2),
        ],
        travel_pb_to_cell: vec![
            edge(100, 10, 2.0, 1.0),
            edge(100, 11, 11.0, 1.0),
            edge(101, 10, 5.0, 1.0),
            edge(101, 11, 3.0, 0.35),
            edge(101, 12, 7.0, 1.0),
            edge(102, 11, 1.0, 1.0),
            edge(102, 12, 1.5, 1.0),
        ],
        travel_pb_to_pb: vec![
            TravelPbToPb {
                congestion_by_window: None,
                from_pb_id: 100,
                to_pb_id: 101,
                car_minutes: 4.0,
                moto_minutes: 3.0,
            },
            TravelPbToPb {
                congestion_by_window: None,
                from_pb_id: 101,
                to_pb_id: 100,
                car_minutes: 4.5,
                moto_minutes: 3.5,
            },
            TravelPbToPb {
                congestion_by_window: None,
                from_pb_id: 101,
                to_pb_id: 102,
                car_minutes: 6.0,
                moto_minutes: 5.0,
            },
        ],
    }
}

fn build_err(instance: &Instance) -> String {
    let err = Problem::build(instance, &PresetParams::default()).unwrap_err();
    assert_eq!(err.code(), "invalid_instance", "{err}");
    err.message().to_string()
}

#[test]
fn small_instance_round_trips_and_builds() {
    let text = fixture("instance.small.json");
    let instance: Instance = serde_json::from_str(&text).unwrap();
    let original: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(serde_json::to_value(&instance).unwrap(), original);

    let problem = Problem::build(&instance, &Preset::Balanced.params()).unwrap();
    assert_eq!(problem.n_cells(), 200);
    assert_eq!(problem.n_pbs(), 80);
    assert_eq!(problem.n_unit_types(), 3);
    assert_eq!(problem.n_regions(), instance.regions.len());
    assert!(problem.total_demand > 0.0);
    assert!(problem.demand.iter().all(|d| d.is_finite() && *d >= 0.0));
    let region_sum: f64 = problem.region_demand.iter().sum();
    assert!((region_sum - problem.total_demand).abs() < 1e-9 * problem.total_demand);
    assert!(problem.n_coverage_edges() > 0);

    for t in 0..problem.n_unit_types() {
        let cutoff = problem.unit_types[t].t_cutoff_min;
        for j in 0..problem.n_pbs() {
            let edges = problem.coverage(t, j);
            assert!(problem.is_allowed(j, t) || edges.is_empty());
            assert!(edges.windows(2).all(|w| w[0].cell < w[1].cell));
            for e in edges {
                assert!(e.p > 0.0 && e.p < 1.0 && e.t <= cutoff && e.t < T_PEN);
                assert!((e.p + e.q - 1.0).abs() < 1e-15);
            }
        }
    }
    for j in 0..problem.n_pbs() {
        for link in problem.pb_links(j) {
            assert!(problem.pb_travel_minutes(link.to as usize, j, 0).is_some());
        }
    }
}

#[test]
fn demand_follows_spec_formula_and_age_fallback() {
    let mut instance = tiny();
    instance.microzones[2].pop_age_norm = Some(0.1);
    let params = Preset::Balanced.params();
    let problem = Problem::build(&instance, &params).unwrap();
    let context = |demog: f64| 0.35 * demog + 0.35 * 0.5 + 0.30 * 0.2 + 0.05;
    // Region "a" has no age data: pure density.
    assert!((problem.demand[0] - 10f64.ln() * context(0.4)).abs() < 1e-12);
    // Cell 11 inherits region "b" pop_age_index; cell 12 uses its own pop_age_norm.
    assert!((problem.demand[1] - 21f64.ln() * context(0.65 * 0.4 + 0.35 * 0.8)).abs() < 1e-12);
    assert!((problem.demand[2] - 6f64.ln() * context(0.65 * 0.4 + 0.35 * 0.1)).abs() < 1e-12);
    assert!((problem.region_demand[1] - problem.demand[1] - problem.demand[2]).abs() < 1e-12);
    assert_eq!(problem.region_cells, vec![vec![0], vec![1, 2]]);
    assert_eq!(problem.cell_index(12), Some(2));
    assert_eq!(problem.region_index("b"), Some(1));
}

#[test]
fn coverage_kernel_respects_doctrine() {
    let problem = Problem::build(&tiny(), &PresetParams::default()).unwrap();
    let (std, moto, tac) = (0, 1, 2);
    assert_eq!(problem.unit_type_index("TacticalUnit"), Some(tac));
    let cells = |t: usize, j: usize| {
        problem
            .coverage(t, j)
            .iter()
            .map(|e| e.cell)
            .collect::<Vec<_>>()
    };

    // PB 100: urban cell for all; the high-risk cell only for tactical (full edge, gamma = 1).
    assert_eq!(cells(std, 0), vec![0]);
    assert_eq!(cells(moto, 0), vec![0]);
    assert_eq!(cells(tac, 0), vec![0, 1]);
    let e = problem.coverage(std, 0)[0];
    assert!((e.p - 0.88 / (1.0 + (2.0f64 - 5.0).exp())).abs() < 1e-12);
    assert_eq!(e.t, 2.0);
    let e = problem.coverage(moto, 0)[0];
    assert!((e.t - 1.6).abs() < 1e-12);
    assert!((e.p - 0.85 / (1.0 + (1.6f64 - 4.0).exp())).abs() < 1e-12);

    // PB 101 (perimeter): attenuated border edge bypasses tiers; deep cell does not.
    assert_eq!(cells(std, 1), vec![0, 1]);
    assert_eq!(cells(tac, 1), vec![0, 1, 2]);
    let e = problem.coverage(std, 1)[1];
    let avail = problem.cell_avail[1];
    assert!(avail > 0.0 && avail <= 1.0);
    assert!((e.p - avail * 0.88 * 0.35 / (1.0 + (3.0f64 - 5.0).exp())).abs() < 1e-12);

    // PB 102 (interior high-risk): tactical only, in pairs.
    assert!(cells(std, 2).is_empty() && cells(moto, 2).is_empty());
    assert_eq!(cells(tac, 2), vec![1, 2]);
    assert!(
        !problem.is_allowed(2, std) && !problem.is_allowed(2, moto) && problem.is_allowed(2, tac)
    );
    assert_eq!(problem.pb_allowed_types[2], vec![tac]);
    assert_eq!(problem.min_group(2, tac), 2);
    assert_eq!(problem.min_group(1, tac), 1);

    // PB links: explicit directions kept, missing reverse mirrored (with a warning).
    assert_eq!(problem.pb_travel_minutes(0, 1, std), Some(4.0));
    assert_eq!(problem.pb_travel_minutes(1, 0, std), Some(4.5));
    assert_eq!(problem.pb_travel_minutes(1, 0, moto), Some(3.5));
    assert_eq!(problem.pb_travel_minutes(2, 1, tac), Some(6.0));
    assert_eq!(problem.pb_travel_minutes(0, 2, std), None);
    assert_eq!(problem.pb_travel_minutes(2, 2, std), Some(0.0));
    assert_eq!(problem.warnings.len(), 1);
}

#[test]
fn cutoff_drops_edges() {
    let mut instance = tiny();
    instance.travel_pb_to_cell[0].car_minutes = 11.0;
    instance.travel_pb_to_cell[0].moto_minutes = 10.5;
    let problem = Problem::build(&instance, &PresetParams::default()).unwrap();
    assert_eq!(problem.coverage(0, 0).len(), 1);
    assert!(problem.coverage(1, 0).is_empty());
}

#[test]
fn rejects_invalid_instances() {
    let mut i = tiny();
    i.travel_pb_to_cell[0].cell_id = 999;
    assert!(build_err(&i).contains("unknown cell_id"));

    let mut i = tiny();
    i.travel_pb_to_cell[0].pb_id = 999;
    assert!(build_err(&i).contains("unknown pb_id"));

    let mut i = tiny();
    i.travel_pb_to_pb[0].to_pb_id = 999;
    assert!(build_err(&i).contains("unknown to_pb_id"));

    let mut i = tiny();
    i.microzones[0].region_id = "nope".into();
    assert!(build_err(&i).contains("unknown region_id"));

    let mut i = tiny();
    i.base_points[0]
        .allowed_unit_types
        .push("Helicopter".into());
    assert!(build_err(&i).contains("unknown unit type"));

    let mut i = tiny();
    i.base_points[2].max_units = 1;
    assert!(build_err(&i).contains("max_units=1 < min_paired_units=2"));

    // Catalog pairing rule applies at interior high-risk PBs even if the PB says 1.
    let mut i = tiny();
    i.base_points[2].min_paired_units = 1;
    i.base_points[2].max_units = 1;
    assert!(build_err(&i).contains("requires 2 paired units"));

    let mut i = tiny();
    i.microzones[1].cell_id = 10;
    assert!(build_err(&i).contains("duplicate cell_id"));

    let mut i = tiny();
    i.base_points[1].pb_id = 100;
    assert!(build_err(&i).contains("duplicate pb_id"));

    let mut i = tiny();
    i.unit_catalog[1].unit_type = "StandardPatrol".into();
    assert!(build_err(&i).contains("duplicate unit_type"));

    let mut i = tiny();
    i.travel_pb_to_cell.push(edge(100, 10, 3.0, 1.0));
    assert!(build_err(&i).contains("more than once"));

    let mut i = tiny();
    i.travel_pb_to_cell[0].car_minutes = f64::NAN;
    assert!(build_err(&i).contains("car_minutes"));

    let mut i = tiny();
    i.unit_catalog[0].p_max = 1.0;
    assert!(build_err(&i).contains("p_max"));

    let mut i = tiny();
    i.schema = 2;
    assert!(build_err(&i).contains("schema"));

    let mut i = tiny();
    i.microzones
        .iter_mut()
        .for_each(|c| c.weighted_crimes = 0.0);
    assert!(build_err(&i).contains("total composite demand"));
}

#[test]
fn unknown_fields_and_tiers_are_rejected() {
    let mut v = serde_json::to_value(tiny()).unwrap();
    v["microzones"][0]["surprise"] = json!(1);
    assert!(serde_json::from_value::<Instance>(v).is_err());

    let mut v = serde_json::to_value(tiny()).unwrap();
    v["microzones"][0]["zone_tier"] = json!("Moon");
    assert!(serde_json::from_value::<Instance>(v).is_err());
}

#[test]
fn spec_examples_deserialize() {
    let blocks = spec_code_blocks();
    assert_eq!(
        blocks.len(),
        6,
        "instance, plan req/resp, rebalance req/resp, error envelope"
    );

    let instance: Instance = serde_json::from_value(blocks[0].clone()).unwrap();
    assert_eq!(serde_json::to_value(&instance).unwrap(), blocks[0]);
    assert_eq!(instance.microzones[0].pop_age_norm, Some(0.48));

    let req: PlanRequest = serde_json::from_value(blocks[1].clone()).unwrap();
    assert_eq!(serde_json::to_value(&req).unwrap(), blocks[1]);
    assert_eq!(req.preset, Some(Preset::Balanced));
    assert_eq!(req.fleet_pool.as_ref().unwrap()["MotoPatrol"], 6);
    assert_eq!(req.busy_units[0].unit_id, "RP-09");
    assert_eq!(req.solver.as_ref().unwrap().seed, Some(1));

    let resp: PlanResponse = serde_json::from_value(blocks[2].clone()).unwrap();
    assert_eq!(serde_json::to_value(&resp).unwrap(), blocks[2]);
    assert_eq!(resp.recommended_allocation.assignments.len(), 3);

    let req: RebalanceRequest = serde_json::from_value(blocks[3].clone()).unwrap();
    assert_eq!(req.units[0].state, UnitState::BusyOnIncident);
    assert_eq!(req.units[0].prior_pb_id, Some(0));
    assert_eq!(req.units[1].current_pb_id, Some(7));
    assert!(req.overrides.is_none());
    assert_eq!(req.resolved_params().unwrap(), Preset::Balanced.params());

    let resp: RebalanceResponse = serde_json::from_value(blocks[4].clone()).unwrap();
    assert_eq!(serde_json::to_value(&resp).unwrap(), blocks[4]);
    assert_eq!(resp.metrics.units_moved, 1);
}

#[test]
fn meta_keeps_extra_properties() {
    let mut v = spec_code_blocks()[2].clone();
    v["meta"]["iterations"] = json!(1234);
    let resp: PlanResponse = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(resp.meta.extra["iterations"], json!(1234));
    assert_eq!(serde_json::to_value(&resp).unwrap(), v);
}

#[test]
fn preset_table_matches_spec() {
    let s = Preset::StableLowMove.params();
    let b = Preset::Balanced.params();
    let m = Preset::MaxResponse.params();
    let row = |f: fn(&PresetParams) -> f64| [f(&s), f(&b), f(&m)];
    assert_eq!(row(|p| p.w1), [0.40, 0.35, 0.25]);
    assert_eq!(row(|p| p.w2), [0.30, 0.35, 0.45]);
    assert_eq!(row(|p| p.w3), [0.30, 0.30, 0.30]);
    assert_eq!(row(|p| p.lambda1), [0.35, 0.25, 0.15]);
    assert_eq!(row(|p| p.lambda2), [2.00, 1.50, 1.00]);
    assert_eq!(row(|p| p.sla_min_coverage_pct), [80.0, 85.0, 90.0]);
    assert_eq!(row(|p| p.sla_max_mean_response_min), [6.0, 5.0, 4.2]);
    assert_eq!(row(|p| p.elbow_min_marginal_gain_pct), [1.0, 0.8, 0.5]);
    assert_eq!(row(|p| p.lambda_dist), [0.12, 0.06, 0.025]);
    assert_eq!(row(|p| p.lambda_switch), [0.60, 0.30, 0.12]);
    assert_eq!(
        [s.max_relocations, b.max_relocations, m.max_relocations],
        [1, 2, 4]
    );
    assert_eq!(row(|p| p.max_reposition_minutes), [5.0, 8.0, 12.0]);
    assert_eq!(row(|p| p.min_gain_threshold_pct), [1.5, 0.7, 0.25]);
    assert_eq!(row(|p| p.alpha_dens), [0.65; 3]);
    assert_eq!(row(|p| p.alpha_age), [0.35; 3]);
    for preset in Preset::ALL {
        assert_eq!(
            serde_json::to_value(preset).unwrap(),
            json!(preset.as_str())
        );
        let p = preset.params();
        assert!((p.w1 + p.w2 + p.w3 - 1.0).abs() < 1e-12);
    }
    assert_eq!(PresetParams::default(), b);
}

#[test]
fn request_params_resolution() {
    let req: PlanRequest = serde_json::from_value(json!({
        "schema": 1,
        "instance_ref": "x",
        "preset": "max_response",
        "p_max": 10,
        "overrides": { "lambda1": 0.5, "k_max": 3, "solver_private_knob": "ignored" },
        "sla": { "min_coverage_pct": 70.0 }
    }))
    .unwrap();
    let p = req.resolved_params().unwrap();
    assert_eq!(p.lambda1, 0.5);
    assert_eq!(p.max_relocations, 3);
    assert_eq!(p.sla_min_coverage_pct, 70.0);
    assert_eq!(p.sla_max_mean_response_min, 4.2);

    let bad = |overrides: Value| {
        let mut r = req.clone();
        r.overrides = Some(overrides.as_object().unwrap().clone());
        r.resolved_params().unwrap_err()
    };
    assert_eq!(bad(json!({ "w1": "high" })).code(), "invalid_request");
    assert_eq!(
        bad(json!({ "max_relocations": 1.5 })).code(),
        "invalid_request"
    );
    assert_eq!(
        bad(json!({ "lambda_dist": -1.0 })).code(),
        "invalid_request"
    );

    assert!(
        serde_json::from_value::<PlanRequest>(json!({ "schema": 1, "instance_ref": "x" })).is_err()
    );
    assert!(
        serde_json::from_value::<PlanRequest>(
            json!({ "schema": 1, "p_max": 3, "preset": "turbo" })
        )
        .is_err()
    );
}

#[test]
fn entry_points_are_implemented() {
    let instance = tiny();
    let req: PlanRequest =
        serde_json::from_value(json!({ "schema": 1, "instance_ref": "tiny", "p_max": 3 })).unwrap();
    let plan = solver_core::plan(&instance, &req).unwrap();
    assert!(plan.recommended_p >= 1 && plan.recommended_p <= 3);

    let req: RebalanceRequest = serde_json::from_value(json!({
        "schema": 1,
        "instance_ref": "tiny",
        "units": [{ "unit_id": "RP-1", "unit_type": "StandardPatrol", "state": "Available", "current_pb_id": 100 }]
    }))
    .unwrap();
    match solver_core::rebalance(&instance, &req) {
        Ok(_) => {}
        Err(err) => assert_ne!(err.code(), "not_implemented"),
    }
}
