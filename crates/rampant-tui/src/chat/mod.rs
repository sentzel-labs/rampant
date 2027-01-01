//! The chat: the main-pane view of a session, laid out top to bottom as
//! a header (the agent, its harness, what it is doing), the transcript
//! ([`timeline`]), the dock of what the agent waits on the user for
//! ([`dock`]) and the composer ([`composer`]).
//!
//! The keyboard is with one of the three: Tab and Shift+Tab move it
//! round (the dock only while it shows something). Esc in the composer
//! goes to the dock when that waits on the user (rather than stopping
//! the turn), Esc in the dock back to the composer, Page Up from the
//! composer to the transcript (↑ there recalls earlier prompts). Typing in the transcript writes in the
//! composer. While a question waits, digits pick its options from the
//! transcript or the dock; the prefix's approve and deny commands answer
//! the first approval from anywhere in the chat.
//!
//! The chat holds the session's `Live` and the tail of its `Timeline`,
//! shows the prompts the composer sent until the transcript has them, and
//! marks the latest turn seen once it is over while the chat has the
//! keyboard, as the desktop's active chat does.

pub mod agents;
pub mod composer;
pub mod context;
pub mod controls;
pub mod dock;
mod follow_up;
mod found;
mod goal;
pub mod links;
pub mod prompts;
mod reading;
pub mod reply_keys;
pub mod timeline;
pub mod tool_image;

#[cfg(test)]
pub mod tests;
#[cfg(test)]
mod tests_reading;

use std::collections::HashMap;
use std::time::Instant;

use rampant_client::{TimelineView, View as SyncView};
use rampant_keymap::Cmd;
use rampant_model::{ActionId, Harness, ItemId, SessionId, TurnId, TurnState};
use rampant_protocol::{
    ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, Key as IndexKey, LiveSnapshot,
    Row as IndexRow, Topic,
};
use rampant_view::actions::draft::Goes;
use rampant_view::actions::prompts::{Echo, Gate, Pending, Prompts};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use self::composer::Composer;
use self::dock::asked::{self as asked_states, AsyncState};
use self::dock::{Dock, Reply};
use self::timeline::{Taken, Timeline};
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};
use rampant_view::chat::away::{self, Departure};

/// The rows of the transcript held from its end, as the desktop's.
pub const TAIL: u32 = 150;

/// What the chat's parts read of the session, gathered once per use.
pub struct Data<'a> {
    pub main: Option<&'a TimelineView>,
    pub live: Option<&'a LiveSnapshot>,
    pub index: Option<&'a HashMap<IndexKey, IndexRow>>,
    pub harness: Harness,
    /// The session's directories, which paths are shown within.
    pub dirs: Vec<String>,
    /// The session's worktree, which its replies' citations are in.
    pub worktree: Option<rampant_protocol::WorktreeRef>,
    /// The chat is on a server, whose files aren't here.
    pub remote: bool,
    /// Prompts on their way that the transcript doesn't show yet.
    pub on_the_way: Vec<String>,
    /// The prompts sent from here to show until the transcript has them.
    pub pending: Vec<Pending>,
    /// Where each async question stands.
    pub asked: &'a HashMap<String, AsyncState>,
    pub can_act: bool,
    pub now: Instant,
    pub now_ms: i64,
    /// How the terminal draws pictures.
    pub pictures: &'a crate::external::picture::Pictures,
    /// The channel's store, which attachments are read from.
    pub store: Option<&'a rampant_core::channel::ChannelPaths>,
    /// The user's status bar items, once rampantd listed them.
    pub status_bar: Option<&'a std::collections::BTreeMap<String, rampant_protocol::StatusItemRow>>,
}

