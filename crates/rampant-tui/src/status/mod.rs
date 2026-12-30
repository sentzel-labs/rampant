//! The footer: the connection to rampantd, a brief message, and the keys
//! the prefix offers.
//!
//! [`connection`] says where the connection stands, as the desktop app's
//! status does, from [`SyncState`]'s own words ([`SyncState::launch_line`],
//! [`refusal_text`], [`recovering_line`](rampant_client::sync::state::recovering_line)).
//! [`Messages`] keeps one short message for a few seconds, as a command
//! the TUI doesn't have yet leaves. [`Counts`] says how many sessions
//! there are and which want the user, as the desktop app's agents item
//! does, beside the focused worktree's branch and pull request.

use std::time::{Duration, Instant};

use rampant_client::ConnState;
use rampant_client::sync::state::{SyncState, refusal_text};
use rampant_keymap::card;
use rampant_protocol::DaemonPhase;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use rampant_view::sidebar::model::{AgentRow, SidebarModel};
use rampant_view::sidebar::traversal::Key;
use rampant_view::sidebar::{StatusGlyph, agent_status};

use crate::app::App;
use crate::theme::Theme;

/// How a status reads: its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Busy,
    Bad,
    Plain,
}

impl Tone {
    pub fn style(self, theme: &Theme) -> ratatui::style::Style {
        let s = theme.scheme;
        match self {
            Self::Good => theme.fg(s.done),
            Self::Busy => theme.fg(s.wait),
            Self::Bad => theme.fg(s.fail),
            Self::Plain => theme.fg(s.soft),
        }
    }
}

/// Where the connection to rampantd stands, in a few words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub tone: Tone,
    pub text: String,
}

pub fn connection(state: &SyncState) -> Connection {
    let say = |tone, text: &str| Connection {
        tone,
        text: text.to_owned(),
    };
    match state.conn() {
        ConnState::Incompatible(reason) => return say(Tone::Bad, &refusal_text(reason)),
        ConnState::CrashLoop { detail } => return say(Tone::Bad, detail),
        _ => {}
    }
    if let Some(DaemonPhase::Failed { .. }) = state.phase() {
        return say(Tone::Bad, "rampantd failed to start; see `rampant doctor`");
    }
    if state.locked() {
        return say(
            Tone::Busy,
            "Waiting for another Rampant window to let go of this channel…",
        );
    }
    if state.connected() && state.settled() {
        if let Some(build) = state.newer_installed() {
            let short: String = build.chars().take(12).collect();
            return say(
                Tone::Busy,
                &format!("Connected to a newer rampantd ({short}); restart to update"),
            );
        }
        return say(Tone::Good, "Connected");
    }
    if let Some(line) = state.launch_line() {
        return say(Tone::Busy, &line);
    }
    match state.error() {
        Some(error) => say(Tone::Bad, error.lines().next().unwrap_or(error)),
        None => say(Tone::Busy, "Connecting to rampantd…"),
    }
}

/// The sessions the status bar counts, as the desktop app's agents item
/// and its card group them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The sessions not archived, with a process or not.
    pub sessions: usize,
    pub needs_you: usize,
    /// At work, or finished while its subagents still work.
    pub working: usize,
    /// Finished with nobody having read it.
    pub unread: usize,
}

impl Counts {
    pub fn of(model: &SidebarModel) -> Self {
        model.agents().fold(Self::default(), |mut all, row| {
            all.sessions += 1;
            match group(row) {
                Some(Group::NeedsYou) => all.needs_you += 1,
                Some(Group::Working) => all.working += 1,
                Some(Group::Unread) => all.unread += 1,
                None => {}
            }
            all
        })
    }

    /// What the bar says of them: the sessions, then each group with any.
    pub fn text(self) -> Vec<(Tone, String)> {
        let mut out = vec![(
            Tone::Plain,
            match self.sessions {
                1 => "1 session".to_owned(),
                n => format!("{n} sessions"),
            },
        )];
        for (n, tone, what) in [
            (self.needs_you, Tone::Busy, "need you"),
            (self.working, Tone::Good, "working"),
            (self.unread, Tone::Plain, "unread"),
        ] {
            if n > 0 {
                out.push((tone, format!("{n} {what}")));
            }
        }
        out
    }
}

