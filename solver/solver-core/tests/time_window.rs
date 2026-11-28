//! Time-of-day support: window resolution (specs/06 §1.1), windowed `Problem`
//! materialisation, and the `plan` / `rebalance` echo.

use std::path::PathBuf;

use serde_json::{Value, json};
use solver_core::model::{Instance, PlanRequest, Preset, RebalanceRequest, ZoneTier};
use solver_core::{Problem, SolveError, plan, rebalance};

const STD: &str = "StandardPatrol";
const MOTO: &str = "MotoPatrol";
const TAC: &str = "TacticalUnit";

/// Three urban cells / interior PBs on a line (PB j sits on cell j); travel is
/// 2 / 5 / 9 car minutes at distance 0 / 1 / 2, moto = 0.8 x car.
/// Windows: morning [6,10), rush [17,22), night [22,6). Hours 10..=16 match none.
fn base() -> Value {
    let unit = |name: &str, tiers: Value, pair: Value| {
        json!({"unit_type": name, "unit_cost": 1.0, "p_max": 0.9, "tau_sla_min": 5.0,
               "kappa": 1.0, "t_cutoff_min": 12.0, "allowed_zone_tiers": tiers,
               "high_risk_min_paired": pair})
    };
    let cell = |i: u32, crimes: f64| {
        json!({"cell_id": i, "h3_index": format!("h{i}"), "lat": -23.5, "lon": -46.6 + 0.01 * i as f64,
               "region_id": "r", "zone_tier": "RegularUrban", "weighted_crimes": crimes,
               "pop_density_norm": 0.4, "circulation_poi_norm": 0.5, "vulnerability_norm": 0.2})
    };
    let pb = |j: u32| {
        json!({"pb_id": j, "external_id": format!("pb{j}"), "name": format!("PB {j}"),
               "lat": -23.5, "lon": -46.6 + 0.01 * j as f64, "region_id": "r",
               "zone_tier": "RegularUrban", "is_perimeter_access": false,
               "allowed_unit_types": [STD, MOTO, TAC], "min_paired_units": 1, "max_units": 2})
    };
    let minutes = [2.0, 5.0, 9.0];
    let mut edges = Vec::new();
    for j in 0..3u32 {
        for i in 0..3u32 {
            let car = minutes[j.abs_diff(i) as usize];
            edges.push(json!({"pb_id": j, "cell_id": i, "car_minutes": car,
                              "moto_minutes": car * 0.8, "perimeter_factor": 1.0}));
        }
    }
    let link = |a: u32, b: u32, car: f64| json!({"from_pb_id": a, "to_pb_id": b, "car_minutes": car, "moto_minutes": car * 0.8});
    let window = |id: &str, label: &str, s: u32, e: u32, car: f64, moto: f64| {
        json!({"id": id, "label": label, "start_hour": s, "end_hour": e, "day_type": "all",
               "car_travel_multiplier": car, "moto_travel_multiplier": moto})
    };
    json!({
        "schema": 1,
        "metadata": {"instance_id": "tw", "region_name": "t", "data_source": "unit-test",
                     "synthetic_fallback_used": true, "demand_epsilon_base": 0.05},
        "time_windows": [
            window("morning", "Morning (06:00-10:00)", 6, 10, 1.3, 1.1),
            window("rush", "Evening Rush (17:00-22:00)", 17, 22, 1.5, 1.2),
            window("night", "Late Night (22:00-06:00)", 22, 6, 0.8, 0.8),
        ],
        "unit_catalog": [
            unit(STD, json!(["RegularUrban"]), Value::Null),
            unit(MOTO, json!(["RegularUrban", "RestrictedRoad"]), Value::Null),
            unit(TAC, json!(["RegularUrban", "RestrictedRoad", "HighArmedRisk"]), json!(2)),
        ],
        "regions": [{"region_id": "r", "name": "R", "coverage_floor": 0.5,
                     "max_response_min": 6.0, "max_units": 6}],
        "microzones": [cell(0, 30.0), cell(1, 8.0), cell(2, 8.0)],
        "base_points": [pb(0), pb(1), pb(2)],
        "travel_pb_to_cell": edges,
        "travel_pb_to_pb": [link(0, 1, 4.0), link(1, 2, 4.0), link(0, 2, 7.0)],
    })
}

