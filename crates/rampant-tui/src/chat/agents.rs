//! The agents dock above the composer, as the desktop's: the session's
//! subagents that haven't ended, one row each, under a header that counts
//! them. A row says what its agent was asked, its model and effort, what
//! it is doing this second, its step tape ([`tape`]) and how long it has
//! worked.
//!
//! With the dock focused (Tab goes round to it), ↑↓ pick a row, Enter
//! opens its agent's own transcript in the agent pane ([`pane`]), `x`
//! stops it where the harness can stop a subagent, and Space folds the
//! list under its header.

pub mod pane;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use rampant_model::{
    ActionId, LiveState, OpenRequest, Request, SessionId, StepKind, StepMark, SubagentPhase, TaskId,
};
use rampant_protocol::{ActResult, Action};
use rampant_view::subagents::{self, Subagent, Tape};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::Data;
use super::timeline::lines::ellipsis;
use crate::keys::is;
use crate::status::Tone;
use crate::style::Styles;
use crate::views::{Key, Out};

/// The ticks a dock row's tape shows at most.
pub const COMPACT_TICKS: usize = subagents::agents::COMPACT_TICKS;

/// The spinner's frames, a tenth of a second each, as the sidebar's.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The session's subagents as its harness tells them, in the order they
/// started.
pub fn all(data: &Data) -> Vec<Subagent> {
    let live = data.live.map(|l| &l.state);
    let rows = data.main.into_iter().flat_map(|v| v.rows.values());
    let mut all = subagents::subagents(live, rows);
    let models = data.live.map_or(&[][..], |l| l.models());
    for agent in &mut all {
        agent.name_model(data.harness, models);
        agent.openable &= data.harness.caps().subagent_items;
        agent.settle_starting(data.harness.tells_steps());
    }
    all
}

/// Those of [`all`] that haven't ended.
pub fn live(data: &Data) -> Vec<Subagent> {
    let mut live = all(data);
    live.retain(Subagent::is_live);
    live
}

/// The header's counts of `live`, those waiting on the user first, and
/// whether each waits: "1 needs approval", "2 need approval", "2 working".
pub fn dock_counts(live: &[Subagent]) -> Vec<(String, bool)> {
    let asking = (live.iter())
        .filter(|a| a.phase == SubagentPhase::NeedsApproval)
        .count();
    let working = live.len() - asking;
    [
        (asking > 0).then(|| {
            let needs = if asking == 1 { "needs" } else { "need" };
            (format!("{asking} {needs} approval"), true)
        }),
        (working > 0).then(|| (format!("{working} working"), false)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// What `agent`'s row calls its task: its title, else its brief's first
/// line, else nothing, as for a launch whose input is still being
/// written, whose row then leads with its name.
pub fn row_title(agent: &Subagent) -> Option<String> {
    let title = agent.title.trim();
    if !title.is_empty() {
        return Some(title.to_owned());
    }
    (agent.prompt.as_deref())
        .and_then(|p| p.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(str::to_owned)
}

/// What `agent` is doing this second, as words and, where it waits on a
/// command, that command on one line. `asks` is the open request
/// attributed to it.
pub fn doing(agent: &Subagent, asks: Option<&OpenRequest>) -> (String, Option<String>) {
    match agent.phase {
        SubagentPhase::Starting => ("Starting up".into(), None),
        SubagentPhase::NeedsApproval => {
            let command = asks.and_then(|open| match &open.req {
                Request::Approval { tool, input, .. } => Some(
                    (input.get("command").and_then(|c| c.as_str()))
                        .map(rampant_model::command_line)
                        .filter(|c| !c.is_empty())
                        .unwrap_or_else(|| tool.clone()),
                ),
                _ => None,
            });
            match command {
                Some(command) => ("Waiting for you to allow".into(), Some(command)),
                None => ("Waiting for your approval".into(), None),
            }
        }
        _ => (agent.activity.clone().unwrap_or_default(), None),
    }
}

/// The open request `agent` asks, if any.
fn asks<'a>(agent: &Subagent, live: Option<&'a LiveState>) -> Option<&'a OpenRequest> {
    let task = agent.task.as_ref()?;
    (live?.open_requests.iter()).find(|open| open.req.subagent() == Some(task))
}

/// The glyph of an agent in `phase` at `now_ms`, and its style.
pub fn phase_glyph(styles: &Styles, phase: SubagentPhase, now_ms: i64) -> Span<'static> {
    let s = styles.colors;
    let (glyph, color) = match phase {
        SubagentPhase::Starting | SubagentPhase::Working => {
            (SPINNER[(now_ms / 100).rem_euclid(10) as usize], s.run)
        }
        SubagentPhase::NeedsApproval => ("!", s.wait),
        SubagentPhase::Finished => ("✓", s.muted),
        SubagentPhase::Failed => ("✗", s.fail),
        SubagentPhase::Stopped => ("◌", s.wait),
    };
    Span::styled(glyph, styles.fg(color))
}

/// The style a phase is told in, in words.
pub fn phase_style(styles: &Styles, phase: SubagentPhase) -> Style {
    let s = styles.colors;
    styles.fg(match phase {
        SubagentPhase::Starting | SubagentPhase::Working => s.run,
        SubagentPhase::NeedsApproval | SubagentPhase::Stopped => s.wait,
        SubagentPhase::Finished => s.muted,
        SubagentPhase::Failed => s.fail,
    })
}

/// The step tape: a tick per step, newest at the right, at most `n`. A
/// tick's height says its kind (short a read or search, medium a command,
/// tall an edit), its colour how it went: failed, waiting on an approval,
/// under way, done.
pub fn tape(styles: &Styles, tape: &Tape, n: usize) -> Vec<Span<'static>> {
    let s = styles.colors;
    (tape.last(n).iter())
        .map(|&(kind, mark)| {
            let glyph = match (mark, kind) {
                (StepMark::Waiting, _) => "▄",
                (_, StepKind::Edit) => "█",
                (_, StepKind::Command) => "▄",
                (_, StepKind::Read | StepKind::Search | StepKind::Other) => "▂",
            };
            let color = match (mark, kind) {
                (StepMark::Failed, _) => s.fail,
                (StepMark::Waiting, _) => s.wait,
                (StepMark::Current, _) => s.run,
                (StepMark::Done, StepKind::Edit) => s.soft,
                (StepMark::Done, StepKind::Command) => s.muted,
                (StepMark::Done, _) => s.faint,
            };
            Span::styled(glyph, styles.fg(color))
        })
        .collect()
}