impl<'a> Data<'a> {
    pub fn of(
        ctx: &Ctx<'a>,
        session: SessionId,
        asked: &'a HashMap<String, AsyncState>,
        prompts: &Prompts,
    ) -> Self {
        let main = match ctx.sync.view(&Timeline::topic(session)) {
            Some((SyncView::Timeline(view), _)) => Some(view),
            _ => None,
        };
        let live = match ctx.sync.view(&Topic::Live { session }) {
            Some((SyncView::Live(Some(live)), _)) => Some(&**live),
            _ => None,
        };
        let agent = ctx.sidebar.agent(session);
        let harness = agent.map_or(Harness::Claude, |a| a.harness);
        let dirs = agent.map(|a| vec![a.cwd.clone()]).unwrap_or_default();
        let pending = match live {
            Some(live) => (prompts.transcript(session, live, gate(harness)).into_iter())
                .filter(|p| {
                    !rampant_view::chat::sender::goes_on(p.source.as_ref())
                        && harness.context_command(&p.text).is_none()
                })
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        Self {
            main,
            live,
            index: ctx.sync.index(),
            harness,
            dirs,
            worktree: agent.and_then(|a| a.worktree.clone()),
            remote: ctx.env.server.is_some(),
            on_the_way: on_the_way(main, live, harness),
            pending,
            asked,
            can_act: ctx.sync.state().can_act(),
            now: ctx.now,
            now_ms: rampant_view::sidebar::now_ms(),
            pictures: &ctx.env.pictures,
            store: composer::pasted::store(ctx),
            status_bar: match ctx.sync.view(&Topic::StatusBar {}) {
                Some((SyncView::StatusBar(items), _)) => Some(items),
                _ => None,
            },
        }
    }
}

fn gate(harness: Harness) -> Gate {
    Gate {
        held: false,
        asking_holds: !harness.prompts_while_asking(),
    }
}

/// The prompts sent that the transcript doesn't show yet.
fn on_the_way(
    main: Option<&TimelineView>,
    live: Option<&LiveSnapshot>,
    harness: Harness,
) -> Vec<String> {
    let queued =
        (live.iter()).flat_map(|l| l.queued.iter().map(|p| (Some(p.action), p.text.as_str())));
    let outbox = live
        .iter()
        .flat_map(|l| (l.outbox.iter()).filter_map(|r| Some((r.action, r.text.as_deref()?))));
    queued
        .chain(outbox)
        .filter(|(id, _)| {
            id.is_none_or(|id| main.is_none_or(|v| v.get(&ItemId::for_action(id)).is_none()))
        })
        .filter(|(_, text)| harness.context_command(text).is_none())
        .map(|(_, text)| text.to_owned())
        .collect()
}

/// The part of the chat with the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Timeline,
    /// The agents dock ([`agents`]).
    Agents,
    Dock,
    Composer,
}

pub struct ChatView {
    session: SessionId,
    pub timeline: Timeline,
    pub dock: Dock,
    pub agents: agents::Agents,
    pub composer: Composer,
    pub part: Part,
    /// The prompts the composer sent, until the transcript has them.
    prompts: Prompts,
    asked: HashMap<String, AsyncState>,
    /// The turn last marked seen.
    seen: Option<TurnId>,
    /// Whether the dock showed something at the last change.
    docked: bool,
    /// A message a search found, on its way into view.
    seek: Option<found::Seek>,
    /// Answers an earlier chat of the session left, taken up once `Live`
    /// says which requests are open ([`crate::kept`]).
    kept: Option<dock::kept::KeptAnswers>,
    /// What the chat keeps for the session's next is left
    /// ([`Self::leave`]).
    left: bool,
    /// The request a follow-up begun now would be for.
    shown: follow_up::Shown,
    /// The request the composer's draft was begun to answer.
    follow_up: Option<rampant_model::RequestId>,
    /// The list of every prompt, open over the transcript.
    pub prompt_list: Option<prompts::PromptList>,
    /// Where the transcript ended as last seen, which the next chat of
    /// the session marks "New" from.
    departed: Option<Departure>,
    /// Coming back to the session: where it was left, or that it has an
    /// unread turn, until the transcript is there to mark.
    returning: Option<Option<Departure>>,
    /// How far the prompts sent from here have come, which have the agent
    /// at work before the `Index` says so.
    underway: rampant_view::actions::prompts::Underway,
    /// A prompt sent from here has the agent at work.
    at_work: bool,
}