fn inst(v: Value) -> Instance {
    serde_json::from_value(v).unwrap()
}

fn resolved(i: &Instance, tw: Option<&str>, hour: Option<u32>) -> Option<String> {
    i.resolve_time_window(tw, hour)
        .unwrap()
        .map(|w| w.id.clone())
}

fn windowed(i: &Instance, id: Option<&str>) -> Problem {
    let w = i.resolve_time_window(id, None).unwrap();
    Problem::build_for_window(i, &Preset::Balanced.params(), w).unwrap()
}

fn plan_req(extra: Value) -> PlanRequest {
    let mut v = json!({"schema": 1, "p_max": 2, "fleet_pool": {STD: 2},
                       "solver": {"seed": 1, "budget_ms": 20}});
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}

fn edge_minutes(p: &Problem, unit: &str, pb: usize, cell: u32) -> Option<f64> {
    let t = p.unit_type_index(unit).unwrap();
    p.coverage(t, pb)
        .iter()
        .find(|e| e.cell == cell)
        .map(|e| e.t)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12
}

#[test]
fn resolution_precedence() {
    let mut v = base();
    let i = inst(v.clone());
    assert_eq!(
        resolved(&i, Some("morning"), None).as_deref(),
        Some("morning")
    );
    assert_eq!(
        resolved(&i, Some("rush"), Some(18)).as_deref(),
        Some("rush")
    );
    assert_eq!(resolved(&i, None, Some(17)).as_deref(), Some("rush"));
    assert_eq!(resolved(&i, None, Some(21)).as_deref(), Some("rush"));
    assert_eq!(resolved(&i, None, Some(9)).as_deref(), Some("morning"));
    // Midnight wrap: [22, 6).
    for h in [22, 23, 0, 5] {
        assert_eq!(
            resolved(&i, None, Some(h)).as_deref(),
            Some("night"),
            "hour {h}"
        );
    }
    assert_eq!(
        resolved(&i, Some("night"), Some(2)).as_deref(),
        Some("night")
    );
    // No request parameter, no default: unscaled baseline.
    assert_eq!(resolved(&i, None, None), None);

    v["metadata"]["default_time_window"] = json!("morning");
    let with_default = inst(v.clone());
    assert_eq!(
        resolved(&with_default, None, None).as_deref(),
        Some("morning")
    );
    assert_eq!(
        resolved(&with_default, Some("rush"), None).as_deref(),
        Some("rush")
    );
    assert_eq!(
        resolved(&with_default, None, Some(23)).as_deref(),
        Some("night")
    );

    // Overlap: first catalog entry wins.
    v["time_windows"].as_array_mut().unwrap().insert(
        0,
        json!({"id": "all_day", "label": "All day", "start_hour": 0, "end_hour": 24,
               "day_type": "all", "car_travel_multiplier": 1.0, "moto_travel_multiplier": 1.0}),
    );
    assert_eq!(
        resolved(&inst(v), None, Some(18)).as_deref(),
        Some("all_day")
    );

    let mut null_default = base();
    null_default["metadata"]["default_time_window"] = Value::Null;
    assert_eq!(resolved(&inst(null_default), None, None), None);
}

