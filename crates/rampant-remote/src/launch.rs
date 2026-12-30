//! Launching an agent on a server: where the user chose to run it, and
//! where the launch is, as the user is told.
//!
//! What drives a launch (persisting its request before sending, checking
//! on it after a reconnect, cancelling) is the frontend's coordinator; these
//! are the values it keeps and shows.

use rampant_model::{ActionId, SessionId};
use rampant_protocol::{ProjectId, TransferPreviewToken, WorktreeRef};
use serde::{Deserialize, Serialize};

/// Where the user chose to run a draft on a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchChoice {
    /// The server's project.
    pub project: ProjectId,
    /// The project's name, as the composer shows it.
    pub project_name: String,
    pub place: LaunchPlace,
}

/// The checkout a launch starts its agent in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaunchPlace {
    /// Open an existing checkout/worktree on the destination host.
    Existing {
        path: String,
        branch: Option<String>,
    },
    /// Create a fresh linked worktree on the destination host.
    NewWorktree {
        start: Option<String>,
        base: Option<String>,
        name: Option<String>,
    },
    /// A new worktree there with the files of the draft's own.
    CurrentFiles(CurrentFiles),
}

/// What the user chose when sending a worktree's files to a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentFiles {
    /// The files as the user last saw them listed.
    pub token: TransferPreviewToken,
    pub branch: String,
    pub trust_setup: bool,
}

/// User-facing lifecycle state of one remote launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteLaunchPhase {
    /// The files attached to the prompt are on their way to the server,
    /// which hasn't heard of the launch yet.
    Attaching,
    /// Setting up the worktree and submitting the task.
    Starting,
    /// Querying the original `request_id` on the pinned server.
    Checking,
    /// Connection dropped before confirmation; check original `request_id`.
    Uncertain { reason: String },
    /// Server durably stored the prompt and can dispatch independently.
    Accepted {
        session: SessionId,
        prompt: ActionId,
        worktree: WorktreeRef,
        branch: Option<String>,
    },
    /// Server observed a running turn for the accepted session.
    Running {
        session: SessionId,
        worktree: WorktreeRef,
        branch: Option<String>,
    },
    /// Server reported a setup step with an uncertain outcome (for example an
    /// interrupted hook). Non-terminal: stays persisted so the user can
    /// inspect or durably cancel it without silently rerunning the hook.
    SetupUncertain { reason: String },
    /// Preflight, provider, or setup failure before acceptance; draft kept.
    NeedsSetup { reason: String },
    /// Server recorded a terminal cancellation tombstone; draft kept.
    Canceled,
}

impl RemoteLaunchPhase {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Accepted { .. } | Self::Running { .. } | Self::NeedsSetup { .. } | Self::Canceled
        )
    }

    /// Whether it ended without an agent, so that it can be tried again.
    pub fn failed(&self) -> bool {
        matches!(self, Self::NeedsSetup { .. } | Self::Canceled)
    }

    pub fn is_in_flight(&self) -> bool {
        matches!(
            self,
            Self::Attaching
                | Self::Starting
                | Self::Checking
                | Self::Uncertain { .. }
                | Self::SetupUncertain { .. }
        )
    }

    pub fn session(&self) -> Option<SessionId> {
        match self {
            Self::Accepted { session, .. } | Self::Running { session, .. } => Some(*session),
            _ => None,
        }
    }

    /// Brief status copy matching the remote launch spec.
    pub fn label(&self, host_name: &str) -> String {
        match self {
            Self::Attaching => format!("Sending attachments to {host_name}"),
            Self::Starting => format!("Starting on {host_name}"),
            Self::Checking => "Checking launch…".to_owned(),
            Self::Uncertain { .. } => "Checking launch…".to_owned(),
            Self::Accepted { .. } => format!("Accepted by {host_name}"),
            Self::Running { .. } => format!("Running on {host_name}"),
            Self::SetupUncertain { .. } => format!("Stopped on {host_name}"),
            Self::NeedsSetup { .. } => format!("Didn't start on {host_name}"),
            Self::Canceled => "Canceled".to_owned(),
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Uncertain { reason }
            | Self::SetupUncertain { reason }
            | Self::NeedsSetup { reason } => Some(reason.as_str()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_labels_match_spec() {
        assert_eq!(
            RemoteLaunchPhase::Starting.label("build"),
            "Starting on build"
        );
        assert_eq!(
            RemoteLaunchPhase::Checking.label("build"),
            "Checking launch…"
        );
        assert_eq!(
            RemoteLaunchPhase::Uncertain {
                reason: "dropped".into()
            }
            .label("build"),
            "Checking launch…"
        );
        assert_eq!(
            RemoteLaunchPhase::Accepted {
                session: format!("{:026}", 1).parse().unwrap(),
                prompt: rampant_client::new_action_id(),
                worktree: WorktreeRef {
                    project: ProjectId("p".into()),
                    path: "/w".into(),
                },
                branch: None,
            }
            .label("build"),
            "Accepted by build"
        );
        assert_eq!(
            RemoteLaunchPhase::Running {
                session: format!("{:026}", 1).parse().unwrap(),
                worktree: WorktreeRef {
                    project: ProjectId("p".into()),
                    path: "/w".into(),
                },
                branch: None,
            }
            .label("build"),
            "Running on build"
        );
        assert_eq!(
            RemoteLaunchPhase::NeedsSetup {
                reason: "auth".into()
            }
            .label("build"),
            "Didn't start on build"
        );
    }
}
