//! Serde mirrors of the versioned JSON contract in `schemas/*.v1.schema.json`.
//! The schemas are authoritative; these types must round-trip them exactly.

pub mod instance;
pub mod plan;
pub mod preset;
pub mod rebalance;

pub use instance::{
    BasePoint, DayType, Instance, Metadata, Microzone, MicrozoneWindowOverride, Region, TimeWindow,
    TravelPbToCell, TravelPbToPb, UnitSpec, ZoneTier,
};
pub use plan::{
    Assignment, BusyUnit, PlanMeta, PlanRequest, PlanResponse, RecommendedAllocation, RegionStats,
    SizingPoint, SlaOpts, SolverOpts,
};
pub use preset::{Preset, PresetParams};
pub use rebalance::{
    RebalanceMeta, RebalanceMetrics, RebalanceRequest, RebalanceResponse, RebalanceSolverOpts,
    Relocation, UnitState, UnitStatus,
};

/// Value of the required `"schema"` field in every payload.
pub const SCHEMA_VERSION: u32 = 1;
