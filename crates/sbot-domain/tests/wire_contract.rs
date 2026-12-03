//! Wire-contract tests for entity enums and domain errors.
//!
//! Values in these enums are persisted in SQLite and sent over JSON-RPC. Each
//! one exposes `as_str`/`from_wire` as the canonical string form; these tests
//! pin the full mapping so a new variant cannot silently change stored data or
//! the protocol.

use std::fmt::Debug;

use sbot_domain::{
    ApprovalState, AutonomyLevel, ChannelKind, ContextPackState, ContextSourceKind,
    DelegationScope, DelegationState, DomainError, EventKind, FeedbackKind, FeedbackState,
    MemberRole, MemberStatus, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier,
    NotificationCategory, Priority, RiskLevel, TaskId, TriggerDisposition,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

fn assert_serde_round_trip<T>(value: &T)
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let encoded = serde_json::to_value(value).expect("serialize");
    let decoded: T = serde_json::from_value(encoded.clone()).expect("deserialize");
    assert_eq!(&decoded, value);
}

macro_rules! assert_wire_enum {
    ($values:expr, $from_wire:expr) => {
        for (name, value) in $values {
            assert_eq!(value.as_str(), name);
            assert_eq!($from_wire(name).as_ref(), Some(&value));
            assert_eq!(serde_json::to_value(&value).unwrap(), json!(name));
            assert_serde_round_trip(&value);
        }
        assert_eq!($from_wire("__unknown__"), None);
    };
}

#[test]
fn channel_kind_as_str_and_serde_are_self_consistent() {
    // `ChannelKind` is not `Copy`, so it is checked separately. The persisted
    // and JSON wire form must match `as_str`/`from_wire` exactly; `GitHub`
    // carries a variant-level rename so it does not serialize as `git_hub`.
    for (name, value) in [
        ("cli", ChannelKind::Cli),
        ("feishu", ChannelKind::Feishu),
        ("email", ChannelKind::Email),
        ("webhook", ChannelKind::Webhook),
        ("timer", ChannelKind::Timer),
        ("web", ChannelKind::Web),
        ("github", ChannelKind::GitHub),
    ] {
        assert_eq!(value.as_str(), name);
        assert_eq!(ChannelKind::from_wire(name).as_ref(), Some(&value));
        assert_eq!(serde_json::to_value(&value).unwrap(), json!(name));
        assert_serde_round_trip(&value);
    }
    assert_eq!(ChannelKind::from_wire("__unknown__"), None);
}

#[test]
fn entity_enum_wire_names_are_stable() {
    assert_wire_enum!(
        [
            ("accepted", TriggerDisposition::Accepted),
            ("filtered", TriggerDisposition::Filtered),
            ("duplicate", TriggerDisposition::Duplicate),
        ],
        TriggerDisposition::from_wire
    );

    assert_wire_enum!(
        [
            ("owner", MemberRole::Owner),
            ("approver", MemberRole::Approver),
            ("member", MemberRole::Member),
        ],
        MemberRole::from_wire
    );

    assert_wire_enum!(
        [
            ("active", MemberStatus::Active),
            ("invited", MemberStatus::Invited),
            ("revoked", MemberStatus::Revoked),
        ],
        MemberStatus::from_wire
    );

    assert_wire_enum!(
        [
            ("approval", DelegationScope::Approval),
            ("rule", DelegationScope::Rule),
            ("channel", DelegationScope::Channel),
        ],
        DelegationScope::from_wire
    );

    assert_wire_enum!(
        [
            ("active", DelegationState::Active),
            ("revoked", DelegationState::Revoked),
            ("expired", DelegationState::Expired),
        ],
        DelegationState::from_wire
    );

    assert_wire_enum!(
        [
            ("user", MemoryScope::User),
            ("workspace", MemoryScope::Workspace),
            ("project", MemoryScope::Project),
            ("session", MemoryScope::Session),
        ],
        MemoryScope::from_wire
    );

    assert_wire_enum!(
        [
            ("episodic", MemoryTier::Episodic),
            ("semantic", MemoryTier::Semantic),
            ("core", MemoryTier::Core),
        ],
        MemoryTier::from_wire
    );

    assert_wire_enum!(
        [
            ("fact", MemoryKind::Fact),
            ("preference", MemoryKind::Preference),
            ("decision", MemoryKind::Decision),
            ("constraint", MemoryKind::Constraint),
            ("summary", MemoryKind::Summary),
            ("skill", MemoryKind::Skill),
        ],
        MemoryKind::from_wire
    );

    assert_wire_enum!(
        [
            ("candidate", MemoryState::Candidate),
            ("active", MemoryState::Active),
            ("archived", MemoryState::Archived),
            ("superseded", MemoryState::Superseded),
            ("deleted", MemoryState::Deleted),
        ],
        MemoryState::from_wire
    );

    assert_wire_enum!(
        [
            ("user", MemorySource::User),
            ("native", MemorySource::Native),
            ("import", MemorySource::Import),
        ],
        MemorySource::from_wire
    );

    assert_wire_enum!(
        [
            ("file", ContextSourceKind::File),
            ("folder", ContextSourceKind::Folder),
            ("url", ContextSourceKind::Url),
        ],
        ContextSourceKind::from_wire
    );

    assert_wire_enum!(
        [
            ("active", ContextPackState::Active),
            ("archived", ContextPackState::Archived),
        ],
        ContextPackState::from_wire
    );

    assert_wire_enum!(
        [
            ("up", FeedbackKind::Up),
            ("down", FeedbackKind::Down),
            ("correction", FeedbackKind::Correction),
            ("remember", FeedbackKind::Remember),
            ("forget", FeedbackKind::Forget),
        ],
        FeedbackKind::from_wire
    );

    assert_wire_enum!(
        [
            ("new", FeedbackState::New),
            ("linked", FeedbackState::Linked),
            ("processed", FeedbackState::Processed),
            ("dismissed", FeedbackState::Dismissed),
        ],
        FeedbackState::from_wire
    );
}

