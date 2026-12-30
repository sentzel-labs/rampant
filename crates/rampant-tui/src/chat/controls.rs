//! The chat's controls, over the chat: what the desktop has in its header's
//! popovers and its composer's pills, one row each. `m` in the transcript
//! opens it.
//!
//! - The agent's goal, for a harness with goals: Enter sets it (typed on
//!   the row), `p` pauses or resumes it, `x` clears it.
//! - The heartbeats and wake-ups: `x` removes one.
//! - The watches: `p` pauses or resumes one, `x` stops it.
//! - The run's MCP servers: Enter signs in to one that asks, `r` asks them
//!   all again.
//! - The speed of the model, where it offers more than one: Enter steps
//!   to the next, a costlier one asked twice.
//! - The mode in force as the harness's default for new chats.
//! - A side chat deletes itself, asked twice.
//! - How full the context is: Enter shows its figures and what the chat
//!   used ([`super::context`]).

use rampant_model::{
    ActionId, AgentMode, GoalChange, GoalStatus, Harness, ModelOption, RunSeq, RunState, SessionId,
};
use rampant_protocol::{
    ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, HeartbeatCadence, LiveSnapshot,
    McpKey, McpServer, McpStatus, Topic, WatchId, WatchState,
};
use rampant_view::chat::facts::Facts;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::dock::field::Field;
use super::timeline::lines::ellipsis;
use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// A row of the controls.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Goal,
    Heartbeat(String),
    Watch(WatchId),
    Mcp(McpKey),
    Speed,
    DefaultMode,
    DeleteSideChat,
    Context,
}

