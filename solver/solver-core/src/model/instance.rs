//! `schemas/instance.v1.schema.json`.

use serde::{Deserialize, Serialize};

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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TravelPbToPb {
    pub from_pb_id: u32,
    pub to_pb_id: u32,
    pub car_minutes: f64,
    pub moto_minutes: f64,
}