/// What a tape of `total` steps counted as `counts` says in words: "14
/// steps: 8 read or searched, 4 edited, 2 ran".
pub fn tape_words(tape: &Tape) -> String {
    let total = tape.total();
    if total == 0 {
        return "no steps yet".to_owned();
    }
    let c = &tape.counts;
    let steps = match total {
        1 => "1 step".to_owned(),
        n => format!("{n} steps"),
    };
    format!(
        "{steps}: {} read or searched, {} edited, {} ran",
        c.read + c.search,
        c.edit,
        c.command,
    )
}

/// The action that stops `task`, where the harness can stop a subagent,
/// it is at work in the running run and no stop is on its way.
pub fn stop_action(
    data: &Data,
    session: SessionId,
    task: &TaskId,
    stopping: bool,
) -> Option<Action> {
    let live = data.live?;
    let unsupported =
        (live.state.open_requests.iter()).any(|r| matches!(r.req, Request::Unsupported { .. }));
    if unsupported || !data.can_act || stopping {
        return None;
    }
    subagents::stop_action(session, data.harness, &live.state, task)
}

/// The dock's state.
pub struct Agents {
    session: SessionId,
    /// Only the header shows.
    pub folded: bool,
    /// The row the keys act on, while the dock has them.
    pub selected: usize,
    /// Stops sent and not yet answered, by action.
    stopping: HashMap<ActionId, TaskId>,
}

/// What a key in the dock asks of the chat.
pub enum Asked {
    Done,
    /// Opens subagent `task` in the agent pane.
    Open(TaskId),
}

