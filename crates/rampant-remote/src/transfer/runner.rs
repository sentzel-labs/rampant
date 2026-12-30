//! The GPUI-free parts of running a transfer's effects: what a daemon's
//! refusal says, and which reply a failed fetch makes.

use rampant_protocol::{Rejection, TransferFetch, TransferId};

use super::machine::{RunnerReply, TransferFailure};

/// Which reply a transfer fetch is answered with, so that a failure to
/// ask goes to the right one.
#[derive(Clone, Copy)]
pub enum FetchKind {
    Preview,
    Pairings,
    Suggestions,
    CommonCommits,
}

impl FetchKind {
    pub fn of(query: &TransferFetch) -> Self {
        match query {
            TransferFetch::ListPairings { .. } => Self::Pairings,
            TransferFetch::SuggestPairings { .. } => Self::Suggestions,
            TransferFetch::CommonCommits { .. } => Self::CommonCommits,
            _ => Self::Preview,
        }
    }

    pub fn err(self, op_gen: u64, message: String) -> RunnerReply {
        match self {
            Self::Preview => RunnerReply::Preview {
                op_gen,
                result: Err(message),
            },
            Self::Pairings => RunnerReply::Pairings {
                op_gen,
                result: Err(message),
            },
            Self::Suggestions => RunnerReply::Suggestions {
                op_gen,
                result: Err(message),
            },
            Self::CommonCommits => RunnerReply::CommonCommits {
                op_gen,
                result: Err(message),
            },
        }
    }
}

/// Converts a daemon [`Rejection`] into user-facing text.
pub fn rejection_text(reason: &Rejection) -> String {
    match reason {
        Rejection::NotFound {} => "Not found on the target host.".to_owned(),
        Rejection::PayloadMismatch {} => {
            "Transfer request conflicted with an existing record.".to_owned()
        }
        Rejection::CreateProjectFailed { message, .. } => message.clone(),
        Rejection::Internal { message } => message.clone(),
        other => format!("{other:?}"),
    }
}

/// Classifies a daemon rejection message into a typed [`TransferFailure`],
/// isolating legacy preview-drift string matching at the runner boundary.
pub fn classify_rejection(reason: &Rejection) -> TransferFailure {
    let message = rejection_text(reason);
    if is_preview_changed_message(&message) {
        TransferFailure::PreviewChanged(message)
    } else {
        TransferFailure::Rejected(message)
    }
}

fn is_preview_changed_message(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("previewchanged")
        || lower.contains("changed since preview")
        || lower.contains("working tree changed")
        || lower.contains("head changed")
}

/// Generates a fresh, safe transfer ID matching daemon validation rules.
pub fn new_transfer_id() -> TransferId {
    TransferId(format!("tr-{}", rampant_client::new_action_id().0))
}
