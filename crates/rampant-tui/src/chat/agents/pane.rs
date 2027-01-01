//! The agent pane: a subagent's own transcript, read-only, over the chat,
//! as the desktop's pane shows it beside the lead's conversation. Its
//! header names the agent, what it was asked and how far it is, with its
//! step tape; below, its scope's rows as the transcript draws them, with
//! the transcript's keys (↑↓, Enter opens a row, `o` a call's output,
//! `y` copies). `x` stops the agent, ← → go to the session's other
//! agents, Esc or `q` closes the pane.

use std::collections::HashMap;

use rampant_keymap::Cmd;
use rampant_model::{ActionId, ScopeId, SessionId, TaskId};
use rampant_protocol::{ActResult, Topic};
use rampant_view::actions::prompts::Prompts;
use rampant_view::subagents::{Subagent, phase_word};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::super::Data;
use super::super::dock::asked::AsyncState;
use super::super::timeline::lines::ellipsis;
use super::super::timeline::{Taken, Timeline};
use super::{Agents, phase_glyph, phase_style, row_title, tape, tape_words};
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct AgentPane {
    session: SessionId,
    task: TaskId,
    timeline: Timeline,
    asked: HashMap<String, AsyncState>,
    prompts: Prompts,
    agents: Agents,
}

impl AgentPane {
    pub fn new(session: SessionId, task: TaskId) -> Self {
        let mut timeline = Timeline::new(session);
        timeline.scope = ScopeId::Agent { task: task.clone() };
        Self {
            session,
            task,
            timeline,
            asked: HashMap::new(),
            prompts: Prompts::default(),
            agents: Agents::new(session),
        }
    }

    pub fn task(&self) -> &TaskId {
        &self.task
    }

    fn topic(&self) -> Topic {
        Timeline::scope_topic(self.session, self.timeline.scope.clone())
    }

    /// What the lead's chat reads: the agent's facts are there.
    fn lead<'a>(&'a self, ctx: &Ctx<'a>) -> Data<'a> {
        Data::of(ctx, self.session, &self.asked, &self.prompts)
    }

    /// What the pane's transcript reads: the agent's own scope.
    fn data<'a>(&'a self, ctx: &Ctx<'a>) -> Data<'a> {
        scoped(self.lead(ctx), ctx, &self.topic())
    }

    /// The agent, as the lead's chat knows it.
    fn agent(&self, ctx: &Ctx) -> Option<Subagent> {
        let lead = self.lead(ctx);
        super::all(&lead)
            .into_iter()
            .find(|a| a.task.as_ref() == Some(&self.task))
    }

    fn header(&self, ctx: &Ctx, width: usize) -> Vec<Line<'static>> {
        let styles = ctx.styles;
        let Some(agent) = self.agent(ctx) else {
            return vec![Line::from(Span::styled(
                " The agent's details are still loading…",
                styles.faint(),
            ))];
        };
        let now = rampant_view::sidebar::now_ms();
        let mut first = vec![
            Span::raw(" "),
            phase_glyph(styles, agent.phase, now),
            Span::raw(" "),
        ];
        let mut name = agent.name();
        if let Some(effort) = &agent.effort {
            name = format!("{name} {effort}");
        }
        if let Some(kind) = agent.kind() {
            name = format!("{name} · {kind}");
        }
        first.push(Span::styled(name, styles.strong()));
        first.push(Span::styled(
            format!("  {}", phase_word(agent.phase)),
            phase_style(styles, agent.phase),
        ));
        if let Some(elapsed) = agent.elapsed_text(now) {
            first.push(Span::styled(format!(" · {elapsed}"), styles.faint()));
        }
        if agent.background {
            first.push(Span::styled(" · in the background", styles.faint()));
        }
        let mut lines = vec![Line::from(first)];
        if let Some(title) = row_title(&agent) {
            lines.push(Line::from(vec![
                Span::styled(" Asked to: ", styles.faint()),
                Span::styled(ellipsis(&title, width.saturating_sub(12)), styles.text()),
            ]));
        }
        let mut steps = vec![Span::raw(" ")];
        steps.extend(tape(styles, &agent.tape, width.saturating_sub(4) / 2));
        steps.push(Span::styled(
            format!("  {}", tape_words(&agent.tape)),
            styles.faint(),
        ));
        lines.push(Line::from(steps));
        lines
    }

    fn keys_line(&self, ctx: &Ctx, live: bool) -> Line<'static> {
        let styles = ctx.styles;
        let mut keys = vec![("esc", "close"), ("← →", "other agents"), ("o", "output")];
        if live && self.agents.can_stop(&self.lead(ctx), &self.task) {
            keys.push(("x", "stop"));
        }
        let mut spans = vec![Span::raw(" ")];
        for (key, what) in keys {
            spans.push(Span::styled(key, styles.key()));
            spans.push(Span::styled(format!(" {what}   "), styles.faint()));
        }
        Line::from(spans)
    }

    /// Goes to the session's agent `by` from this one, among those with a
    /// transcript to open.
    fn step(&self, ctx: &Ctx, by: isize, out: &mut Out) {
        let all: Vec<TaskId> = (super::all(&self.lead(ctx)).into_iter())
            .filter(|a| a.openable)
            .filter_map(|a| a.task)
            .collect();
        let Some(at) = all.iter().position(|t| *t == self.task) else {
            return;
        };
        let n = all.len() as isize;
        if n < 2 {
            out.message(Tone::Plain, "No other agent to show");
            return;
        }
        let next = all[(at as isize + by).rem_euclid(n) as usize].clone();
        out.ui(Ui::Overlay(Box::new(AgentPane::new(self.session, next))));
    }

    fn project(&mut self, ctx: &Ctx, out: &mut Out) {
        self.timeline.working = self.agent(ctx).is_some_and(|a| a.is_live());
        let topic = self.topic();
        let lead = Data::of(ctx, self.session, &self.asked, &self.prompts);
        let data = scoped(lead, ctx, &topic);
        self.timeline.project(&data, out);
    }
}