impl ChatView {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            timeline: Timeline::new(session),
            dock: Dock::new(session),
            agents: agents::Agents::new(session),
            composer: Composer::new(session),
            part: Part::Composer,
            prompts: Prompts::default(),
            asked: HashMap::new(),
            seen: None,
            docked: false,
            seek: None,
            kept: None,
            left: false,
            shown: follow_up::Shown::default(),
            follow_up: None,
            prompt_list: None,
            departed: None,
            returning: None,
            underway: Default::default(),
            at_work: false,
        }
    }

    /// Takes up what the session's last chat left: where the reader was
    /// and the answers being written.
    fn take_up(&mut self, ctx: &Ctx) {
        self.left = false;
        if let Some(was) = reading::take(self.session) {
            self.timeline.model = was.model;
            self.timeline.scroll = was.scroll;
            self.timeline.cursor = was.cursor;
            self.part = was.part;
            self.returning = was.departure.map(Some);
        }
        // An unread turn of a chat not seen yet here is marked new.
        let unread = ctx.sidebar.agent(self.session).is_some_and(|a| {
            (a.unseen && (a.completed || a.last_turn_failed)) || a.open_request.is_some()
        });
        if self.returning.is_none() && unread {
            self.returning = Some(None);
        }
        self.kept = crate::kept::take_answers(self.session);
    }

    /// Leaves for the session's next chat what [`Self::take_up`] takes.
    fn leave(&mut self) {
        if self.left {
            return;
        }
        self.left = true;
        let answers = self.kept.take().or_else(|| self.dock.kept());
        crate::kept::leave_answers(self.session, answers);
        let part = match self.part {
            // A card the next chat may not have: its own keys say.
            Part::Dock if !self.dock.typing() => Part::Composer,
            part => part,
        };
        reading::leave(
            self.session,
            reading::Reading {
                model: std::mem::take(&mut self.timeline.model),
                scroll: self.timeline.scroll.clone(),
                cursor: self.timeline.cursor.clone(),
                part,
                departure: self.departed.take(),
            },
        );
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    fn data<'a>(&'a self, ctx: &Ctx<'a>) -> Data<'a> {
        Data::of(ctx, self.session, &self.asked, &self.prompts)
    }

    /// The parts Tab goes round, in order.
    fn parts(&self, ctx: &Ctx) -> Vec<Part> {
        let data = self.data(ctx);
        let mut parts = vec![Part::Timeline];
        if self.agents.height(&data) > 0 {
            parts.push(Part::Agents);
        }
        if !self.dock.is_empty(&data) {
            parts.push(Part::Dock);
        }
        parts.push(Part::Composer);
        parts
    }

    fn cycle(&mut self, ctx: &Ctx, by: isize, out: &mut Out) {
        let parts = self.parts(ctx);
        let at = parts.iter().position(|p| *p == self.part).unwrap_or(0) as isize;
        let n = parts.len() as isize;
        let next = parts[((at + by).rem_euclid(n)) as usize];
        self.focus(ctx, next, out);
    }

    /// Gives `part` the keyboard; the composer saves its draft as it
    /// gives it up.
    fn focus(&mut self, ctx: &Ctx, part: Part, out: &mut Out) {
        if self.part == Part::Composer && part != Part::Composer {
            self.composer.flush(ctx, out);
        }
        self.part = part;
    }

    /// Takes the prompts the composer sent, to show them until the
    /// transcript has them.
    fn take_sent(&mut self) -> bool {
        let mut any = false;
        for sent in self.composer.take_sent() {
            if let Goes::Prompt(mode) = sent.goes {
                (self.prompts).add(self.session, sent.id, sent.text, sent.attachments, mode);
                any = true;
            }
        }
        any
    }

    /// Brings the prompts sent up to date with `Live` and the transcript.
    fn reconcile(&mut self, ctx: &Ctx) {
        let data = self.data(ctx);
        let (Some(live), main, harness) = (data.live.cloned(), data.main, data.harness) else {
            return;
        };
        let echoes: Vec<(ActionId, Echo)> = (self.prompts.all(self.session))
            .map(|p| {
                let echo = match main {
                    None => Echo::Missing,
                    Some(view) => match view.get(&ItemId::for_action(p.id)) {
                        Some(row) => Echo::Shown(row.item.turn),
                        None => {
                            let first = view.rows.values().next();
                            match view.older.is_some()
                                && first.is_some_and(|r| r.item.at_ms > p.sent_ms)
                            {
                                true => Echo::Unloaded,
                                false => Echo::Missing,
                            }
                        }
                    },
                };
                (p.id, echo)
            })
            .collect();
        let head = |id: ActionId| {
            main.and_then(|v| v.get(&ItemId::for_action(id)))
                .map(|row| Echo::Shown(row.item.turn))
        };
        let shown: Vec<(ActionId, Option<Echo>)> = (live.queued.iter())
            .map(|q| (q.action, head(q.action)))
            .collect();
        drop(data);
        self.prompts
            .reconcile(self.session, &live, gate(harness), |id, _| {
                if let Some((_, echo)) = echoes.iter().find(|(e, _)| *e == id) {
                    return *echo;
                }
                (shown.iter().find(|(e, _)| *e == id))
                    .and_then(|(_, e)| *e)
                    .unwrap_or(Echo::Missing)
            });
    }

    /// Follows the prompts sent from here until the `Index` tells of their
    /// turn: until then the header says the agent is at work, as the
    /// desktop's does from when a prompt goes out.
    fn follow_underway(&mut self, ctx: &Ctx) {
        let agent = ctx.sidebar.agent(self.session);
        let working =
            agent.is_some_and(|a| a.status == rampant_protocol::SessionStatus::Working {});
        let held = ctx.sidebar.setup_of(self.session).is_some();
        let harness = agent.map_or(Harness::Claude, |a| a.harness);
        let gate = Gate {
            held,
            ..gate(harness)
        };
        let live = match ctx.sync.view(&Topic::Live {
            session: self.session,
        }) {
            Some((SyncView::Live(Some(live)), _)) => Some(&**live),
            _ => None,
        };
        self.at_work =
            (self.underway).follow(&self.prompts, self.session, live, gate, working, |_| false);
    }

    /// Marks the latest turn seen once it is over, while the chat has the
    /// keyboard.
    fn mark_seen(&mut self, ctx: &Ctx, out: &mut Out) {
        if !ctx.focused {
            return;
        }
        let data = self.data(ctx);
        let Some(live) = data.live else {
            return;
        };
        let turn = match (&live.state.turn, live.state.last_turn) {
            (TurnState::Idle {}, Some(seen)) => seen,
            _ => return,
        };
        if self.seen == Some(turn) {
            return;
        }
        self.seen = Some(turn);
        out.act(Action::MarkSeen {
            session: self.session,
            turn: Some(turn),
        });
    }

    fn header(&self, ctx: &Ctx, data: &Data) -> Line<'static> {
        let styles = ctx.styles;
        let agent = ctx.sidebar.agent(self.session);
        let name = rampant_view::sidebar::model::agent_name(agent);
        let mut spans = vec![
            Span::styled(format!(" {name}"), styles.strong()),
            Span::styled(format!("  {}", data.harness.display_name()), styles.muted()),
        ];
        if let Some(live) = data.live {
            let s = styles.colors;
            let (word, style) = match &live.state.turn {
                TurnState::Running { .. } if !live.state.open_requests.is_empty() => {
                    ("waiting on you", styles.fg(s.wait))
                }
                TurnState::Running { .. } => ("working", styles.fg(s.run)),
                // A prompt sent from here, before its turn is told of.
                TurnState::Idle {} if self.at_work => ("working", styles.fg(s.run)),
                TurnState::Idle {} => ("idle", styles.faint()),
            };
            spans.push(Span::styled(format!(" · {word}"), style));
            if let Some(model) = &live.state.model {
                spans.push(Span::styled(format!(" · {model}"), styles.faint()));
            }
            // Who works, counting the subagents.
            let lead = rampant_view::subagents::status::lead_name(
                live.state.model.as_deref(),
                data.harness,
            );
            let crew = rampant_view::subagents::Crew::of_live(&live.state, &lead, data.harness)
                .named_in(data.harness, live.models());
            if let Some(status) = crew.status() {
                let tone = match status.tone {
                    rampant_view::subagents::status::Tone::Run => s.run,
                    rampant_view::subagents::status::Tone::Wait => s.wait,
                };
                spans.push(Span::styled(format!(" · {}", status.text), styles.fg(tone)));
                if let Some(also) = status.also {
                    spans.push(Span::styled(format!(", {also}"), styles.faint()));
                }
            }
            let todos = &live.state.todos;
            if !todos.is_empty() {
                let done = (todos.iter())
                    .filter(|t| t.status == rampant_model::TodoStatus::Completed)
                    .count();
                spans.push(Span::styled(
                    format!(" · tasks {done}/{}", todos.len()),
                    styles.faint(),
                ));
            }
            // The next wake-up and the heartbeats that repeat; the chat's
            // controls (`m`) list them.
            let (wakes, repeats) = rampant_view::chat::heartbeats::live(&live.heartbeats);
            if let Some(wake) = wakes.first() {
                let next = rampant_view::chat::heartbeats::next(wake);
                let at = rampant_view::fmt::clock(next, data.now_ms);
                let more = match wakes.len() {
                    1 => String::new(),
                    n => format!(" +{}", n - 1),
                };
                spans.push(Span::styled(format!(" · ⏰ {at}{more}"), styles.accent()));
            }
            if !repeats.is_empty() {
                spans.push(Span::styled(
                    format!(" · ↻ {}", repeats.len()),
                    styles.accent(),
                ));
            }
            let watching = live.watches.len();
            if watching > 0 {
                spans.push(Span::styled(
                    format!(" · {watching} watching"),
                    styles.faint(),
                ));
            }
        } else {
            // What the sidebar knows, until `Live` comes: its subagents at
            // work, else its state.
            match agent.and_then(|a| a.crew().status()) {
                Some(crew) => spans.push(Span::styled(format!(" · {}", crew.text), styles.faint())),
                None => {
                    let (glyph, _) = rampant_view::sidebar::agent_status(agent);
                    let word = match self.at_work {
                        true => "working",
                        false => crate::sidebar::state_word(glyph),
                    };
                    spans.push(Span::styled(format!(" · {word}"), styles.faint()));
                }
            }
            spans.push(Span::styled(" · loading…", styles.faint()));
        }
        // The worktree's setup the agent waits on: its step and how far.
        if let Some(op) = ctx.sidebar.setup_of(self.session) {
            let s = styles.colors;
            let style = match &op.state {
                rampant_protocol::WorktreeOpState::Failed { .. } => styles.fg(s.fail),
                rampant_protocol::WorktreeOpState::Interrupted {} => styles.fg(s.wait),
                _ => styles.fg(s.run),
            };
            spans.push(Span::styled(
                format!(" · {}", crate::worktree::setup::status(op)),
                style,
            ));
            let detail = crate::worktree::setup::detail(op, data.now_ms);
            if !detail.is_empty() {
                spans.push(Span::styled(format!(" · {detail}"), styles.faint()));
            }
        }
        Line::from(spans)
    }

    /// The header, the transcript, the agents dock, the dock, the goal's
    /// banner and the composer's areas.
    fn areas(&self, ctx: &Ctx, data: &Data, area: Rect) -> [Rect; 6] {
        let header = Rect::new(area.x, area.y, area.width, area.height.min(1));
        let rest = area.height.saturating_sub(1);
        let composer_h = self.composer.height(area.width).min(rest);
        let goal_h = u16::from(goal::shown(data).is_some()).min(rest - composer_h);
        let rest = rest - goal_h;
        let dock_want = (self.dock).height(data, ctx.styles, area.width, self.part == Part::Dock);
        // The transcript keeps a few rows, the docks may take the rest.
        let room = rest.saturating_sub(composer_h).saturating_sub(3);
        let dock_h = dock_want.min(room);
        let agents_h = self.agents.height(data).min(room - dock_h);
        let timeline_h = rest - composer_h - dock_h - agents_h;
        let timeline = Rect::new(area.x, area.y + 1, area.width, timeline_h);
        let agents = Rect::new(area.x, timeline.y + timeline_h, area.width, agents_h);
        let dock = Rect::new(area.x, agents.y + agents_h, area.width, dock_h);
        let goal = Rect::new(area.x, dock.y + dock_h, area.width, goal_h);
        let composer = Rect::new(area.x, goal.y + goal_h, area.width, composer_h);
        [header, timeline, agents, dock, goal, composer]
    }

    /// Opens subagent `task`'s own transcript in the agent pane.
    fn open_agent(&self, task: rampant_model::TaskId, out: &mut Out) {
        let pane = agents::pane::AgentPane::new(self.session, task);
        out.ui(Ui::Overlay(Box::new(pane)));
    }

    fn timeline_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        if let Some(d) = (key.pressed.typed.as_deref()).and_then(|t| t.parse::<usize>().ok())
            && (1..=9).contains(&d)
            && self.timeline.find.is_none()
            && self.dock.picking(&data)
            && self.dock.digit(&data, d, out)
        {
            if self.dock.typing() {
                self.part = Part::Dock;
            }
            return true;
        }
        if self.prompt_list.is_some() {
            return self.prompt_list_key(ctx, key, out);
        }
        let taken = self.timeline.key(&data, ctx.styles, key, out);
        drop(data);
        match taken {
            Some(taken) => self.taken(ctx, taken, out),
            None => {
                // Typing goes to the composer.
                let p = key.pressed;
                if is(p, "m") {
                    let controls = controls::Controls::new(self.session);
                    out.ui(Ui::Overlay(Box::new(controls)));
                    return true;
                }
                let typed = p.typed.is_some() && !p.key.ctrl && !p.key.alt && !is(p, "q");
                if typed {
                    self.part = Part::Composer;
                    return self.composer.key(ctx, key, out);
                }
                false
            }
        }
    }

    /// Carries on with what a key or click on the transcript did.
    fn taken(&mut self, ctx: &Ctx, taken: Taken, out: &mut Out) -> bool {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        match taken {
            Taken::Done => true,
            Taken::Output(item) => {
                let pager = timeline::pager::Pager::new(self.session, item, "Output".into());
                out.ui(Ui::Overlay(Box::new(pager)));
                true
            }
            Taken::Quote(text) => {
                match self.timeline.quote_action(&data, &text) {
                    Some(action) => {
                        out.act(action);
                        self.part = Part::Composer;
                    }
                    None => out.message(Tone::Busy, "The draft is still loading."),
                }
                true
            }
            Taken::Link(url) => {
                let at = links::Place::of(self.session, &data);
                drop(data);
                links::open(ctx, &at, url, out);
                true
            }
            Taken::Prompts => {
                self.prompt_list = Some(prompts::PromptList::new(self.session, &data, out));
                true
            }
            Taken::Hints => {
                self.timeline.take_hints(&data, ctx.styles);
                if !self.timeline.hinting() {
                    out.message(Tone::Plain, "No links in view");
                }
                true
            }
            Taken::Image(item) => {
                let image = tool_image::ToolImage::new(self.session, item, 0);
                out.ui(Ui::Overlay(Box::new(image)));
                true
            }
            Taken::Retry(text, attachments) => {
                drop(data);
                self.composer.retry(ctx, &text, attachments, out);
                true
            }
            Taken::Agent(task) => {
                drop(data);
                self.open_agent(task, out);
                true
            }
        }
    }

    fn prompt_list_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        let Some(list) = &mut self.prompt_list else {
            return false;
        };
        let picked = list.key(&data, &self.timeline, ctx.styles, key);
        drop(data);
        self.picked(ctx, picked, out);
        true
    }

    /// Does what the prompt list picked.
    fn picked(&mut self, ctx: &Ctx, picked: prompts::Picked, out: &mut Out) {
        match picked {
            prompts::Picked::Stay => {}
            prompts::Picked::Close => self.prompt_list = None,
            prompts::Picked::Go(entry) => {
                self.prompt_list = None;
                self.part = Part::Timeline;
                self.seek_item(ctx, entry.id, entry.pos, out);
            }
        }
    }

    fn composer_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        // While the agent waits on the user, Esc goes to what it waits
        // on rather than stopping the turn.
        if is(p, "escape") {
            let data = self.data(ctx);
            if !self.dock.is_empty(&data) {
                drop(data);
                self.focus(ctx, Part::Dock, out);
                return true;
            }
        }
        if self.follow_up_key(ctx, key, out) {
            return true;
        }
        if self.composer.key(ctx, key, out) {
            return true;
        }
        if is(p, "up") || is(p, "pageup") {
            // Up from the composer reads the transcript.
            self.focus(ctx, Part::Timeline, out);
            let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
            if is(p, "pageup") {
                let page = self.timeline.page();
                self.timeline.scroll_by(&data, ctx.styles, page, out);
            } else {
                self.timeline.step(&data, ctx.styles, -1, out);
            }
            return true;
        }
        false
    }

    /// After anything the composer may have sent from.
    fn after(&mut self, ctx: &Ctx, out: &mut Out) {
        // A terminal's text came for the draft: the composer has the keys.
        if self.composer.take_terminal_texts(ctx, out) {
            self.part = Part::Composer;
        }
        if self.take_sent() {
            self.timeline.dismiss_new();
            // The prompt shows at once, at the end.
            let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
            self.timeline.project(&data, out);
            drop(data);
            self.timeline.to_bottom();
        }
        self.mark_seen(ctx, out);
        self.show_on_send(ctx);
        self.follow_underway(ctx);
    }
}