#[test]
fn resolution_errors() {
    let i = inst(base());
    let code = |tw: Option<&str>, h: Option<u32>| i.resolve_time_window(tw, h).unwrap_err().code();
    assert_eq!(code(Some("nope"), None), "invalid_time_window");
    assert_eq!(code(None, Some(12)), "invalid_time_window");
    assert_eq!(code(None, Some(24)), "invalid_time_window");
    assert_eq!(code(Some("rush"), Some(3)), "conflicting_time_window");
    assert_eq!(code(Some("night"), Some(6)), "conflicting_time_window");

    let mut legacy = base();
    legacy.as_object_mut().unwrap().remove("time_windows");
    let legacy = inst(legacy);
    for (tw, h) in [(Some("rush"), None), (None, Some(18))] {
        let e = legacy.resolve_time_window(tw, h).unwrap_err();
        assert!(matches!(e, SolveError::InvalidTimeWindow(_)), "{e}");
    }

    // The entry points surface the same codes.
    let e = plan(&i, &plan_req(json!({"time_window": "nope"}))).unwrap_err();
    assert_eq!(e.code(), "invalid_time_window");
    let e = plan(
        &i,
        &plan_req(json!({"time_window": "rush", "hour_of_day": 3})),
    )
    .unwrap_err();
    assert_eq!(e.code(), "conflicting_time_window");
    let req: RebalanceRequest = serde_json::from_value(json!({
        "schema": 1, "hour_of_day": 12,
        "units": [{"unit_id": "u1", "unit_type": STD, "state": "Available", "current_pb_id": 0}],
    }))
    .unwrap();
    assert_eq!(
        rebalance(&i, &req).unwrap_err().code(),
        "invalid_time_window"
    );
}

#[test]
fn invalid_window_definitions_are_invalid_instance() {
    type Mutation = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Mutation)> = vec![
        (
            "duplicate",
            Box::new(|v| v["time_windows"][1]["id"] = json!("morning")),
        ),
        (
            "car_travel_multiplier",
            Box::new(|v| v["time_windows"][0]["car_travel_multiplier"] = json!(0.0)),
        ),
        (
            "moto_travel_multiplier",
            Box::new(|v| v["time_windows"][0]["moto_travel_multiplier"] = json!(-1.0)),
        ),
        (
            "start_hour",
            Box::new(|v| v["time_windows"][0]["start_hour"] = json!(24)),
        ),
        (
            "end_hour",
            Box::new(|v| v["time_windows"][0]["end_hour"] = json!(25)),
        ),
        (
            "default_time_window",
            Box::new(|v| v["metadata"]["default_time_window"] = json!("ghost")),
        ),
        (
            "by_time_window",
            Box::new(|v| {
                v["microzones"][0]["by_time_window"] = json!({"ghost": {"weighted_crimes": 1.0}})
            }),
        ),
        (
            "weighted_crimes",
            Box::new(|v| {
                v["microzones"][0]["by_time_window"] = json!({"rush": {"weighted_crimes": -1.0}})
            }),
        ),
        (
            "circulation_poi_norm",
            Box::new(|v| {
                v["microzones"][0]["by_time_window"] =
                    json!({"rush": {"circulation_poi_norm": 1.5}})
            }),
        ),
        (
            "congestion_by_window",
            Box::new(|v| v["travel_pb_to_cell"][0]["congestion_by_window"] = json!({"ghost": 1.2})),
        ),
        (
            "congestion_by_window",
            Box::new(|v| v["travel_pb_to_pb"][0]["congestion_by_window"] = json!({"rush": 0.0})),
        ),
    ];
    for (needle, mutate) in cases {
        let mut v = base();
        mutate(&mut v);
        // Defects are reported even when no window is active.
        let e = Problem::build(&inst(v), &Preset::Balanced.params()).unwrap_err();
        assert_eq!(e.code(), "invalid_instance", "{needle}: {e}");
        assert!(e.message().contains(needle), "{needle}: {e}");
    }
}

