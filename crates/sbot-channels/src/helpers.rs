//! Validation, self-message filtering and read-position helpers.

use chrono::{DateTime, Utc};

use crate::types::{ChannelError, SourceEvent};

/// Maximum accepted message length, in Unicode scalar values.
pub const MAX_TEXT_CHARS: usize = 100_000;

fn validate_non_empty(field: &str, value: &str) -> Result<(), ChannelError> {
    if value.trim().is_empty() {
        return Err(ChannelError::Validation(format!(
            "{field} must not be empty"
        )));
    }
    Ok(())
}

/// Reject whitespace-only or oversized text.
pub fn validate_text(field: &str, value: &str) -> Result<(), ChannelError> {
    validate_non_empty(field, value)?;
    if value.chars().count() > MAX_TEXT_CHARS {
        return Err(ChannelError::Validation(format!(
            "{field} exceeds {MAX_TEXT_CHARS} characters"
        )));
    }
    Ok(())
}

/// Reject empty thread identifiers.
pub fn validate_thread_id(field: &str, value: &str) -> Result<(), ChannelError> {
    validate_non_empty(field, value)
}

/// Validate an inbound event.
///
/// Empty text is accepted only when the event carries attachments, matching
/// attachment-only IM messages. Text length is always bounded.
pub fn validate_source_event(event: &SourceEvent) -> Result<(), ChannelError> {
    validate_non_empty("external_id", &event.external_id)?;
    validate_non_empty("thread_external_id", &event.thread_external_id)?;
    if event.text.trim().is_empty() && event.attachments.is_empty() {
        return Err(ChannelError::Validation(
            "text must not be empty when no attachments are present".to_owned(),
        ));
    }
    if event.text.chars().count() > MAX_TEXT_CHARS {
        return Err(ChannelError::Validation(format!(
            "text exceeds {MAX_TEXT_CHARS} characters"
        )));
    }
    Ok(())
}

/// Whether `actor` is the bot's own identity.
///
/// Matching is exact after trimming surrounding whitespace. Adapters that
/// expose a separate sender-type field (for example Feishu `sender_type`)
/// should check that in addition to this helper.
pub fn is_self_message<S: AsRef<str>>(actor: Option<&str>, self_ids: &[S]) -> bool {
    let Some(actor) = actor.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    self_ids
        .iter()
        .any(|candidate| candidate.as_ref().trim() == actor)
}

/// A persisted cursor describing the last consumed event.
///
/// Channels store this as `read_position` so polling adapters (IMAP, timers)
/// can skip already processed events without a full dedup table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPosition {
    pub external_id: String,
    pub received_at: DateTime<Utc>,
}

impl ReadPosition {
    /// Cursor for the event that was just consumed.
    pub fn capture(event: &SourceEvent) -> Self {
        Self {
            external_id: event.external_id.clone(),
            received_at: event.received_at,
        }
    }

    /// Whether `event` is at or before this cursor.
    pub fn is_consumed(&self, event: &SourceEvent) -> bool {
        event.received_at < self.received_at
            || (event.received_at == self.received_at
                && event.external_id.as_str() <= self.external_id.as_str())
    }

    /// Advance the cursor when `event` is newer. Returns `true` when moved.
    pub fn advance(&mut self, event: &SourceEvent) -> bool {
        if self.is_consumed(event) {
            return false;
        }
        self.external_id.clone_from(&event.external_id);
        self.received_at = event.received_at;
        true
    }

    /// Wire form persisted in `channels.read_position`: `<unix millis>|<id>`.
    pub fn to_wire(&self) -> String {
        format!(
            "{}|{}",
            self.received_at.timestamp_millis(),
            self.external_id
        )
    }

    /// Parse [`ReadPosition::to_wire`].
    pub fn from_wire(value: &str) -> Result<Self, ChannelError> {
        let (millis, external_id) = value.split_once('|').ok_or_else(|| {
            ChannelError::Validation("read position must be `<millis>|<external_id>`".to_owned())
        })?;
        let millis = millis.parse::<i64>().map_err(|_| {
            ChannelError::Validation("read position has an invalid timestamp".to_owned())
        })?;
        let received_at = DateTime::from_timestamp_millis(millis).ok_or_else(|| {
            ChannelError::Validation("read position timestamp is out of range".to_owned())
        })?;
        if external_id.trim().is_empty() {
            return Err(ChannelError::Validation(
                "read position external id must not be empty".to_owned(),
            ));
        }
        Ok(Self {
            external_id: external_id.to_owned(),
            received_at,
        })
    }
}

/// Cursor helper: capture the read position after consuming `event`.
pub fn read_position(event: &SourceEvent) -> ReadPosition {
    ReadPosition::capture(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_validation_rejects_blank_and_oversized() {
        assert!(validate_text("text", " \n\t ").is_err());
        assert!(validate_text("text", "hello").is_ok());
        assert!(validate_text("text", &"x".repeat(MAX_TEXT_CHARS)).is_ok());
        assert!(validate_text("text", &"x".repeat(MAX_TEXT_CHARS + 1)).is_err());
    }

    #[test]
    fn source_event_allows_attachment_only_and_requires_ids() {
        let mut event = SourceEvent::new("m1", "t1", "hello");
        assert!(event.validate().is_ok());
        event.text = "   ".to_owned();
        assert!(event.validate().is_err());
        event.attachments.push(sbot_domain::Attachment {
            name: "a.png".to_owned(),
            uri: "file:///a.png".to_owned(),
            mime: Some("image/png".to_owned()),
        });
        assert!(event.validate().is_ok());
        event.external_id = " ".to_owned();
        assert!(event.validate().is_err());
    }

    #[test]
    fn self_message_matching_trims_and_ignores_empty() {
        let ids = ["ou_bot".to_owned(), "bot@example.com".to_owned()];
        assert!(is_self_message(Some(" ou_bot "), &ids));
        assert!(is_self_message(Some("bot@example.com"), &ids));
        assert!(!is_self_message(Some("ou_user"), &ids));
        assert!(!is_self_message(None, &ids));
        assert!(!is_self_message(Some(""), &ids));
    }

    #[test]
    fn read_position_round_trips_and_orders_events() {
        let mut event = SourceEvent::new("m1", "t1", "first");
        event.received_at = DateTime::from_timestamp_millis(1_000).unwrap();
        let mut position = read_position(&event);
        assert_eq!(position, ReadPosition::capture(&event));
        assert_eq!(
            ReadPosition::from_wire(&position.to_wire()).unwrap(),
            position
        );
        assert!(position.is_consumed(&event));

        let mut newer = SourceEvent::new("m2", "t1", "second");
        newer.received_at = DateTime::from_timestamp_millis(2_000).unwrap();
        assert!(position.advance(&newer));
        assert_eq!(position.external_id, "m2");
        assert!(!position.advance(&event));
    }
}
