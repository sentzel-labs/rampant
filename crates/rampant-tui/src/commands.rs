//! The app's own handlers of the keymap's commands, after the overlay and
//! the main view had theirs ([`View::command`](crate::views::View::command)).
//! A command none of them handles says it isn't in the TUI yet.
//!
//! A command that acts on what is selected or open belongs to the view
//! that shows it; one that moves about the window, or acts on the sidebar's
//! rows, is the shell's ([`crate::shell::commands`]).

use rampant_keymap::Cmd;

use crate::app::App;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::terminal::NewShell;
use crate::views::{Out, Ui};
use rampant_model::config::PopupScope;

/// Runs `cmd` if the app handles it. Returns whether it did.
pub fn run(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    if crate::shell::commands::run(app, cmd, std::time::Instant::now(), out) {
        return true;
    }
    if crate::remote::command(app, cmd, out) {
        return true;
    }
    // Worktree operations, new agents, fork, hand over, move and rewind.
    if crate::worktree::command(app, cmd, out) {
        return true;
    }
    // Settings, themes, diagnostics, support and updates.
    if crate::settings::commands::run(app, cmd, out) {
        return true;
    }
    // History, the archive and usage.
    if crate::history::commands::run(app, cmd, out) {
        return true;
    }
    match cmd {
        Cmd::ShowKeys => {
            let keys = crate::palette::keys::Keys::new(&app.keymap, &app.popups());
            out.ui(Ui::Overlay(Box::new(keys)));
        }
        Cmd::TogglePopup => {
            let global = (app.sync.workspace().and_then(|w| w.config.as_ref()))
                .is_some_and(|c| c.interaction.popup_shell_scope == PopupScope::Global);
            let selected = app.sidebar.selected();
            let at = crate::terminal::worktree_of(selected.as_ref(), &app.sidebar.model);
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
            let current = app.here();
            let chooser =
                crate::pickers::window::Chooser::new(&app.sidebar.model, current.as_ref());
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
        Cmd::ToggleChanges | Cmd::MaximiseChanges => {
            let item = app.here();
            let model = &app.sidebar.model;
            let at = crate::terminal::worktree_of(item.as_ref(), model);
            let recipient = match &item {
                Some(Item::Session(id)) => Some(*id),
                _ => None,
            };
            match at {
                Some(at) => {
                    let view = crate::changes::ChangesView::new(at, recipient, item);
                    out.ui(Ui::Open(Box::new(view)));
                }
                None => out.message(Tone::Plain, "Choose a worktree or an agent in one first"),
            }
        }
        Cmd::Search => {
            let profile = app.sync.workspace().and_then(|w| w.profile.clone());
            let picker = crate::pickers::history::History::new(profile, out);
            out.ui(Ui::Overlay(Box::new(picker)));
        }
        // Pages and devices, which open in other programs.
        Cmd::ToggleBrowser
        | Cmd::MaximiseBrowser
        | Cmd::ClearBrowserData
        | Cmd::AnnotatePage
        | Cmd::ToggleBrowserNotes
        | Cmd::ToggleDevice
        | Cmd::ChooseDevice
        | Cmd::CloseDevice
        | Cmd::LookBackDevice
        | Cmd::InspectDevice => return crate::external::command(app, cmd, out),
        _ => return crate::attention::command(cmd, out),
    }
    true
}

/// The folder of the worktree of what the main pane shows, else of the
/// sidebar's selection, and its label; an agent outside every worktree's,
/// its own.
fn here_worktree(app: &App) -> Option<(std::path::PathBuf, String)> {
    let model = &app.sidebar.model;
    let item = app.here()?;
    let at = match &item {
        Item::Session(id) => {
            let s = model.agent(*id)?;
            match &s.worktree {
                Some(at) => at.clone(),
                None => {
                    let name = s.cwd.rsplit('/').next().unwrap_or(&s.cwd).to_owned();
                    return Some((s.cwd.clone().into(), name));
                }
            }
        }
        _ => crate::terminal::worktree_of(Some(&item), model)?,
    };
    let label = model
        .worktree(&at)
        .map_or_else(|| at.path.clone(), |(_, w)| w.label.clone());
    Some((at.path.clone().into(), label))
}

/// The project of what the main pane shows, else of the sidebar's
/// selection.
fn here_project(app: &App) -> Option<rampant_protocol::ProjectId> {
    let item = app.here()?;
    crate::pickers::project::project_of(&app.sidebar.model, &item)
}