#[test]
fn multipliers_scale_travel_and_degrade_service() {
    let i = inst(base());
    let (b, rush, night) = (
        windowed(&i, None),
        windowed(&i, Some("rush")),
        windowed(&i, Some("night")),
    );
    assert_eq!(b.time_window, None);
    assert_eq!(rush.time_window.as_deref(), Some("rush"));

    assert!(close(edge_minutes(&b, STD, 0, 1).unwrap(), 5.0));
    assert!(close(edge_minutes(&rush, STD, 0, 1).unwrap(), 7.5));
    assert!(close(edge_minutes(&rush, TAC, 0, 1).unwrap(), 7.5));
    assert!(close(edge_minutes(&rush, MOTO, 0, 1).unwrap(), 4.0 * 1.2));
    assert!(close(edge_minutes(&night, STD, 0, 1).unwrap(), 4.0));
    // 9 min * 1.5 exceeds the 12 min cutoff: the edge is pruned in the rush window.
    assert!(edge_minutes(&b, STD, 0, 2).is_some());
    assert!(edge_minutes(&rush, STD, 0, 2).is_none());

    let (std, moto) = (
        b.unit_type_index(STD).unwrap(),
        b.unit_type_index(MOTO).unwrap(),
    );
    assert!(close(b.pb_travel_minutes(0, 1, std).unwrap(), 4.0));
    assert!(close(rush.pb_travel_minutes(0, 1, std).unwrap(), 6.0));
    assert!(close(rush.pb_travel_minutes(1, 0, std).unwrap(), 6.0));
    assert!(close(
        rush.pb_travel_minutes(0, 1, moto).unwrap(),
        3.2 * 1.2
    ));
    assert_eq!(rush.pb_travel_minutes(2, 2, std), Some(0.0));
    // Demand is untouched without by_time_window overrides.
    assert_eq!(b.demand, rush.demand);

    let base_resp = plan(&i, &plan_req(json!({}))).unwrap();
    let rush_resp = plan(&i, &plan_req(json!({"time_window": "rush"}))).unwrap();
    let night_resp = plan(&i, &plan_req(json!({"hour_of_day": 23}))).unwrap();
    let last = |r: &solver_core::PlanResponse| r.sizing_curve.last().unwrap().clone();
    assert!(last(&rush_resp).pct_risk_covered < last(&base_resp).pct_risk_covered);
    assert!(last(&rush_resp).mean_response_time_min > last(&base_resp).mean_response_time_min);
    assert!(last(&night_resp).pct_risk_covered > last(&base_resp).pct_risk_covered);
    // (Faster travel may pick a different, higher-coverage layout, so mean
    // response is only compared in the congested direction.)

    assert_eq!(base_resp.meta.time_window, None);
    assert_eq!(rush_resp.meta.time_window.as_deref(), Some("rush"));
    assert_eq!(night_resp.meta.time_window.as_deref(), Some("night"));
    assert!(
        rush_resp
            .summary_banner
            .contains("for Evening Rush (17:00-22:00)")
    );
    assert!(!base_resp.summary_banner.contains("Evening Rush"));
    // The baseline echo is an explicit null.
    let v = serde_json::to_value(&base_resp).unwrap();
    assert!(v["meta"].as_object().unwrap().contains_key("time_window"));
    assert_eq!(v["meta"]["time_window"], Value::Null);

    // Same (instance, window, seed) -> identical allocation.
    let again = plan(&i, &plan_req(json!({"time_window": "rush"}))).unwrap();
    assert_eq!(
        again.recommended_allocation,
        rush_resp.recommended_allocation
    );
    assert_eq!(again.sizing_curve, rush_resp.sizing_curve);
}

#[test]
fn default_window_applies_when_request_is_silent() {
    let mut v = base();
    v["metadata"]["default_time_window"] = json!("rush");
    let i = inst(v);
    let resp = plan(&i, &plan_req(json!({}))).unwrap();
    assert_eq!(resp.meta.time_window.as_deref(), Some("rush"));
    let explicit = plan(&inst(base()), &plan_req(json!({"time_window": "rush"}))).unwrap();
    assert_eq!(resp.sizing_curve, explicit.sizing_curve);
}

