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
        Cmd::ShowKeys => {
            let keys = crate::palette::keys::Keys::new(&app.keymap, &app.popups());
            out.ui(Ui::Overlay(Box::new(keys)));
        }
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
        Cmd::CommandPalette => {
            let state = crate::palette::State {
                sidebar_hidden: !app.sidebar_shown,
            };
            let palette = crate::palette::Palette::new(
                &app.keymap,
                &app.popups(),
                app.palette.clone(),
                state,
            );
            out.ui(Ui::Overlay(Box::new(palette)));
        }
        Cmd::ChooseWindow => {
            let current = app.opened.as_ref().or(app.sidebar.selected());
            let chooser = crate::pickers::window::Chooser::new(&app.sidebar.model, current);
            out.ui(Ui::Overlay(Box::new(chooser)));
        }
        Cmd::SwitchProject => {
            let here = here_project(app);
            let switcher = crate::pickers::project::Switcher::new(
                &app.sidebar.model,
                app.sync.workspace(),
                here.as_ref(),
            );
            out.ui(Ui::Overlay(Box::new(switcher)));
        }
        Cmd::LastProject => {
            use crate::pickers::project;
            let here = here_project(app);
            let visits = project::visits(app.sync.workspace());
            let last = (project::order(&app.sidebar.model, &visits, here.as_ref()).into_iter())
                .find(|p| Some(p) != here.as_ref() && visits.get(p).is_some());
            match last.and_then(|p| project::destination(&app.sidebar.model, &visits, &p)) {
                Some(item) => app.select_and_open(item, out),
                None => out.message(Tone::Plain, "No other project visited yet"),
            }
        }
        Cmd::OpenProject => {
            let picker = crate::pickers::open_project::OpenProject::new(out);
            out.ui(Ui::Overlay(Box::new(picker)));
        }
        Cmd::AddProjectRoot => {
            let picker = crate::pickers::root::AddRoot::new(out);
            out.ui(Ui::Overlay(Box::new(picker)));
        }
        Cmd::OpenFile | Cmd::SearchFiles => {
            let Some((root, label)) = here_worktree(app) else {
                out.message(Tone::Plain, "Choose a worktree or an agent in one first");
                return true;
            };
            let view: Box<dyn crate::views::View> = if cmd == Cmd::OpenFile {
                Box::new(crate::pickers::files::FilePicker::new(root, label))
            } else {
                Box::new(crate::pickers::text::TextSearch::new(root, label))
            };
            out.ui(Ui::Overlay(view));
        }
        Cmd::Search => {
            let profile = app.sync.workspace().and_then(|w| w.profile.clone());
            let picker = crate::pickers::history::History::new(profile, out);
            out.ui(Ui::Overlay(Box::new(picker)));
        }
        _ => return false,
    }
    true
}

/// The folder of the worktree of what the main pane shows, else of the
/// sidebar's selection, and its label; an agent outside every worktree's,
/// its own.
fn here_worktree(app: &App) -> Option<(std::path::PathBuf, String)> {
    let model = &app.sidebar.model;
    let item = app.opened.as_ref().or(app.sidebar.selected())?;
    let at = match item {
        Item::Worktree(at) => at.clone(),
        Item::Shell(id) => model.shell(*id)?.at.clone(),
        Item::Project(id) => model.project(id)?.worktrees.first()?.at.clone(),
        Item::Session(id) => {
            let s = model.session(*id)?;
            match &s.worktree {
                Some(at) => at.clone(),
                None => {
                    let name = s.cwd.rsplit('/').next().unwrap_or(&s.cwd).to_owned();
                    return Some((s.cwd.clone().into(), name));
                }
            }
        }
        Item::Other => return None,
    };
    let label = model
        .worktree(&at)
        .map_or_else(|| at.path.clone(), |w| w.label.clone());
    Some((at.path.clone().into(), label))
}

/// The project of what the main pane shows, else of the sidebar's
/// selection.
fn here_project(app: &App) -> Option<rampant_protocol::ProjectId> {
    let item = app.opened.as_ref().or(app.sidebar.selected())?;
    crate::pickers::project::project_of(&app.sidebar.model, item)
}
