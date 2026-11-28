//! Named operational presets (specs/06 §4) and their numeric parameter table.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::SolveError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    StableLowMove,
    #[default]
    Balanced,
    MaxResponse,
}

/// Every tunable of the model. Field names double as the keys accepted in the
/// request `overrides` object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetParams {
    /// Demographic (population density + age) demand weight.
    pub w1: f64,
    /// Circulation / POI demand weight.
    pub w2: f64,
    /// Social vulnerability demand weight.
    pub w3: f64,
    /// Demographic blend: `Demog = alpha_dens * pop_density_norm + alpha_age * pop_age`.
    pub alpha_dens: f64,
    pub alpha_age: f64,
    /// Worst-region maximin weight (scaled by total demand in `F_static`).
    pub lambda1: f64,
    /// Regional floor-deficit penalty weight (scaled by `D_r`).
    pub lambda2: f64,
    pub sla_min_coverage_pct: f64,
    pub sla_max_mean_response_min: f64,
    /// Elbow cutoff, percentage points of risk covered per additional unit.
    pub elbow_min_marginal_gain_pct: f64,
    /// Per-minute transit penalty (scaled by mean per-unit demand share).
    pub lambda_dist: f64,
    /// Fixed per-moved-unit penalty (scaled by mean per-unit demand share).
    pub lambda_switch: f64,
    /// `K_max`: relocations allowed per rebalance event.
    pub max_relocations: u32,
    /// `T_reposition_max` in minutes.
    pub max_reposition_minutes: f64,
    /// `tau_gain`: minimum citywide risk recovered (pct points) to trigger moves.
    pub min_gain_threshold_pct: f64,
    /// Demand-driven workload `beta >= 0`: single-unit coverage of cell `i` is
    /// multiplied by `min(1, (1 + beta) / (1 + beta * D_i / mean_D))`; 0 disables it.
    #[serde(default = "default_workload_beta")]
    pub workload_beta: f64,
    /// Clamp of the fleet-dependent reach scale `sqrt(reference_fleet / fleet)`.
    #[serde(default = "default_reach_scale_min")]
    pub reach_scale_min: f64,
    #[serde(default = "default_reach_scale_max")]
    pub reach_scale_max: f64,
}

pub const DEFAULT_ALPHA_DENS: f64 = 0.65;
pub const DEFAULT_ALPHA_AGE: f64 = 0.35;
pub const DEFAULT_WORKLOAD_BETA: f64 = 0.5;
pub const DEFAULT_REACH_SCALE_MIN: f64 = 0.5;
pub const DEFAULT_REACH_SCALE_MAX: f64 = 2.0;

fn default_workload_beta() -> f64 {
    DEFAULT_WORKLOAD_BETA
}

fn default_reach_scale_min() -> f64 {
    DEFAULT_REACH_SCALE_MIN
}

fn default_reach_scale_max() -> f64 {
    DEFAULT_REACH_SCALE_MAX
}

impl Preset {
    pub const ALL: [Preset; 3] = [Preset::StableLowMove, Preset::Balanced, Preset::MaxResponse];

    pub fn as_str(self) -> &'static str {
        match self {
            Preset::StableLowMove => "stable_low_move",
            Preset::Balanced => "balanced",
            Preset::MaxResponse => "max_response",
        }
    }

    pub fn params(self) -> PresetParams {
        let (w, lambda, sla, hysteresis, k_max, t_repo, tau_gain) = match self {
            Preset::StableLowMove => (
                (0.40, 0.30, 0.30),
                (0.35, 2.00),
                (80.0, 6.0, 1.0),
                (0.12, 0.60),
                1,
                5.0,
                1.5,
            ),
            Preset::Balanced => (
                (0.35, 0.35, 0.30),
                (0.25, 1.50),
                (85.0, 5.0, 0.8),
                (0.06, 0.30),
                2,
                8.0,
                0.7,
            ),
            Preset::MaxResponse => (
                (0.25, 0.45, 0.30),
                (0.15, 1.00),
                (90.0, 4.2, 0.5),
                (0.025, 0.12),
                4,
                12.0,
                0.25,
            ),
        };
        PresetParams {
            w1: w.0,
            w2: w.1,
            w3: w.2,
            alpha_dens: DEFAULT_ALPHA_DENS,
            alpha_age: DEFAULT_ALPHA_AGE,
            lambda1: lambda.0,
            lambda2: lambda.1,
            sla_min_coverage_pct: sla.0,
            sla_max_mean_response_min: sla.1,
            elbow_min_marginal_gain_pct: sla.2,
            lambda_dist: hysteresis.0,
            lambda_switch: hysteresis.1,
            max_relocations: k_max,
            max_reposition_minutes: t_repo,
            min_gain_threshold_pct: tau_gain,
            workload_beta: DEFAULT_WORKLOAD_BETA,
            reach_scale_min: DEFAULT_REACH_SCALE_MIN,
            reach_scale_max: DEFAULT_REACH_SCALE_MAX,
        }
    }
}

