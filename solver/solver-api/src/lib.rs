//! HTTP API (axum) and CLI over `solver-core`. No optimisation logic lives here:
//! this crate only parses requests, resolves instances and maps errors.

pub mod cli;
pub mod error;
pub mod server;
pub mod store;
