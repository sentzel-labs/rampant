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
    // Configured popups and scripts.
    if crate::terminal::command::command(app, cmd, out) {
        return true;
    }
    match cmd {
        // A chat shown takes it ([`crate::chat::composer::attach`]).
        Cmd::AttachFiles => out.message(Tone::Plain, "Open a chat to attach files to it"),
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
            let state = crate::palette::State::of(app);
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
            let chooser = crate::pickers::window::Chooser::new(
                &app.sidebar.model,
                &app.sidebar.all,
                current.as_ref(),
            );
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
                let recent = (app.sidebar.opened).of(&root.to_string_lossy()).to_vec();
                Box::new(crate::pickers::files::FilePicker::new(root, label).recent(recent))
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
        // What a chat or a terminal does, asked where neither has the
        // keyboard.
        Cmd::ApproveRequest | Cmd::DenyRequest => out.message(
            Tone::Plain,
            "No agent in view waits for an answer: open its chat first",
        ),
        Cmd::CopyLastCommand
        | Cmd::StepMessage { .. }
        | Cmd::ReopenSideChat
        | Cmd::StopTurn
        | Cmd::ChooseModel
        | Cmd::ChooseMode
        | Cmd::ChooseEffort
        | Cmd::EditQueuedPrompt
        | Cmd::FocusComposer
        | Cmd::Find
        | Cmd::FindNext
        | Cmd::FindPrev => out.message(Tone::Plain, "Give a chat the keyboard first"),
        Cmd::ChooseAgent => out.message(
            Tone::Plain,
            "Only an agent that hasn't started can change its agent",
        ),
        Cmd::TerminalSelectAll | Cmd::TerminalClear | Cmd::SendPrefix | Cmd::TerminalAddToChat => {
            out.message(Tone::Plain, "Show a terminal first")
        }
        // The terminal's font is the host terminal's.
        Cmd::TextLarger | Cmd::TextSmaller | Cmd::TextReset => {
            out.message(Tone::Plain, "The terminal sets the text size")
        }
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

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rampant_keymap::Cmd;

    use crate::app::tests::{connected, rows};
    use crate::sidebar::Item;
    use crate::testing::sid;
    use crate::views::Out;

    /// Every command a config file can name, with one of each numbered.
    const NAMES: &[&str] = &[
        "new-shell-tab",
        "new-shell-in",
        "open-project",
        "new-agent-tab",
        "new-agent-in",
        "split-right",
        "split-down",
        "split-agent-right",
        "split-agent-down",
        "next-tab",
        "prev-tab",
        "last-tab",
        "choose-window",
        "rename-tab",
        "close-tab",
        "close-pane",
        "close-terminal",
        "next-line",
        "prev-line",
        "focus-left",
        "focus-down",
        "focus-up",
        "focus-right",
        "navigate-back",
        "navigate-forward",
        "next-pane",
        "prev-pane",
        "toggle-zoom",
        "swap-prev",
        "swap-next",
        "swap-left",
        "swap-down",
        "swap-up",
        "swap-right",
        "rotate-panes",
        "next-layout",
        "resize-left",
        "resize-down",
        "resize-up",
        "resize-right",
        "toggle-popup",
        "send-prefix",
        "next-attention",
        "search",
        "open-file",
        "search-files",
        "open-in-editor",
        "remove-worktree",
        "clean-up-worktrees",
        "set-up-git",
        "rebase-worktree",
        "merge-worktree",
        "update-main",
        "merge-and-remove-worktree",
        "copy-branch-name",
        "rename-session",
        "copy-session-link",
        "rename-project",
        "set-up-worktrees",
        "mute-project",
        "copy-debug-info",
        "copy-last-command",
        "previous-message",
        "next-message",
        "reopen-side-chat",
        "toggle-focus",
        "toggle-changes",
        "toggle-sidebar",
        "show-processes",
        "open-port",
        "stop-process",
        "select-theme",
        "next-theme",
        "previous-theme",
        "maximise-changes",
        "new-worktree",
        "open-branch",
        "open-config",
        "check-for-updates",
        "whats-new",
        "show-settings",
        "show-diagnostics",
        "show-usage",
        "reveal-logs",
        "open-daemon-log",
        "reveal-data-folder",
        "reveal-crash-reports",
        "copy-support-info",
        "add-project-root",
        "add-server",
        "command-palette",
        "switch-profile",
        "last-profile",
        "switch-project",
        "last-project",
        "move-project-up",
        "move-project-down",
        "find",
        "find-next",
        "find-prev",
        "terminal-select-all",
        "terminal-clear",
        "terminal-add-to-chat",
        "text-larger",
        "text-smaller",
        "text-reset",
        "show-keys",
        "archive-session",
        "restore-session",
        "snooze-session",
        "wake-session",
        "toggle-read",
        "stop-agent",
        "stop-turn",
        "approve-request",
        "deny-request",
        "fork-session",
        "edit-last-prompt",
        "edit-queued-prompt",
        "hand-over",
        "move-to-worktree",
        "choose-model",
        "choose-mode",
        "choose-agent",
        "choose-effort",
        "focus-composer",
        "attach-files",
        "show-history",
        "reveal-in-finder",
        "recently-removed",
        "close-project",
        "annotate-page",
        "toggle-browser-notes",
        "toggle-browser",
        "toggle-device",
        "close-device",
        "look-back-device",
        "inspect-device",
        "choose-device",
        "maximise-browser",
        "clear-browser-data",
        "tab-1",
        "line-1",
    ];

    /// The commands the TUI doesn't have, which the parity checklist
    /// (dev/tui-parity.md) lists as gaps: none now.
    const LACKING: &[&str] = &[];

    /// The commands that say they aren't in the TUI yet, with the sidebar
    /// on a chat that is shown or not.
    fn lacking(shown: bool) -> Vec<&'static str> {
        let mut lacking = Vec::new();
        for name in NAMES {
            let mut app = connected(rows());
            let now = Instant::now();
            if shown {
                let mut out = Out::default();
                app.select_and_open(Item::Session(sid(1)), &mut out);
                app.apply(out);
            }
            let cmd = Cmd::from_name(name).expect("a command");
            let mut out = Out::default();
            app.command(cmd, now, &mut out);
            app.apply(out);
            let said = app.messages.current().map(|m| m.text.clone());
            if said.is_some_and(|m| m.contains("not in the TUI yet")) {
                lacking.push(*name);
            }
        }
        lacking
    }

    #[test]
    fn only_the_known_gaps_are_not_in_the_tui() {
        assert_eq!(lacking(false), LACKING);
        assert_eq!(lacking(true), LACKING);
    }

    fn run(app: &mut crate::app::App, cmd: Cmd) -> Vec<crate::app::Effect> {
        let mut out = Out::default();
        app.command(cmd, Instant::now(), &mut out);
        app.apply(out)
    }

    fn said(app: &crate::app::App) -> Option<String> {
        app.messages.current().map(|m| m.text.clone())
    }

    #[test]
    fn back_and_forward_retrace_the_chats_shown() {
        let mut app = connected(rows());
        for n in [1, 2] {
            let mut out = Out::default();
            app.select_and_open(Item::Session(sid(n)), &mut out);
            app.apply(out);
        }
        assert_eq!(app.opened, Some(Item::Session(sid(2))));
        run(&mut app, Cmd::Navigate { forward: false });
        assert_eq!(app.opened, Some(Item::Session(sid(1))));
        assert_eq!(app.sidebar.selected(), Some(Item::Session(sid(1))));
        run(&mut app, Cmd::Navigate { forward: false });
        assert_eq!(said(&app).as_deref(), Some("Nothing to go back to"));
        assert_eq!(app.opened, Some(Item::Session(sid(1))));
        run(&mut app, Cmd::Navigate { forward: true });
        assert_eq!(app.opened, Some(Item::Session(sid(2))));
        run(&mut app, Cmd::Navigate { forward: true });
        assert_eq!(said(&app).as_deref(), Some("Nothing to go forward to"));
        // Going back and then elsewhere forgets the way forward.
        run(&mut app, Cmd::Navigate { forward: false });
        let mut out = Out::default();
        app.select_and_open(Item::Session(sid(2)), &mut out);
        app.apply(out);
        run(&mut app, Cmd::Navigate { forward: true });
        assert_eq!(said(&app).as_deref(), Some("Nothing to go forward to"));
    }

    #[test]
    fn moving_a_project_is_a_command_too() {
        let mut app = connected(rows());
        run(&mut app, Cmd::StepProject { down: true });
        // The only project listed has nowhere to go.
        assert_eq!(said(&app).as_deref(), Some("It can't move further"));
    }

    #[test]
    fn close_terminal_leaves_a_chat_alone() {
        let mut app = connected(rows());
        let mut out = Out::default();
        app.select_and_open(Item::Session(sid(1)), &mut out);
        app.apply(out);
        let effects = run(&mut app, Cmd::CloseTerminal);
        assert!(
            !(effects.iter()).any(|e| matches!(e, crate::app::Effect::Act { .. })),
            "{effects:?}"
        );
        assert_eq!(
            said(&app).as_deref(),
            Some("The selected pane isn't a terminal")
        );
    }

    #[test]
    fn the_worktree_opens_in_the_editor_and_the_file_manager() {
        let mut app = connected(rows());
        app.sidebar.select(Item::Session(sid(1)));
        for cmd in [Cmd::RevealInFileManager, Cmd::OpenInEditor] {
            let effects = run(&mut app, cmd);
            // An editor of its own runs beside the TUI; a terminal one
            // in a new terminal tab of the worktree, given the path in
            // its environment.
            let runs: Vec<_> =
                (effects.iter())
                    .filter_map(|e| match e {
                        crate::app::Effect::Run(run) => Some(run.args.clone()),
                        crate::app::Effect::Act {
                            action:
                                rampant_protocol::Action::Layout(
                                    rampant_protocol::layout::LayoutAction::Place {
                                        resource:
                                            rampant_protocol::layout::PlaceResource::Command {
                                                env, ..
                                            },
                                        ..
                                    },
                                ),
                            ..
                        } => Some(env.iter().map(|(_, v)| v.clone()).collect()),
                        _ => None,
                    })
                    .collect();
            assert_eq!(runs.len(), 1, "{cmd:?}: {effects:?}");
            assert!(runs[0].iter().any(|a| a == "/a"), "{cmd:?}: {runs:?}");
        }
    }

    #[test]
    fn new_shell_in_lists_every_worktree() {
        let mut app = connected(rows());
        run(&mut app, Cmd::NewShellIn);
        let text = crate::screen(&app, 100, 30);
        assert!(text.contains("New shell in…"), "{text}");
        assert!(text.contains("alpha · "), "{text}");
    }
}