pub struct Controls {
    session: SessionId,
    selected: usize,
    /// The goal being typed, while its row's field has the keys.
    goal: Option<Field>,
    /// The row a second Enter confirms.
    confirm: Option<Row>,
    /// The MCP fetch on its way, `Some(None)` until its ID is known, and
    /// the server it signs in to.
    mcp: Option<(Option<FetchId>, Option<McpKey>)>,
    /// Actions sent, said if refused.
    acts: Vec<(ActionId, &'static str)>,
}

impl Controls {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            selected: 0,
            goal: None,
            confirm: None,
            mcp: None,
            acts: Vec::new(),
        }
    }

    fn live<'a>(&self, ctx: &Ctx<'a>) -> Option<&'a LiveSnapshot> {
        match ctx.sync.view(&Topic::Live {
            session: self.session,
        }) {
            Some((rampant_client::View::Live(Some(live)), _)) => Some(&**live),
            _ => None,
        }
    }

    fn facts(&self, ctx: &Ctx) -> Option<Facts> {
        Facts::of(ctx.sync.index()?, self.session)
    }

    fn harness(&self, ctx: &Ctx) -> Harness {
        self.facts(ctx).map_or(Harness::Claude, |f| f.harness)
    }

    /// The run the MCP servers are asked of: Claude's, or Codex's once
    /// ready.
    fn mcp_run(&self, ctx: &Ctx) -> Option<RunSeq> {
        let live = self.live(ctx)?;
        let RunState::Running { run } = live.state.run else {
            return None;
        };
        match self.harness(ctx) {
            Harness::Claude => Some(run),
            Harness::Codex if live.state.ready_session(run).is_some() => Some(run),
            _ => None,
        }
    }

    /// The model the speeds are of, if it offers any.
    fn speed_model<'a>(&self, live: &'a LiveSnapshot) -> Option<&'a ModelOption> {
        ModelOption::speed_model(live.models(), live.state.model.as_deref())
            .filter(|m| !m.speeds.is_empty())
    }

    /// The mode in force, as the composer's footer says it.
    fn mode(&self, ctx: &Ctx) -> Option<AgentMode> {
        let facts = self.facts(ctx)?;
        let live = self.live(ctx);
        (facts.mode).or_else(|| live?.state.mode.as_deref().and_then(AgentMode::parse))
    }

    pub fn rows(&self, ctx: &Ctx) -> Vec<Row> {
        let mut rows = Vec::new();
        let Some(live) = self.live(ctx) else {
            return rows;
        };
        let harness = self.harness(ctx);
        if harness.caps().goals {
            rows.push(Row::Goal);
        }
        for h in (live.heartbeats.iter()).filter(|h| h.ended.is_none()) {
            rows.push(Row::Heartbeat(h.id.clone()));
        }
        for w in (live.watches.iter()).filter(|w| !matches!(w.state, WatchState::Ended { .. })) {
            rows.push(Row::Watch(w.id.clone()));
        }
        if self.mcp_run(ctx).is_some() {
            rows.extend(live.mcp.iter().map(|m| Row::Mcp(m.key.clone())));
        }
        if self.speed_model(live).is_some() {
            rows.push(Row::Speed);
        }
        if self.mode(ctx).is_some() {
            rows.push(Row::DefaultMode);
        }
        if self.facts(ctx).is_some_and(|f| f.side_chat_of.is_some()) {
            rows.push(Row::DeleteSideChat);
        }
        if live.state.context.is_some() || live.usage.is_some() {
            rows.push(Row::Context);
        }
        rows
    }

    fn act(&mut self, action: Action, refused: &'static str, out: &mut Out) {
        let id = out.act(action);
        self.acts.push((id, refused));
    }

    fn ask_mcp(&mut self, ctx: &Ctx, sign_in: Option<McpKey>, out: &mut Out) {
        let Some(run) = self.mcp_run(ctx) else {
            return;
        };
        if self.mcp.is_some() {
            return;
        }
        self.mcp = Some((None, sign_in.clone()));
        out.fetch(FetchReq::Mcp {
            session: self.session,
            run,
            sign_in,
            callback: None,
        });
    }

    /// The row's text: what it is, and the keys it takes.
    fn line(&self, ctx: &Ctx, row: &Row, width: usize) -> Line<'static> {
        let theme = ctx.theme;
        let s = theme.scheme;
        let now = rampant_view::sidebar::now_ms();
        let live = self.live(ctx);
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut keys: Vec<(&str, &str)> = Vec::new();
        match row {
            Row::Goal => {
                let goal = live.and_then(|l| l.state.goal.as_ref());
                spans.push(Span::styled("Goal  ", theme.muted()));
                match (&self.goal, goal) {
                    (Some(field), _) => {
                        spans.push(Span::styled(field.text.clone(), theme.text()));
                        keys.push(("enter", "set"));
                        keys.push(("esc", "cancel"));
                    }
                    (None, Some(goal)) => {
                        spans.push(Span::styled(goal.objective.clone(), theme.text()));
                        spans.push(Span::styled(
                            format!(" · {}", goal_word(goal.status)),
                            theme.faint(),
                        ));
                        keys.push(("enter", "change"));
                        match goal.status {
                            GoalStatus::Active => keys.push(("p", "pause")),
                            st if st.resumable() => keys.push(("p", "resume")),
                            _ => {}
                        }
                        keys.push(("x", "clear"));
                    }
                    (None, None) => {
                        spans.push(Span::styled("none", theme.faint()));
                        keys.push(("enter", "set one"));
                    }
                }
            }
            Row::Heartbeat(id) => {
                let Some(h) = live.and_then(|l| l.heartbeats.iter().find(|h| h.id == *id)) else {
                    return Line::default();
                };
                let what = h.name.clone().unwrap_or_else(|| h.prompt.clone());
                let (word, when) = match &h.cadence {
                    HeartbeatCadence::At { .. } => ("Wake-up  ", String::new()),
                    HeartbeatCadence::Every { every_ms } => (
                        "Heartbeat  ",
                        format!(
                            " · every {}",
                            rampant_view::fmt::duration((*every_ms / 1000) as i64)
                        ),
                    ),
                    HeartbeatCadence::Cron { cron } => ("Heartbeat  ", format!(" · {cron}")),
                };
                spans.push(Span::styled(word, theme.muted()));
                spans.push(Span::styled(
                    rampant_model::one_line(&what).to_string(),
                    theme.text(),
                ));
                spans.push(Span::styled(when, theme.faint()));
                if let Some(next) = h.next_ms {
                    let at = rampant_view::fmt::clock(next, now);
                    if !at.is_empty() {
                        spans.push(Span::styled(format!(" · next {at}"), theme.faint()));
                    }
                }
                keys.push(("x", "remove"));
            }
            Row::Watch(id) => {
                let Some(w) = live.and_then(|l| l.watches.iter().find(|w| w.id == *id)) else {
                    return Line::default();
                };
                spans.push(Span::styled("Watch  ", theme.muted()));
                spans.push(Span::styled(w.title.clone(), theme.text()));
                match &w.state {
                    WatchState::Paused { reason, .. } => {
                        spans.push(Span::styled(
                            format!(" · paused: {}", reason.text()),
                            theme.fg(s.wait),
                        ));
                        keys.push(("p", "resume"));
                    }
                    _ => keys.push(("p", "pause")),
                }
                keys.push(("x", "stop"));
            }
            Row::Mcp(key) => {
                let Some(m) = live.and_then(|l| l.mcp.iter().find(|m| m.key == *key)) else {
                    return Line::default();
                };
                spans.push(Span::styled("MCP  ", theme.muted()));
                spans.push(Span::styled(m.key.name.clone(), theme.text()));
                if let Some(env) = &m.key.environment {
                    spans.push(Span::styled(format!(" ({env})"), theme.faint()));
                }
                let (word, tone) = mcp_word(m);
                spans.push(Span::styled(format!(" · {word}"), theme.fg(tone(s))));
                if signs_in(m) {
                    keys.push(("enter", "sign in"));
                }
                keys.push(("r", "refresh"));
            }
            Row::Speed => {
                let Some(live) = live else {
                    return Line::default();
                };
                spans.push(Span::styled("Speed  ", theme.muted()));
                spans.push(Span::styled(speed_name(self, live), theme.text()));
                if self.confirm == Some(Row::Speed) {
                    let next = next_speed(self, live).map(|(_, name)| name);
                    spans.push(Span::styled(
                        format!(
                            " · {} costs more: Enter again to use it",
                            next.unwrap_or_default()
                        ),
                        theme.fg(s.wait),
                    ));
                }
                keys.push(("enter", "next speed"));
            }
            Row::DefaultMode => {
                let mode = self.mode(ctx).map_or("", |m| m.label());
                spans.push(Span::styled("Mode  ", theme.muted()));
                spans.push(Span::styled(format!("{mode}, for this chat"), theme.text()));
                keys.push(("enter", "make it the default"));
            }
            Row::Context => {
                spans.push(Span::styled("Context  ", theme.muted()));
                let harness = self.harness(ctx);
                let said = live
                    .and_then(|l| super::context::figures(l, harness))
                    .map(|f| {
                        let ktok = rampant_view::chat::context::ktok;
                        format!(
                            "{}% · {} / {}",
                            (f.full() * 100.).round() as u8,
                            ktok(f.tokens),
                            ktok(f.window)
                        )
                    });
                spans.push(Span::styled(
                    said.unwrap_or_else(|| "what this chat used".into()),
                    theme.text(),
                ));
                keys.push(("enter", "details"));
            }
            Row::DeleteSideChat => {
                spans.push(Span::styled("Side chat  ", theme.muted()));
                match self.confirm == Some(Row::DeleteSideChat) {
                    true => spans.push(Span::styled(
                        "Enter again deletes it for good",
                        theme.fg(s.wait),
                    )),
                    false => spans.push(Span::styled("this chat", theme.text())),
                }
                keys.push(("enter", "delete"));
            }
        }
        let mut right: Vec<Span<'static>> = Vec::new();
        for (key, what) in keys {
            right.push(Span::styled(format!("  {key}"), theme.key()));
            right.push(Span::styled(format!(" {what}"), theme.faint()));
        }
        let right_w: usize = right.iter().map(Span::width).sum();
        let left_w: usize = spans.iter().map(Span::width).sum();
        let room = width.saturating_sub(right_w + 2);
        if left_w > room {
            let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
            spans = vec![Span::styled(ellipsis(&text, room), theme.text())];
        }
        let left_w: usize = spans.iter().map(Span::width).sum();
        let mut line = vec![Span::raw(" ")];
        line.extend(spans);
        line.push(Span::raw(
            " ".repeat(width.saturating_sub(left_w + right_w + 1)),
        ));
        line.extend(right);
        Line::from(line)
    }

    fn enter(&mut self, ctx: &Ctx, row: &Row, out: &mut Out) {
        let live = self.live(ctx);
        match row {
            Row::Context => {
                let view = super::context::ContextView::new(self.session);
                out.ui(Ui::Overlay(Box::new(view)));
            }
            Row::Goal => match self.goal.take() {
                Some(field) => {
                    let objective = field.text.trim().to_owned();
                    if !objective.is_empty() {
                        let change = GoalChange::Set { objective };
                        self.goal_change(change, out);
                    }
                }
                None => {
                    let goal = live.and_then(|l| l.state.goal.as_ref());
                    self.goal = Some(Field::new(goal.map_or("", |g| g.objective.as_str())));
                }
            },
            Row::Mcp(key) => match live.and_then(|l| l.mcp.iter().find(|m| m.key == *key)) {
                Some(m) if signs_in(m) => self.ask_mcp(ctx, Some(key.clone()), out),
                _ => out.message(Tone::Plain, "It doesn't ask to sign in"),
            },
            Row::Speed => {
                let Some(live) = live else {
                    return;
                };
                let Some((tier, _)) = next_speed(self, live) else {
                    return;
                };
                let costly =
                    tier != rampant_model::STANDARD && !live.speed.confirmed.contains(&tier);
                if costly && self.confirm != Some(Row::Speed) {
                    self.confirm = Some(Row::Speed);
                    return;
                }
                self.confirm = None;
                let action = Action::SetSpeed {
                    session: self.session,
                    tier,
                    confirmed: costly,
                };
                self.act(action, "Speed not changed", out);
            }
            Row::DefaultMode => {
                let Some(mode) = self.mode(ctx) else {
                    return;
                };
                let harness = self.harness(ctx);
                self.act(
                    Action::SetDefaultMode { harness, mode },
                    "Default mode not changed",
                    out,
                );
                out.message(
                    Tone::Plain,
                    format!(
                        "New {} chats start in {}",
                        harness.display_name(),
                        mode.label()
                    ),
                );
            }
            Row::DeleteSideChat => {
                if self.confirm != Some(Row::DeleteSideChat) {
                    self.confirm = Some(Row::DeleteSideChat);
                    return;
                }
                self.confirm = None;
                let action = Action::DeleteSideChat {
                    session: self.session,
                };
                self.act(action, "Side chat not deleted", out);
                out.ui(Ui::Close);
            }
            Row::Heartbeat(_) | Row::Watch(_) => {}
        }
    }

    fn goal_change(&mut self, change: GoalChange, out: &mut Out) {
        let action = Action::SetGoal {
            session: self.session,
            change,
        };
        self.act(action, "Goal not changed", out);
    }
}

