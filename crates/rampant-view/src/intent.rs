//! What a new agent's composer starts with, carried by the layout action
//! that opens it ([`crate::workspace::AgentIntent`]).

use std::rc::Rc;

use rampant_model::TerminalSource;
use rampant_protocol::{Harness, HistoryHit};

/// What a new chat is filled in with, such as to start on an issue or pull
/// request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefill {
    pub harness: Option<Harness>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub prompt: String,
    /// Starts in a new worktree, not where the session is.
    pub worktree: bool,
    /// The issue it is about, kept with a worktree made for it.
    pub issue: Option<Issue>,
    /// The pull request a new worktree checks out.
    pub pull: Option<Pull>,
    /// Sends the prompt at once.
    pub send: bool,
    /// Starts with the model and effort the user last picked, as a new chat
    /// does: an action configured for GitHub items starts with its own.
    pub last_picked: bool,
}

/// An issue to make a worktree for, whose branch is named after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
}

/// A pull request to check out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub url: String,
    pub number: u64,
    pub title: String,
}

/// Text selected in a terminal, on its way into a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedText {
    pub text: String,
    pub from: TerminalSource,
}

/// A message a search found, in the past session a chat runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundMessage {
    pub harness: Harness,
    pub native_id: String,
    pub message: i64,
    /// What matched in it, as written there: the most telling first.
    pub find: Vec<String>,
}

impl FoundMessage {
    /// The message `hit` was found by; `None` for a session found by its
    /// title, project or branch only.
    pub fn of(hit: &HistoryHit) -> Option<Rc<Self>> {
        let snippet = hit.snippet.as_ref()?;
        let message = snippet.message.filter(|_| !snippet.find.is_empty())?;
        Some(Rc::new(Self {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
            message,
            find: snippet.find.clone(),
        }))
    }
}
