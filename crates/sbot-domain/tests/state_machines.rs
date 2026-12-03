//! Exhaustive and property-based tests for domain state machines.
//!
//! The transition tables in `sbot_domain::state` are security relevant: a bug
//! that lets a terminal state move again, or that silently drops a transition,
//! can resurrect finished work or strand a task. These tests pin the shape of
//! every table rather than individual examples, so adding a state forces the
//! author to revisit the invariants.

use proptest::prelude::*;
use sbot_domain::{
    ApprovalState, ChannelState, EmailDraftState, MemorySessionMode, RunState, TaskState,
    ThreadState,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

const TASK_STATES: [TaskState; 10] = [
    TaskState::Proposed,
    TaskState::Running,
    TaskState::Paused,
    TaskState::WaitingApproval,
    TaskState::WaitingInput,
    TaskState::Blocked,
    TaskState::Done,
    TaskState::Failed,
    TaskState::Cancelled,
    TaskState::Rejected,
];

const RUN_STATES: [RunState; 9] = [
    RunState::Starting,
    RunState::Running,
    RunState::WaitingApproval,
    RunState::WaitingInput,
    RunState::Paused,
    RunState::CoDrive,
    RunState::Completed,
    RunState::Failed,
    RunState::Cancelled,
];

const APPROVAL_STATES: [ApprovalState; 5] = [
    ApprovalState::Pending,
    ApprovalState::Approved,
    ApprovalState::Rejected,
    ApprovalState::Expired,
    ApprovalState::Revoked,
];

const EMAIL_DRAFT_STATES: [EmailDraftState; 5] = [
    EmailDraftState::Draft,
    EmailDraftState::PendingApproval,
    EmailDraftState::Approved,
    EmailDraftState::Rejected,
    EmailDraftState::Queued,
];

const MEMORY_SESSION_MODES: [MemorySessionMode; 4] = [
    MemorySessionMode::Inherit,
    MemorySessionMode::ReadOnly,
    MemorySessionMode::Off,
    MemorySessionMode::Ephemeral,
];

/// `EmailDraftState` has no `is_terminal` helper; the terminal set is part of
/// the documented lifecycle (rejected and queued drafts are final).
const EMAIL_DRAFT_TERMINAL: [EmailDraftState; 2] =
    [EmailDraftState::Rejected, EmailDraftState::Queued];

fn email_draft_is_terminal(state: EmailDraftState) -> bool {
    EMAIL_DRAFT_TERMINAL.contains(&state)
}

fn assert_serde_round_trip<T>(value: T)
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug + Copy,
{
    let encoded = serde_json::to_string(&value).expect("serialize state");
    let decoded: T = serde_json::from_str(&encoded).expect("deserialize state");
    assert_eq!(decoded, value, "serde round-trip changed {encoded}");
}

/// Walk a transition table with arbitrary candidates, asserting that a
/// terminal state is never left and that the predicate is deterministic.
fn walk<S>(
    start: S,
    sequence: &[S],
    can_transition: impl Fn(S, S) -> bool,
    is_terminal: impl Fn(S) -> bool,
) where
    S: Copy + std::fmt::Debug,
{
    let mut current = start;
    for &next in sequence {
        let allowed = can_transition(current, next);
        assert_eq!(
            allowed,
            can_transition(current, next),
            "transition predicate is not deterministic for {current:?} -> {next:?}"
        );
        if allowed {
            assert!(
                !is_terminal(current),
                "terminal state {current:?} accepted a transition to {next:?}"
            );
            current = next;
        }
    }
    if is_terminal(current) {
        for &candidate in sequence {
            assert!(
                !can_transition(current, candidate),
                "terminal state {current:?} left for {candidate:?}"
            );
        }
    }
}

#[test]
fn task_state_table_is_well_formed() {
    for state in TASK_STATES {
        assert!(
            !state.can_transition_to(&state),
            "TaskState::{state:?} may not self-transition"
        );
        let valid: Vec<TaskState> = TASK_STATES
            .into_iter()
            .filter(|next| state.can_transition_to(next))
            .collect();
        if state.is_terminal() {
            assert!(
                valid.is_empty(),
                "terminal TaskState::{state:?} has outgoing edges: {valid:?}"
            );
        } else {
            assert!(
                !valid.is_empty(),
                "non-terminal TaskState::{state:?} has no valid next state"
            );
        }
    }
}

#[test]
fn run_state_table_is_well_formed() {
    for state in RUN_STATES {
        assert!(
            !state.can_transition_to(&state),
            "RunState::{state:?} may not self-transition"
        );
        let valid: Vec<RunState> = RUN_STATES
            .into_iter()
            .filter(|next| state.can_transition_to(next))
            .collect();
        if state.is_terminal() {
            assert!(
                valid.is_empty(),
                "terminal RunState::{state:?} has outgoing edges: {valid:?}"
            );
        } else {
            assert!(
                !valid.is_empty(),
                "non-terminal RunState::{state:?} has no valid next state"
            );
        }
    }
}

#[test]
fn approval_state_table_is_well_formed() {
    for state in APPROVAL_STATES {
        assert!(
            !state.can_transition_to(&state),
            "ApprovalState::{state:?} may not self-transition"
        );
        let valid: Vec<ApprovalState> = APPROVAL_STATES
            .into_iter()
            .filter(|next| state.can_transition_to(next))
            .collect();
        if state.is_terminal() {
            assert!(
                valid.is_empty(),
                "terminal ApprovalState::{state:?} has outgoing edges: {valid:?}"
            );
        } else {
            assert!(
                !valid.is_empty(),
                "non-terminal ApprovalState::{state:?} has no valid next state"
            );
        }
    }
}

#[test]
fn email_draft_state_table_is_well_formed() {
    for state in EMAIL_DRAFT_STATES {
        assert!(
            !state.can_transition_to(state),
            "EmailDraftState::{state:?} may not self-transition"
        );
        let valid: Vec<EmailDraftState> = EMAIL_DRAFT_STATES
            .into_iter()
            .filter(|next| state.can_transition_to(*next))
            .collect();
        if email_draft_is_terminal(state) {
            assert!(
                valid.is_empty(),
                "terminal EmailDraftState::{state:?} has outgoing edges: {valid:?}"
            );
        } else {
            assert!(
                !valid.is_empty(),
                "non-terminal EmailDraftState::{state:?} has no valid next state"
            );
        }
    }

    // The happy path is reachable and only flows forward.
    assert!(EmailDraftState::Draft.can_transition_to(EmailDraftState::PendingApproval));
    assert!(
        EmailDraftState::PendingApproval.can_transition_to(EmailDraftState::Approved)
            && EmailDraftState::PendingApproval.can_transition_to(EmailDraftState::Rejected)
    );
    assert!(EmailDraftState::Approved.can_transition_to(EmailDraftState::Queued));
    assert!(!EmailDraftState::Queued.can_transition_to(EmailDraftState::Draft));
    assert!(!EmailDraftState::Rejected.can_transition_to(EmailDraftState::PendingApproval));
}

#[test]
fn approval_pending_can_reach_each_terminal_decision() {
    let decisions = [
        ApprovalState::Approved,
        ApprovalState::Rejected,
        ApprovalState::Expired,
        ApprovalState::Revoked,
    ];
    for decision in decisions {
        assert!(
            ApprovalState::Pending.can_transition_to(&decision),
            "Pending must reach {decision:?}"
        );
        assert!(decision.is_terminal());
        for other in APPROVAL_STATES {
            assert!(
                !decision.can_transition_to(&other),
                "terminal {decision:?} must not reach {other:?}"
            );
        }
    }
    assert!(!ApprovalState::Pending.is_terminal());
}

#[test]
fn approval_to_task_state_mapping_matches_documentation() {
    assert_eq!(
        ApprovalState::Approved.to_task_state(),
        Some(TaskState::Running)
    );
    assert_eq!(
        ApprovalState::Rejected.to_task_state(),
        Some(TaskState::WaitingInput)
    );
    assert_eq!(
        ApprovalState::Expired.to_task_state(),
        Some(TaskState::WaitingInput)
    );
    assert_eq!(ApprovalState::Revoked.to_task_state(), None);
    assert_eq!(ApprovalState::Pending.to_task_state(), None);

    // Documented mappings must be legal task transitions from the state that
    // waits on the approval.
    for approval in APPROVAL_STATES {
        if let Some(task_state) = approval.to_task_state() {
            assert!(
                TaskState::WaitingApproval.can_transition_to(&task_state),
                "{approval:?} maps to unreachable task state {task_state:?}"
            );
        }
    }
}

#[test]
fn memory_session_mode_semantics_are_exhaustive() {
    let expected = [
        (MemorySessionMode::Inherit, "inherit", true, true),
        (MemorySessionMode::ReadOnly, "read_only", true, false),
        (MemorySessionMode::Off, "off", false, false),
        (MemorySessionMode::Ephemeral, "ephemeral", false, false),
    ];
    for (mode, name, recall, extraction) in expected {
        assert_eq!(mode.as_str(), name);
        assert_eq!(mode.allows_recall(), recall, "recall for {mode:?}");
        assert_eq!(
            mode.allows_extraction(),
            extraction,
            "extraction for {mode:?}"
        );
        assert_eq!(serde_json::to_value(mode).unwrap(), json!(name));
        assert_serde_round_trip(mode);
    }
    assert_eq!(MemorySessionMode::default(), MemorySessionMode::Inherit);
}

#[test]
fn every_state_round_trips_through_serde() {
    for state in TASK_STATES {
        assert_serde_round_trip(state);
    }
    for state in RUN_STATES {
        assert_serde_round_trip(state);
    }
    for state in APPROVAL_STATES {
        assert_serde_round_trip(state);
    }
    for state in EMAIL_DRAFT_STATES {
        assert_serde_round_trip(state);
    }
    for mode in MEMORY_SESSION_MODES {
        assert_serde_round_trip(mode);
    }
    for state in [
        ThreadState::Active,
        ThreadState::Archived,
        ThreadState::Closed,
    ] {
        assert_serde_round_trip(state);
    }
    for state in [
        ChannelState::Enabled,
        ChannelState::Disabled,
        ChannelState::Error,
    ] {
        assert_serde_round_trip(state);
    }
}

#[test]
fn state_wire_names_are_stable() {
    let task_names = [
        (TaskState::Proposed, "proposed"),
        (TaskState::Running, "running"),
        (TaskState::Paused, "paused"),
        (TaskState::WaitingApproval, "waiting_approval"),
        (TaskState::WaitingInput, "waiting_input"),
        (TaskState::Blocked, "blocked"),
        (TaskState::Done, "done"),
        (TaskState::Failed, "failed"),
        (TaskState::Cancelled, "cancelled"),
        (TaskState::Rejected, "rejected"),
    ];
    for (state, name) in task_names {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
    }

    let run_names = [
        (RunState::Starting, "starting"),
        (RunState::Running, "running"),
        (RunState::WaitingApproval, "waiting_approval"),
        (RunState::WaitingInput, "waiting_input"),
        (RunState::Paused, "paused"),
        (RunState::CoDrive, "co_drive"),
        (RunState::Completed, "completed"),
        (RunState::Failed, "failed"),
        (RunState::Cancelled, "cancelled"),
    ];
    for (state, name) in run_names {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
    }

    let approval_names = [
        (ApprovalState::Pending, "pending"),
        (ApprovalState::Approved, "approved"),
        (ApprovalState::Rejected, "rejected"),
        (ApprovalState::Expired, "expired"),
        (ApprovalState::Revoked, "revoked"),
    ];
    for (state, name) in approval_names {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
    }

    let draft_names = [
        (EmailDraftState::Draft, "draft"),
        (EmailDraftState::PendingApproval, "pending_approval"),
        (EmailDraftState::Approved, "approved"),
        (EmailDraftState::Rejected, "rejected"),
        (EmailDraftState::Queued, "queued"),
    ];
    for (state, name) in draft_names {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
    }
}

fn task_state_any() -> impl Strategy<Value = TaskState> {
    prop::sample::select(&TASK_STATES[..])
}

fn run_state_any() -> impl Strategy<Value = RunState> {
    prop::sample::select(&RUN_STATES[..])
}

fn approval_state_any() -> impl Strategy<Value = ApprovalState> {
    prop::sample::select(&APPROVAL_STATES[..])
}

fn email_draft_state_any() -> impl Strategy<Value = EmailDraftState> {
    prop::sample::select(&EMAIL_DRAFT_STATES[..])
}

proptest! {
    #[test]
    fn task_walks_never_leave_terminal_states(sequence in prop::collection::vec(task_state_any(), 0..128)) {
        walk(
            TaskState::Proposed,
            &sequence,
            |current, next| current.can_transition_to(&next),
            |state| state.is_terminal(),
        );
    }

    #[test]
    fn run_walks_never_leave_terminal_states(sequence in prop::collection::vec(run_state_any(), 0..128)) {
        walk(
            RunState::Starting,
            &sequence,
            |current, next| current.can_transition_to(&next),
            |state| state.is_terminal(),
        );
    }

    #[test]
    fn approval_walks_never_leave_terminal_states(sequence in prop::collection::vec(approval_state_any(), 0..128)) {
        walk(
            ApprovalState::Pending,
            &sequence,
            |current, next| current.can_transition_to(&next),
            |state| state.is_terminal(),
        );
    }

    #[test]
    fn email_draft_walks_never_leave_terminal_states(sequence in prop::collection::vec(email_draft_state_any(), 0..128)) {
        walk(
            EmailDraftState::Draft,
            &sequence,
            |current, next| current.can_transition_to(next),
            email_draft_is_terminal,
        );
    }

    #[test]
    fn terminal_states_reject_arbitrary_targets(
        task_from in task_state_any(),
        task_to in task_state_any(),
        run_from in run_state_any(),
        run_to in run_state_any(),
        approval_from in approval_state_any(),
        approval_to in approval_state_any(),
        draft_from in email_draft_state_any(),
        draft_to in email_draft_state_any(),
    ) {
        if task_from.is_terminal() {
            prop_assert!(!task_from.can_transition_to(&task_to));
        }
        if run_from.is_terminal() {
            prop_assert!(!run_from.can_transition_to(&run_to));
        }
        if approval_from.is_terminal() {
            prop_assert!(!approval_from.can_transition_to(&approval_to));
        }
        if email_draft_is_terminal(draft_from) {
            prop_assert!(!draft_from.can_transition_to(draft_to));
        }
    }

    #[test]
    fn transition_predicates_are_pure(
        task_from in task_state_any(),
        task_to in task_state_any(),
        run_from in run_state_any(),
        run_to in run_state_any(),
        approval_from in approval_state_any(),
        approval_to in approval_state_any(),
        draft_from in email_draft_state_any(),
        draft_to in email_draft_state_any(),
    ) {
        prop_assert_eq!(
            task_from.can_transition_to(&task_to),
            task_from.can_transition_to(&task_to)
        );
        prop_assert_eq!(
            run_from.can_transition_to(&run_to),
            run_from.can_transition_to(&run_to)
        );
        prop_assert_eq!(
            approval_from.can_transition_to(&approval_to),
            approval_from.can_transition_to(&approval_to)
        );
        prop_assert_eq!(
            draft_from.can_transition_to(draft_to),
            draft_from.can_transition_to(draft_to)
        );
    }
}
