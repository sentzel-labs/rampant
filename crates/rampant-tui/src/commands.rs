//! The app's own handlers of the keymap's commands, after the overlay and
//! the main view had theirs ([`View::command`](crate::views::View::command)).
//! A command none of them handles says it isn't in the TUI yet.
//!
//! A command that acts on what is selected or open belongs to the view
//! that shows it; one that moves about the window, here.

use rampant_keymap::Cmd;
use rampant_protocol::layout::Direction;

use crate::app::{App, Focus};
use crate::sidebar::Item;
use crate::status::Tone;
use crate::terminal::NewShell;
use crate::views::{Out, Ui};
use rampant_model::config::PopupScope;

/// Runs `cmd` if the app handles it. Returns whether it did.
pub fn run(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    match cmd {
        Cmd::StepLine { forward } => {
            app.sidebar.step(if forward { 1 } else { -1 });
            app.open_selection(out);
        }
        Cmd::Line(n) => {
            if app.sidebar.select_session(usize::from(n)) {
                app.open_selection(out);
            }
        }
        Cmd::NextAttention => match app.sidebar.next_attention() {
            Some(id) => app.select_and_open(Item::Session(id), out),
            None => out.message(Tone::Plain, "No agent needs you"),
        },
        Cmd::Focus(Direction::Left) if app.sidebar_shown => app.focus = Focus::Sidebar,
        Cmd::Focus(Direction::Right) => app.focus = Focus::Main,
        Cmd::Focus(Direction::Up) if app.focus == Focus::Sidebar => app.sidebar.step(-1),
        Cmd::Focus(Direction::Down) if app.focus == Focus::Sidebar => app.sidebar.step(1),
        Cmd::Focus(_) => {}
        Cmd::ToggleSidebar => {
            app.sidebar_shown = !app.sidebar_shown;
            app.focus = if app.sidebar_shown {
                Focus::Sidebar
            } else {
                Focus::Main
            };
        }
        Cmd::ShowKeys => app.prefix.open_card(),
        Cmd::NewShellTab => {
            match crate::terminal::worktree_of(app.sidebar.selected(), &app.sidebar.model) {
                Some(at) => out.ui(Ui::Open(Box::new(NewShell::shell(at)))),
                None => out.message(Tone::Plain, "Choose a worktree for the shell"),
            }
        }
        Cmd::TogglePopup => {
            let global = (app.sync.workspace().and_then(|w| w.config.as_ref()))
                .is_some_and(|c| c.interaction.popup_shell_scope == PopupScope::Global);
            let at = crate::terminal::worktree_of(app.sidebar.selected(), &app.sidebar.model);
            let at = at.filter(|_| !global);
            out.ui(Ui::Overlay(Box::new(NewShell::popup(at))));
        }
        _ => return false,
    }
    true
}