enum Group {
    NeedsYou,
    Working,
    Unread,
}

/// The group of `row`, as the desktop app's card has it; `None` for an
/// idle one.
fn group(row: &AgentRow) -> Option<Group> {
    let works = agent_status(Some(row)).0 == StatusGlyph::Running || !row.subagents.is_empty();
    match Key::of(row) {
        Some(Key::NeedsYou(..)) => Some(Group::NeedsYou),
        _ if works => Some(Group::Working),
        Some(Key::Unread(..)) => Some(Group::Unread),
        None => None,
    }
}

/// The focused worktree's branch and pull request, for the bar.
fn focused(app: &App) -> Option<String> {
    let worktree = app.selected_worktree()?;
    let (_, group) = app.sidebar.model.worktree(&worktree)?;
    Some(match &group.pr {
        Some(pr) => format!("⎇ {} #{}", group.label, pr.number),
        None => format!("⎇ {}", group.label),
    })
}

/// How long a message stays.
pub const MESSAGE_FOR: Duration = Duration::from_secs(4);

/// The brief message the footer shows, if any.
#[derive(Clone, Debug, Default)]
pub struct Messages {
    shown: Option<(Connection, Instant)>,
}

impl Messages {
    /// Shows `text` until [`MESSAGE_FOR`] after `now`.
    pub fn show(&mut self, tone: Tone, text: impl Into<String>, now: Instant) {
        self.shown = Some((
            Connection {
                tone,
                text: text.into(),
            },
            now + MESSAGE_FOR,
        ));
    }

    /// Drops the message once its time is up. Returns whether it did.
    pub fn expire(&mut self, now: Instant) -> bool {
        let over = self.shown.as_ref().is_some_and(|(_, until)| now >= *until);
        if over {
            self.shown = None;
        }
        over
    }

    pub fn current(&self) -> Option<&Connection> {
        self.shown.as_ref().map(|(m, _)| m)
    }

    /// When the message goes, so the loop wakes for it.
    pub fn deadline(&self) -> Option<Instant> {
        self.shown.as_ref().map(|(_, until)| *until)
    }
}

