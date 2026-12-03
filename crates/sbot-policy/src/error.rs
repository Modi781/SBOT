//! Policy errors with stable, actionable categories.

use chrono::{DateTime, Utc};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("invalid policy configuration: {0}")]
    Config(String),
    #[error("invalid glob pattern `{pattern}` in rule `{rule}` field `{field}`")]
    InvalidGlob {
        rule: String,
        field: &'static str,
        pattern: String,
    },
    #[error("second confirmation code is invalid")]
    InvalidSecondConfirmation,
    #[error("second confirmation code expired at {0}")]
    SecondConfirmationExpired(DateTime<Utc>),
    #[error("second confirmation code was already used")]
    SecondConfirmationUsed,
    #[error("capability token signature is invalid")]
    InvalidSignature,
    #[error("capability token expired at {expired_at} (now {now})")]
    TokenExpired {
        expired_at: DateTime<Utc>,
        now: DateTime<Utc>,
    },
    #[error("capability token is bound to run `{0}`")]
    RunMismatch(String),
    #[error("capability token is bound to tool `{0}`")]
    ToolMismatch(String),
    #[error("capability token is bound to a different arguments digest")]
    ArgumentsMismatch,
}
