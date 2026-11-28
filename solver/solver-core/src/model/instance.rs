//! `schemas/instance.v1.schema.json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::SolveError;

/// Severity order `RegularUrban < RestrictedRoad < HighArmedRisk` (specs/03 §1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ZoneTier {
    RegularUrban,
    RestrictedRoad,
    HighArmedRisk,
}

impl ZoneTier {
    pub const COUNT: usize = 3;

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub schema: u32,
    pub metadata: Metadata,
    /// Shift catalog (specs/02 §1.4); absent on legacy single-shift instances.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_windows: Option<Vec<TimeWindow>>,
    pub unit_catalog: Vec<UnitSpec>,
    pub regions: Vec<Region>,
    pub microzones: Vec<Microzone>,
    pub base_points: Vec<BasePoint>,
    pub travel_pb_to_cell: Vec<TravelPbToCell>,
    pub travel_pb_to_pb: Vec<TravelPbToPb>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub instance_id: String,
    pub region_name: String,
    pub data_source: String,
    pub synthetic_fallback_used: bool,
    pub demand_epsilon_base: f64,
    /// Window used when a request names neither `time_window` nor `hour_of_day`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_time_window: Option<String>,
    /// Total fleet size at which the catalog's `tau_sla_min` / `t_cutoff_min`
    /// apply (see `crate::reach`); absent = reach never scales.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_fleet_size: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitSpec {
    /// Open string; the MVP catalog uses StandardPatrol / MotoPatrol / TacticalUnit.
    pub unit_type: String,
    pub unit_cost: f64,
    pub p_max: f64,
    pub tau_sla_min: f64,
    pub kappa: f64,
    pub t_cutoff_min: f64,
    pub allowed_zone_tiers: Vec<ZoneTier>,
    /// Required-but-nullable in the schema, so always serialised.
    pub high_risk_min_paired: Option<u32>,
    /// Vehicles of this type the operator owns; absent on legacy instances.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_units: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub region_id: String,
    pub name: String,
    pub coverage_floor: f64,
    pub max_response_min: f64,
    pub max_units: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pop_density: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pop_age_index: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Microzone {
    pub cell_id: u32,
    pub h3_index: String,
    pub lat: f64,
    pub lon: f64,
    pub region_id: String,
    pub zone_tier: ZoneTier,
    pub weighted_crimes: f64,
    pub pop_density_norm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pop_age_norm: Option<f64>,
    pub circulation_poi_norm: f64,
    pub vulnerability_norm: f64,
    /// Per-window overrides keyed by `TimeWindow::id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_time_window: Option<BTreeMap<String, MicrozoneWindowOverride>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BasePoint {
    pub pb_id: u32,
    pub external_id: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub region_id: String,
    pub zone_tier: ZoneTier,
    pub is_perimeter_access: bool,
    pub allowed_unit_types: Vec<String>,
    pub min_paired_units: u32,
    pub max_units: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TravelPbToCell {
    pub pb_id: u32,
    pub cell_id: u32,
    pub car_minutes: f64,
    pub moto_minutes: f64,
    pub perimeter_factor: f64,
    /// Per-window edge congestion multiplier keyed by `TimeWindow::id`; replaces
    /// the window's citywide car multiplier on this pair (specs/02 §2.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub congestion_by_window: Option<BTreeMap<String, f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TravelPbToPb {
    pub from_pb_id: u32,
    pub to_pb_id: u32,
    pub car_minutes: f64,
    pub moto_minutes: f64,
    /// Per-window edge congestion multiplier keyed by `TimeWindow::id`; replaces
    /// the window's citywide car multiplier on this pair (specs/02 §2.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub congestion_by_window: Option<BTreeMap<String, f64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayType {
    All,
    Weekday,
    Weekend,
}

/// Operational shift: active for local hours `[start_hour, end_hour)`, wrapping
/// across midnight when `start_hour > end_hour`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeWindow {
    pub id: String,
    pub label: String,
    pub start_hour: u32,
    pub end_hour: u32,
    pub day_type: DayType,
    /// Scales `car_minutes` (every unit type except MotoPatrol).
    pub car_travel_multiplier: f64,
    /// Scales `moto_minutes` (MotoPatrol).
    pub moto_travel_multiplier: f64,
}

impl TimeWindow {
    pub fn contains_hour(&self, hour: u32) -> bool {
        if self.start_hour <= self.end_hour {
            self.start_hour <= hour && hour < self.end_hour
        } else {
            hour >= self.start_hour || hour < self.end_hour
        }
    }
}

/// Every field falls back to the microzone's base value when absent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicrozoneWindowOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weighted_crimes: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circulation_poi_norm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_tier: Option<ZoneTier>,
}

impl Instance {
    /// Resolves the active shift (specs/06 §1.1): explicit `time_window` id →
    /// first catalog entry containing `hour_of_day` →
    /// `metadata.default_time_window` → `None` (unscaled baseline).
    pub fn resolve_time_window(
        &self,
        time_window: Option<&str>,
        hour_of_day: Option<u32>,
    ) -> Result<Option<&TimeWindow>, SolveError> {
        let bad = SolveError::InvalidTimeWindow;
        let catalog = self.time_windows.as_deref().unwrap_or(&[]);
        if let Some(h) = hour_of_day
            && h > 23
        {
            return Err(bad(format!("hour_of_day must be in 0..=23, got {h}")));
        }
        if catalog.is_empty() {
            if let Some(id) = time_window {
                return Err(bad(format!(
                    "time_window '{id}' requested but instance '{}' has no time_windows catalog",
                    self.metadata.instance_id
                )));
            }
            if let Some(h) = hour_of_day {
                return Err(bad(format!(
                    "hour_of_day {h} requested but instance '{}' has no time_windows catalog",
                    self.metadata.instance_id
                )));
            }
        }
        let known = || {
            catalog
                .iter()
                .map(|w| w.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if let Some(id) = time_window {
            let w = catalog
                .iter()
                .find(|w| w.id == id)
                .ok_or_else(|| bad(format!("unknown time_window '{id}' (known: {})", known())))?;
            if let Some(h) = hour_of_day
                && !w.contains_hour(h)
            {
                return Err(SolveError::ConflictingTimeWindow(format!(
                    "hour_of_day {h} falls outside time_window '{id}' ([{}, {}))",
                    w.start_hour, w.end_hour
                )));
            }
            return Ok(Some(w));
        }
        if let Some(h) = hour_of_day {
            return catalog
                .iter()
                .find(|w| w.contains_hour(h))
                .map(Some)
                .ok_or_else(|| {
                    bad(format!(
                        "hour_of_day {h} matches no time window (known: {})",
                        known()
                    ))
                });
        }
        match self.metadata.default_time_window.as_deref() {
            None => Ok(None),
            Some(id) => catalog
                .iter()
                .find(|w| w.id == id)
                .map(Some)
                .ok_or_else(|| {
                    SolveError::InvalidInstance(format!(
                        "metadata.default_time_window '{id}' is not in time_windows"
                    ))
                }),
        }
    }
}