impl View for ChatView {
    fn title(&self, ctx: &Ctx) -> String {
        rampant_view::sidebar::model::agent_name(ctx.sidebar.agent(self.session))
    }

    fn topics(&self) -> Vec<Topic> {
        let mut topics = vec![
            Topic::Live {
                session: self.session,
            },
            Timeline::topic(self.session),
        ];
        for topic in self.composer.topics() {
            if !topics.contains(&topic) {
                topics.push(topic);
            }
        }
        topics
    }

    fn opened(&mut self, ctx: &Ctx, _: &mut Out) {
        self.take_up(ctx);
    }

    fn closed(&mut self, ctx: &Ctx, out: &mut Out) {
        self.composer.flush(ctx, out);
        self.leave();
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        self.composer.woken(ctx, out);
        self.after(ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let data = self.data(ctx);
        let [header, timeline, agents, dock, goal_area, composer] = self.areas(ctx, &data, area);
        if goal_area.height > 0 {
            goal::render(&data, ctx.styles, goal_area, buf);
        }
        buf.set_line(header.x, header.y, &self.header(ctx, &data), header.width);
        let focused = ctx.focused;
        let on = |part| focused && self.part == part;
        (self.timeline).render(&data, ctx.styles, on(Part::Timeline), timeline, buf);
        if let Some(list) = &self.prompt_list {
            list.render(&data, &self.timeline, ctx.styles, timeline, buf);
        }
        if agents.height > 0 {
            (self.agents).render(&data, ctx.styles, on(Part::Agents), agents, buf);
        }
        if dock.height > 0 {
            (self.dock).render(&data, ctx.styles, on(Part::Dock), dock, buf);
        }
        let composer_ctx = Ctx {
            focused: on(Part::Composer),
            ..*ctx
        };
        self.composer.render(&composer_ctx, composer, buf);
        self.composer.popup(&composer_ctx, timeline, buf);
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let data = self.data(ctx);
        let [_, _, _, dock, _, composer] = self.areas(ctx, &data, area);
        match self.part {
            Part::Composer => self.composer.cursor(composer),
            Part::Dock => {
                let mut scratch = Buffer::empty(dock);
                self.dock
                    .render(&data, ctx.styles, true, dock, &mut scratch)
            }
            Part::Timeline | Part::Agents => None,
        }
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let was_empty = self.draft_empty();
        let took = match self.part {
            Part::Composer => self.composer_key(ctx, key, out),
            _ if (is(p, "tab") || is(p, "shift-tab"))
                && !(self.part == Part::Timeline && self.timeline.find.is_some()) =>
            {
                false
            }
            Part::Timeline => self.timeline_key(ctx, key, out),
            Part::Agents => {
                let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
                let asked = self.agents.key(&data, key, out);
                drop(data);
                match asked {
                    Some(agents::Asked::Open(task)) => {
                        self.open_agent(task, out);
                        true
                    }
                    Some(agents::Asked::Done) => true,
                    None if is(p, "escape") => {
                        self.focus(ctx, Part::Composer, out);
                        true
                    }
                    None => false,
                }
            }
            Part::Dock => {
                let typing = self.dock.typing();
                let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
                let took = self.dock.key(&data, key, ctx.now, out);
                drop(data);
                if !took && !typing && is(p, "escape") {
                    self.focus(ctx, Part::Composer, out);
                    true
                } else {
                    took
                }
            }
        };
        // Tab the parts didn't take goes round them.
        let took = took || {
            let tab = is(p, "tab") || is(p, "shift-tab");
            if tab {
                self.cycle(ctx, if is(p, "tab") { 1 } else { -1 }, out);
            }
            tab
        };
        self.draft_began(ctx.now, was_empty);
        self.after(ctx, out);
        took
    }

    fn mouse(&mut self, ctx: &Ctx, event: &crossterm::event::MouseEvent, out: &mut Out) -> bool {
        use crossterm::event::{MouseButton, MouseEventKind};
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        if let Some(list) = &self.prompt_list
            && event.kind == MouseEventKind::Down(MouseButton::Left)
        {
            let picked = list.click(&data, &self.timeline, ctx.styles, event.column, event.row);
            drop(data);
            if let Some(picked) = picked {
                self.picked(ctx, picked, out);
                return true;
            }
            self.prompt_list = None;
            return self.mouse(ctx, event, out);
        }
        let copy =
            (ctx.sync.workspace().and_then(|w| w.config.as_ref())).is_none_or(|c| c.copy_on_select);
        let taken = self.timeline.mouse(&data, ctx.styles, event, copy, out);
        drop(data);
        let Some(taken) = taken else {
            return false;
        };
        if matches!(event.kind, MouseEventKind::Down(_)) {
            self.focus(ctx, Part::Timeline, out);
        }
        let took = self.taken(ctx, taken, out);
        self.after(ctx, out);
        took
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        if self.part == Part::Dock && self.dock.paste(text) {
            return true;
        }
        self.part = Part::Composer;
        let was_empty = self.draft_empty();
        self.composer.paste(ctx, text, out);
        self.draft_began(ctx.now, was_empty);
        self.after(ctx, out);
        true
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        let took = match cmd {
            Cmd::ApproveRequest | Cmd::DenyRequest => {
                let reply = match cmd {
                    Cmd::ApproveRequest => Reply::Allow,
                    _ => Reply::Deny,
                };
                if let Err(why) = self.dock.reply(&data, reply, ctx.now, out) {
                    out.message(Tone::Busy, why);
                }
                true
            }
            Cmd::Find => {
                drop(data);
                self.focus(ctx, Part::Timeline, out);
                if self.timeline.find.is_none() {
                    self.timeline.find = Some(timeline::find::Find::default());
                }
                true
            }
            Cmd::FindNext | Cmd::FindPrev => {
                if self.timeline.find.is_some() {
                    let forward = cmd == Cmd::FindNext;
                    self.timeline.find_step(&data, ctx.styles, forward, out);
                } else {
                    out.message(Tone::Plain, "Nothing to find yet: find opens with /");
                }
                drop(data);
                true
            }
            Cmd::CopyLastCommand => {
                let said = last_command(data.main);
                drop(data);
                match said {
                    Ok(command) => {
                        out.effect(crate::app::Effect::Copy(command.clone()));
                        out.message(Tone::Plain, format!("Copied {command}"));
                    }
                    Err(why) => out.message(Tone::Plain, why),
                }
                true
            }
            Cmd::FocusComposer => {
                drop(data);
                self.focus(ctx, Part::Composer, out);
                true
            }
            Cmd::StepMessage { forward } => {
                self.timeline.step_prompt(&data, ctx.styles, forward, out);
                drop(data);
                self.focus(ctx, Part::Timeline, out);
                true
            }
            _ => {
                drop(data);
                self.composer.command(ctx, cmd, out)
            }
        };
        self.after(ctx, out);
        took
    }

    fn approval_waits(&self, ctx: &Ctx) -> bool {
        self.dock.approval_waits(&self.data(ctx))
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], out: &mut Out) {
        self.reconcile(ctx);
        if self.data(ctx).live.is_some()
            && let Some(kept) = self.kept.take()
        {
            self.dock.take_up(kept);
        }
        let asked = {
            let data = self.data(ctx);
            (data.main).map_or_else(HashMap::new, |view| {
                asked_states::states(view, &data.on_the_way)
            })
        };
        self.asked = asked;
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        self.timeline.project(&data, out);
        mark_new(
            &mut self.timeline,
            &mut self.returning,
            &mut self.departed,
            &data,
        );
        self.dock.sync(&data, out);
        let docked = !self.dock.is_empty(&data);
        drop(data);
        self.note_request(ctx);
        // A card that comes while the transcript has the keys takes them,
        // as nothing is being written there.
        if docked && !self.docked && self.part == Part::Timeline {
            self.part = Part::Dock;
        }
        if !docked && self.part == Part::Dock {
            self.part = Part::Composer;
        }
        if self.part == Part::Agents && self.agents.height(&self.data(ctx)) == 0 {
            self.part = Part::Composer;
        }
        self.docked = docked;
        self.composer.changed(ctx, topics, out);
        self.seek_on(ctx, out);
        self.after(ctx, out);
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        self.composer.acked(ctx, id, result, out);
        self.dock.acked(id, result, out);
        self.agents.acked(id, result, out);
        if self.timeline.removals.acked(id, result, ctx.now) {
            let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
            self.timeline.project(&data, out);
        }
        if !matches!(result, ActResult::Done { .. }) {
            self.prompts.remove(self.session, id);
        }
        self.after(ctx, out);
    }

