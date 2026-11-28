//! solver-core: pure model + metaheuristic solvers for the equity-extended
//! Maximal Covering Location Problem (see ARCHITECTURE.md).
//!
//! No I/O, no networking, no globals. All randomness flows through an
//! explicitly seeded RNG passed by the caller.

pub mod eval;
pub mod model;
pub mod solvers;
