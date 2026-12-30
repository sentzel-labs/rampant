//! Where a session's menu command "Open in split right" puts it.

use rampant_model::{PaneId, SessionId, WindowId};
use rampant_protocol::layout::{Binding, WorktreeLayout};

/// Where "Open in split right" puts a session.
pub enum SplitAt {
    /// A new pane right of `anchor`, as it isn't in one.
    Place { window: WindowId, anchor: PaneId },
    /// Its pane `pane`, moved right of `anchor`.
    Move {
        window: WindowId,
        anchor: PaneId,
        pane: PaneId,
    },
}

impl SplitAt {
    /// Where `session` goes in `layout`, as its worktree's selected tab is
    /// now, or why it can't.
    pub fn of(layout: &WorktreeLayout, session: SessionId) -> Result<Self, &'static str> {
        let window = (layout.active)
            .and_then(|id| layout.window(id))
            .ok_or("no tab to split")?;
        let anchor = window.selected;
        Ok(match layout.find(&Binding::Agent { session }) {
            None => Self::Place {
                window: window.id,
                anchor,
            },
            Some((_, pane)) if pane == anchor => return Err("selected in its tab"),
            Some((_, pane)) => Self::Move {
                window: window.id,
                anchor,
                pane,
            },
        })
    }
}