#[test]
fn risk_and_autonomy_wire_names_are_stable() {
    for level in [RiskLevel::R0, RiskLevel::R1, RiskLevel::R2, RiskLevel::R3] {
        assert_eq!(serde_json::to_value(level).unwrap(), json!(level.as_str()));
        assert_serde_round_trip(&level);
        assert_eq!(level.to_string(), level.as_str());
    }
    assert!(!RiskLevel::R0.requires_approval_by_default());
    assert!(!RiskLevel::R1.requires_approval_by_default());
    assert!(RiskLevel::R2.requires_approval_by_default());
    assert!(RiskLevel::R3.requires_approval_by_default());
    assert!(!RiskLevel::R2.requires_second_confirmation());
    assert!(RiskLevel::R3.requires_second_confirmation());

    for level in [
        AutonomyLevel::L0,
        AutonomyLevel::L1,
        AutonomyLevel::L2,
        AutonomyLevel::L3,
        AutonomyLevel::L4,
    ] {
        assert_eq!(serde_json::to_value(level).unwrap(), json!(level.as_str()));
        assert_serde_round_trip(&level);
        assert_eq!(level.to_string(), level.as_str());
    }
    assert_eq!(AutonomyLevel::default(), AutonomyLevel::L2);
}

#[test]
fn event_kinds_round_trip_their_wire_names() {
    assert!(EventKind::all().len() >= 30);
    for &kind in EventKind::all() {
        let wire = kind.as_str();
        assert_eq!(EventKind::from_wire(wire), Some(kind));
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(wire));
        assert_serde_round_trip(&kind);
    }
    assert_eq!(EventKind::from_wire("__unknown__"), None);
}

#[test]
fn notification_category_labels_and_priorities_are_exhaustive() {
    let cases = [
        (
            NotificationCategory::NeedsDecision,
            "Needs your decision",
            Priority::High,
        ),
        (
            NotificationCategory::NeedsInput,
            "Needs your input",
            Priority::High,
        ),
        (
            NotificationCategory::PendingApproval,
            "Pending approval",
            Priority::Normal,
        ),
        (NotificationCategory::Silenced, "Silenced", Priority::Low),
        (NotificationCategory::Completed, "Completed", Priority::Low),
        (NotificationCategory::Anomaly, "Anomaly", Priority::High),
    ];
    for (category, label, priority) in cases {
        assert_eq!(category.label(), label);
        assert_eq!(category.priority(), priority);
    }
}

#[test]
fn domain_error_codes_and_messages_are_stable() {
    let cases = [
        (
            DomainError::InvalidId {
                kind: "TaskId",
                value: "nope".to_owned(),
            },
            40001,
            "invalid TaskId id: nope",
        ),
        (
            DomainError::InvalidTransition {
                from: "done".to_owned(),
                to: "running".to_owned(),
            },
            40902,
            "invalid state transition: done -> running",
        ),
        (
            DomainError::Validation("empty".to_owned()),
            40001,
            "validation failed: empty",
        ),
        (
            DomainError::NotFound {
                kind: "task",
                id: "task_1".to_owned(),
            },
            40401,
            "task not found: task_1",
        ),
        (
            DomainError::Conflict("duplicate".to_owned()),
            40901,
            "conflict: duplicate",
        ),
        (
            DomainError::PolicyDenied("R3".to_owned()),
            40301,
            "policy denied: R3",
        ),
        (
            DomainError::Serialization("bad json".to_owned()),
            40001,
            "serialization error: bad json",
        ),
    ];
    for (error, code, message) in cases {
        assert_eq!(error.code(), code);
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn identifier_helpers_expose_wire_and_ulid_forms() {
    let id = TaskId::new();
    assert_eq!(TaskId::prefix(), "task_");
    assert!(id.as_str().starts_with("task_"));
    assert_eq!(id.to_string(), id.as_str());
    assert_eq!(TaskId::from(id.as_ulid()), id);
    assert_eq!(id.into_inner(), id.as_ulid());
    assert_eq!(id.as_str().parse::<TaskId>().unwrap(), id);
    assert_eq!(id.as_ulid().to_string().parse::<TaskId>().unwrap(), id);
    assert!("not-an-id".parse::<TaskId>().is_err());
    assert_eq!(
        serde_json::from_str::<TaskId>(&serde_json::to_string(&id).unwrap()).unwrap(),
        id
    );
}

#[test]
fn approval_state_wire_names_are_stable() {
    for (name, state) in [
        ("pending", ApprovalState::Pending),
        ("approved", ApprovalState::Approved),
        ("rejected", ApprovalState::Rejected),
        ("expired", ApprovalState::Expired),
        ("revoked", ApprovalState::Revoked),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
        assert_serde_round_trip(&state);
    }
}
