//! Fleet-dependent reach: with fewer vehicles each one patrols a wider area.
//!
//! `s = clamp(sqrt(reference_fleet_size / fleet), reach_scale_min, reach_scale_max)`
//! stretches the time axis of the coverage kernel (`tau' = tau * s`,
//! `t_cutoff' = t_cutoff * s`, `kappa' = kappa / s`), keeping `p_max`. Without
//! a reference fleet size `s = 1` exactly.

use serde_json::{Map, Value, json};

use crate::error::SolveError;
use crate::model::{Instance, PresetParams};
use crate::problem::Problem;

/// Override key replacing `metadata.reference_fleet_size`.
pub const REFERENCE_FLEET_KEY: &str = "reference_fleet_size";

/// Reference fleet size: the `reference_fleet_size` override if present, else
/// the instance metadata value.
pub fn reference_fleet_size(
    instance: &Instance,
    overrides: Option<&Map<String, Value>>,
) -> Result<Option<u32>, SolveError> {
    match overrides.and_then(|o| o.get(REFERENCE_FLEET_KEY)) {
        None => Ok(instance.metadata.reference_fleet_size),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n >= 1)
            .map(Some)
            .ok_or_else(|| {
                SolveError::InvalidRequest(format!(
                    "override '{REFERENCE_FLEET_KEY}' must be an integer >= 1, got {v}"
                ))
            }),
    }
}

/// Reach scale for a total fleet of `fleet` units (treated as at least 1).
pub fn reach_scale(reference: Option<u32>, fleet: u32, params: &PresetParams) -> f64 {
    match reference {
        Some(reference) if reference >= 1 => (f64::from(reference) / f64::from(fleet.max(1)))
            .sqrt()
            .clamp(params.reach_scale_min, params.reach_scale_max),
        _ => 1.0,
    }
}

/// Diagnostics shared by the plan and rebalance `meta`.
pub fn insert_meta(
    extra: &mut Map<String, Value>,
    problem: &Problem,
    reference: Option<u32>,
    fleet: u32,
) {
    extra.insert("reach_scale".into(), json!(problem.reach_scale));
    extra.insert("reference_fleet_size".into(), json!(reference));
    extra.insert("fleet_size_for_reach".into(), json!(fleet));
    extra.insert("workload_beta".into(), json!(problem.params.workload_beta));
    let mut reach = Map::new();
    for u in &problem.unit_types {
        reach.insert(
            u.name.clone(),
            json!({"tau_sla_min": u.tau_sla_min, "t_cutoff_min": u.t_cutoff_min}),
        );
    }
    extra.insert("effective_reach".into(), Value::Object(reach));
}

/// Banner sentence for a non-unit scale; `None` when `s == 1`.
pub fn banner_note(scale: f64, reference: Option<u32>, fleet: u32) -> Option<String> {
    let reference = reference?;
    if scale > 1.0 {
        Some(format!(
            "Reach per vehicle widened {scale:.1}x because the fleet ({fleet}) is smaller than the reference fleet ({reference})."
        ))
    } else if scale < 1.0 {
        Some(format!(
            "Reach per vehicle narrowed to {scale:.1}x because the fleet ({fleet}) is larger than the reference fleet ({reference})."
        ))
    } else {
        None
    }
}
