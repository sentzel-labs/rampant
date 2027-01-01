//! Which of the palette's commands can't run where the TUI is, and why:
//! one that can't stays
//! listed, dimmed, its reason in place of its keys, and the palette ranks
//! it last.

use rampant_keymap::Cmd;
use rampant_protocol::layout::Binding;

use crate::app::App;

/// What the palette says of a command rampantd must answer while it isn't
/// there.
pub const RAMPANTD_AWAY: &str = "rampantd isn't connected; it can't do that now.";

/// Why `cmd` can't run now, if it can't.
pub fn blocked(app: &App, cmd: Cmd) -> Option<String> {
    // The main view's say first: a server's knows its worktree.
    let ctx = app.ctx(false, std::time::Instant::now());
    if let Some(can) = app.main.can_run(&ctx, cmd) {
        return can.err();
    }
    let why = |text: &str| Some(text.to_owned());
    let can_act = app.sync.state().can_act();
    let sessions = app.session_targets();
    let worktree = app.worktree_target();
    let project = app.project_target();
    let multi = app.sidebar.model.multi();
    match cmd {
        Cmd::SwitchProfile | Cmd::LastProfile if !multi => why("There is only one profile."),
        Cmd::LastProfile if app.shell.last_profile.is_none() => why("No profile before this one."),
        Cmd::OpenFile if worktree.is_none() => why("No worktree is selected to open a file from."),
        Cmd::SearchFiles if worktree.is_none() => {
            why("No worktree is selected to search the files of.")
        }
        Cmd::OpenInEditor | Cmd::RevealInFileManager if worktree.is_none() => {
            why("No worktree is selected to open.")
        }
        Cmd::OpenConfig
            if app
                .sync
                .workspace()
                .and_then(|w| w.config.as_ref())
                .is_none() =>
        {
            why("rampantd hasn't sent the config file's place yet.")
        }
        Cmd::CopyBranchName => match worktree {
            None => why("Not in a git worktree."),
            Some(at) => match app.sidebar.model.worktree(&at) {
                None => why("The selected worktree is no longer listed."),
                Some((_, g)) if g.folder => {
                    why("A folder isn't a git repository: it has no branch to copy.")
                }
                Some((_, g)) if g.detached => why("HEAD is detached: no branch to copy."),
                Some(_) => None,
            },
        },
        // The link is the session's ID, so it needs nothing of rampantd.
        Cmd::CopySessionLink if sessions.len() != 1 => why("No session is shown."),
        Cmd::CopySessionLink => None,
        Cmd::OpenPort if ports(app) == 0 => why("Nothing listens on a port."),
        Cmd::StopProcess if !can_act => {
            why("rampantd isn't connected; nothing can be stopped now.")
        }
        Cmd::StopProcess if stoppable(app) == 0 => why("Nothing Rampant can stop is running."),
        Cmd::TogglePopup if worktree.is_none() => {
            why("A popup shell opens in a worktree, and this selection has none.")
        }
        Cmd::CloseTerminal | Cmd::TerminalSelectAll | Cmd::TerminalClear
            if !shows_terminal(app) =>
        {
            why("No terminal is shown.")
        }
        cmd if acts(cmd) && !can_act => why(RAMPANTD_AWAY),
        Cmd::RenameSession
        | Cmd::ArchiveSession
        | Cmd::SnoozeSession
        | Cmd::WakeSession
        | Cmd::ToggleRead
        | Cmd::StopAgent
        | Cmd::CopyDebugInfo
        | Cmd::ForkSession
        | Cmd::HandOver
        | Cmd::MoveToWorktree
            if sessions.is_empty() =>
        {
            why("No session is shown.")
        }
        Cmd::WakeSession
            if !(sessions.iter())
                .filter_map(|id| app.sidebar.model.agent(*id))
                .any(|a| a.snoozed()) =>
        {
            why("It isn't snoozed.")
        }
        Cmd::RenameProject | Cmd::MuteProject | Cmd::SetUpWorktrees if project.is_none() => {
            why("No project is selected.")
        }
        Cmd::NewShellTab | Cmd::NewAgentTab if worktree.is_none() && project.is_none() => {
            why("No worktree is selected.")
        }
        _ => None,
    }
}

/// Whether running `cmd` asks rampantd.
fn acts(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::NewShellTab
            | Cmd::NewAgentTab
            | Cmd::NewWorktree
            | Cmd::OpenBranch
            | Cmd::OpenProject
            | Cmd::RenameSession
            | Cmd::RenameProject
            | Cmd::MuteProject
            | Cmd::ArchiveSession
            | Cmd::RestoreSession
            | Cmd::SnoozeSession
            | Cmd::WakeSession
            | Cmd::ToggleRead
            | Cmd::StopAgent
            | Cmd::CopyDebugInfo
            | Cmd::ForkSession
            | Cmd::HandOver
            | Cmd::MoveToWorktree
            | Cmd::SetUpWorktrees
            | Cmd::CleanUpWorktrees
            | Cmd::SwitchProfile
            | Cmd::LastProfile
            | Cmd::ShowHistory
            | Cmd::ShowUsage
            | Cmd::ShowMetrics
            | Cmd::ShowTasks
    )
}

fn ports(app: &App) -> usize {
    crate::status::bar::jobs(&app.sync)
        .map_or(0, |s| rampant_view::resources::Ports::every(s).len())
}

fn stoppable(app: &App) -> usize {
    crate::status::bar::jobs(&app.sync).map_or(0, |s| rampant_view::resources::to_stop(s).len())
}

fn shows_terminal(app: &App) -> bool {
    app.shown_window()
        .is_some_and(|(_, w)| matches!(w.root.binding(w.selected), Some(Binding::Terminal { .. })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{connected, rows};
    use crate::sidebar::Item;
    use crate::testing::sid;

    #[test]
    fn commands_say_why_they_can_t_run_here() {
        let mut app = connected(rows());
        assert_eq!(
            blocked(&app, Cmd::SwitchProfile).as_deref(),
            Some("There is only one profile.")
        );
        assert_eq!(
            blocked(&app, Cmd::OpenPort).as_deref(),
            Some("Nothing listens on a port.")
        );
        // An agent in the sidebar: what acts on a session can.
        app.sidebar.select(Item::Session(sid(1)));
        assert_eq!(blocked(&app, Cmd::ArchiveSession), None);
        assert_eq!(blocked(&app, Cmd::CopySessionLink), None);
        assert_eq!(
            blocked(&app, Cmd::WakeSession).as_deref(),
            Some("It isn't snoozed.")
        );
        // rampantd away, what asks it can't; copying a link still can.
        let now = std::time::Instant::now();
        let lost = rampant_client::Event::State(rampant_client::ConnState::Connecting);
        app.update(crate::event::Event::Sync(lost), now);
        app.flush(now);
        assert_eq!(
            blocked(&app, Cmd::ArchiveSession).as_deref(),
            Some(RAMPANTD_AWAY)
        );
        assert_eq!(blocked(&app, Cmd::CopySessionLink), None);
    }
}
