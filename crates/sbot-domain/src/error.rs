//! Domain errors with stable, user-actionable categories.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DomainError {
    #[error("invalid {kind} id: {value}")]
    InvalidId { kind: &'static str, value: String },
    #[error("invalid state transition: {from} -> {to}")]
    InvalidTransition { from: String, to: String },
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("{kind} not found: {id}")]
    NotFound { kind: &'static str, id: String },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("policy denied: {0}")]
    PolicyDenied(String),
    #[error("serialization error: {0}")]
    Serialization(String),
}

impl DomainError {
    pub fn code(&self) -> u32 {
        match self {
            Self::InvalidId { .. } | Self::Validation(_) | Self::Serialization(_) => 40001,
            Self::NotFound { .. } => 40401,
            Self::Conflict(_) => 40901,
            Self::InvalidTransition { .. } => 40902,
            Self::PolicyDenied(_) => 40301,
        }
    }
}