#[test]
fn demand_overrides_shift_demand_and_placement() {
    let mut v = base();
    v["microzones"][2]["by_time_window"] =
        json!({"night": {"weighted_crimes": 400.0, "circulation_poi_norm": 1.0}});
    v["microzones"][0]["by_time_window"] = json!({"night": {"weighted_crimes": 0.5}});
    // Neutral multipliers isolate the demand effect.
    v["time_windows"][2]["car_travel_multiplier"] = json!(1.0);
    v["time_windows"][2]["moto_travel_multiplier"] = json!(1.0);
    let i = inst(v);
    let (b, night, rush) = (
        windowed(&i, None),
        windowed(&i, Some("night")),
        windowed(&i, Some("rush")),
    );
    assert_eq!(
        b.demand, rush.demand,
        "overrides of other windows are inert"
    );
    assert!(close(night.demand[1], b.demand[1]));
    assert!(night.demand[0] < b.demand[0]);
    assert!(night.demand[2] > b.demand[2]);
    let params = Preset::Balanced.params();
    // Density only (no age data): D = ln(1 + crimes) * (w1*dens + w2*poi + w3*vuln + eps).
    let want = 401f64.ln() * (params.w1 * 0.4 + params.w2 * 1.0 + params.w3 * 0.2 + 0.05);
    assert!(
        close(night.demand[2], want),
        "{} vs {want}",
        night.demand[2]
    );
    // Partial override: circulation falls back to the base value.
    let want0 = 1.5f64.ln() * (params.w1 * 0.4 + params.w2 * 0.5 + params.w3 * 0.2 + 0.05);
    assert!(close(night.demand[0], want0));
    assert!(close(night.total_demand, night.demand.iter().sum::<f64>()));

    let one = |extra: Value| {
        let mut r = plan_req(extra);
        r.p_max = 1;
        r.fleet_pool = Some([(STD.to_string(), 1)].into_iter().collect());
        let resp = plan(&i, &r).unwrap();
        assert_eq!(resp.recommended_allocation.assignments.len(), 1);
        resp.recommended_allocation.assignments[0].pb_id
    };
    let (day_pb, night_pb) = (one(json!({})), one(json!({"time_window": "night"})));
    assert_ne!(day_pb, 2);
    assert_eq!(night_pb, 2);
}

#[test]
fn congestion_by_window_replaces_the_citywide_multiplier() {
    let mut v = base();
    // Edge index 1 is (pb 0, cell 1): 5 car / 4 moto minutes.
    v["travel_pb_to_cell"][1]["congestion_by_window"] = json!({"rush": 2.0, "night": 0.5});
    v["travel_pb_to_pb"][0]["congestion_by_window"] = json!({"rush": 1.8});
    let i = inst(v);
    let (b, rush, night, morning) = (
        windowed(&i, None),
        windowed(&i, Some("rush")),
        windowed(&i, Some("night")),
        windowed(&i, Some("morning")),
    );
    assert!(close(edge_minutes(&b, STD, 0, 1).unwrap(), 5.0));
    assert!(close(edge_minutes(&rush, STD, 0, 1).unwrap(), 10.0));
    // Moto scales the edge factor by mu_moto / mu_car.
    assert!(close(
        edge_minutes(&rush, MOTO, 0, 1).unwrap(),
        4.0 * 2.0 * 1.2 / 1.5
    ));
    assert!(close(edge_minutes(&night, STD, 0, 1).unwrap(), 2.5));
    // No entry for the window, or another pair: citywide multiplier.
    assert!(close(edge_minutes(&morning, STD, 0, 1).unwrap(), 6.5));
    assert!(close(edge_minutes(&rush, STD, 1, 0).unwrap(), 7.5));

    let (std, moto) = (
        b.unit_type_index(STD).unwrap(),
        b.unit_type_index(MOTO).unwrap(),
    );
    assert!(close(rush.pb_travel_minutes(0, 1, std).unwrap(), 4.0 * 1.8));
    assert!(
        close(rush.pb_travel_minutes(1, 0, std).unwrap(), 4.0 * 1.8),
        "mirrored pair"
    );
    assert!(close(
        rush.pb_travel_minutes(0, 1, moto).unwrap(),
        3.2 * 1.8 * 1.2 / 1.5
    ));
    assert!(close(rush.pb_travel_minutes(1, 2, std).unwrap(), 6.0));
    assert!(close(night.pb_travel_minutes(0, 1, std).unwrap(), 3.2));
}