fn goal_word(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => "working on it",
        GoalStatus::Paused => "paused",
        GoalStatus::Blocked => "blocked",
        GoalStatus::UsageLimited => "stopped by the usage limit",
        GoalStatus::BudgetLimited => "budget spent",
        GoalStatus::Complete => "met",
    }
}

/// Whether a server asks to be signed in to and can be.
fn signs_in(m: &McpServer) -> bool {
    m.status == McpStatus::NeedsSignIn && m.can_sign_in
}

type Tone_ = fn(&rampant_theme::ColorScheme) -> rampant_theme::Rgba;

fn mcp_word(m: &McpServer) -> (&'static str, Tone_) {
    match m.status {
        McpStatus::Connected => ("connected", |s| s.run),
        McpStatus::Connecting => ("connecting…", |s| s.muted),
        McpStatus::NeedsSignIn if m.sign_in_failed => ("sign-in failed", |s| s.fail),
        McpStatus::NeedsSignIn => ("needs sign-in", |s| s.wait),
        McpStatus::Failed => ("failed", |s| s.fail),
        McpStatus::Disabled => ("disabled", |s| s.faint),
        McpStatus::Unknown => ("unknown", |s| s.faint),
    }
}

/// The speeds of the model in force, standard first: ID and name.
fn speeds(controls: &Controls, live: &LiveSnapshot) -> Vec<(String, String)> {
    let mut all = vec![(rampant_model::STANDARD.to_owned(), "Standard".to_owned())];
    if let Some(model) = controls.speed_model(live) {
        all.extend((model.speeds.iter()).map(|t| (t.id.clone(), t.name.clone())));
    }
    all
}

