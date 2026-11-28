//! solver-core: pure model + metaheuristic solvers for the equity-extended
//! Maximal Covering Location Problem (see ARCHITECTURE.md).
//!
//! No I/O, no networking, no globals. All randomness flows through an
//! explicitly seeded RNG passed by the caller.

pub mod error;
pub mod eval;
pub mod model;
pub mod plan;
pub mod problem;
pub mod reach;
pub mod rebalance;
pub mod solvers;

pub use error::SolveError;
pub use model::{
    Instance, PlanRequest, PlanResponse, Preset, PresetParams, RebalanceRequest, RebalanceResponse,
};
pub use plan::plan;
pub use problem::{CoverageEdge, PbLink, Problem, T_PEN, UnitTypeInfo};
pub use rebalance::rebalance;
