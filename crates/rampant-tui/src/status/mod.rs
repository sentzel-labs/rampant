//! The footer: the status bar, a brief message, and the keys the prefix
//! offers; and over everything on request, the bar's details.
//!
//! The bar is the desktop app's ([`bar`]): the connection to rampantd, the
//! sessions and those that want the user, what Rampant's processes use,
//! the shown worktree's branch and pull request, plan usage with its pace,
//! the updater's word and the user's own items ([`items`]), each where the
//! config's `status_bar.left` and `.right` put it, in a row or two
//! ([`height`]). Where the desktop app shows a card on hover, the details
//! ([`details`]) list it all, with what can be done to each.
//!
//! [`connection`] says where the connection stands, as the desktop app's
//! status does, from [`SyncState`]'s own words ([`SyncState::launch_line`],
//! [`refusal_text`], [`recovering_line`](rampant_client::sync::state::recovering_line)).
//! [`Messages`] keeps one short message for a few seconds, as a command
//! the TUI doesn't have yet leaves. [`Counts`] says how many sessions
//! there are and which want the user, as the desktop app's agents item
//! and its card group them.

pub mod bar;
pub mod details;
pub mod items;

pub use bar::{Status, TOPICS};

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

pub(crate) enum Group {
    NeedsYou,
    Working,
    Unread,
}

/// The group of `row`, as the desktop app's card has it; `None` for an
/// idle one.
pub(crate) fn group(row: &AgentRow) -> Option<Group> {
    let works = agent_status(Some(row)).0 == StatusGlyph::Running || !row.subagents.is_empty();
    match Key::of(row) {
        Some(Key::NeedsYou(..)) => Some(Group::NeedsYou),
        _ if works => Some(Group::Working),
        Some(Key::Unread(..)) => Some(Group::Unread),
        None => None,
    }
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

/// The rows the footer takes at `width` in a window `height` rows tall:
/// one while the bar and the keys fit side by side, else two, the bar
/// over the keys, where the window has room for it.
pub fn height(app: &App, width: u16, height: u16) -> u16 {
    if height < TWO_ROWS_FROM {
        return 1;
    }
    let state = bar::derive(app, now_ms());
    let [left, right] = bar::parts(app, &state);
    let need = joined_width(&left) + joined_width(&right) + line_width(&hints(app)) + 4;
    if need <= usize::from(width) { 1 } else { 2 }
}

/// The least window height a two-row footer is drawn in.
const TWO_ROWS_FROM: u16 = 12;

/// What parts are set apart by.
const GAP: &str = "  ·  ";

fn now_ms() -> i64 {
    rampant_core::clock::now_ms()
}

fn line_width(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

fn joined_width(parts: &[bar::Part]) -> usize {
    let gaps = parts.len().saturating_sub(1) * GAP.chars().count();
    parts.iter().map(bar::Part::width).sum::<usize>() + gaps
}

/// `parts` with gaps between, as many as fit in `room` from the first,
/// those that say something is wrong kept first.
fn join(parts: Vec<bar::Part>, room: usize, theme: &Theme) -> Vec<Span<'static>> {
    let mut parts = parts;
    while joined_width(&parts) > room && !parts.is_empty() {
        // The last that isn't trouble goes first; then the last.
        let trouble = |p: &bar::Part| {
            matches!(
                p.slot,
                rampant_view::status::Slot::Own(
                    rampant_view::status::Own::DiskFull | rampant_view::status::Own::NoSkill
                )
            )
        };
        let at = (parts.iter().rposition(|p| !trouble(p))).unwrap_or(parts.len() - 1);
        parts.remove(at);
    }
    let mut spans = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(GAP, theme.faint()));
        }
        spans.extend(part.spans);
    }
    spans
}

/// The keys to remember, at the right.
fn hints(app: &App) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let keymap = &app.keymap;
    let mut right = Vec::new();
    if app.focus == crate::app::Focus::Sidebar && app.sidebar_shown && app.overlay.is_none() {
        right.push(Span::styled(" s ", theme.key()));
        right.push(Span::styled(" status  ", theme.muted()));
    }
    if keymap.prefix_key.is_some() {
        right.push(Span::styled(
            format!(" {} ? ", keymap.prefix_label()),
            theme.key(),
        ));
        right.push(Span::styled(" keys  ", theme.muted()));
    }
    right.push(Span::styled(" q ", theme.key()));
    right.push(Span::styled(" quit ", theme.muted()));
    right
}

