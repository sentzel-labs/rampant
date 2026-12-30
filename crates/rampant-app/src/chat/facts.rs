//! What the `Index` says of the chat's session that changes how it draws;
//! the facts themselves are [`rampant_view::chat::facts`]'s.

use rampant_protocol::WorktreeOpRow;

pub(super) use rampant_view::chat::facts::*;

impl super::ChatView {
    /// The setup of the worktree the session waits on, if it does.
    pub(super) fn setup_row(&self) -> Option<&WorktreeOpRow> {
        self.facts.as_ref()?.setup.as_deref()
    }
}
