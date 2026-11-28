//! `schemas/plan_request.v1.schema.json` and `plan_response.v1.schema.json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::instance::Instance;
use super::preset::{Preset, PresetParams};
use crate::error::SolveError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub schema: u32,
    /// Resolved by the API layer; core entry points take the resolved `&Instance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<Instance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<Preset>,
    /// `Instance::time_windows[].id`; see `Instance::resolve_time_window`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hour_of_day: Option<u32>,
    /// Free-form expert overrides; see [`PresetParams::with_overrides`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Map<String, Value>>,
    /// Upper bound on total shift fleet (busy + available).
    pub p_max: u32,
    /// Garage counts per unit type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_pool: Option<BTreeMap<String, u32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub busy_units: Vec<BusyUnit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sla: Option<SlaOpts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver: Option<SolverOpts>,
}

impl PlanRequest {
    /// Preset table → `overrides` → explicit `sla` block (highest precedence).
    pub fn resolved_params(&self) -> Result<PresetParams, SolveError> {
        let mut params = self
            .preset
            .unwrap_or_default()
            .params()
            .with_overrides(self.overrides.as_ref())?;
        if let Some(sla) = &self.sla {
            if let Some(v) = sla.min_coverage_pct {
                params.sla_min_coverage_pct = v;
            }
            if let Some(v) = sla.max_mean_response_min {
                params.sla_max_mean_response_min = v;
            }
            if let Some(v) = sla.elbow_min_marginal_gain_pct {
                params.elbow_min_marginal_gain_pct = v;
            }
        }
        params.validate()?;
        Ok(params)
    }
}

/// A unit pre-committed to an incident: zero preventive coverage, immovable,
/// counted against `p_max` and `fleet_pool` (specs/04 §2.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusyUnit {
    pub unit_id: String,
    pub unit_type: String,
    pub incident_cell_id: u32,
    pub release_eta_min: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlaOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_coverage_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mean_response_min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elbow_min_marginal_gain_pct: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolverOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algo: Option<String>,
    /// Schema type is a plain (possibly negative) integer; cast with `as u64` to seed an RNG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanResponse {
    pub schema: u32,
    pub recommended_p: u32,
    /// `"sla_target_met"` or `"diminishing_returns_elbow"` (specs/04 §4.2).
    pub recommendation_basis: String,
    pub elbow_p: u32,
    pub summary_banner: String,
    pub sizing_curve: Vec<SizingPoint>,
    pub recommended_allocation: RecommendedAllocation,
    pub meta: PlanMeta,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizingPoint {
    /// Total shift fleet `P = P_busy + P_avail`.
    pub p: u32,
    pub pct_risk_covered: f64,
    pub marginal_risk_gain_pct: f64,
    pub mean_response_time_min: f64,
    pub worst_region_coverage_pct: f64,
    pub equity_floors_met: bool,
    pub sla_met: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecommendedAllocation {
    pub p: u32,
    pub assignments: Vec<Assignment>,
    pub per_region: Vec<RegionStats>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub unit_id: String,
    pub unit_type: String,
    pub pb_id: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionStats {
    pub region_id: String,
    pub coverage_pct: f64,
    pub floor_pct: f64,
    pub mean_response_min: f64,
    pub floor_met: bool,
}

/// `additionalProperties: true` in the schema: extra diagnostics go in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanMeta {
    pub algo: String,
    pub seed: i64,
    pub elapsed_ms: u64,
    /// Resolved window id; `null` on the unscaled baseline.
    #[serde(default)]
    pub time_window: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
