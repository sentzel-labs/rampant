//! Terminal marks on the sidebar's lines, as the desktop shows them: a
//! bell (`🔔`) or a finished command (`•`) while the terminal was out of
//! view, judged from its `Index` row by [`rampant_view::shell::marks`].
//! Showing the terminal clears its mark.

use std::collections::HashMap;

use rampant_model::TerminalId;
use rampant_protocol::Topic;
use rampant_view::shell::marks::Seen;
use rampant_view::sidebar::Mark;
use rampant_view::workspace::Selection;

use crate::app::App;

/// Each terminal's counters as last seen, and the mark they earned.
#[derive(Debug, Default)]
pub struct Marks {
    seen: HashMap<TerminalId, Seen>,
    /// The `Index`'s snapshots as last counted: a new one is a baseline.
    snapshots: u64,
}

impl Marks {
    /// Terminal `id`'s mark.
    pub fn get(&self, id: TerminalId) -> Mark {
        self.seen.get(&id).map_or(Mark::None, |s| s.mark)
    }
}

/// The terminals the user can see: the shown tab's panes (the selected
/// one alone when zoomed), what the main area shows by itself, and the
/// popup over everything; none while the TUI's terminal has lost focus.
pub fn in_view(app: &App) -> Vec<TerminalId> {
    if !app.notifier.active {
        return Vec::new();
    }
    if let Some(id) = app.overlay.as_ref().and_then(|o| o.terminal()) {
        return vec![id];
    }
    match (app.shown_window(), app.selected_worktree()) {
        (Some((_, window)), _) => {
            let leaves = window.root.leaves();
            (leaves.into_iter())
                .filter(|(pane, _)| !window.zoomed || *pane == window.selected)
                .filter_map(|(_, binding)| Selection::from(binding).terminal())
                .collect()
        }
        (None, Some(_)) if !app.shell.loose => Vec::new(),
        _ => app.main.terminal().into_iter().collect(),
    }
}

/// Follows the shells' bells and finished commands, marking those not in
/// view and clearing those in it.
pub fn update(app: &mut App) {
    let in_view = in_view(app);
    let index = Topic::Index {};
    let current = app.sync.view(&index).is_some_and(|(_, live)| live);
    let snapshots = (app.sync.handle(&index)).map_or(0, |h| app.sync.state().snapshots(h));
    let marks = &mut app.sidebar.marks;
    if current {
        let fresh = snapshots != marks.snapshots;
        marks.snapshots = snapshots;
        let shells: Vec<_> = app.sidebar.model.shells().cloned().collect();
        marks
            .seen
            .retain(|id, _| shells.iter().any(|s| s.id == *id));
        for shell in &shells {
            let visible = in_view.contains(&shell.id);
            marks
                .seen
                .entry(shell.id)
                .and_modify(|seen| {
                    if fresh {
                        seen.rebase(shell);
                    }
                    seen.observe(shell, visible);
                })
                .or_insert_with(|| Seen::new(shell));
        }
    } else {
        // A stale view tells nothing new; what shows is still seen.
        for id in in_view {
            if let Some(seen) = marks.seen.get_mut(&id) {
                seen.mark = Mark::None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rampant_client::{Event as ClientEvent, TopicHandle};
    use rampant_protocol::{Op, Row, ServerMsg, SubId};

    use crate::event::Event;
    use crate::sidebar::Item;
    use crate::testing::{shell, tid};

    use super::*;

    fn rang(bell: u64, command: u64) -> Row {
        let mut row = shell(9, "p1", "/a", "zsh");
        if let Row::Terminal(t) = &mut row {
            t.bell_seq = bell;
            t.last_command = (command > 0).then_some(rampant_protocol::CommandEnd {
                seq: command,
                status: Some(0),
            });
        }
        row
    }

    #[test]
    fn a_bell_out_of_view_marks_the_line_until_it_shows() {
        let mut rows = crate::app::tests::rows();
        rows.push(rang(0, 0));
        let mut app = crate::app::tests::connected(rows);
        let now = Instant::now();
        let mut seq = 0;
        let mut send = |app: &mut App, row: Row| {
            seq += 1;
            let event = ClientEvent::Topic {
                handle: TopicHandle(1),
                msg: ServerMsg::Delta {
                    sub: SubId(1),
                    seq,
                    ops: vec![Op::Upsert(Box::new(row))],
                },
            };
            app.update(Event::Sync(event), now);
            app.flush(now);
        };
        assert_eq!(app.sidebar.marks.get(tid(9)), Mark::None);
        send(&mut app, rang(0, 1));
        assert_eq!(app.sidebar.marks.get(tid(9)), Mark::Command);
        let text = crate::screen(&app, 90, 12);
        assert!(text.contains("zsh •"), "{text}");
        send(&mut app, rang(1, 1));
        assert_eq!(app.sidebar.marks.get(tid(9)), Mark::Bell);
        // Showing it clears the mark; a bell while it shows doesn't mark.
        app.select_and_open(Item::Shell(tid(9)), &mut crate::views::Out::default());
        app.update(Event::Tick, now);
        app.flush(now);
        assert_eq!(app.sidebar.marks.get(tid(9)), Mark::None);
        send(&mut app, rang(2, 1));
        assert_eq!(app.sidebar.marks.get(tid(9)), Mark::None);
    }
}