impl Agents {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            folded: false,
            selected: 0,
            stopping: HashMap::new(),
        }
    }

    fn stopping(&self, task: &TaskId) -> bool {
        self.stopping.values().any(|t| t == task)
    }

    /// Whether `task` can be stopped from here now.
    pub fn can_stop(&self, data: &Data, task: &TaskId) -> bool {
        stop_action(data, self.session, task, self.stopping(task)).is_some()
    }

    /// Stops `task`, where it can be; says why not otherwise.
    pub fn stop(&mut self, data: &Data, task: &TaskId, out: &mut Out) {
        if self.stopping(task) {
            out.message(Tone::Plain, "Stopping it already");
            return;
        }
        match stop_action(data, self.session, task, false) {
            Some(action) => {
                let id = out.act(action);
                self.stopping.insert(id, task.clone());
            }
            None if !data.harness.stops_subagents() => out.message(
                Tone::Plain,
                format!("{} can't stop a subagent", data.harness.display_name()),
            ),
            None => out.message(Tone::Plain, "It can't be stopped now"),
        }
    }

    pub fn acked(&mut self, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.stopping.remove(&id).is_some()
            && let ActResult::Rejected { reason } = result
        {
            let why = rampant_view::actions::draft::describe(reason);
            out.message(Tone::Busy, format!("Not stopped: {why}"));
        }
    }

    /// The rows it takes, none while no subagent is at work.
    pub fn height(&self, data: &Data) -> u16 {
        let n = live(data).len();
        match (n, self.folded) {
            (0, _) => 0,
            (_, true) => 1,
            (n, false) => 1 + n as u16,
        }
    }

    pub fn key(&mut self, data: &Data, key: &Key, out: &mut Out) -> Option<Asked> {
        let p = key.pressed;
        let live = live(data);
        if live.is_empty() {
            return None;
        }
        self.selected = self.selected.min(live.len() - 1);
        let agent = &live[self.selected];
        if is(p, "space") {
            self.folded = !self.folded;
        } else if self.folded && is(p, "enter") {
            self.folded = false;
        } else if is(p, "up") || is(p, "k") {
            self.selected = self.selected.saturating_sub(1);
        } else if is(p, "down") || is(p, "j") {
            self.selected = (self.selected + 1).min(live.len() - 1);
        } else if is(p, "enter") || is(p, "o") {
            return match agent.task.clone().filter(|_| agent.openable) {
                Some(task) => Some(Asked::Open(task)),
                None => {
                    out.message(Tone::Plain, "Its transcript isn't one Rampant can show");
                    Some(Asked::Done)
                }
            };
        } else if is(p, "x") {
            match &agent.task {
                Some(task) => self.stop(data, &task.clone(), out),
                None => out.message(Tone::Plain, "It hasn't started yet"),
            }
        } else {
            return None;
        }
        Some(Asked::Done)
    }

    pub fn render(
        &self,
        data: &Data,
        styles: &Styles,
        focused: bool,
        area: Rect,
        buf: &mut Buffer,
    ) {
        let live = live(data);
        if live.is_empty() || area.height == 0 {
            return;
        }
        let width = area.width as usize;
        let s = styles.colors;
        // The header: "Agents", the counts at the right.
        let mut right: Vec<Span> = Vec::new();
        for (text, waits) in dock_counts(&live) {
            let style = match waits {
                true => styles.fg(s.wait),
                false => styles.fg(s.run),
            };
            right.push(Span::styled(format!("{text}  "), style));
        }
        right.push(Span::styled(
            if self.folded { "▸ " } else { "▾ " },
            styles.faint(),
        ));
        let right_w: usize = right.iter().map(|s| s.content.width()).sum();
        let mut head = vec![Span::styled(" Agents", styles.muted())];
        head.push(Span::raw(" ".repeat(width.saturating_sub(7 + right_w))));
        head.extend(right);
        buf.set_line(area.x, area.y, &Line::from(head), area.width);
        if self.folded {
            return;
        }
        let state = data.live.map(|l| &l.state);
        let selected = self.selected.min(live.len() - 1);
        for (i, agent) in live.iter().enumerate() {
            let y = area.y + 1 + i as u16;
            if y >= area.bottom() {
                break;
            }
            let line = self.row(data, styles, agent, asks(agent, state), width);
            buf.set_line(area.x, y, &line, area.width);
            if focused && i == selected {
                buf.set_style(Rect::new(area.x, y, area.width, 1), styles.selected(true));
            }
        }
    }

    fn row(
        &self,
        data: &Data,
        styles: &Styles,
        agent: &Subagent,
        asks: Option<&OpenRequest>,
        width: usize,
    ) -> Line<'static> {
        let s = styles.colors;
        // The right end: the tape and the clock.
        let mut right = tape(styles, &agent.tape, COMPACT_TICKS.min(width / 6));
        if let Some(elapsed) = agent.elapsed_text(data.now_ms) {
            right.push(Span::styled(format!(" {elapsed:>7}"), styles.faint()));
        }
        if agent.task.as_ref().is_some_and(|t| self.stopping(t)) {
            right.push(Span::styled(" stopping", styles.faint()));
        }
        right.push(Span::raw(" "));
        let right_w: usize = right.iter().map(|s| s.content.width()).sum();
        let mut left = vec![
            Span::raw("  "),
            phase_glyph(styles, agent.phase, data.now_ms),
            Span::raw(" "),
        ];
        let room = width.saturating_sub(right_w + 4);
        let title = row_title(agent);
        let mut name = agent.name();
        if let Some(effort) = &agent.effort {
            name = format!("{name} {effort}");
        }
        let (words, command) = doing(agent, asks);
        let waits = agent.phase == SubagentPhase::NeedsApproval;
        // The title takes up to a third, the name its own, what it does
        // the rest.
        let mut used = 0;
        if let Some(title) = &title {
            let t = ellipsis(title, (room / 3).max(8));
            used += t.width() + 2;
            left.push(Span::styled(t, styles.text()));
            left.push(Span::raw("  "));
            let n = ellipsis(&name, room.saturating_sub(used).max(1));
            used += n.width() + 2;
            left.push(Span::styled(n, styles.faint()));
        } else {
            let n = ellipsis(&name, room.max(1));
            used += n.width() + 2;
            left.push(Span::styled(n, styles.text()));
        }
        let rest = room.saturating_sub(used);
        if rest > 1 && !words.is_empty() {
            left.push(Span::raw("  "));
            let words = ellipsis(&words, rest);
            let w = words.width();
            let style = match waits {
                true => styles.fg(s.wait),
                false => styles.muted(),
            };
            left.push(Span::styled(words, style));
            if let Some(command) = command
                && rest > w + 2
            {
                left.push(Span::raw(" "));
                left.push(Span::styled(
                    ellipsis(&command, rest - w - 1),
                    styles.fg(s.soft),
                ));
            }
        }
        let left_w: usize = left.iter().map(|s| s.content.width()).sum();
        left.push(Span::raw(
            " ".repeat(width.saturating_sub(left_w + right_w)),
        ));
        left.extend(right);
        Line::from(left)
    }
}
