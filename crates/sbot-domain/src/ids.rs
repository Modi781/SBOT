//! ULID-backed identifier newtypes.
//!
//! Identifiers are prefixed on the wire (`task_01H...`) while the storage layer
//! stores the same textual representation. Parsing accepts both the prefixed
//! form and a bare ULID so imported data and manual input remain ergonomic.

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ulid::Ulid;

macro_rules! id_type {
    ($name:ident, $prefix:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Ulid);

        impl $name {
            pub fn new() -> Self {
                Self(Ulid::new())
            }

            pub fn as_ulid(&self) -> Ulid {
                self.0
            }

            pub fn into_inner(self) -> Ulid {
                self.0
            }

            pub fn prefix() -> &'static str {
                $prefix
            }

            pub fn as_str(&self) -> String {
                format!("{}{}", $prefix, self.0)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}{}", $prefix, self.0)
            }
        }

        impl FromStr for $name {
            type Err = crate::DomainError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                let raw = value.strip_prefix($prefix).unwrap_or(value);
                Ulid::from_string(raw)
                    .map(Self)
                    .map_err(|_| crate::DomainError::InvalidId {
                        kind: stringify!($name),
                        value: value.to_owned(),
                    })
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                value.parse().map_err(D::Error::custom)
            }
        }

        impl From<Ulid> for $name {
            fn from(value: Ulid) -> Self {
                Self(value)
            }
        }
    };
}

id_type!(WorkspaceId, "ws_");
id_type!(BotId, "bot_");
id_type!(BotMessageId, "bmsg_");
id_type!(BotBindingId, "bbind_");
id_type!(ChannelId, "ch_");
id_type!(ThreadId, "th_");
id_type!(TriggerId, "tr_");
id_type!(TaskId, "task_");
id_type!(RunId, "run_");
id_type!(ApprovalId, "apr_");
id_type!(ArtifactId, "art_");
id_type!(DeviceId, "dev_");
id_type!(DeviceCertificateId, "dvc_");
id_type!(MemoryId, "mem_");
id_type!(EntityId, "ent_");
id_type!(MemoryEventId, "mev_");
id_type!(ProjectId, "prj_");
id_type!(SkillId, "skl_");
id_type!(NotificationId, "ntf_");
id_type!(ReceiptId, "rcp_");
id_type!(ContextPackId, "ctx_");
id_type!(DelegationId, "dlg_");
id_type!(OutboxId, "out_");
id_type!(EmailDraftId, "emd_");
id_type!(FeedbackId, "fb_");
id_type!(SubscriptionId, "sub_");
id_type!(SessionId, "ses_");
id_type!(WatchId, "wh_");
id_type!(WatchHitId, "whh_");
id_type!(EventId, "");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_prefixed_and_bare_forms() {
        let id = TaskId::new();
        let prefixed = id.to_string();
        assert!(prefixed.starts_with("task_"));
        assert_eq!(prefixed.parse::<TaskId>().unwrap(), id);
        assert_eq!(id.as_ulid().to_string().parse::<TaskId>().unwrap(), id);
    }

    #[test]
    fn rejects_invalid_ids() {
        assert!("task_not-a-ulid".parse::<TaskId>().is_err());
    }

    #[test]
    fn serde_uses_prefixed_wire_format() {
        let id = WorkspaceId::new();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{}\"", id));
        assert_eq!(serde_json::from_str::<WorkspaceId>(&json).unwrap(), id);
    }
}