    fn seek(&mut self, _: &Ctx, found: rampant_view::intent::FoundMessage, out: &mut Out) -> bool {
        self.start_seek(found, out);
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.seek_sent(id, req);
        self.timeline.linker.sent(id, req);
        if let Some(list) = &mut self.prompt_list {
            list.sent(id, req);
        }
        self.timeline.expanded.fetch_sent(id, req);
        self.timeline.thumbs.get_mut().fetch_sent(id, req);
        self.composer.fetch_sent(id, req);
        self.dock.fetch_sent(id, req);
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        self.seek_fetched(ctx, id, body, out);
        if self.timeline.linker.fetched(id, body) {
            self.timeline.forget_all();
        }
        if let Some(list) = &mut self.prompt_list {
            list.fetched(id, body);
        }
        self.timeline.finding_fetched(id, body);
        let (server, waker) = (ctx.env.server.as_ref(), &ctx.env.waker);
        (self.timeline.thumbs.get_mut()).fetched(id, body, server, waker);
        self.composer.fetched(ctx, id, body, out);
        self.dock.fetched(id, body, out);
        self.after(ctx, out);
    }
}

impl Drop for ChatView {
    /// A chat that goes without closing, as the TUI ends, leaves what it
    /// keeps too.
    fn drop(&mut self) {
        self.leave();
    }
}