/// What the armed prefix waits for, else the message, if either shows.
fn lead(app: &App) -> Option<Vec<Span<'static>>> {
    let theme = &app.theme;
    let keymap = &app.keymap;
    let mut lead = Vec::new();
    if app.prefix.is_armed() {
        match app.prefix.leader() {
            Some(leader) => {
                let (title, entries, escape) = card::after_leader(keymap, leader);
                lead.push(Span::styled(title, theme.accent()));
                for (keys, text) in entries {
                    lead.push(Span::raw("  "));
                    lead.push(Span::styled(format!(" {} ", keys.join(" ")), theme.key()));
                    lead.push(Span::styled(format!(" {text}"), theme.text()));
                }
                lead.push(Span::raw("  "));
                lead.push(Span::styled(" Esc ", theme.key()));
                lead.push(Span::styled(format!(" {escape}"), theme.muted()));
            }
            None => {
                let prefix = keymap.prefix_label();
                lead.push(Span::styled(format!("{prefix} …"), theme.accent()));
                if let Some(key) = card::card_key(keymap).filter(|_| !app.prefix.card_open()) {
                    lead.push(Span::raw("  "));
                    lead.push(Span::styled(format!(" {key} "), theme.key()));
                    lead.push(Span::styled(" every key", theme.muted()));
                }
            }
        }
        return Some(lead);
    }
    let message = app.messages.current()?;
    lead.push(Span::styled(
        message.text.clone(),
        message.tone.style(theme),
    ));
    Some(lead)
}

/// Draws `left` from the left of `area` and `right` against its right
/// edge, if it fits beside.
fn line(area: Rect, left: Vec<Span<'static>>, right: Vec<Span<'static>>, buf: &mut Buffer) {
    let mut spans = vec![Span::raw(" ")];
    spans.extend(left);
    let left = Line::from(spans);
    let left_width = left.width();
    Paragraph::new(left).render(area, buf);
    let mut right = right;
    right.push(Span::raw(" "));
    let right = Line::from(right);
    let width = right.width();
    if usize::from(area.width) >= width + left_width + 2 {
        let at = Rect {
            x: area.x + area.width - width as u16,
            width: width as u16,
            ..area
        };
        Paragraph::new(right).render(at, buf);
    }
}

/// Draws the footer, a row or two ([`height`]): the status bar's parts
/// from the config's `status_bar.left` and `.right`, as the desktop app's
/// bar has them, the keys to remember, and the message or what the armed
/// prefix waits for.
pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let theme = &app.theme;
    buf.set_style(area, theme.bar());
    if area.height == 0 {
        return;
    }
    let state = bar::derive(app, now_ms());
    let [mut left, right] = bar::parts(app, &state);
    let lead = lead(app);
    let width = usize::from(area.width).saturating_sub(2);
    let armed = app.prefix.is_armed();
    // The connection, and the message or what the armed prefix waits for
    // after it, are on the last row; the rest is over them on two rows.
    let is_conn = |p: &bar::Part| {
        p.slot
            == rampant_view::status::Slot::Own(rampant_view::status::Own::Part(
                rampant_model::config::BarPart::Connection,
            ))
    };
    if area.height >= 2 {
        let [top, bottom] = ratatui::layout::Layout::vertical([
            ratatui::layout::Constraint::Length(1),
            ratatui::layout::Constraint::Length(1),
        ])
        .areas(Rect { height: 2, ..area });
        let conn = left.first().is_some_and(is_conn).then(|| left.remove(0));
        let right_width = joined_width(&right);
        let left = join(left, width.saturating_sub(right_width + 2), theme);
        let right = join(right, width.saturating_sub(line_width(&left) + 2), theme);
        line(top, left, right, buf);
        let mut spans = conn.map(|p| p.spans).unwrap_or_default();
        if let Some(lead) = lead {
            if !spans.is_empty() {
                spans.push(Span::styled("  │  ", theme.faint()));
            }
            spans.extend(lead);
        }
        let hints = if armed { Vec::new() } else { hints(app) };
        line(bottom, spans, hints, buf);
        return;
    }
    // One row: the message, or what the armed prefix waits for, follows the
    // connection in place of the other parts.
    if let Some(lead) = lead {
        let conn = left.first().is_some_and(is_conn).then(|| left.remove(0));
        let mut spans = conn.map(|p| p.spans).unwrap_or_default();
        if !spans.is_empty() {
            spans.push(Span::styled("  │  ", theme.faint()));
        }
        spans.extend(lead);
        let hints = if armed { Vec::new() } else { hints(app) };
        line(area, spans, hints, buf);
        return;
    }
    // The left first, then as much of the right as fits beside it.
    let hints = hints(app);
    let room = width.saturating_sub(line_width(&hints) + 2);
    let left = join(left, room, theme);
    let mut right = join(right, room.saturating_sub(line_width(&left) + 5), theme);
    if !right.is_empty() {
        right.push(Span::raw("   "));
    }
    right.extend(hints);
    line(area, left, right, buf);
}

#[cfg(test)]
mod tests_bar;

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
        assert!(
            footer.contains("● Connected  ·  2 sessions · 1 working"),
            "{footer}"
        );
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