#[test]
fn zone_tier_overrides_drive_coverage_and_eligibility() {
    let mut v = base();
    v["microzones"][1]["by_time_window"] = json!({"night": {"zone_tier": "RestrictedRoad"}});
    v["microzones"][2]["by_time_window"] = json!({"morning": {"zone_tier": "HighArmedRisk"}});
    let i = inst(v);
    let (b, night, morning) = (
        windowed(&i, None),
        windowed(&i, Some("night")),
        windowed(&i, Some("morning")),
    );
    let idx = |n: &str| b.unit_type_index(n).unwrap();

    assert_eq!(b.cell_tier, vec![ZoneTier::RegularUrban; 3]);
    assert_eq!(b.pb_tier, vec![ZoneTier::RegularUrban; 3]);
    assert!((0..3).all(|pb| b.is_allowed(pb, idx(STD))));

    // Night: cell 1 becomes RestrictedRoad, so cars neither cover it nor stage
    // at its host PB; motos and tactical teams are unaffected.
    assert_eq!(night.cell_tier[1], ZoneTier::RestrictedRoad);
    assert_eq!(
        night.pb_tier,
        vec![
            ZoneTier::RegularUrban,
            ZoneTier::RestrictedRoad,
            ZoneTier::RegularUrban
        ]
    );
    assert!(edge_minutes(&night, STD, 0, 1).is_none());
    assert!(edge_minutes(&night, MOTO, 0, 1).is_some());
    assert!(!night.is_allowed(1, idx(STD)));
    assert!(night.is_allowed(1, idx(MOTO)) && night.is_allowed(1, idx(TAC)));
    assert!(night.is_allowed(0, idx(STD)) && night.is_allowed(2, idx(STD)));
    assert_eq!(night.pb_allowed_types[1], vec![idx(MOTO), idx(TAC)]);

    // Morning: PB 2 escalates to HighArmedRisk -> tactical pairs only.
    assert_eq!(morning.pb_tier[2], ZoneTier::HighArmedRisk);
    assert_eq!(morning.pb_allowed_types[2], vec![idx(TAC)]);
    assert_eq!(morning.min_group(2, idx(TAC)), 2);
    assert_eq!(b.min_group(2, idx(TAC)), 1);
    assert!(edge_minutes(&morning, MOTO, 1, 2).is_none());

    // The plan never stations a car at the restricted PB.
    let mut r = plan_req(json!({"time_window": "night"}));
    r.p_max = 3;
    r.fleet_pool = Some([(STD.to_string(), 3)].into_iter().collect());
    let resp = plan(&i, &r).unwrap();
    assert!(
        resp.recommended_allocation
            .assignments
            .iter()
            .all(|a| a.pb_id != 1)
    );
}

#[test]
fn relaxation_readmits_types_excluded_by_the_static_tier() {
    let mut v = base();
    v["microzones"][1]["zone_tier"] = json!("RestrictedRoad");
    v["microzones"][1]["by_time_window"] = json!({"night": {"zone_tier": "RegularUrban"}});
    v["base_points"][1]["zone_tier"] = json!("RestrictedRoad");
    v["base_points"][1]["allowed_unit_types"] = json!([MOTO]);
    let i = inst(v);
    let (b, night) = (windowed(&i, None), windowed(&i, Some("night")));
    let idx = |n: &str| b.unit_type_index(n).unwrap();
    assert_eq!(b.pb_allowed_types[1], vec![idx(MOTO)]);
    // StandardPatrol was excluded by the tier; TacticalUnit by a direct refinement.
    assert_eq!(night.pb_allowed_types[1], vec![idx(STD), idx(MOTO)]);
    assert!(edge_minutes(&b, STD, 0, 1).is_none());
    assert!(edge_minutes(&night, STD, 0, 1).is_some());
}