impl Default for PresetParams {
    fn default() -> Self {
        Preset::default().params()
    }
}

impl PresetParams {
    /// Applies the request `overrides` object. Recognised keys are the field
    /// names of this struct plus the spec-symbol aliases `k_max`,
    /// `t_reposition_max`, `tau_gain`, `elbow_epsilon`. A recognised key with a
    /// non-numeric value is an `invalid_request`; unrecognised keys are left
    /// alone because the schema allows arbitrary extra properties (solvers may
    /// read their own knobs from the same object).
    pub fn with_overrides(
        mut self,
        overrides: Option<&Map<String, Value>>,
    ) -> Result<Self, SolveError> {
        let Some(overrides) = overrides else {
            return Ok(self);
        };
        for (key, value) in overrides {
            let slot: &mut f64 = match key.as_str() {
                "w1" => &mut self.w1,
                "w2" => &mut self.w2,
                "w3" => &mut self.w3,
                "alpha_dens" => &mut self.alpha_dens,
                "alpha_age" => &mut self.alpha_age,
                "lambda1" => &mut self.lambda1,
                "lambda2" => &mut self.lambda2,
                "sla_min_coverage_pct" => &mut self.sla_min_coverage_pct,
                "sla_max_mean_response_min" => &mut self.sla_max_mean_response_min,
                "elbow_min_marginal_gain_pct" | "elbow_epsilon" => {
                    &mut self.elbow_min_marginal_gain_pct
                }
                "lambda_dist" => &mut self.lambda_dist,
                "lambda_switch" => &mut self.lambda_switch,
                "max_reposition_minutes" | "t_reposition_max" => &mut self.max_reposition_minutes,
                "min_gain_threshold_pct" | "tau_gain" => &mut self.min_gain_threshold_pct,
                "workload_beta" => &mut self.workload_beta,
                "reach_scale_min" => &mut self.reach_scale_min,
                "reach_scale_max" => &mut self.reach_scale_max,
                "max_relocations" | "k_max" => {
                    self.max_relocations = value
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(|| {
                            SolveError::InvalidRequest(format!(
                                "override '{key}' must be a non-negative integer, got {value}"
                            ))
                        })?;
                    continue;
                }
                _ => continue,
            };
            *slot = value.as_f64().ok_or_else(|| {
                SolveError::InvalidRequest(format!(
                    "override '{key}' must be a number, got {value}"
                ))
            })?;
        }
        Ok(self)
    }

    /// All parameters finite and non-negative; percentages within `[0, 100]`.
    pub fn validate(&self) -> Result<(), SolveError> {
        let fields = [
            ("w1", self.w1),
            ("w2", self.w2),
            ("w3", self.w3),
            ("alpha_dens", self.alpha_dens),
            ("alpha_age", self.alpha_age),
            ("lambda1", self.lambda1),
            ("lambda2", self.lambda2),
            ("sla_min_coverage_pct", self.sla_min_coverage_pct),
            ("sla_max_mean_response_min", self.sla_max_mean_response_min),
            (
                "elbow_min_marginal_gain_pct",
                self.elbow_min_marginal_gain_pct,
            ),
            ("lambda_dist", self.lambda_dist),
            ("lambda_switch", self.lambda_switch),
            ("max_reposition_minutes", self.max_reposition_minutes),
            ("min_gain_threshold_pct", self.min_gain_threshold_pct),
            ("workload_beta", self.workload_beta),
            ("reach_scale_min", self.reach_scale_min),
            ("reach_scale_max", self.reach_scale_max),
        ];
        for (name, v) in fields {
            if !v.is_finite() || v < 0.0 {
                return Err(SolveError::InvalidRequest(format!(
                    "parameter '{name}' must be finite and >= 0, got {v}"
                )));
            }
        }
        if self.sla_min_coverage_pct > 100.0 {
            return Err(SolveError::InvalidRequest(format!(
                "parameter 'sla_min_coverage_pct' must be <= 100, got {}",
                self.sla_min_coverage_pct
            )));
        }
        if self.reach_scale_min <= 0.0 || self.reach_scale_min > self.reach_scale_max {
            return Err(SolveError::InvalidRequest(format!(
                "parameters need 0 < reach_scale_min <= reach_scale_max, got [{}, {}]",
                self.reach_scale_min, self.reach_scale_max
            )));
        }
        Ok(())
    }
}