/// Marks "New" what came since the reader left, once the transcript is
/// there to mark (`returning`); notes where it ends as it is seen
/// (`departed`).
fn mark_new(
    timeline: &mut Timeline,
    returning: &mut Option<Option<Departure>>,
    departed: &mut Option<Departure>,
    data: &Data,
) {
    let Some(view) = data.main else {
        return;
    };
    if let Some(departure) = returning.as_ref()
        && (departure.is_some() || data.live.is_some())
    {
        let unread = data.live.and_then(|l| l.state.last_turn);
        let parsed = |id: &ItemId| timeline.parsed(id);
        let boundary = away::first_new(&view.rows, departure.as_ref(), unread, parsed);
        *returning = None;
        timeline.set_away(boundary);
    }
    *departed = Some(away::departure(&view.rows, |id| timeline.parsed(id)));
}

/// The last shell command the agent wrote in a reply that is loaded, for
/// copy-last-command; else why there is none.
pub(crate) fn last_command(view: Option<&TimelineView>) -> Result<String, &'static str> {
    use rampant_model::{ItemBody, ItemStatus};
    let view = view.ok_or("The transcript hasn't loaded yet")?;
    let found = (view.rows.values().rev()).find_map(|row| match &row.item.body {
        ItemBody::AssistantText { text, .. } => {
            let streaming = row.item.status == ItemStatus::Streaming;
            markup::commands::last_command(text, streaming)
        }
        _ => None,
    });
    match (found, view.older) {
        (Some(command), _) => Ok(command),
        (None, None) => Err("The agent gave no command in this chat"),
        (None, Some(_)) => Err("No command in the replies loaded: scroll up to load earlier ones"),
    }
}
