//! Domain state machines.
//!
//! Transitions are exhaustively matched. Terminals are intentionally
//! one-way: a failed task is recovered by creating a new run or task rather
//! than by mutating history.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Proposed,
    Running,
    Paused,
    WaitingApproval,
    WaitingInput,
    Blocked,
    Done,
    Failed,
    Cancelled,
    Rejected,
    /// A speculative candidate whose value fell below the delivery gate. The
    /// work is retained for audit but never shown as a normal completion.
    Discarded,
}

impl TaskState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::WaitingApproval => "waiting_approval",
            Self::WaitingInput => "waiting_input",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
            Self::Discarded => "discarded",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Cancelled | Self::Rejected | Self::Discarded
        )
    }

    pub fn can_transition_to(&self, next: &Self) -> bool {
        use TaskState::*;
        matches!(
            (self, next),
            (Proposed, Running | Rejected | Cancelled)
                | (
                    Running,
                    Paused
                        | WaitingApproval
                        | WaitingInput
                        | Blocked
                        | Done
                        | Failed
                        | Cancelled
                        | Discarded
                )
                | (Paused, Running | Cancelled)
                | (WaitingApproval, Running | WaitingInput | Cancelled)
                | (WaitingInput, Running | Blocked | Cancelled)
                | (Blocked, Running | Failed | Cancelled)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Starting,
    Running,
    WaitingApproval,
    WaitingInput,
    Paused,
    CoDrive,
    Completed,
    Failed,
    Cancelled,
}

impl RunState {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn can_transition_to(&self, next: &Self) -> bool {
        use RunState::*;
        matches!(
            (self, next),
            (Starting, Running | Failed | Cancelled)
                | (
                    Running,
                    WaitingApproval
                        | WaitingInput
                        | Paused
                        | CoDrive
                        | Completed
                        | Failed
                        | Cancelled
                )
                | (WaitingApproval, Running | WaitingInput | Cancelled)
                | (WaitingInput, Running | Failed | Cancelled)
                | (Paused, Running | Cancelled)
                | (CoDrive, Running | Paused | Cancelled)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Rejected,
    Expired,
    Revoked,
}

impl ApprovalState {
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Pending)
    }

    pub fn can_transition_to(&self, next: &Self) -> bool {
        matches!(self, Self::Pending)
            && matches!(
                next,
                Self::Approved | Self::Rejected | Self::Expired | Self::Revoked
            )
    }
}

impl ApprovalState {
    pub fn to_task_state(&self) -> Option<TaskState> {
        match self {
            Self::Approved => Some(TaskState::Running),
            Self::Rejected | Self::Expired => Some(TaskState::WaitingInput),
            Self::Revoked => None,
            Self::Pending => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    Active,
    Archived,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelState {
    Enabled,
    Disabled,
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASK_STATES: [TaskState; 11] = [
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
        TaskState::Discarded,
    ];

    #[test]
    fn terminal_task_states_never_transition() {
        for state in TASK_STATES {
            if state.is_terminal() {
                for next in TASK_STATES {
                    assert!(!state.can_transition_to(&next), "{state:?} -> {next:?}");
                }
            }
        }
    }

    #[test]
    fn approval_reject_routes_task_to_waiting_input_not_cancel() {
        assert_eq!(
            ApprovalState::Rejected.to_task_state(),
            Some(TaskState::WaitingInput)
        );
        assert_eq!(
            ApprovalState::Expired.to_task_state(),
            Some(TaskState::WaitingInput)
        );
        assert_eq!(
            ApprovalState::Approved.to_task_state(),
            Some(TaskState::Running)
        );
    }

    #[test]
    fn approval_only_leaves_pending() {
        assert!(ApprovalState::Pending.can_transition_to(&ApprovalState::Approved));
        assert!(!ApprovalState::Approved.can_transition_to(&ApprovalState::Rejected));
    }

    #[test]
    fn run_terminals_are_final() {
        for state in [RunState::Completed, RunState::Failed, RunState::Cancelled] {
            for next in [
                RunState::Starting,
                RunState::Running,
                RunState::Paused,
                RunState::Completed,
            ] {
                assert!(!state.can_transition_to(&next));
            }
        }
    }
}