/// Draws the footer: the connection on the left, then the message or what
/// the armed prefix waits for, and the keys to remember on the right.
pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let theme = &app.theme;
    buf.set_style(area, theme.bar());
    let conn = connection(app.sync.state());
    let dot = match conn.tone {
        Tone::Good => "●",
        Tone::Bad => "✗",
        _ => "◌",
    };
    let mut left = vec![
        Span::raw(" "),
        Span::styled(dot, conn.tone.style(theme)),
        Span::raw(" "),
        Span::styled(conn.text, conn.tone.style(theme)),
    ];
    let keymap = &app.keymap;
    let prefix = keymap.prefix_label();
    if app.prefix.is_armed() {
        left.push(Span::styled("  │  ", theme.faint()));
        match app.prefix.leader() {
            Some(leader) => {
                let (title, entries, escape) = card::after_leader(keymap, leader);
                left.push(Span::styled(title, theme.accent()));
                for (keys, text) in entries {
                    left.push(Span::raw("  "));
                    left.push(Span::styled(format!(" {} ", keys.join(" ")), theme.key()));
                    left.push(Span::styled(format!(" {text}"), theme.text()));
                }
                left.push(Span::raw("  "));
                left.push(Span::styled(" Esc ", theme.key()));
                left.push(Span::styled(format!(" {escape}"), theme.muted()));
            }
            None => {
                left.push(Span::styled(format!("{prefix} …"), theme.accent()));
                if let Some(key) = card::card_key(keymap).filter(|_| !app.prefix.card_open()) {
                    left.push(Span::raw("  "));
                    left.push(Span::styled(format!(" {key} "), theme.key()));
                    left.push(Span::styled(" every key", theme.muted()));
                }
            }
        }
    } else if let Some(message) = app.messages.current() {
        left.push(Span::styled("  │  ", theme.faint()));
        left.push(Span::styled(
            message.text.clone(),
            message.tone.style(theme),
        ));
    }
    let left = Line::from(left);
    let left_width = left.width() as u16;
    Paragraph::new(left).render(area, buf);
    if app.prefix.is_armed() {
        return;
    }
    let mut facts = Vec::new();
    if app.sync.state().connected() && app.sidebar.built() {
        let fact = |facts: &mut Vec<Span<'static>>, tone: Tone, text: String| {
            facts.push(Span::styled(text, tone.style(theme)));
            facts.push(Span::styled("  ·  ", theme.faint()));
        };
        if let Some(at) = focused(app) {
            fact(&mut facts, Tone::Plain, at);
        }
        for (tone, text) in Counts::of(&app.sidebar.model).text() {
            fact(&mut facts, tone, text);
        }
        facts.pop();
        facts.push(Span::raw("   "));
    }
    let mut right = Vec::new();
    if keymap.prefix_key.is_some() {
        right.push(Span::styled(format!(" {prefix} ? "), theme.key()));
        right.push(Span::styled(" keys  ", theme.muted()));
    }
    right.push(Span::styled(" q ", theme.key()));
    right.push(Span::styled(" quit ", theme.muted()));
    let mut right = Line::from(right);
    let with_facts = Line::from(
        facts
            .into_iter()
            .chain(right.spans.clone())
            .collect::<Vec<_>>(),
    );
    if area.width >= with_facts.width() as u16 + left_width + 2 {
        right = with_facts;
    }
    let width = right.width() as u16;
    if area.width >= width + left_width + 2 {
        let at = Rect {
            x: area.x + area.width - width,
            width,
            ..area
        };
        Paragraph::new(right).render(at, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_client::{Event, Incompatible};
    use rampant_protocol::Refusal;

    #[test]
    fn a_fresh_state_is_connecting() {
        let state = SyncState::default();
        let c = connection(&state);
        assert_eq!(c.tone, Tone::Busy);
        assert_eq!(c.text, "Connecting to rampantd…");
    }

    #[test]
    fn a_refusal_says_why() {
        let mut state = SyncState::default();
        state.apply(Event::State(ConnState::Incompatible(
            Incompatible::Refused(Refusal::UiLocked {}),
        )));
        let c = connection(&state);
        assert_eq!(c.tone, Tone::Bad);
        assert!(c.text.contains("Another Rampant window"), "{}", c.text);
    }

    #[test]
    fn a_failed_connection_says_its_error() {
        let mut state = SyncState::default();
        state.apply(Event::State(ConnState::Connecting));
        state.apply(Event::ConnectFailed("no socket\nmore".into()));
        state.apply(Event::State(ConnState::Disconnected));
        assert_eq!(connection(&state).text, "no socket");
    }

    #[test]
    fn the_counts_group_sessions_as_the_agents_card_does() {
        use crate::testing::{project, session, worktree};
        use rampant_protocol::SessionStatus;
        let app = crate::app::tests::connected(vec![
            project("p1", "alpha"),
            worktree("p1", "/a", Some("main"), true),
            session(1, Some(("p1", "/a")), "one", SessionStatus::Idle {}),
            session(2, Some(("p1", "/a")), "two", SessionStatus::Working {}),
        ]);
        let counts = Counts::of(&app.sidebar.model);
        assert_eq!(
            (counts.sessions, counts.working, counts.needs_you),
            (2, 1, 0)
        );
        let text: Vec<_> = counts.text().into_iter().map(|(_, t)| t).collect();
        assert_eq!(text, ["2 sessions", "1 working"]);
        let screen = crate::screen(&app, 120, 12);
        let footer = screen.lines().last().unwrap();
        assert!(footer.contains("2 sessions  ·  1 working"), "{footer}");
    }

    #[test]
    fn a_message_goes_after_its_time() {
        let now = Instant::now();
        let mut messages = Messages::default();
        messages.show(Tone::Plain, "hi", now);
        assert!(!messages.expire(now + Duration::from_secs(1)));
        assert_eq!(messages.current().map(|m| m.text.as_str()), Some("hi"));
        assert!(messages.expire(now + MESSAGE_FOR));
        assert!(messages.current().is_none());
    }
}