impl View for AgentPane {
    fn title(&self, ctx: &Ctx) -> String {
        match self.agent(ctx) {
            Some(agent) => match row_title(&agent) {
                Some(title) => format!("{} · {title}", agent.name()),
                None => agent.name(),
            },
            None => "Agent".into(),
        }
    }

    fn topics(&self) -> Vec<Topic> {
        vec![
            Topic::Live {
                session: self.session,
            },
            Timeline::topic(self.session),
            self.topic(),
        ]
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        self.project(ctx, out);
    }

    fn changed(&mut self, ctx: &Ctx, _: &[Topic], out: &mut Out) {
        self.project(ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let width = area.width as usize;
        let header = self.header(ctx, width);
        let mut y = area.y;
        for line in &header {
            if y >= area.bottom() {
                return;
            }
            buf.set_line(area.x, y, line, area.width);
            y += 1;
        }
        let keys_y = area.bottom().saturating_sub(1);
        let live = self.agent(ctx).is_some_and(|a| a.is_live());
        if keys_y > y {
            buf.set_line(area.x, keys_y, &self.keys_line(ctx, live), area.width);
        }
        let list = Rect::new(area.x, y, area.width, keys_y.saturating_sub(y));
        if list.height > 0 {
            let data = self.data(ctx);
            self.timeline.render(&data, ctx.styles, true, list, buf);
        }
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if (is(p, "escape") || is(p, "q")) && self.timeline.find.is_none() {
            out.ui(Ui::Close);
            return true;
        }
        if is(p, "left") || is(p, "right") {
            self.step(ctx, if is(p, "left") { -1 } else { 1 }, out);
            return true;
        }
        if is(p, "x") {
            let lead = Data::of(ctx, self.session, &self.asked, &self.prompts);
            let live = (super::all(&lead).into_iter())
                .any(|a| a.task.as_ref() == Some(&self.task) && a.is_live());
            match live {
                true => self.agents.stop(&lead, &self.task.clone(), out),
                false => out.message(Tone::Plain, "It has ended"),
            }
            return true;
        }
        let topic = self.topic();
        let lead = Data::of(ctx, self.session, &self.asked, &self.prompts);
        let data = scoped(lead, ctx, &topic);
        match self.timeline.key(&data, ctx.styles, key, out) {
            Some(Taken::Output(item)) => {
                let pager =
                    super::super::timeline::pager::Pager::new(self.session, item, "Output".into());
                out.ui(Ui::Overlay(Box::new(pager)));
                true
            }
            Some(Taken::Link(url)) => {
                let at = crate::chat::links::Place::of(self.session, &data);
                crate::chat::links::open(ctx, &at, url, out);
                true
            }
            Some(Taken::Prompts) => {
                out.message(Tone::Plain, "The lead's transcript lists the prompts");
                true
            }
            Some(Taken::Hints) => {
                self.timeline.take_hints(&data, ctx.styles);
                true
            }
            // A subagent's transcript takes no quotes into a draft.
            Some(Taken::Quote(_)) => {
                out.message(Tone::Plain, "Quote from the lead's transcript");
                true
            }
            Some(Taken::Agent(task)) => {
                out.ui(Ui::Overlay(Box::new(AgentPane::new(self.session, task))));
                true
            }
            Some(Taken::Image(item)) => {
                let image = crate::chat::tool_image::ToolImage::new(self.session, item, 0);
                out.ui(Ui::Overlay(Box::new(image)));
                true
            }
            // Only the lead's transcript offers to send again.
            Some(Taken::Done | Taken::Retry(..)) => true,
            None => false,
        }
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        match cmd {
            Cmd::Find => {
                if self.timeline.find.is_none() {
                    self.timeline.find = Some(super::super::timeline::find::Find::default());
                }
                true
            }
            Cmd::FindNext | Cmd::FindPrev => {
                let topic = self.topic();
                let lead = Data::of(ctx, self.session, &self.asked, &self.prompts);
                let data = scoped(lead, ctx, &topic);
                if self.timeline.find.is_some() {
                    self.timeline
                        .find_step(&data, ctx.styles, cmd == Cmd::FindNext, out);
                }
                true
            }
            _ => false,
        }
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        self.agents.acked(id, result, out);
    }
}

/// `lead`, the lead chat's data, reading the scope of `topic` in place of
/// the lead's transcript.
fn scoped<'a>(mut lead: Data<'a>, ctx: &Ctx<'a>, topic: &Topic) -> Data<'a> {
    lead.main = match ctx.sync.view(topic) {
        Some((rampant_client::View::Timeline(view), _)) => Some(view),
        _ => None,
    };
    lead.on_the_way = Vec::new();
    lead.pending = Vec::new();
    lead
}
