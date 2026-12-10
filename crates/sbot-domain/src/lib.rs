//! SBOT domain layer: identifiers, aggregates, state machines and event types.
//!
//! This crate has no I/O. All persistence, transport and UI layers depend on it.

pub mod entities;
pub mod error;
pub mod events;
pub mod ids;
pub mod memory_events;
pub mod projects;
pub mod risk;
pub mod skills;
pub mod state;
pub mod watches;

pub use entities::*;
pub use error::DomainError;
pub use events::{EVENT_SCHEMA_VERSION, EventEnvelope, EventKind};
pub use ids::*;
pub use memory_events::*;
pub use projects::*;
pub use risk::*;
pub use skills::*;
pub use state::*;
pub use watches::*;

use chrono::{DateTime, Utc};

/// Current UTC timestamp. Centralized so tests can reason about time sources.
pub fn now() -> DateTime<Utc> {
    Utc::now()
}

/// Epoch milliseconds, the canonical SQLite integer timestamp unit.
pub fn epoch_millis(ts: DateTime<Utc>) -> i64 {
    ts.timestamp_millis()
}

/// Reconstruct a UTC timestamp from epoch milliseconds.
pub fn from_epoch_millis(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
}

/// Validate free-form text input that becomes a task title/goal.
pub fn validate_text(field: &str, value: &str, max_len: usize) -> Result<(), DomainError> {
    if value.trim().is_empty() {
        return Err(DomainError::Validation(format!(
            "{field} must not be empty"
        )));
    }
    if value.chars().count() > max_len {
        return Err(DomainError::Validation(format!(
            "{field} exceeds {max_len} characters"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_round_trip_millis() {
        let now = now();
        let millis = epoch_millis(now);
        assert_eq!(epoch_millis(from_epoch_millis(millis)), millis);
    }

    #[test]
    fn text_validation_rejects_empty_and_oversized() {
        assert!(validate_text("title", "  ", 10).is_err());
        assert!(validate_text("title", "hello", 10).is_ok());
        assert!(validate_text("title", "hello world", 5).is_err());
    }
}
