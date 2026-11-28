//! Structured solver errors. `code()` is the stable machine string the API
//! layer puts in the `{error:{code, message}}` envelope.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SolveError {
    /// Malformed or semantically invalid request (bad override, unknown unit type, ...).
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// Instance artefact violates the schema contract or referential integrity.
    #[error("invalid instance: {0}")]
    InvalidInstance(String),
    /// `len(busy_units) > p_max` or a non-positive deployable budget.
    #[error("invalid fleet budget: {0}")]
    InvalidFleetBudget(String),
    /// Per-type busy/requested units exceed `fleet_pool`.
    #[error("fleet pool exceeded: {0}")]
    FleetPoolExceeded(String),
    /// A supplied placement breaks doctrine (eligibility, caps, tactical pairing).
    #[error("doctrine violation: {0}")]
    DoctrineViolation(String),
    /// No doctrinally feasible allocation exists for the request.
    #[error("infeasible: {0}")]
    Infeasible(String),
    /// Unknown window id, unmatched hour, or window parameters against an
    /// instance without a `time_windows` catalog.
    #[error("invalid time window: {0}")]
    InvalidTimeWindow(String),
    /// `hour_of_day` lies outside the explicitly requested `time_window`.
    #[error("conflicting time window: {0}")]
    ConflictingTimeWindow(String),
    #[error("not implemented: {0}")]
    NotImplemented(String),
}

impl SolveError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::InvalidInstance(_) => "invalid_instance",
            Self::InvalidFleetBudget(_) => "invalid_fleet_budget",
            Self::FleetPoolExceeded(_) => "fleet_pool_exceeded",
            Self::DoctrineViolation(_) => "doctrine_violation",
            Self::Infeasible(_) => "infeasible",
            Self::InvalidTimeWindow(_) => "invalid_time_window",
            Self::ConflictingTimeWindow(_) => "conflicting_time_window",
            Self::NotImplemented(_) => "not_implemented",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::InvalidRequest(m)
            | Self::InvalidInstance(m)
            | Self::InvalidFleetBudget(m)
            | Self::FleetPoolExceeded(m)
            | Self::DoctrineViolation(m)
            | Self::Infeasible(m)
            | Self::InvalidTimeWindow(m)
            | Self::ConflictingTimeWindow(m)
            | Self::NotImplemented(m) => m,
        }
    }
}