fn speed_name(controls: &Controls, live: &LiveSnapshot) -> String {
    let tier = live
        .speed
        .tier
        .as_deref()
        .unwrap_or(rampant_model::STANDARD);
    (speeds(controls, live).into_iter())
        .find(|(id, _)| id == tier)
        .map_or_else(|| tier.to_owned(), |(_, name)| name)
}

fn next_speed(controls: &Controls, live: &LiveSnapshot) -> Option<(String, String)> {
    let all = speeds(controls, live);
    let tier = live
        .speed
        .tier
        .as_deref()
        .unwrap_or(rampant_model::STANDARD);
    let at = all.iter().position(|(id, _)| id == tier).unwrap_or(0);
    all.get((at + 1) % all.len()).cloned()
}

impl View for Controls {
    fn title(&self, _: &Ctx) -> String {
        "Chat controls".into()
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Live {
            session: self.session,
        }]
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        // The servers' state is asked once the panel opens, as the
        // desktop's popover does.
        self.ask_mcp(ctx, None, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let rows = self.rows(ctx);
        let width = area.width as usize;
        if rows.is_empty() {
            let text = match self.live(ctx) {
                Some(_) => " Nothing to change here: no goal, heartbeat, watch or MCP server.",
                None => " Loading…",
            };
            buf.set_line(
                area.x,
                area.y,
                &Line::from(Span::styled(text, theme.faint())),
                area.width,
            );
        }
        let selected = self.selected.min(rows.len().saturating_sub(1));
        for (i, row) in rows.iter().enumerate() {
            let y = area.y + i as u16;
            if y + 1 >= area.bottom() {
                break;
            }
            buf.set_line(area.x, y, &self.line(ctx, row, width), area.width);
            if i == selected {
                buf.set_style(Rect::new(area.x, y, area.width, 1), theme.selected(true));
            }
        }
        let foot = Line::from(Span::styled(" ↑↓ choose · Esc closes", theme.faint()));
        buf.set_line(area.x, area.bottom().saturating_sub(1), &foot, area.width);
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let field = self.goal.as_ref()?;
        let at = self.rows(ctx).iter().position(|r| *r == Row::Goal)?;
        let x = area.x + 7 + unicode_width::UnicodeWidthStr::width(field.text.as_str()) as u16;
        Some((x.min(area.right().saturating_sub(1)), area.y + at as u16))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let k = |name: &str| is(p, name);
        if let Some(field) = &mut self.goal {
            if k("escape") {
                self.goal = None;
            } else if k("enter") {
                self.enter(ctx, &Row::Goal, out);
            } else {
                field.key(key);
            }
            return true;
        }
        let rows = self.rows(ctx);
        if k("escape") || k("q") {
            out.ui(Ui::Close);
            return true;
        }
        if k("up") || k("k") {
            self.selected = self.selected.saturating_sub(1);
            self.confirm = None;
            return true;
        }
        if k("down") || k("j") {
            self.selected = (self.selected + 1).min(rows.len().saturating_sub(1));
            self.confirm = None;
            return true;
        }
        let Some(row) = rows
            .get(self.selected.min(rows.len().saturating_sub(1)))
            .cloned()
        else {
            return false;
        };
        if k("enter") {
            self.enter(ctx, &row, out);
            return true;
        }
        let live = self.live(ctx);
        match row {
            Row::Goal if k("x") => self.goal_change(GoalChange::Clear {}, out),
            Row::Goal if k("p") => match live.and_then(|l| l.state.goal.as_ref()) {
                Some(g) if g.status == GoalStatus::Active => {
                    self.goal_change(GoalChange::Pause {}, out)
                }
                Some(g) if g.status.resumable() => self.goal_change(GoalChange::Resume {}, out),
                _ => out.message(Tone::Plain, "No goal to pause"),
            },
            Row::Heartbeat(heartbeat) if k("x") => {
                let action = Action::RemoveHeartbeat {
                    session: self.session,
                    heartbeat,
                };
                self.act(action, "Not removed", out);
            }
            Row::Watch(watch) if k("p") => {
                let paused = (live.into_iter().flat_map(|l| &l.watches))
                    .any(|w| w.id == watch && matches!(w.state, WatchState::Paused { .. }));
                let session = self.session;
                let action = match paused {
                    true => Action::ResumeWatch { session, watch },
                    false => Action::PauseWatch { session, watch },
                };
                self.act(action, "Watch not changed", out);
            }
            Row::Watch(watch) if k("x") => {
                let action = Action::StopWatch {
                    session: self.session,
                    watch,
                };
                self.act(action, "Watch not stopped", out);
            }
            Row::Mcp(_) if k("r") => self.ask_mcp(ctx, None, out),
            _ => return false,
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        match &mut self.goal {
            Some(field) => {
                field.insert(text.lines().next().unwrap_or(""));
                true
            }
            None => false,
        }
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(at) = self.acts.iter().position(|(a, _)| *a == id) else {
            return;
        };
        let (_, refused) = self.acts.remove(at);
        if let ActResult::Rejected { reason } = result {
            let why = rampant_view::actions::draft::describe(reason);
            out.message(Tone::Busy, format!("{refused}: {why}"));
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let (FetchReq::Mcp { session, .. }, Some((asked @ None, _))) = (req, &mut self.mcp)
            && *session == self.session
        {
            *asked = Some(id);
        }
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        let Some((Some(asked), sign_in)) = &self.mcp else {
            return;
        };
        if *asked != id {
            return;
        }
        let signing_in = sign_in.is_some();
        self.mcp = None;
        match body {
            Ok(FetchBody::Mcp {
                browser: Some(url), ..
            }) if signing_in => {
                out.effect(Effect::OpenUrl(url.as_str().to_owned()));
                out.message(Tone::Plain, "Sign in in the browser");
            }
            Ok(_) if signing_in => out.message(Tone::Busy, "Sign-in failed. Try again."),
            Ok(_) => {}
            Err(_) => out.message(Tone::Busy, "Couldn't refresh the MCP servers"),
        }
    }
}

#[cfg(test)]
mod tests;
