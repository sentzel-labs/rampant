//! The factory ledger: a project's persistent queue of tasks for agents
//! ([`Action::Task`](crate::Action::Task), [`FetchReq::Tasks`](crate::FetchReq::Tasks)).
//! Each task runs in a worktree of its own, started by rampantd's
//! dispatcher once the tasks it comes after are done, and is done when
//! that worktree's branch is merged.

use rampant_model::SessionId;
use serde::{Deserialize, Serialize};

use crate::index::ProjectId;

/// Where a task stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// Waiting for a worker: every task it comes after is done.
    Ready,
    /// A worker has its worktree and works on it.
    Running,
    /// Its worker stopped short: checks kept failing, or the merge was
    /// refused. `retry` sends it back.
    NeedsHuman,
    /// Waiting for tasks it comes after.
    Blocked,
    /// Its worktree was merged, or someone marked it done.
    Done,
    /// Dropped: no worker takes it.
    Dropped,
}

impl TaskState {
    pub const ALL: [TaskState; 6] = [
        Self::Running,
        Self::NeedsHuman,
        Self::Ready,
        Self::Blocked,
        Self::Done,
        Self::Dropped,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::NeedsHuman => "needs_human",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Dropped => "dropped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// Whether nothing more happens to it unless someone retries it.
    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Dropped)
    }
}

/// A task of the ledger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub project: ProjectId,
    pub title: String,
    /// What to do, in the words of whoever added it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    /// What must hold for it to be done.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accept: String,
    /// Higher goes first among ready tasks.
    pub priority: i32,
    /// The tasks it comes after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u64>,
    pub state: TaskState,
    /// Why it needs a human, or was dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The worktree its worker was started in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The agent that added it, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<SessionId>,
    /// In ms since the epoch.
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
}

/// What [`Action::Task`](crate::Action::Task) asks of the ledger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskCall {
    /// Adds a task; done with [`Created::Task`](crate::Created::Task).
    /// Rejected as invalid input with an empty title or an `after` of
    /// another project or none.
    Add {
        project: ProjectId,
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        body: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        accept: String,
        #[serde(default)]
        priority: i32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<u64>,
        /// The agent adding it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<SessionId>,
    },
    /// Drops a task that isn't done; its worktree is left as it is.
    Drop { id: u64 },
    /// Marks a task done by hand; the tasks after it may start.
    Done { id: u64 },
    /// Sends a task that needs a human, or was dropped, back to be worked
    /// on: its worker, in the worktree it had, hears `note` if given.
    Retry {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}
