//! The cards that say what wants the user, opened by a key on the
//! sidebar's cursor and read as a [`sheet`]:
//!
//! - `p` on an agent: its peek ([`peek`]), the last prompt and reply and
//!   what holds it up; on a worktree that merges, the merge's card
//!   ([`merge`]);
//! - `c` on a worktree or its agents: its pull request's card ([`pr`]);
//! - `w` there: the worktree's processes ([`processes`]), as its hover
//!   card has them; the keymap's `show-processes`, `stop-process` and
//!   `open-port` list every worktree's;
//! - `i` on a project: its GitHub inbox ([`inbox`]);
//! - `s`: the status bar's details ([`crate::status::details`]);
//! - `v`: the worktrees waiting for review ([`crate::review`]).

pub mod inbox;
pub mod merge;
pub mod peek;
pub mod pr;
pub mod processes;
pub mod sheet;

use rampant_keymap::{Cmd, Pressed};
use rampant_view::workspace::Selection;

use crate::app::App;
use crate::keys::is;
use crate::sidebar::RowKey;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// How wide text in a sheet is wrapped.
pub const WIDTH: usize = 72;

/// `text` in lines of at most `width` characters, broken between words
/// where it can be; its own line breaks kept.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let mut word = word.to_owned();
            while word.chars().count() > width {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                lines.push(head);
            }
            let len = line.chars().count();
            if len > 0 && len + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        lines.push(line);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The sidebar's keys for what wants the user, on its cursor's row.
/// Returns whether it took the key.
pub fn sidebar_key(app: &mut App, pressed: &Pressed, out: &mut Out) -> bool {
    let cursor = app.sidebar.cursor().cloned();
    if is(pressed, "p") {
        match cursor {
            Some(RowKey::Line(Selection::Agent(id))) => out.ui(Ui::Overlay(peek::open(id))),
            // A worktree's merge has its card.
            Some(RowKey::Card(at))
                if rampant_view::sidebar::merge::of_worktree(&app.sidebar.model, &at).is_some() =>
            {
                out.ui(Ui::Overlay(merge::open(at)))
            }
            _ => out.message(Tone::Plain, "Put the cursor on an agent to peek at it"),
        }
    } else if is(pressed, "c") {
        match app.worktree_target() {
            Some(at) if app.sidebar.model.worktree_pr(&at).is_some() => {
                out.ui(Ui::Overlay(pr::open(at)))
            }
            _ => out.message(Tone::Plain, "No pull request here"),
        }
    } else if is(pressed, "w") {
        match app.worktree_target() {
            Some(at) => out.ui(Ui::Overlay(processes::open(processes::Scope::Worktree(at)))),
            None => out.message(Tone::Plain, "Put the cursor on a worktree"),
        }
    } else if is(pressed, "i") {
        match app.sidebar.cursor_project() {
            Some(id) => out.ui(Ui::Overlay(inbox::open(id))),
            None => out.message(Tone::Plain, "Put the cursor on a project"),
        }
    } else if is(pressed, "s") {
        out.ui(Ui::Overlay(crate::status::details::open(app)));
    } else if is(pressed, "v") {
        out.ui(Ui::Overlay(crate::review::open()));
    } else {
        return false;
    }
    true
}

/// Runs the keymap's commands for processes. Returns whether it did.
pub fn command(cmd: Cmd, out: &mut Out) -> bool {
    let scope = match cmd {
        Cmd::ShowProcesses => processes::Scope::All,
        Cmd::StopProcess => processes::Scope::ToStop,
        Cmd::OpenPort => processes::Scope::Ports,
        _ => return false,
    };
    out.ui(Ui::Overlay(processes::open(scope)));
    true
}

/// Turns banners on or off as the user asked, saying so; the status
/// details show it.
pub(crate) fn set_banners(app: &mut App, on: bool, now: std::time::Instant, out: &mut Out) {
    let said = match app.notifier.set_enabled(on) {
        Err(why) => (Tone::Bad, why),
        Ok(()) if on => (
            Tone::Good,
            format!(
                "Banners on: the terminal is asked to show them ({})",
                app.notifier.osc.flavor.name()
            ),
        ),
        Ok(()) => (Tone::Plain, "Banners off".to_owned()),
    };
    app.messages.show(said.0, said.1, now);
    if app.overlay.is_some() {
        out.ui(Ui::Overlay(crate::status::details::open(app)));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rampant_protocol::{Job, JobOwner, JobRole, JobsSnapshot};

    pub fn job(owner: JobOwner, role: JobRole, pid: i32, footprint: u64) -> Job {
        Job {
            owner,
            worktree: None,
            role,
            run: None,
            pid,
            start_us: 1,
            pgid: pid,
            command: format!("cmd{pid}"),
            procs: Vec::new(),
            cpu: Some(1.),
            cpu5: None,
            footprint,
            growing: false,
            runaway: None,
            dismissed: false,
            ports: Vec::new(),
        }
    }

    pub fn snapshot(jobs: Vec<Job>) -> JobsSnapshot {
        JobsSnapshot {
            daemon_footprint: None,
            sampled_at_ms: 0,
            host: rampant_protocol::Host {
                cpus: 8,
                memory: 16 << 30,
                used: None,
                pressure: None,
            },
            jobs,
            removed: Vec::new(),
        }
    }

    #[test]
    fn text_wraps_between_words() {
        assert_eq!(
            super::wrap("one two three\nfour", 7),
            ["one two", "three", "four"]
        );
        assert_eq!(super::wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    }
}