#[test]
fn perimeter_base_points_keep_static_rules() {
    let mut v = base();
    v["microzones"][1]["by_time_window"] = json!({"night": {"zone_tier": "HighArmedRisk"}});
    v["base_points"][1]["is_perimeter_access"] = json!(true);
    let night = windowed(&inst(v), Some("night"));
    assert_eq!(night.pb_tier[1], ZoneTier::RegularUrban);
    assert_eq!(night.pb_allowed_types[1].len(), 3);
}

#[test]
fn rebalance_uses_window_times_and_withdraws_ineligible_units() {
    let mut v = base();
    v["microzones"][1]["by_time_window"] = json!({"night": {"zone_tier": "RestrictedRoad"}});
    let i = inst(v);
    let req = |extra: Value| -> RebalanceRequest {
        let mut r = json!({"schema": 1, "units": [
            {"unit_id": "u1", "unit_type": STD, "state": "Available", "current_pb_id": 1}]});
        r.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(r).unwrap()
    };
    let day = rebalance(&i, &req(json!({}))).unwrap();
    assert_eq!(day.meta.time_window, None);
    assert_eq!(
        serde_json::to_value(&day).unwrap()["meta"]["time_window"],
        Value::Null
    );
    assert!(day.relocations.is_empty(), "{:?}", day.relocations);

    let night = rebalance(&i, &req(json!({"hour_of_day": 23}))).unwrap();
    assert_eq!(night.meta.time_window.as_deref(), Some("night"));
    assert_eq!(night.trigger_reason, "mandatory_safety_move");
    assert_eq!(night.relocations.len(), 1);
    let m = &night.relocations[0];
    assert_eq!((m.unit_id.as_str(), m.from_pb_id), ("u1", 1));
    assert_ne!(m.to_pb_id, 1);
    // 4.0 base car minutes x 0.8 night multiplier.
    assert!(close(m.transit_minutes, 3.2), "{}", m.transit_minutes);
    assert!(m.reason.contains("time-window eligibility"), "{}", m.reason);
    assert_eq!(
        rebalance(&i, &req(json!({"hour_of_day": 23})))
            .unwrap()
            .relocations,
        night.relocations
    );

    // Rush stretches the 7.0 min hop 0 -> 2 beyond the 8.0 min balanced cap.
    let rush = windowed(&i, Some("rush"));
    let std = rush.unit_type_index(STD).unwrap();
    assert!(
        rush.pb_travel_minutes(0, 2, std).unwrap()
            > Preset::Balanced.params().max_reposition_minutes
    );
}

#[test]
fn legacy_instance_is_unchanged() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/processed/instance.small.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("SKIP: {} missing (run the ETL)", path.display());
        return;
    };
    let raw: Value = serde_json::from_str(&text).unwrap();
    let i: Instance = serde_json::from_value(raw.clone()).unwrap();
    if i.time_windows.is_some() {
        eprintln!("SKIP: instance.small.json now carries time_windows");
        return;
    }
    // No time-of-day key appears when a legacy instance is re-serialised.
    let out = serde_json::to_string(&i).unwrap();
    for key in [
        "time_windows",
        "default_time_window",
        "by_time_window",
        "congestion_by_window",
    ] {
        assert!(!out.contains(key), "{key}");
    }
    assert_eq!(serde_json::to_value(&i).unwrap(), raw);

    let params = Preset::Balanced.params();
    let (a, b) = (
        Problem::build(&i, &params).unwrap(),
        Problem::build_for_window(&i, &params, None).unwrap(),
    );
    assert_eq!(a.demand, b.demand);
    assert_eq!(a.n_coverage_edges(), b.n_coverage_edges());
    assert_eq!(a.time_window, None);

    let req: PlanRequest = serde_json::from_value(
        json!({"schema": 1, "p_max": 6, "solver": {"seed": 1, "budget_ms": 20}}),
    )
    .unwrap();
    assert_eq!(plan(&i, &req).unwrap().meta.time_window, None);
    let mut windowed = req.clone();
    windowed.hour_of_day = Some(18);
    assert_eq!(
        plan(&i, &windowed).unwrap_err().code(),
        "invalid_time_window"
    );
}
