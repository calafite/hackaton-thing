use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::json;
use solver_core::model::{
    BasePoint, Instance, Metadata, Microzone, Preset, RebalanceRequest, RebalanceResponse, Region,
    TravelPbToCell, TravelPbToPb, UnitSpec, UnitState, UnitStatus, ZoneTier,
};
use solver_core::{Problem, rebalance};

const PRESETS: [Preset; 3] = [Preset::StableLowMove, Preset::Balanced, Preset::MaxResponse];

fn small() -> Instance {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/processed/instance.small.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn avail(id: &str, ty: &str, pb: u32) -> UnitStatus {
    UnitStatus {
        unit_id: id.into(),
        unit_type: ty.into(),
        state: UnitState::Available,
        incident_cell_id: None,
        release_eta_min: None,
        prior_pb_id: None,
        current_pb_id: Some(pb),
    }
}

fn busy(id: &str, ty: &str, cell: u32, prior: Option<u32>) -> UnitStatus {
    UnitStatus {
        unit_id: id.into(),
        unit_type: ty.into(),
        state: UnitState::BusyOnIncident,
        incident_cell_id: Some(cell),
        release_eta_min: Some(20.0),
        prior_pb_id: prior,
        current_pb_id: None,
    }
}

fn req(preset: Preset, units: Vec<UnitStatus>) -> RebalanceRequest {
    RebalanceRequest {
        time_window: None,
        hour_of_day: None,
        schema: 1,
        instance_ref: Some("x".into()),
        instance: None,
        preset: Some(preset),
        units,
        overrides: None,
        solver: None,
    }
}

fn with_overrides(mut r: RebalanceRequest, v: serde_json::Value) -> RebalanceRequest {
    r.overrides = Some(v.as_object().unwrap().clone());
    r
}

/// Greedy max-coverage placement of `n` StandardPatrol units respecting caps,
/// then the unit covering the most demand goes busy.
#[allow(clippy::needless_range_loop)]
fn small_fleet(inst: &Instance, preset: Preset, n: usize, n_busy: usize) -> Vec<UnitStatus> {
    let p = Problem::build(inst, &preset.params()).unwrap();
    let t = p.unit_type_index("StandardPatrol").unwrap();
    let mut uncov = vec![1.0f64; p.n_cells()];
    let mut pb_cnt = vec![0u32; p.n_pbs()];
    let mut reg_cnt = vec![0u32; p.n_regions()];
    let mut placed: Vec<(usize, f64)> = Vec::new();
    for _ in 0..n {
        let mut best: Option<(usize, f64)> = None;
        for pb in 0..p.n_pbs() {
            if !p.is_allowed(pb, t) || p.min_group(pb, t) > 1 || pb_cnt[pb] >= p.pb_max_units[pb] {
                continue;
            }
            if let Some(r) = p.pb_region[pb]
                && reg_cnt[r as usize] >= p.region_max_units[r as usize]
            {
                continue;
            }
            let g: f64 = p
                .coverage(t, pb)
                .iter()
                .map(|e| p.demand[e.cell as usize] * uncov[e.cell as usize] * e.p)
                .sum();
            if best.is_none_or(|(_, bg)| g > bg) {
                best = Some((pb, g));
            }
        }
        let (pb, g) = best.expect("room for another unit");
        for e in p.coverage(t, pb) {
            uncov[e.cell as usize] *= e.q;
        }
        pb_cnt[pb] += 1;
        if let Some(r) = p.pb_region[pb] {
            reg_cnt[r as usize] += 1;
        }
        placed.push((pb, g));
    }
    placed
        .iter()
        .enumerate()
        .map(|(i, &(pb, _))| {
            let id = format!("RP-{:02}", i + 1);
            if i < n_busy {
                busy(&id, "StandardPatrol", p.cell_ids[0], Some(p.pb_ids[pb]))
            } else {
                avail(&id, "StandardPatrol", p.pb_ids[pb])
            }
        })
        .collect()
}

/// Checks every invariant of a response against the instance and request.
fn check(inst: &Instance, request: &RebalanceRequest, resp: &RebalanceResponse) {
    let params = request.resolved_params().unwrap();
    let scale = resp.meta.extra["reach_scale"].as_f64().unwrap();
    let p = Problem::build_scaled(inst, &params, None, scale).unwrap();
    let by_id: HashMap<&str, &UnitStatus> = request
        .units
        .iter()
        .map(|u| (u.unit_id.as_str(), u))
        .collect();
    assert_eq!(resp.schema, 1);
    assert!(resp.relocations.len() <= params.max_relocations as usize);
    assert_eq!(resp.metrics.units_moved as usize, resp.relocations.len());
    assert_eq!(resp.rebalance_triggered, !resp.relocations.is_empty());
    // Only a mandatory pairing repair may trade coverage away.
    if resp.meta.extra["safety_moves"] == 0 {
        assert!(
            resp.metrics.post_rebalance_coverage_pct >= resp.metrics.degraded_coverage_pct - 1e-9
        );
    }
    assert!(resp.metrics.pre_incident_coverage_pct >= resp.metrics.degraded_coverage_pct - 1e-9);
    assert!((0.0..=100.0).contains(&resp.metrics.hole_recovered_pct));
    let transit: f64 = resp.relocations.iter().map(|r| r.transit_minutes).sum();
    assert!((transit - resp.metrics.total_transit_minutes).abs() < 1e-9);

    let mut pos: HashMap<&str, u32> = request
        .units
        .iter()
        .filter(|u| u.state == UnitState::Available)
        .map(|u| (u.unit_id.as_str(), u.current_pb_id.unwrap()))
        .collect();
    let mut moved = HashSet::new();
    for r in &resp.relocations {
        let u = by_id[r.unit_id.as_str()];
        assert_eq!(u.state, UnitState::Available, "busy unit moved");
        assert!(moved.insert(r.unit_id.as_str()), "unit moved twice");
        assert_eq!(u.current_pb_id, Some(r.from_pb_id));
        assert_eq!(u.unit_type, r.unit_type);
        assert_ne!(r.from_pb_id, r.to_pb_id);
        let t = p.unit_type_index(&u.unit_type).unwrap();
        let (from, to) = (
            p.pb_index(r.from_pb_id).unwrap(),
            p.pb_index(r.to_pb_id).unwrap(),
        );
        assert!(p.is_allowed(to, t), "destination forbids unit type");
        let minutes = p.pb_travel_minutes(from, to, t).unwrap();
        assert!((minutes - r.transit_minutes).abs() < 1e-9);
        assert!(minutes <= params.max_reposition_minutes + 1e-9);
        assert!(!r.reason.is_empty());
        pos.insert(r.unit_id.as_str(), r.to_pb_id);
    }

    // Final state: caps, pairing, and reported coverage vs brute force.
    let nt = p.n_unit_types();
    let mut cnt = vec![0u32; p.n_pbs() * nt];
    for (id, pb_id) in &pos {
        let t = p.unit_type_index(&by_id[id].unit_type).unwrap();
        cnt[p.pb_index(*pb_id).unwrap() * nt + t] += 1;
    }
    let mut uncov = vec![1.0f64; p.n_cells()];
    let mut reg_cnt = vec![0u32; p.n_regions()];
    let dests: HashSet<u32> = resp.relocations.iter().map(|r| r.to_pb_id).collect();
    for pb in 0..p.n_pbs() {
        let mut total = 0;
        for t in 0..nt {
            let c = cnt[pb * nt + t];
            total += c;
            if dests.contains(&p.pb_ids[pb]) {
                assert!(
                    c == 0 || c >= p.min_group(pb, t),
                    "pairing broken at destination"
                );
            }
            for e in p.coverage(t, pb) {
                for _ in 0..c {
                    uncov[e.cell as usize] *= 1.0 - e.p;
                }
            }
        }
        if dests.contains(&p.pb_ids[pb]) {
            assert!(total <= p.pb_max_units[pb], "pb cap exceeded");
        }
        if let Some(r) = p.pb_region[pb] {
            reg_cnt[r as usize] += total;
        }
    }
    for r in &resp.relocations {
        let (from, to) = (
            p.pb_index(r.from_pb_id).unwrap(),
            p.pb_index(r.to_pb_id).unwrap(),
        );
        if let Some(reg) = p.pb_region[to]
            && p.pb_region[from] != Some(reg)
        {
            assert!(
                reg_cnt[reg as usize] <= p.region_max_units[reg as usize],
                "region cap"
            );
        }
        let t = p.unit_type_index(&r.unit_type).unwrap();
        let left = cnt[from * nt + t];
        assert!(
            left == 0 || left >= p.min_group(from, t),
            "pairing broken at origin"
        );
    }
    let cov = 100.0
        * (1.0 - uncov.iter().zip(&p.demand).map(|(u, d)| u * d).sum::<f64>() / p.total_demand);
    assert!(
        (cov - resp.metrics.post_rebalance_coverage_pct).abs() < 1e-7,
        "incremental {} vs brute force {cov}",
        resp.metrics.post_rebalance_coverage_pct
    );
    assert_eq!(resp.meta.extra["algo"], "greedy_best_improvement");
    assert!(resp.meta.extra["summary"].is_string());
    assert!(resp.meta.extra["warnings"].is_array());
}

#[test]
fn small_instance_invariants_per_preset() {
    let inst = small();
    let mut any_move = false;
    for preset in PRESETS {
        for (n, n_busy) in [(6, 1), (10, 1), (10, 3), (14, 2)] {
            let request = req(preset, small_fleet(&inst, preset, n, n_busy));
            let resp = rebalance(&inst, &request).unwrap();
            check(&inst, &request, &resp);
            println!(
                "{preset:?} n={n} busy={n_busy}: {} moves, {} | pre {:.2} degraded {:.2} post {:.2} hole {:.1}% transit {:.1} | {}",
                resp.relocations.len(),
                resp.trigger_reason,
                resp.metrics.pre_incident_coverage_pct,
                resp.metrics.degraded_coverage_pct,
                resp.metrics.post_rebalance_coverage_pct,
                resp.metrics.hole_recovered_pct,
                resp.metrics.total_transit_minutes,
                resp.meta.extra["summary"]
            );
            any_move |= !resp.relocations.is_empty();
            if preset == Preset::StableLowMove {
                assert!(resp.relocations.len() <= 1);
            }
            let json = serde_json::to_value(&resp).unwrap();
            let back: RebalanceResponse = serde_json::from_value(json).unwrap();
            assert_eq!(back, resp);
        }
    }
    assert!(
        any_move,
        "expected at least one scenario to trigger a relocation"
    );
}

#[test]
fn deterministic_modulo_elapsed() {
    let inst = small();
    let request = req(
        Preset::MaxResponse,
        small_fleet(&inst, Preset::MaxResponse, 10, 3),
    );
    let mut a = rebalance(&inst, &request).unwrap();
    let mut b = rebalance(&inst, &request).unwrap();
    for r in [&mut a, &mut b] {
        r.meta.elapsed_ms = 0;
        r.meta.extra.remove("search_ms");
    }
    assert_eq!(a, b);
    // Input order of units must not change which units move where.
    let mut rev = request.clone();
    rev.units.reverse();
    let c = rebalance(&inst, &rev).unwrap();
    let key = |r: &RebalanceResponse| {
        let mut v: Vec<_> = r
            .relocations
            .iter()
            .map(|x| (x.unit_id.clone(), x.to_pb_id))
            .collect();
        v.sort();
        v
    };
    assert_eq!(key(&a), key(&c));
}

#[test]
fn zero_budget_and_no_busy_units() {
    let inst = small();
    let units = small_fleet(&inst, Preset::Balanced, 10, 2);
    let r = with_overrides(
        req(Preset::MaxResponse, units),
        json!({"max_relocations": 0}),
    );
    let resp = rebalance(&inst, &r).unwrap();
    assert!(resp.relocations.is_empty());
    assert!(!resp.rebalance_triggered);
    assert_eq!(resp.metrics.total_transit_minutes, 0.0);
    assert_eq!(
        resp.metrics.post_rebalance_coverage_pct,
        resp.metrics.degraded_coverage_pct
    );
}

fn unit_spec(name: &str, tiers: &[ZoneTier], pair: Option<u32>) -> UnitSpec {
    UnitSpec {
        unit_type: name.into(),
        unit_cost: 1.0,
        p_max: 0.9,
        tau_sla_min: 5.0,
        kappa: 1.0,
        t_cutoff_min: 12.0,
        allowed_zone_tiers: tiers.to_vec(),
        high_risk_min_paired: pair,
        available_units: None,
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

fn pb(
    id: u32,
    region: &str,
    tier: ZoneTier,
    allowed: &[&str],
    min_paired: u32,
    max: u32,
) -> BasePoint {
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
        min_paired_units: min_paired,
        max_units: max,
    }
}

fn region(id: &str, max_units: u32) -> Region {
    Region {
        region_id: id.into(),
        name: id.to_uppercase(),
        coverage_floor: 0.0,
        max_response_min: 6.0,
        max_units,
        pop_density: None,
        pop_age_index: None,
    }
}

fn link(from: u32, to: u32, minutes: f64) -> TravelPbToPb {
    TravelPbToPb {
        congestion_by_window: None,
        from_pb_id: from,
        to_pb_id: to,
        car_minutes: minutes,
        moto_minutes: minutes,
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

/// Region "a": hot cell 1 (PB 100), quiet cell 2 (PB 101), mild cell 4 (PB 104).
/// Region "b": cell 3, PB 102 (high-risk interior, tactical pairs only) and
/// PB 103 (urban). PB 100 <-> 101 is 3 min, 101 -> 104 is 2 min, 103 <-> 102 is 4 min.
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
            unit_spec("StandardPatrol", &[RegularUrban], None),
            unit_spec("MotoPatrol", &[RegularUrban, RestrictedRoad], None),
            unit_spec(
                "TacticalUnit",
                &[RegularUrban, RestrictedRoad, HighArmedRisk],
                Some(2),
            ),
        ],
        regions: vec![region("a", 3), region("b", 2)],
        microzones: vec![
            cell(1, "a", 100.0),
            cell(2, "a", 1.0),
            cell(3, "b", 10.0),
            cell(4, "a", 3.0),
        ],
        base_points: vec![
            pb(100, "a", RegularUrban, &all, 1, 1),
            pb(101, "a", RegularUrban, &all, 1, 2),
            pb(102, "b", HighArmedRisk, &["TacticalUnit"], 2, 2),
            pb(103, "b", RegularUrban, &all, 1, 2),
            pb(104, "a", RegularUrban, &all, 1, 1),
        ],
        travel_pb_to_cell: vec![
            edge(100, 1, 1.0),
            edge(101, 2, 1.0),
            edge(102, 3, 1.0),
            edge(103, 3, 9.0),
            edge(104, 4, 1.0),
        ],
        travel_pb_to_pb: vec![
            link(100, 101, 3.0),
            link(101, 100, 3.0),
            link(101, 104, 2.0),
            link(103, 102, 4.0),
            link(102, 103, 4.0),
        ],
    }
}

#[test]
fn tiny_obvious_move_is_chosen() {
    let inst = tiny();
    for preset in PRESETS {
        // Move costs scale with 1 / |U_shift| (specs/05 §3), so pad the shift
        // to a realistic size with units tied up elsewhere.
        let mut units = vec![
            busy("RP-1", "StandardPatrol", 1, Some(100)),
            avail("RP-2", "StandardPatrol", 101),
        ];
        for i in 0..8 {
            units.push(busy(&format!("ZZ-{i}"), "MotoPatrol", 3, None));
        }
        let request = req(preset, units);
        let resp = rebalance(&inst, &request).unwrap();
        check(&inst, &request, &resp);
        assert_eq!(resp.relocations.len(), 1, "{preset:?}");
        let r = &resp.relocations[0];
        assert_eq!(
            (r.unit_id.as_str(), r.from_pb_id, r.to_pb_id),
            ("RP-2", 101, 100)
        );
        assert_eq!(r.transit_minutes, 3.0);
        assert!(resp.rebalance_triggered);
        assert_eq!(resp.trigger_reason, "coverage_hole_exceeded_hysteresis");
        let m = &resp.metrics;
        assert!(m.post_rebalance_coverage_pct > m.degraded_coverage_pct + 10.0);
        assert!(m.pre_incident_coverage_pct > m.post_rebalance_coverage_pct);
        assert!(m.hole_recovered_pct > 50.0 && m.hole_recovered_pct < 100.0);
        let x = &resp.meta.extra;
        assert!(
            x["mean_response_min_after"].as_f64().unwrap()
                < x["mean_response_min_before"].as_f64().unwrap()
        );
    }
}

#[test]
fn tiny_hysteresis_and_cost_gates() {
    let inst = tiny();
    // Hot cell stays covered; the only improving move (101 -> 104) recovers
    // a small share of city risk.
    let units = vec![
        avail("RP-1", "StandardPatrol", 100),
        avail("RP-2", "StandardPatrol", 101),
        busy("RP-3", "StandardPatrol", 4, Some(104)),
    ];
    let free = json!({"lambda_dist": 0.0, "lambda_switch": 0.0, "lambda1": 0.0, "lambda2": 0.0});
    let open = with_overrides(req(Preset::Balanced, units.clone()), {
        let mut v = free.clone();
        v["min_gain_threshold_pct"] = json!(0.0);
        v
    });
    let resp = rebalance(&inst, &open).unwrap();
    check(&inst, &open, &resp);
    assert_eq!(resp.relocations.len(), 1);
    assert_eq!(resp.relocations[0].to_pb_id, 104);
    let gain = resp.metrics.post_rebalance_coverage_pct - resp.metrics.degraded_coverage_pct;
    assert!(gain > 0.0 && gain < 50.0, "{gain}");

    let gated = with_overrides(req(Preset::Balanced, units.clone()), {
        let mut v = free.clone();
        v["min_gain_threshold_pct"] = json!(gain + 0.01);
        v
    });
    let resp = rebalance(&inst, &gated).unwrap();
    check(&inst, &gated, &resp);
    assert!(resp.relocations.is_empty());
    assert!(!resp.rebalance_triggered);
    assert_eq!(resp.trigger_reason, "gain_below_hysteresis_threshold");
    assert_eq!(resp.metrics.units_moved, 0);
    assert_eq!(resp.metrics.total_transit_minutes, 0.0);
    assert_eq!(resp.metrics.hole_recovered_pct, 0.0);

    // Same gain, no threshold, but move friction outweighs it.
    let costly = with_overrides(
        req(Preset::Balanced, units.clone()),
        json!({"min_gain_threshold_pct": 0.0, "lambda_switch": 50.0, "lambda1": 0.0, "lambda2": 0.0}),
    );
    let resp = rebalance(&inst, &costly).unwrap();
    assert!(resp.relocations.is_empty());
    assert_eq!(resp.trigger_reason, "move_cost_exceeds_gain");

    // Out of reposition range.
    let near = with_overrides(req(Preset::Balanced, units), {
        let mut v = free.clone();
        v["min_gain_threshold_pct"] = json!(0.0);
        v["max_reposition_minutes"] = json!(1.5);
        v
    });
    let resp = rebalance(&inst, &near).unwrap();
    assert!(resp.relocations.is_empty());
    assert_eq!(resp.trigger_reason, "no_improving_move");
}

#[test]
fn tiny_caps_block_moves() {
    let mut inst = tiny();
    // Region "a" is full for outsiders and PB 100 is the only attractive target.
    inst.travel_pb_to_pb.push(link(103, 100, 2.0));
    inst.regions[0].max_units = 1;
    let request = with_overrides(
        req(
            Preset::MaxResponse,
            vec![
                avail("RP-1", "StandardPatrol", 101),
                avail("RP-2", "StandardPatrol", 103),
            ],
        ),
        json!({"max_reposition_minutes": 2.5}),
    );
    let resp = rebalance(&inst, &request).unwrap();
    check(&inst, &request, &resp);
    assert!(resp.relocations.is_empty(), "{:?}", resp.relocations);

    inst.regions[0].max_units = 2;
    let resp = rebalance(&inst, &request).unwrap();
    check(&inst, &request, &resp);
    assert_eq!(resp.relocations.len(), 1);
    assert_eq!(resp.relocations[0].unit_id, "RP-2");
    assert_eq!(resp.relocations[0].to_pb_id, 100);
}

#[test]
fn tiny_tactical_pairing() {
    let inst = tiny();
    // A valid pair is never split, and two tacticals may enter together.
    let pair = req(
        Preset::MaxResponse,
        vec![
            avail("TAT-1", "TacticalUnit", 102),
            avail("TAT-2", "TacticalUnit", 102),
        ],
    );
    let resp = rebalance(&inst, &pair).unwrap();
    check(&inst, &pair, &resp);
    assert!(resp.relocations.len() != 1);

    let outside = with_overrides(
        req(
            Preset::MaxResponse,
            vec![
                avail("TAT-1", "TacticalUnit", 103),
                avail("TAT-2", "TacticalUnit", 103),
            ],
        ),
        json!({"lambda_dist": 0.0, "lambda_switch": 0.0}),
    );
    let resp = rebalance(&inst, &outside).unwrap();
    check(&inst, &outside, &resp);
    assert_eq!(resp.relocations.len(), 2);
    assert!(resp.relocations.iter().all(|r| r.to_pb_id == 102));
    // A group move needs budget for the whole group.
    let one = with_overrides(
        outside.clone(),
        json!({"lambda_dist": 0.0, "lambda_switch": 0.0, "k_max": 1}),
    );
    assert!(rebalance(&inst, &one).unwrap().relocations.is_empty());

    // Partner went busy: the orphan is repaired even under a prohibitive
    // threshold (mandatory safety move), here by withdrawing to PB 103.
    let orphan = with_overrides(
        req(
            Preset::StableLowMove,
            vec![
                avail("TAT-1", "TacticalUnit", 102),
                busy("TAT-2", "TacticalUnit", 3, Some(102)),
            ],
        ),
        json!({"min_gain_threshold_pct": 99.0}),
    );
    let resp = rebalance(&inst, &orphan).unwrap();
    check(&inst, &orphan, &resp);
    assert_eq!(resp.relocations.len(), 1);
    assert_eq!(resp.relocations[0].to_pb_id, 103);
    assert_eq!(resp.trigger_reason, "mandatory_safety_move");
    assert!(
        resp.relocations[0]
            .reason
            .starts_with("Mandatory safety move")
    );

    // With a partner in reach, pairing-in or withdrawal both end valid.
    let rescue = req(
        Preset::Balanced,
        vec![
            avail("TAT-1", "TacticalUnit", 102),
            avail("TAT-3", "TacticalUnit", 103),
            busy("TAT-2", "TacticalUnit", 3, Some(102)),
        ],
    );
    let resp = rebalance(&inst, &rescue).unwrap();
    check(&inst, &rescue, &resp);
    assert_eq!(resp.relocations.len(), 1);
    assert_eq!(resp.relocations[0].unit_id, "TAT-3");
    assert_eq!(resp.relocations[0].to_pb_id, 102);
}

#[test]
fn invalid_states_report_error_codes() {
    let inst = tiny();
    let code = |units: Vec<UnitStatus>| {
        rebalance(&inst, &req(Preset::Balanced, units))
            .unwrap_err()
            .code()
    };
    assert_eq!(code(vec![]), "invalid_request");
    assert_eq!(
        code(vec![
            avail("RP-1", "StandardPatrol", 100),
            avail("RP-1", "StandardPatrol", 101)
        ]),
        "invalid_request"
    );
    assert_eq!(code(vec![avail("X", "Helicopter", 100)]), "invalid_request");
    assert_eq!(
        code(vec![avail("X", "StandardPatrol", 999)]),
        "invalid_request"
    );
    assert_eq!(
        code(vec![avail("X", "StandardPatrol", 102)]),
        "doctrine_violation"
    );
    assert_eq!(
        code(vec![busy("X", "StandardPatrol", 999, None)]),
        "invalid_request"
    );
    assert_eq!(
        code(vec![busy("X", "StandardPatrol", 1, Some(999))]),
        "invalid_request"
    );
    let mut no_pb = avail("X", "StandardPatrol", 100);
    no_pb.current_pb_id = None;
    assert_eq!(code(vec![no_pb]), "invalid_request");
    let mut no_cell = busy("X", "StandardPatrol", 1, None);
    no_cell.incident_cell_id = None;
    assert_eq!(code(vec![no_cell]), "invalid_request");

    let bad_override = with_overrides(
        req(Preset::Balanced, vec![avail("X", "StandardPatrol", 100)]),
        json!({"lambda_dist": "high"}),
    );
    assert_eq!(
        rebalance(&inst, &bad_override).unwrap_err().code(),
        "invalid_request"
    );
    let mut bad_schema = req(Preset::Balanced, vec![avail("X", "StandardPatrol", 100)]);
    bad_schema.schema = 2;
    assert_eq!(
        rebalance(&inst, &bad_schema).unwrap_err().code(),
        "invalid_request"
    );
    let mut bad_inst = tiny();
    bad_inst.schema = 2;
    let ok = req(Preset::Balanced, vec![avail("X", "StandardPatrol", 100)]);
    assert_eq!(
        rebalance(&bad_inst, &ok).unwrap_err().code(),
        "invalid_instance"
    );

    // All units busy is a valid, empty answer.
    let resp = rebalance(
        &inst,
        &req(
            Preset::Balanced,
            vec![busy("X", "StandardPatrol", 1, Some(100))],
        ),
    )
    .unwrap();
    assert!(resp.relocations.is_empty());
    assert_eq!(resp.metrics.degraded_coverage_pct, 0.0);
    assert!(resp.metrics.pre_incident_coverage_pct > 0.0);
}

#[test]
fn full_instance_when_present() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/processed/instance.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("data/processed/instance.json absent; skipping");
        return;
    };
    let inst: Instance = serde_json::from_str(&text).unwrap();
    for preset in PRESETS {
        let request = req(preset, small_fleet(&inst, preset, 60, 6));
        let resp = rebalance(&inst, &request).unwrap();
        check(&inst, &request, &resp);
        println!(
            "full {preset:?}: {} moves in {} ms (search {:.2} ms), {} | pre {:.2} degraded {:.2} post {:.2} hole {:.1}%",
            resp.relocations.len(),
            resp.meta.elapsed_ms,
            resp.meta.extra["search_ms"].as_f64().unwrap(),
            resp.trigger_reason,
            resp.metrics.pre_incident_coverage_pct,
            resp.metrics.degraded_coverage_pct,
            resp.metrics.post_rebalance_coverage_pct,
            resp.metrics.hole_recovered_pct
        );
    }
}
