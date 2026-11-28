//! `schemas/rebalance_request.v1.schema.json` and `rebalance_response.v1.schema.json`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::instance::Instance;
use super::preset::{Preset, PresetParams};
use crate::error::SolveError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebalanceRequest {
    pub schema: u32,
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
    pub units: Vec<UnitStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver: Option<RebalanceSolverOpts>,
}

impl RebalanceRequest {
    /// Preset table → `overrides`.
    pub fn resolved_params(&self) -> Result<PresetParams, SolveError> {
        let params = self
            .preset
            .unwrap_or_default()
            .params()
            .with_overrides(self.overrides.as_ref())?;
        params.validate()?;
        Ok(params)
    }
}

/// specs/05 §2 state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UnitState {
    Available,
    BusyOnIncident,
}

/// One fleet unit. `Available` units carry `current_pb_id`; `BusyOnIncident`
/// units carry `incident_cell_id` / `release_eta_min` and optionally the
/// `prior_pb_id` they were pulled from (used for pre-incident coverage).
/// The schema leaves all four optional, so presence is checked by the solver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitStatus {
    pub unit_id: String,
    pub unit_type: String,
    pub state: UnitState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident_cell_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_eta_min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_pb_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_pb_id: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebalanceSolverOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebalanceResponse {
    pub schema: u32,
    pub rebalance_triggered: bool,
    pub trigger_reason: String,
    pub relocations: Vec<Relocation>,
    pub metrics: RebalanceMetrics,
    pub meta: RebalanceMeta,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relocation {
    pub unit_id: String,
    pub unit_type: String,
    pub from_pb_id: u32,
    pub to_pb_id: u32,
    pub transit_minutes: f64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebalanceMetrics {
    pub pre_incident_coverage_pct: f64,
    pub degraded_coverage_pct: f64,
    pub post_rebalance_coverage_pct: f64,
    pub hole_recovered_pct: f64,
    pub units_moved: u32,
    pub total_transit_minutes: f64,
}

/// `additionalProperties: true` in the schema: extra diagnostics go in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RebalanceMeta {
    pub seed: i64,
    pub elapsed_ms: u64,
    /// Resolved window id; `null` on the unscaled baseline.
    #[serde(default)]
    pub time_window: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
