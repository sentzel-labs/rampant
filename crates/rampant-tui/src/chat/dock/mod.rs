//! What the agent waits on the user for, between the transcript and the
//! composer, a card each, as the desktop's dock has them: approvals
//! (Allow once, Allow for session or the agent's own always option, Deny,
//! Deny with feedback; a plan's two ways to approve and Keep planning),
//! questions (options, several picked, an own answer, a form one
//! question at a time), a request Rampant can't show (Deny or Interrupt),
//! a private request (MCP forms, browser sign-ins, permissions, dialogs),
//! a secret (typed masked, never into the draft), an async question of
//! the newest reply, and what the agents this one started wait on.
//!
//! With the dock focused, the card's keys answer the first card, or the
//! one ← → pick: `y` allows, `a` allows always, `n` denies, `f` writes
//! feedback, digits pick options, Space toggles the option under the
//! cursor, Enter answers. The prefix's approve and deny commands answer the
//! first approval from anywhere. As in the desktop app, a key answers an
//! approval only once its card has shown for [`SETTLE`].

pub mod asked;
pub mod field;
pub mod kept;
pub mod workers;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use rampant_model::config::keys::display_key;
use rampant_model::{
    ActionId, AgentMode, AlwaysOffer, AsyncQuestion, Harness, ItemBody, ItemId, OpenRequest,
    Question, Request, RequestId, SessionGrant, TurnState,
};
use rampant_protocol::interaction::{Decision, Field as FormField, Kind, Prompt};
use rampant_protocol::{
    ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, QuestionAnswer, SendMode, secret,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;
use serde_json::Value;

use self::field::Field;
use super::Data;
use super::timeline::lines::{Lines, Piece};
use super::timeline::markdown::Md;
use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::theme::Theme;
use crate::views::{Key, Out};

/// How long a request's card has shown before the keys answer it, so a
/// press meant for the one before it doesn't.
pub const SETTLE: Duration = Duration::from_millis(500);

/// The verb of an approval whose tool says nothing more.
pub const GENERIC_VERB: &str = "to run?";

/// The most lines a card's well shows.
const WELL_LINES: usize = 12;

const SECRET_WARNING: &str = "Kept out of chat. Commands running as you can read this file and \
    may print its contents. Rampant deletes it when this turn ends or after 30 minutes, whichever \
    comes first.";

/// An answer the approve and deny commands give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Allow,
    Deny,
}

/// A form's progress, or a card's own answers.
#[derive(Clone, Debug, Default)]
struct Form {
    /// The question the user opened.
    open: Option<usize>,
    /// Each question's own answer.
    own: Vec<String>,
}

/// What the field on a card is for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Typing {
    Feedback(RequestId),
    Own(RequestId, usize),
    /// A private form's field.
    Input(RequestId, usize),
    Secret,
    Async(String),
}

/// A private request's card.
#[derive(Default)]
struct Interaction {
    /// The fetch on its way, `Some(None)` until its ID is known.
    pending: Option<Option<FetchId>>,
    /// The decision on its way.
    deciding: Option<Decision>,
    prompt: Option<Box<Prompt>>,
    failed: bool,
    settled: bool,
    /// A form's values, as typed or picked.
    inputs: Vec<Input>,
    /// The field the keys edit.
    at: usize,
}

#[derive(Clone, Debug)]
enum Input {
    Text(String),
    Pick(Option<Value>),
}

impl Input {
    fn new(field: &FormField) -> Self {
        let default = field.schema.get("default");
        if !field.options.is_empty() {
            return Self::Pick(default.cloned());
        }
        Self::Text(match default {
            None => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        })
    }

    fn value(&self, field: &FormField) -> Option<Value> {
        match self {
            Self::Text(text) => {
                if text.is_empty() && !(field.required && field.schema["type"] == "string") {
                    return None;
                }
                if field.schema["type"] == "string" {
                    Some(Value::String(text.clone()))
                } else {
                    Some(serde_json::from_str(text).unwrap_or(Value::Null))
                }
            }
            Self::Pick(v) => v.clone(),
        }
    }
}

/// The secret's card.
struct Secret {
    id: String,
    label: Option<secret::Label>,
    pending: Option<Option<FetchId>>,
    providing: bool,
    failed: bool,
}

/// A card the dock shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Card {
    Secret,
    Request(Box<OpenRequest>),
    Async(AsyncQuestion),
    Worker(usize),
}

pub struct Dock {
    session: SessionId,
    picks: HashMap<RequestId, Vec<Vec<String>>>,
    forms: HashMap<RequestId, Form>,
    typing: Option<Typing>,
    pub field: Field,
    /// Requests answered from here, by the action that answers each.
    sent: HashMap<ActionId, RequestId>,
    taken: HashSet<RequestId>,
    /// Async questions answered from here.
    async_sent: HashSet<String>,
    /// The approval the keys answer, and when its card first showed.
    drawn: RefCell<Option<(RequestId, Instant)>>,
    /// The card the keys answer, of [`Self::cards`].
    pub selected: usize,
    /// The option under the cursor of the question keys pick for.
    option: usize,
    interactions: HashMap<RequestId, Interaction>,
    secret: Option<Secret>,
    pub workers: workers::Workers,
}

use rampant_model::SessionId;

impl Dock {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            picks: HashMap::new(),
            forms: HashMap::new(),
            typing: None,
            field: Field::default(),
            sent: HashMap::new(),
            taken: HashSet::new(),
            async_sent: HashSet::new(),
            drawn: RefCell::new(None),
            selected: 0,
            option: 0,
            interactions: HashMap::new(),
            secret: None,
            workers: workers::Workers::new(session),
        }
    }

    // ---- What there is.

    fn open<'a>(data: &'a Data) -> &'a [OpenRequest] {
        data.live.map_or(&[], |l| &l.state.open_requests)
    }

    /// The cards, in the order they show.
    pub fn cards(&self, data: &Data) -> Vec<Card> {
        let mut cards = Vec::new();
        if self.secret.is_some() {
            cards.push(Card::Secret);
        }
        cards.extend((Self::open(data).iter().cloned()).map(|r| Card::Request(Box::new(r))));
        if key_target(Self::open(data)).is_none()
            && let Some(q) = self.keyed_async(data)
        {
            cards.push(Card::Async(q));
        }
        cards.extend((0..self.workers.rows.len()).map(Card::Worker));
        cards
    }

    pub fn is_empty(&self, data: &Data) -> bool {
        self.cards(data).is_empty()
    }

    fn current(&self, data: &Data) -> Option<Card> {
        let cards = self.cards(data);
        let n = cards.len();
        cards
            .into_iter()
            .nth(self.selected.min(n.saturating_sub(1)))
    }

    fn keyed_async(&self, data: &Data) -> Option<AsyncQuestion> {
        let main = data.main?;
        let q = asked::keyed(main, data.asked)?;
        (!self.async_sent.contains(&q.id)).then_some(q)
    }

    fn is_claude(data: &Data) -> bool {
        data.harness == Harness::Claude
    }

    fn is_plan(data: &Data, open: &OpenRequest) -> bool {
        Self::is_claude(data)
            && matches!(&open.req, Request::Approval { tool, .. } if tool == "ExitPlanMode")
    }

    fn is_form(data: &Data, questions: &[Question]) -> bool {
        data.harness != Harness::Claude
            && (questions.len() > 1 || questions.first().is_some_and(|q| q.multi_select))
    }

    /// Whether `request` has its answer, or one is on its way: sent from
    /// here, or in the transcript already.
    pub fn answer_taken(&self, data: &Data, request: &RequestId) -> bool {
        self.taken.contains(request)
            || (data.main)
                .and_then(|v| v.get(&ItemId::request(request)))
                .is_some_and(|row| {
                    matches!(
                        row.item.body,
                        ItemBody::Request {
                            resolution: Some(_),
                            ..
                        }
                    )
                })
    }

    /// The approval the keys answer: the first open one with no answer.
    pub fn keyed_approval<'a>(&self, data: &'a Data) -> Option<&'a OpenRequest> {
        Self::open(data)
            .iter()
            .find(|r| matches!(r.req, Request::Approval { .. }) && !self.answer_taken(data, &r.id))
    }

    /// Whether an approval waits on the user.
    pub fn approval_waits(&self, data: &Data) -> bool {
        self.keyed_approval(data).is_some()
    }

    fn unsupported(data: &Data) -> bool {
        (Self::open(data).iter()).any(|r| matches!(r.req, Request::Unsupported { .. }))
    }

    /// The questions of `request` if it is open and can be answered now.
    fn can_pick(&self, data: &Data, request: &RequestId) -> Option<Vec<Question>> {
        if !data.can_act || self.answer_taken(data, request) || Self::unsupported(data) {
            return None;
        }
        Self::open(data).iter().find_map(|r| match &r.req {
            Request::Question { questions } if r.id == *request => Some(questions.clone()),
            _ => None,
        })
    }

    fn answered(&self, request: &RequestId, qi: usize) -> bool {
        answered(self.picks.get(request), self.forms.get(request), qi)
    }

    /// Whether a card's field has the keys.
    pub fn typing(&self) -> bool {
        self.typing.is_some()
    }

    // ---- Keeping up with rampantd.

    /// Takes in what the topics say now: inspects new private requests
    /// and secrets, and forgets what closed.
    pub fn sync(&mut self, data: &Data, out: &mut Out) {
        let open = Self::open(data);
        let ids: HashSet<&RequestId> = open.iter().map(|r| &r.id).collect();
        self.picks.retain(|id, _| ids.contains(id));
        self.forms.retain(|id, _| ids.contains(id));
        self.taken.retain(|id| ids.contains(id));
        self.interactions.retain(|id, _| ids.contains(id));
        let typing_gone = match &self.typing {
            Some(Typing::Feedback(r) | Typing::Own(r, _) | Typing::Input(r, _)) => !ids.contains(r),
            Some(Typing::Secret) => data.live.and_then(|l| l.secret.as_ref()).is_none(),
            Some(Typing::Async(q)) => self.keyed_async(data).is_none_or(|k| k.id != *q),
            None => false,
        };
        if typing_gone {
            self.typing = None;
            self.field = Field::default();
        }
        for r in open
            .iter()
            .filter(|r| matches!(r.req, Request::Interactive {}))
        {
            if !self.interactions.contains_key(&r.id) {
                self.interactions
                    .insert(r.id.clone(), Interaction::default());
                self.respond(r.id.clone(), Decision::Inspect, out);
            }
        }
        let secret = (data.live)
            .filter(|_| data.can_act)
            .and_then(|l| l.secret.as_ref())
            .map(|p| p.id.clone());
        if self.secret.as_ref().map(|s| &s.id) != secret.as_ref() {
            self.secret = None;
            if self.typing == Some(Typing::Secret) {
                self.typing = None;
                self.field = Field::default();
            }
            if let Some(id) = secret {
                self.secret = Some(Secret {
                    id: id.clone(),
                    label: None,
                    pending: None,
                    providing: false,
                    failed: false,
                });
                self.secret_fetch(secret::Request::Inspect { id }, out);
            }
        }
        if let Some(index) = data.index {
            self.workers.sync(index, out);
        }
        let n = self.cards(data).len();
        self.selected = self.selected.min(n.saturating_sub(1));
    }

    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        match req {
            FetchReq::Interaction { request, .. } => {
                if let Some(card) = self.interactions.get_mut(request)
                    && card.pending == Some(None)
                {
                    card.pending = Some(Some(id));
                }
            }
            FetchReq::Secret { .. } => {
                if let Some(s) = &mut self.secret
                    && s.pending == Some(None)
                {
                    s.pending = Some(Some(id));
                }
            }
            FetchReq::RequestOutcome { .. } => self.workers.fetch_sent(id, req),
            _ => {}
        }
    }

    pub fn fetched(
        &mut self,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) -> bool {
        if let Some((request, card)) =
            (self.interactions.iter_mut()).find(|(_, c)| c.pending == Some(Some(id)))
        {
            let request = request.clone();
            card.pending = None;
            let opening = matches!(card.deciding.take(), Some(Decision::Open));
            match body {
                Ok(FetchBody::Interaction {
                    prompt: Some(prompt),
                    ..
                }) => {
                    if let Kind::Form(fields) = &prompt.kind {
                        card.inputs = fields.iter().map(Input::new).collect();
                    }
                    card.prompt = Some(prompt.clone());
                }
                Ok(FetchBody::Interaction {
                    browser: Some(url),
                    prompt: None,
                }) if opening => {
                    out.effect(Effect::OpenUrl(url.as_str().to_owned()));
                    self.respond(request, Decision::Opened(url.clone()), out);
                }
                Ok(FetchBody::Interaction {
                    prompt: None,
                    browser: None,
                }) => {
                    card.settled = true;
                    card.prompt = None;
                    card.inputs.clear();
                }
                _ => card.failed = true,
            }
            return true;
        }
        if let Some(s) = &mut self.secret
            && s.pending == Some(Some(id))
        {
            s.pending = None;
            if s.providing && !matches!(body, Ok(FetchBody::Secret(secret::Reply::Settled))) {
                out.message(
                    Tone::Bad,
                    "Could not confirm delivery. A fresh request may be needed.",
                );
            }
            s.providing = false;
            match body {
                Ok(FetchBody::Secret(secret::Reply::Metadata(label))) => {
                    s.label = Some(label.clone())
                }
                Ok(FetchBody::Secret(secret::Reply::Settled)) => s.label = None,
                _ => s.failed = true,
            }
            return true;
        }
        self.workers.fetched(id, body, out)
    }

    /// An answer sent from here came back: one refused can be given again.
    pub fn acked(&mut self, id: ActionId, result: &ActResult, out: &mut Out) -> bool {
        if self.workers.acked(id, result, out) {
            return true;
        }
        let Some(request) = self.sent.remove(&id) else {
            return false;
        };
        if !matches!(result, ActResult::Done { .. }) {
            self.taken.remove(&request);
            out.message(Tone::Bad, "Couldn't send the answer.");
        }
        true
    }

    // ---- Answering.

    fn act(&mut self, request: &RequestId, action: Action, out: &mut Out) {
        let id = out.act(action);
        self.sent.insert(id, request.clone());
        self.taken.insert(request.clone());
    }

    pub fn approve(&mut self, request: &RequestId, mode: Option<AgentMode>, out: &mut Out) {
        let action = Action::Approve {
            session: self.session,
            request: request.clone(),
            mode,
            from: None,
            chat: None,
        };
        self.act(request, action, out);
    }

    fn approve_always(&mut self, request: &RequestId, out: &mut Out) {
        let action = Action::ApproveAlways {
            session: self.session,
            request: request.clone(),
            from: None,
        };
        self.act(request, action, out);
    }

    pub fn deny(&mut self, request: &RequestId, message: Option<String>, out: &mut Out) {
        let action = Action::Deny {
            session: self.session,
            request: request.clone(),
            message,
            from: None,
            chat: None,
        };
        self.act(request, action, out);
        if matches!(&self.typing, Some(Typing::Feedback(r)) if r == request) {
            self.typing = None;
            self.field = Field::default();
        }
    }

    fn answer(
        &mut self,
        request: &RequestId,
        questions: &[Question],
        picks: Vec<Vec<String>>,
        out: &mut Out,
    ) {
        let own = self
            .forms
            .get(request)
            .map(|f| f.own.clone())
            .unwrap_or_default();
        let answers = (questions.iter().zip(picks).enumerate())
            .map(|(qi, (q, labels))| QuestionAnswer {
                question: q.question.clone(),
                labels,
                text: own
                    .get(qi)
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty()),
            })
            .collect();
        let action = Action::Answer {
            session: self.session,
            request: request.clone(),
            answers,
            from: None,
        };
        self.act(request, action, out);
        if matches!(&self.typing, Some(Typing::Own(r, _)) if r == request) {
            self.typing = None;
            self.field = Field::default();
        }
    }

    fn submit(&mut self, request: &RequestId, questions: &[Question], out: &mut Out) {
        let mut picks = self.picks.get(request).cloned().unwrap_or_default();
        picks.resize(questions.len(), Vec::new());
        self.answer(request, questions, picks, out);
    }

    /// Picks option `label` of question `qi`: a lone single choice answers
    /// at once; otherwise a single choice replaces the question's pick and
    /// a multiple choice is toggled.
    fn pick(
        &mut self,
        data: &Data,
        request: &RequestId,
        questions: &[Question],
        qi: usize,
        label: String,
        out: &mut Out,
    ) {
        let single = questions.len() == 1 && !questions[0].multi_select;
        if single {
            if let Some(form) = self.forms.get_mut(request)
                && let Some(own) = form.own.get_mut(qi)
            {
                own.clear();
            }
            self.answer(request, questions, vec![vec![label]], out);
            return;
        }
        let picks = (self.picks.entry(request.clone()))
            .or_insert_with(|| vec![Vec::new(); questions.len()]);
        let chosen = &mut picks[qi];
        if questions[qi].multi_select {
            match chosen.iter().position(|l| *l == label) {
                Some(ix) => {
                    chosen.remove(ix);
                }
                None => chosen.push(label),
            }
        } else {
            *chosen = vec![label];
        }
        let form = self.forms.entry(request.clone()).or_default();
        if !questions[qi].multi_select {
            // A pick replaces the question's own answer, and moves on.
            if let Some(own) = form.own.get_mut(qi) {
                own.clear();
            }
            form.open = None;
            self.option = 0;
        } else if Self::is_form(data, questions) {
            form.open = Some(qi);
        }
    }

    /// Moves on to the next question without an answer, or submits once
    /// each has one.
    fn advance(&mut self, data: &Data, request: &RequestId, questions: &[Question], out: &mut Out) {
        let n = questions.len();
        if (0..n).all(|qi| self.answered(request, qi)) {
            self.submit(request, questions, out);
            return;
        }
        if !Self::is_form(data, questions) {
            if let Some(form) = self.forms.get_mut(request) {
                form.open = None;
            }
            return;
        }
        let current = pick_target(questions, self.picks.get(request), self.forms.get(request));
        let next = (1..n)
            .map(|d| (current + d) % n)
            .find(|&qi| !self.answered(request, qi));
        if let Some(next) = next {
            self.forms.entry(request.clone()).or_default().open = Some(next);
            self.option = 0;
        }
    }

    /// Opens the field for question `qi`'s own answer.
    fn write_own(&mut self, request: &RequestId, qi: usize) {
        let form = self.forms.entry(request.clone()).or_default();
        form.open = Some(qi);
        if form.own.len() <= qi {
            form.own.resize(qi + 1, String::new());
        }
        self.field = Field::new(&form.own[qi]);
        self.typing = Some(Typing::Own(request.clone(), qi));
    }

    fn answer_async(&mut self, data: &Data, q: &AsyncQuestion, answer: &str, out: &mut Out) {
        let answer = answer.trim();
        if answer.is_empty() || !data.can_act {
            return;
        }
        let running = data
            .live
            .is_some_and(|l| matches!(l.state.turn, TurnState::Running { .. }));
        let action = Action::Send {
            session: self.session,
            text: rampant_model::async_questions::reply(q, answer),
            attachments: Vec::new(),
            mode: if running {
                SendMode::Steer
            } else {
                SendMode::Queue
            },
            consumes_draft_rev: None,
            from: None,
            no_report: false,
        };
        out.act(action);
        self.async_sent.insert(q.id.clone());
        if self.typing == Some(Typing::Async(q.id.clone())) {
            self.typing = None;
            self.field = Field::default();
        }
    }

    fn interrupt(&self, data: &Data, out: &mut Out) {
        if let Some(TurnState::Running { turn, .. }) = data.live.map(|l| &l.state.turn) {
            out.act(Action::Interrupt {
                session: self.session,
                turn: *turn,
            });
        }
    }

    fn respond(&mut self, request: RequestId, decision: Decision, out: &mut Out) {
        let Some(card) = self.interactions.get_mut(&request) else {
            return;
        };
        if card.pending.is_some() || card.settled {
            return;
        }
        card.failed = false;
        card.pending = Some(None);
        card.deciding = Some(decision.clone());
        out.fetch(FetchReq::Interaction {
            session: self.session,
            request,
            decision,
        });
    }

    fn secret_fetch(&mut self, request: secret::Request, out: &mut Out) {
        let Some(s) = &mut self.secret else {
            return;
        };
        if s.pending.is_some() {
            return;
        }
        s.providing = matches!(request, secret::Request::Provide { .. });
        s.pending = Some(None);
        out.fetch(FetchReq::Secret {
            session: self.session,
            request,
        });
    }

    fn submit_secret(&mut self, provide: bool, out: &mut Out) {
        let Some(s) = (self.secret.as_ref())
            .filter(|s| s.pending.is_none() && !s.failed && s.label.is_some())
        else {
            return;
        };
        let id = s.id.clone();
        if provide && secret::Answer::validate_insert(&self.field.text, 0).is_err() {
            return;
        }
        let value = self.field.take();
        let request = if provide {
            let Ok(answer) = secret::Answer::try_from(value) else {
                return;
            };
            secret::Request::Provide { id, answer }
        } else {
            secret::Request::Decline { id }
        };
        self.typing = None;
        self.secret_fetch(request, out);
    }

    /// The approve or deny command: answers the first approval as its
    /// card's Allow or Deny does, or says why not.
    pub fn reply(
        &mut self,
        data: &Data,
        reply: Reply,
        now: Instant,
        out: &mut Out,
    ) -> Result<(), &'static str> {
        if !data.can_act {
            return Err("rampantd isn't connected.");
        }
        data.live.ok_or("The session is still loading.")?;
        let open = self
            .keyed_approval(data)
            .ok_or("The agent isn't waiting for approval.")?
            .clone();
        if Self::is_plan(data, &open) {
            return Err("A plan is answered on its card.");
        }
        if matches!(&self.typing, Some(Typing::Feedback(r)) if *r == open.id) {
            return Err("Send or cancel the feedback on the request first.");
        }
        if reply == Reply::Allow && Self::unsupported(data) {
            return Err("The agent also asked something Rampant can't show. Deny that first.");
        }
        let settled = (self.drawn.borrow().as_ref())
            .is_some_and(|(id, since)| *id == open.id && now.duration_since(*since) >= SETTLE);
        if !settled {
            return Err("The request only just appeared. Read it, then press again.");
        }
        // One that isn't the card in view is shown instead, for the next
        // press to answer.
        let cards = self.cards(data);
        let at = cards
            .iter()
            .position(|c| matches!(c, Card::Request(r) if r.id == open.id));
        if let Some(at) = at
            && at != self.selected.min(cards.len().saturating_sub(1))
        {
            self.selected = at;
            return Err("Scrolled to the request. Press again to answer it.");
        }
        match reply {
            Reply::Allow => self.approve(&open.id, None, out),
            Reply::Deny => self.deny(&open.id, None, out),
        }
        Ok(())
    }

    /// Whether the approval `open` can be answered by a key now; the
    /// reason if not.
    fn approval_ready(
        &self,
        data: &Data,
        open: &OpenRequest,
        now: Instant,
    ) -> Result<(), &'static str> {
        if !data.can_act {
            return Err("rampantd isn't connected.");
        }
        if self.answer_taken(data, &open.id) {
            return Err("Its answer is on its way.");
        }
        let settled = (self.drawn.borrow().as_ref())
            .is_some_and(|(id, since)| *id == open.id && now.duration_since(*since) >= SETTLE);
        if !settled {
            return Err("The request only just appeared. Read it, then press again.");
        }
        Ok(())
    }

    /// Digits pick options of the first open question, or of the newest
    /// reply's async question when no request is docked.
    pub fn digit(&mut self, data: &Data, n: usize, out: &mut Out) -> bool {
        let Some(request) = key_target(Self::open(data)).map(|r| r.id.clone()) else {
            let Some(q) = self.keyed_async(data) else {
                return false;
            };
            if n > q.options.len() + 1 {
                return false;
            }
            if n == q.options.len() + 1 {
                self.field = Field::default();
                self.typing = Some(Typing::Async(q.id.clone()));
            } else {
                let answer = q.options[n - 1].clone();
                self.answer_async(data, &q, &answer, out);
            }
            return true;
        };
        let Some(questions) = self.can_pick(data, &request) else {
            return false;
        };
        let qi = pick_target(
            &questions,
            self.picks.get(&request),
            self.forms.get(&request),
        );
        let Some(q) = questions.get(qi) else {
            return false;
        };
        if n == q.options.len() + 1 && data.harness.takes_own_answer(q) {
            self.write_own(&request, qi);
            return true;
        }
        let Some(option) = q.options.get(n - 1) else {
            return false;
        };
        let label = option.label.clone();
        self.pick(data, &request, &questions, qi, label, out);
        true
    }

    /// Whether digits pick an option now.
    pub fn picking(&self, data: &Data) -> bool {
        match key_target(Self::open(data)) {
            Some(open) => self.can_pick(data, &open.id).is_some(),
            None => self.keyed_async(data).is_some(),
        }
    }

    /// The keys, while the dock has them. Returns whether it took `key`.
    pub fn key(&mut self, data: &Data, key: &Key, now: Instant, out: &mut Out) -> bool {
        let p = key.pressed;
        let k = |name: &str| is(p, name);
        if self.typing.is_some() {
            return self.field_key(data, key, out);
        }
        let n = self.cards(data).len();
        if k("left") {
            self.selected = self.selected.saturating_sub(1);
            self.option = 0;
            return true;
        }
        if k("right") {
            self.selected = (self.selected + 1).min(n.saturating_sub(1));
            self.option = 0;
            return true;
        }
        let Some(card) = self.current(data) else {
            return false;
        };
        if let Some(d) = p.typed.as_deref().and_then(|t| t.parse::<usize>().ok())
            && (1..=9).contains(&d)
            && !matches!(&card, Card::Request(r) if matches!(r.req, Request::Interactive {}))
            && !matches!(card, Card::Worker(_))
        {
            return self.digit(data, d, out);
        }
        match card {
            Card::Secret => {
                if k("enter") || p.typed.is_some() {
                    self.typing = Some(Typing::Secret);
                    self.field = Field::masked();
                    if let Some(t) = &p.typed {
                        self.field.insert(t);
                    }
                    return true;
                }
                if k("ctrl-d") {
                    self.submit_secret(false, out);
                    return true;
                }
                false
            }
            Card::Request(open) => self.request_key(data, &open, key, now, out),
            Card::Async(q) => {
                if k("enter") {
                    self.field = Field::default();
                    self.typing = Some(Typing::Async(q.id.clone()));
                    return true;
                }
                false
            }
            Card::Worker(ix) => self.workers.key(ix, key, now, out),
        }
    }

    fn request_key(
        &mut self,
        data: &Data,
        open: &OpenRequest,
        key: &Key,
        now: Instant,
        out: &mut Out,
    ) -> bool {
        let p = key.pressed;
        let k = |name: &str| is(p, name);
        let busy = self.answer_taken(data, &open.id);
        match &open.req {
            Request::Approval { .. } => {
                let plan = Self::is_plan(data, open);
                let unsupported = Self::unsupported(data);
                let ready = |dock: &Self| dock.approval_ready(data, open, now);
                let refuse = |why: &str, out: &mut Out| out.message(Tone::Busy, why);
                if k("y") || (plan && k("e")) || (k("a") && always_label(&open.req).is_some()) {
                    if unsupported {
                        refuse(
                            "The agent also asked something Rampant can't show. Deny that first.",
                            out,
                        );
                    } else if let Err(why) = ready(self) {
                        refuse(why, out);
                    } else if k("a") {
                        self.approve_always(&open.id, out);
                    } else {
                        let mode = (plan && k("y")).then_some(AgentMode::AcceptEdits);
                        self.approve(&open.id, mode, out);
                    }
                    return true;
                }
                if k("n") {
                    match ready(self) {
                        Ok(()) => self.deny(&open.id, None, out),
                        Err(why) => refuse(why, out),
                    }
                    return true;
                }
                if k("f") && Self::is_claude(data) && !busy {
                    self.field = Field::default();
                    self.typing = Some(Typing::Feedback(open.id.clone()));
                    return true;
                }
                false
            }
            Request::Question { questions } => {
                let Some(questions) = self
                    .can_pick(data, &open.id)
                    .or_else(|| Some(questions.clone()))
                else {
                    return false;
                };
                let qi = pick_target(
                    &questions,
                    self.picks.get(&open.id),
                    self.forms.get(&open.id),
                );
                let q = &questions[qi.min(questions.len().saturating_sub(1))];
                let own = data.harness.takes_own_answer(q);
                let rows = q.options.len() + usize::from(own);
                if k("up") || k("k") {
                    self.option = self.option.saturating_sub(1);
                    return true;
                }
                if k("down") || k("j") {
                    self.option = (self.option + 1).min(rows.saturating_sub(1));
                    return true;
                }
                if self.can_pick(data, &open.id).is_none() {
                    return k("enter") || k("space");
                }
                if k("space")
                    || (k("enter") && q.options.len() > self.option && !self.answered(&open.id, qi))
                {
                    if self.option == q.options.len() && own {
                        self.write_own(&open.id, qi);
                    } else if let Some(o) = q.options.get(self.option) {
                        let label = o.label.clone();
                        self.pick(data, &open.id, &questions, qi, label, out);
                    }
                    return true;
                }
                if k("enter") {
                    if self.option == q.options.len() && own && !self.answered(&open.id, qi) {
                        self.write_own(&open.id, qi);
                    } else {
                        self.advance(data, &open.id, &questions, out);
                    }
                    return true;
                }
                if k("n") {
                    self.deny(&open.id, None, out);
                    return true;
                }
                false
            }
            Request::Unsupported { .. } => {
                if k("n") && !busy && data.can_act {
                    self.deny(&open.id, None, out);
                    return true;
                }
                if k("i") {
                    self.interrupt(data, out);
                    return true;
                }
                false
            }
            Request::Interactive {} => self.interaction_key(data, open, key, out),
        }
    }

    fn interaction_key(
        &mut self,
        data: &Data,
        open: &OpenRequest,
        key: &Key,
        out: &mut Out,
    ) -> bool {
        let p = key.pressed;
        let k = |name: &str| is(p, name);
        let id = open.id.clone();
        let Some(card) = self.interactions.get(&id) else {
            return false;
        };
        if !data.can_act || card.pending.is_some() || card.settled {
            return false;
        }
        if card.failed && card.prompt.is_none() {
            if k("r") {
                self.respond(id, Decision::Inspect, out);
                return true;
            }
            return false;
        }
        let Some(prompt) = card.prompt.clone() else {
            return false;
        };
        let decide = |dock: &mut Self, d: Decision, out: &mut Out| {
            dock.respond(id.clone(), d, out);
            true
        };
        match &prompt.kind {
            Kind::Form(fields) => {
                let at = card.at.min(fields.len().saturating_sub(1));
                if k("up") {
                    if let Some(c) = self.interactions.get_mut(&id) {
                        c.at = at.saturating_sub(1);
                    }
                    return true;
                }
                if k("down") {
                    if let Some(c) = self.interactions.get_mut(&id) {
                        c.at = (at + 1).min(fields.len().saturating_sub(1));
                    }
                    return true;
                }
                if k("ctrl-d") {
                    return decide(self, Decision::Decline, out);
                }
                if k("ctrl-x") {
                    return decide(self, Decision::Cancel, out);
                }
                if k("enter") {
                    let content = form_content(fields, &card.inputs);
                    if rampant_protocol::interaction::valid(fields, &content) {
                        return decide(self, Decision::Submit(content), out);
                    }
                    out.message(Tone::Busy, "Fill in the required fields first.");
                    return true;
                }
                match (fields.get(at), card.inputs.get(at).cloned()) {
                    (Some(field), Some(Input::Pick(value))) if k("space") => {
                        let next = cycle(field, value.as_ref());
                        if let Some(c) = self.interactions.get_mut(&id) {
                            c.inputs[at] = Input::Pick(next);
                        }
                        true
                    }
                    (Some(_), Some(Input::Text(text))) if p.typed.is_some() || k("backspace") => {
                        self.field = Field::new(&text);
                        self.typing = Some(Typing::Input(id.clone(), at));
                        self.field_key(data, key, out)
                    }
                    _ => false,
                }
            }
            Kind::Browser => match () {
                _ if k("o") => decide(self, Decision::Open, out),
                _ if k("d") => decide(self, Decision::Decline, out),
                _ if k("c") => decide(self, Decision::Cancel, out),
                _ => false,
            },
            Kind::Tool => match () {
                _ if k("y") => decide(self, Decision::Allow, out),
                _ if k("n") => decide(self, Decision::Decline, out),
                _ => false,
            },
            Kind::Permissions => match () {
                _ if k("y") => decide(self, Decision::Allow, out),
                _ if k("a") => decide(self, Decision::AllowSession, out),
                _ if k("n") => decide(self, Decision::Decline, out),
                _ => false,
            },
            Kind::Dialog(options) => {
                if let Some(d) = p.typed.as_deref().and_then(|t| t.parse::<usize>().ok())
                    && let Some((result, _)) = options.get(d.wrapping_sub(1))
                {
                    return decide(self, Decision::Choose(result.clone()), out);
                }
                k("c") && decide(self, Decision::Cancel, out)
            }
            Kind::Invalid => k("c") && decide(self, Decision::Cancel, out),
        }
    }

    /// The keys while a card's field has them: Enter sends what it is for,
    /// Esc puts it away.
    fn field_key(&mut self, data: &Data, key: &Key, out: &mut Out) -> bool {
        let Some(typing) = self.typing.clone() else {
            return false;
        };
        let p = key.pressed;
        if is(p, "escape") {
            match &typing {
                Typing::Own(r, qi) => {
                    let text = self.field.take();
                    if let Some(own) = self.forms.get_mut(r).and_then(|f| f.own.get_mut(*qi)) {
                        *own = text;
                    }
                }
                Typing::Input(r, at) => {
                    let text = self.field.take();
                    if let Some(c) = self.interactions.get_mut(r) {
                        c.inputs[*at] = Input::Text(text);
                    }
                }
                _ => {
                    self.field.take();
                }
            }
            self.typing = None;
            return true;
        }
        if is(p, "enter") {
            match typing {
                Typing::Feedback(r) => {
                    let text = self.field.text.trim().to_owned();
                    if !text.is_empty() && Self::is_claude(data) && !self.answer_taken(data, &r) {
                        self.deny(&r, Some(text), out);
                    }
                }
                Typing::Own(r, qi) => {
                    let text = self.field.take();
                    self.typing = None;
                    if let Some(form) = self.forms.get_mut(&r) {
                        if form.own.len() <= qi {
                            form.own.resize(qi + 1, String::new());
                        }
                        form.own[qi] = text;
                        form.open = None;
                    }
                    // An own answer replaces a single choice's pick.
                    if let Some(questions) = self.can_pick(data, &r) {
                        if !questions[qi].multi_select
                            && let Some(p) = self.picks.get_mut(&r).and_then(|p| p.get_mut(qi))
                        {
                            p.clear();
                        }
                        self.advance(data, &r, &questions, out);
                    }
                }
                Typing::Input(r, at) => {
                    let text = self.field.take();
                    self.typing = None;
                    if let Some(c) = self.interactions.get_mut(&r) {
                        c.inputs[at] = Input::Text(text);
                    }
                }
                Typing::Secret => self.submit_secret(true, out),
                Typing::Async(q) => {
                    let text = self.field.text.clone();
                    if let Some(q) = self.keyed_async(data).filter(|k| k.id == q) {
                        self.answer_async(data, &q, &text, out);
                    }
                }
            }
            return true;
        }
        if typing == Typing::Secret && is(p, "ctrl-d") {
            self.submit_secret(false, out);
            return true;
        }
        if typing == Typing::Secret
            && let Some(t) = &p.typed
            && let Err(why) = secret::Answer::validate_insert(t, self.field.text.len())
        {
            out.message(Tone::Busy, why);
            return true;
        }
        // Tab and the moves out are the chat's.
        if is(p, "tab") || is(p, "shift-tab") {
            return false;
        }
        self.field.key(key);
        if let Typing::Input(r, at) = &typing
            && let Some(c) = self.interactions.get_mut(r)
        {
            c.inputs[*at] = Input::Text(self.field.text.clone());
        }
        true
    }

    pub fn paste(&mut self, text: &str) -> bool {
        if self.typing.is_some() {
            let line = text.lines().next().unwrap_or("");
            if self.typing == Some(Typing::Secret)
                && secret::Answer::validate_insert(line, self.field.text.len()).is_err()
            {
                return true;
            }
            self.field.insert(line);
            return true;
        }
        false
    }

    // ---- Drawing.

    /// The lines of the card the keys answer, and the others as one line
    /// each, with where the field goes.
    pub fn lines(
        &self,
        data: &Data,
        theme: &Theme,
        width: usize,
        focused: bool,
    ) -> (Lines, Option<(usize, usize)>) {
        let mut out = Lines::new(width.max(1));
        let mut field_at = None;
        let cards = self.cards(data);
        if cards.is_empty() {
            return (out, None);
        }
        let selected = self.selected.min(cards.len() - 1);
        let card = &cards[selected];
        // The approval the keys answer is new while another is drawn.
        let keyed = self.keyed_approval(data).map(|o| o.id.clone());
        let new = self.drawn.borrow().as_ref().map(|(id, _)| id) != keyed.as_ref();
        if new {
            *self.drawn.borrow_mut() = keyed.map(|id| (id, data.now));
        }
        match card {
            Card::Secret => self.secret_lines(theme, &mut out, &mut field_at),
            Card::Request(open) => self.request_lines(data, theme, open, &mut out, &mut field_at),
            Card::Async(q) => self.async_lines(theme, q, &mut out, &mut field_at),
            Card::Worker(ix) => self.workers.lines(*ix, data, theme, &mut out),
        }
        if cards.len() > 1 {
            let others = cards.len() - 1;
            let s = if others == 1 { "" } else { "s" };
            out.line(vec![Span::styled(
                format!(
                    "{} of {} · {others} more card{s} · ← → between them",
                    selected + 1,
                    cards.len()
                ),
                theme.faint(),
            )]);
        }
        if !focused && self.picking(data) && !self.typing() {
            out.line(vec![Span::styled(
                "Esc, then the digits pick".to_owned(),
                theme.faint(),
            )]);
        }
        (out, field_at)
    }

    fn head(out: &mut Lines, _: &Theme, glyph: &str, tone: Style, title: Vec<Span<'static>>) {
        let mut spans = vec![Span::styled(format!("{glyph} "), tone)];
        spans.extend(title);
        out.line(spans);
    }

    fn keys(out: &mut Lines, theme: &Theme, keys: &[(&str, &str)]) {
        let mut spans = Vec::new();
        for (n, (key, label)) in keys.iter().enumerate() {
            if n > 0 {
                spans.push(Span::styled("  ", theme.faint()));
            }
            spans.push(Span::styled(format!(" {key} "), theme.key()));
            spans.push(Span::styled(format!(" {label}"), theme.text()));
        }
        out.line(spans);
    }

    fn well(out: &mut Lines, theme: &Theme, text: &str, shell: bool) {
        let well = Style::new().bg(theme.color(theme.scheme.well));
        let all: Vec<&str> = text.lines().collect();
        for (n, line) in all.iter().take(WELL_LINES).enumerate() {
            let prefix = if shell && n == 0 { "$ " } else { "  " };
            let style = well.patch(theme.text());
            let lead = vec![Span::styled(prefix.to_owned(), well.patch(theme.faint()))];
            out.verbatim(line, style, &lead);
        }
        if all.len() > WELL_LINES {
            out.line(vec![Span::styled(
                format!("  … {} more lines", all.len() - WELL_LINES),
                theme.faint(),
            )]);
        }
    }

    fn field_line(
        &self,
        out: &mut Lines,
        theme: &Theme,
        label: &str,
        field_at: &mut Option<(usize, usize)>,
    ) {
        let width = label.chars().count() + 1;
        let shown = self.field.shown();
        out.line(vec![
            Span::styled(format!("{label} "), theme.muted()),
            Span::styled(shown, theme.strong()),
        ]);
        *field_at = Some((out.len() - 1, width));
    }

    fn request_lines(
        &self,
        data: &Data,
        theme: &Theme,
        open: &OpenRequest,
        out: &mut Lines,
        field_at: &mut Option<(usize, usize)>,
    ) {
        let s = theme.scheme;
        let wait = theme.fg(s.wait);
        let busy = self.answer_taken(data, &open.id);
        let unsupported = Self::unsupported(data);
        match &open.req {
            Request::Approval {
                tool,
                input,
                subagent,
                ..
            } => {
                let plan = Self::is_plan(data, open);
                let mcp = rampant_model::mcp_title(tool);
                if plan {
                    Self::head(
                        out,
                        theme,
                        "◆",
                        wait,
                        vec![Span::styled("Proposed plan".to_owned(), theme.strong())],
                    );
                    if let Some(source) = input["plan"].as_str().filter(|s| !s.trim().is_empty()) {
                        let doc = markup::github::parse_reply(source);
                        Md::new(theme).blocks(&doc.blocks, out, &[Span::raw("  ")]);
                    }
                    review_fields(out, theme, input, true);
                } else {
                    let (verb, text) = if mcp.is_some() && (input.is_object() || input.is_null()) {
                        (GENERIC_VERB, None)
                    } else {
                        approval_text(tool, input, &data.dirs)
                    };
                    let who = subagent.as_ref().map(|task| {
                        (data.live.into_iter())
                            .flat_map(|l| &l.state.tasks)
                            .find(|t| t.id == *task)
                            .map_or_else(|| "A subagent".to_owned(), |t| t.description.clone())
                    });
                    let tool_name = mcp.clone().unwrap_or_else(|| tool.clone());
                    let title = match &who {
                        None => vec![
                            Span::styled("Allow ".to_owned(), theme.strong()),
                            Span::styled(tool_name, theme.accent()),
                            Span::styled(format!(" {verb}"), theme.strong()),
                        ],
                        Some(who) if verb == GENERIC_VERB => vec![
                            Span::styled("Allow ".to_owned(), theme.strong()),
                            Span::styled(who.clone(), wait),
                            Span::styled(" to run ".to_owned(), theme.strong()),
                            Span::styled(tool_name, theme.accent()),
                            Span::styled("?".to_owned(), theme.strong()),
                        ],
                        Some(who) => vec![
                            Span::styled("Allow ".to_owned(), theme.strong()),
                            Span::styled(who.clone(), wait),
                            Span::styled(format!(" {verb}"), theme.strong()),
                        ],
                    };
                    Self::head(out, theme, "◆", wait, title);
                    match text {
                        Some((shell, text)) => Self::well(out, theme, &text, shell),
                        None => review_fields(out, theme, input, false),
                    }
                }
                if busy {
                    out.line(vec![Span::styled("Sending…".to_owned(), theme.muted())]);
                    return;
                }
                if let Some(Typing::Feedback(r)) = &self.typing
                    && *r == open.id
                {
                    self.field_line(out, theme, "Feedback:", field_at);
                    let send = if plan {
                        "Keep planning"
                    } else {
                        "Deny with feedback"
                    };
                    Self::keys(out, theme, &[("↵", send), ("Esc", "Cancel")]);
                    return;
                }
                let always = always_label(&open.req);
                let lone = always.is_none() && data.harness != Harness::Claude;
                let mut keys: Vec<(&str, String)> = Vec::new();
                if plan {
                    keys.push(("y", "Approve, auto-accept edits".into()));
                    keys.push(("e", "Approve, ask for edits".into()));
                } else {
                    keys.push(("y", if lone { "Allow" } else { "Allow once" }.into()));
                }
                if let Some(label) = &always {
                    let grants = label.grants.join(", ");
                    keys.push((
                        "a",
                        match grants.is_empty() {
                            true => label.action.clone(),
                            false => format!("{} {grants}", label.action),
                        },
                    ));
                }
                if Self::is_claude(data) {
                    keys.push((
                        "f",
                        if plan {
                            "Keep planning with feedback…"
                        } else {
                            "Deny with feedback…"
                        }
                        .into(),
                    ));
                }
                keys.push(("n", if plan { "Keep planning" } else { "Deny" }.into()));
                let refs: Vec<(&str, &str)> = keys.iter().map(|(k, l)| (*k, l.as_str())).collect();
                Self::keys(out, theme, &refs);
                if lone {
                    let note = match data.harness {
                        Harness::Codex => "Not for session".to_owned(),
                        _ => "No always-allow here".to_owned(),
                    };
                    out.line(vec![Span::styled(note, theme.faint())]);
                }
                if unsupported {
                    out.line(vec![Span::styled(
                        "The agent also asked something Rampant can't show. Deny that first."
                            .to_owned(),
                        theme.faint(),
                    )]);
                }
            }
            Request::Question { questions } => {
                let ask = theme.fg(s.ask);
                let picks = self.picks.get(&open.id);
                let form = self.forms.get(&open.id);
                let target = pick_target(questions, picks, form);
                let is_form = Self::is_form(data, questions);
                for (qi, q) in questions.iter().enumerate() {
                    if is_form && qi != target {
                        // A form's other questions, a line each.
                        let mark = if self.answered(&open.id, qi) {
                            "✓"
                        } else {
                            "○"
                        };
                        let heading = asked_heading(&q.question);
                        out.line(vec![
                            Span::styled(format!("  {mark} "), theme.muted()),
                            Span::styled(heading, theme.muted()),
                        ]);
                        continue;
                    }
                    let mut title = Vec::new();
                    if let Some(h) = &q.header {
                        title.push(Span::styled(format!("[{h}] "), ask));
                    }
                    let (heading, detail) = asked_parts(&q.question);
                    title.push(Span::styled(heading, theme.strong()));
                    if q.multi_select {
                        title.push(Span::styled("  Pick any".to_owned(), theme.muted()));
                    }
                    Self::head(out, theme, "?", ask, title);
                    match detail {
                        Some(Value::Object(m)) => {
                            review_fields(out, theme, &Value::Object(m), false)
                        }
                        Some(Value::String(text)) => Self::well(out, theme, &text, false),
                        _ => {}
                    }
                    let picked = picks.and_then(|p| p.get(qi));
                    for (oi, o) in q.options.iter().enumerate() {
                        let on = picked.is_some_and(|p| p.contains(&o.label));
                        let mark = match (q.multi_select, on) {
                            (true, true) => "☑",
                            (true, false) => "☐",
                            (false, true) => "●",
                            (false, false) => "○",
                        };
                        let cursor = qi == target && oi == self.option;
                        let style = if cursor {
                            theme.selected(true)
                        } else {
                            theme.text()
                        };
                        let mut spans = vec![
                            Span::styled(
                                if cursor { "› " } else { "  " }.to_owned(),
                                theme.accent(),
                            ),
                            Span::styled(format!("{} ", oi + 1), theme.key()),
                            Span::styled(format!("{mark} "), theme.muted()),
                            Span::styled(o.label.clone(), style),
                        ];
                        if let Some(d) = &o.description {
                            spans.push(Span::styled(format!(" — {d}"), theme.muted()));
                        }
                        out.line(spans);
                    }
                    if data.harness.takes_own_answer(q) {
                        let n = q.options.len() + 1;
                        let cursor = qi == target && self.option == q.options.len();
                        if let Some(Typing::Own(r, at)) = &self.typing
                            && *r == open.id
                            && *at == qi
                        {
                            self.field_line(out, theme, &format!("  {n} ✎"), field_at);
                        } else {
                            let own = form
                                .and_then(|f| f.own.get(qi))
                                .filter(|t| !t.trim().is_empty());
                            let label =
                                own.cloned().unwrap_or_else(|| "Something else…".to_owned());
                            out.line(vec![
                                Span::styled(
                                    if cursor { "› " } else { "  " }.to_owned(),
                                    theme.accent(),
                                ),
                                Span::styled(format!("{n} "), theme.key()),
                                Span::styled("✎ ".to_owned(), theme.muted()),
                                Span::styled(
                                    label,
                                    if cursor {
                                        theme.selected(true)
                                    } else {
                                        theme.muted()
                                    },
                                ),
                            ]);
                        }
                    }
                }
                if busy {
                    out.line(vec![Span::styled("Sending…".to_owned(), theme.muted())]);
                    return;
                }
                let single = questions.len() == 1 && !questions[0].multi_select;
                let complete = (0..questions.len()).all(|qi| self.answered(&open.id, qi));
                let mut keys: Vec<(&str, &str)> = Vec::new();
                let digits = questions.get(target).map_or(0, |q| {
                    (q.options.len() + usize::from(data.harness.takes_own_answer(q))).min(9)
                });
                let range = format!("1–{digits}");
                if digits > 0 {
                    keys.push((range.as_str(), "pick"));
                }
                if !single {
                    keys.push(("↵", if complete { "Answer" } else { "Next" }));
                }
                keys.push(("n", "Deny"));
                Self::keys(out, theme, &keys);
            }
            Request::Unsupported { subtype, .. } => {
                Self::head(
                    out,
                    theme,
                    "◆",
                    wait,
                    vec![Span::styled(
                        "The agent asked something Rampant can't show".to_owned(),
                        theme.strong(),
                    )],
                );
                out.text(
                    &format!("The agent asked something Rampant can't show ({subtype}). Deny it, or interrupt the turn."),
                    theme.text(),
                    &[Span::raw("  ")],
                );
                Self::keys(out, theme, &[("n", "Deny"), ("i", "Interrupt")]);
            }
            Request::Interactive {} => self.interaction_lines(theme, open, out, field_at),
        }
    }

    fn interaction_lines(
        &self,
        theme: &Theme,
        open: &OpenRequest,
        out: &mut Lines,
        field_at: &mut Option<(usize, usize)>,
    ) {
        let wait = theme.fg(theme.scheme.wait);
        let card = self.interactions.get(&open.id);
        let Some(prompt) = card.and_then(|c| c.prompt.as_ref()) else {
            let says = match card {
                Some(c) if c.failed => "Request unavailable. Try again.",
                Some(c) if c.settled => "Answered",
                _ => "Loading private request…",
            };
            Self::head(
                out,
                theme,
                "◆",
                wait,
                vec![Span::styled("Private request".to_owned(), theme.strong())],
            );
            out.line(vec![Span::styled(format!("  {says}"), theme.muted())]);
            if card.is_some_and(|c| c.failed) {
                Self::keys(out, theme, &[("r", "Retry")]);
            }
            return;
        };
        let card = card.expect("a prompt is a card's");
        Self::head(
            out,
            theme,
            "◆",
            wait,
            vec![Span::styled(prompt.title.clone(), theme.strong())],
        );
        if card.failed {
            out.line(vec![Span::styled(
                "  Request unavailable. Try again.".to_owned(),
                theme.fg(theme.scheme.fail),
            )]);
        }
        if !prompt.message.is_empty() {
            out.text(&prompt.message, theme.text(), &[Span::raw("  ")]);
        }
        review_fields(out, theme, &prompt.detail, false);
        let decline = display_key("ctrl-d");
        let cancel = display_key("ctrl-x");
        match &prompt.kind {
            Kind::Form(fields) => {
                for (ix, (field, input)) in fields.iter().zip(&card.inputs).enumerate() {
                    let cursor = ix == card.at;
                    let mark = if field.required { "*" } else { "" };
                    let label = format!(
                        "{}{} {}:",
                        if cursor { "›" } else { " " },
                        field.title,
                        mark
                    );
                    let typing = matches!(&self.typing, Some(Typing::Input(r, at)) if *r == open.id && *at == ix);
                    if typing {
                        self.field_line(out, theme, &label, field_at);
                    } else {
                        let value = match input {
                            Input::Text(t) => t.clone(),
                            Input::Pick(v) => (field.options.iter())
                                .find(|(o, _)| Some(o) == v.as_ref())
                                .map_or_else(
                                    || "—".to_owned(),
                                    |(_, l)| format!("{l} (Space changes)"),
                                ),
                        };
                        out.line(vec![
                            Span::styled(
                                format!("{label} "),
                                if cursor {
                                    theme.accent()
                                } else {
                                    theme.muted()
                                },
                            ),
                            Span::styled(value, theme.text()),
                        ]);
                    }
                    if !field.description.is_empty() {
                        out.text(&field.description, theme.faint(), &[Span::raw("    ")]);
                    }
                }
                let label = if fields.is_empty() {
                    "Accept"
                } else {
                    "Submit"
                };
                Self::keys(
                    out,
                    theme,
                    &[("↵", label), (&decline, "Decline"), (&cancel, "Cancel")],
                );
            }
            Kind::Browser => Self::keys(
                out,
                theme,
                &[("o", "Open in browser"), ("d", "Decline"), ("c", "Cancel")],
            ),
            Kind::Tool => Self::keys(out, theme, &[("y", "Allow once"), ("n", "Deny")]),
            Kind::Permissions => Self::keys(
                out,
                theme,
                &[
                    ("y", "Allow for this turn"),
                    ("a", rampant_model::ALLOW_FOR_SESSION),
                    ("n", "Deny"),
                ],
            ),
            Kind::Dialog(options) => {
                let digits: Vec<String> = (1..=options.len()).map(|n| n.to_string()).collect();
                let mut keys: Vec<(&str, &str)> = (digits.iter().zip(options))
                    .map(|(d, (_, label))| (d.as_str(), label.as_str()))
                    .collect();
                keys.push(("c", "Cancel"));
                Self::keys(out, theme, &keys);
            }
            Kind::Invalid => Self::keys(out, theme, &[("c", "Cancel")]),
        }
    }

    fn secret_lines(&self, theme: &Theme, out: &mut Lines, field_at: &mut Option<(usize, usize)>) {
        let ask = theme.fg(theme.scheme.ask);
        let Some(s) = &self.secret else {
            return;
        };
        Self::head(
            out,
            theme,
            "◆",
            ask,
            vec![Span::styled("Secret requested".to_owned(), theme.strong())],
        );
        if s.failed {
            out.line(vec![Span::styled(
                "  Request unavailable. A fresh request may be needed.".to_owned(),
                theme.muted(),
            )]);
            return;
        }
        let Some(label) = &s.label else {
            out.line(vec![Span::styled("  Loading…".to_owned(), theme.muted())]);
            return;
        };
        out.line(vec![Span::styled(
            format!("  {}", label.name),
            theme.accent(),
        )]);
        out.text(&label.purpose, theme.text(), &[Span::raw("  ")]);
        out.text(SECRET_WARNING, theme.faint(), &[Span::raw("  ")]);
        if self.typing == Some(Typing::Secret) {
            self.field_line(out, theme, "  Value:", field_at);
        } else {
            out.line(vec![Span::styled(
                "  Value: (type it here)".to_owned(),
                theme.faint(),
            )]);
        }
        let decline = display_key("ctrl-d");
        Self::keys(out, theme, &[("↵", "Provide"), (&decline, "Decline")]);
    }

    fn async_lines(
        &self,
        theme: &Theme,
        q: &AsyncQuestion,
        out: &mut Lines,
        field_at: &mut Option<(usize, usize)>,
    ) {
        let ask = theme.fg(theme.scheme.ask);
        Self::head(
            out,
            theme,
            "?",
            ask,
            vec![Span::styled(q.title.clone(), theme.strong())],
        );
        for (n, o) in q.options.iter().enumerate() {
            out.line(vec![
                Span::styled(format!("  {} ", n + 1), theme.key()),
                Span::styled(o.clone(), theme.text()),
            ]);
        }
        let n = q.options.len() + 1;
        if self.typing == Some(Typing::Async(q.id.clone())) {
            self.field_line(out, theme, &format!("  {n} ✎"), field_at);
        } else {
            out.line(vec![
                Span::styled(format!("  {n} "), theme.key()),
                Span::styled("✎ Something else…".to_owned(), theme.muted()),
            ]);
        }
        let range = format!("1–{}", n.min(9));
        Self::keys(out, theme, &[(&range, "answer"), ("↵", "write an answer")]);
    }

    /// Draws the dock in `area`, its card's end in view, and returns where
    /// the cursor of its field goes.
    pub fn render(
        &self,
        data: &Data,
        theme: &Theme,
        focused: bool,
        area: Rect,
        buf: &mut Buffer,
    ) -> Option<(u16, u16)> {
        let (lines, field_at) =
            self.lines(data, theme, area.width.saturating_sub(2) as usize, focused);
        let rule = if focused {
            theme.accent()
        } else {
            theme.border()
        };
        buf.set_string(area.x, area.y, "─".repeat(area.width as usize), rule);
        let room = area.height.saturating_sub(1) as usize;
        let skip = lines.len().saturating_sub(room);
        let mut cursor = None;
        for (n, line) in lines.lines.iter().skip(skip).take(room).enumerate() {
            let y = area.y + 1 + n as u16;
            buf.set_line(area.x + 1, y, line, area.width.saturating_sub(2));
            if let Some((at, col)) = field_at
                && at == n + skip
            {
                let x = area.x + 1 + col as u16;
                let r = Rect::new(x, y, area.width.saturating_sub(2 + col as u16), 1);
                cursor = Some(self.field.render(r, theme.strong(), buf));
            }
        }
        cursor.filter(|_| focused && self.typing.is_some())
    }

    /// The rows the dock wants at `width`.
    pub fn height(&self, data: &Data, theme: &Theme, width: u16, focused: bool) -> u16 {
        let (lines, _) = self.lines(data, theme, width.saturating_sub(2) as usize, focused);
        if lines.is_empty() {
            0
        } else {
            lines.len() as u16 + 1
        }
    }
}

/// A form's values as its fields say.
fn form_content(fields: &[FormField], inputs: &[Input]) -> Value {
    let mut content = serde_json::Map::new();
    for (field, input) in fields.iter().zip(inputs) {
        if let Some(value) = input.value(field) {
            content.insert(field.key.clone(), value);
        }
    }
    Value::Object(content)
}

/// The option after `value`, round to none.
fn cycle(field: &FormField, value: Option<&Value>) -> Option<Value> {
    let at = value.and_then(|v| field.options.iter().position(|(o, _)| o == v));
    match at {
        None => field.options.first().map(|(o, _)| o.clone()),
        Some(i) if i + 1 < field.options.len() => Some(field.options[i + 1].0.clone()),
        Some(_) => None,
    }
}

/// An approval's input as key and value lines; a plan leaves out its
/// plan, which shows above.
fn review_fields(out: &mut Lines, theme: &Theme, input: &Value, plan: bool) {
    let Value::Object(map) = input else {
        return;
    };
    for (key, value) in map {
        let label = match (plan, key.as_str(), value) {
            (true, "plan", _) | (true, "planFilePath", Value::Null) => continue,
            (true, "planFilePath", Value::String(p)) if p.trim().is_empty() => continue,
            (true, "planFilePath", _) => "Plan file",
            _ => key.as_str(),
        };
        let shown = match value {
            Value::String(s)
                if !(s.trim().is_empty() || serde_json::from_str::<Value>(s).is_ok()) =>
            {
                s.clone()
            }
            v => v.to_string(),
        };
        let pieces = [
            Piece::new(format!("{label}: "), theme.muted()),
            Piece::new(shown, theme.text()),
        ];
        out.wrap(&pieces, &[Span::raw("  ")], &[Span::raw("    ")]);
    }
}

/// A question's first paragraph, and what follows it: a JSON object of
/// arguments, or text.
fn asked_parts(question: &str) -> (String, Option<Value>) {
    let text = question.trim();
    let (heading, rest) = match text.find("\n\n") {
        Some(at) => (&text[..at], text[at..].trim()),
        None => (text, ""),
    };
    let detail = match serde_json::from_str::<Value>(rest) {
        _ if rest.is_empty() => None,
        Ok(v @ Value::Object(_)) if v.as_object().is_some_and(|m| !m.is_empty()) => Some(v),
        _ => Some(Value::String(rest.to_owned())),
    };
    (heading.trim_end().to_owned(), detail)
}

fn asked_heading(question: &str) -> String {
    asked_parts(question).0
}

/// What an approval asks in words: its verb, and its text, whether that
/// is a shell command.
pub fn approval_text(
    tool: &str,
    input: &Value,
    dirs: &[String],
) -> (&'static str, Option<(bool, String)>) {
    let field = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let json = || match input {
        Value::Object(m) if m.is_empty() => None,
        _ => Some(serde_json::to_string_pretty(input).unwrap_or_default()),
    };
    let (verb, text) = match tool {
        "Bash" => ("to run this command?", field("command")),
        "Edit" => (
            "to change this file?",
            match (field("file_path"), field("old_string"), field("new_string")) {
                (Some(path), Some(old), Some(new)) => Some(format!(
                    "{path}\n\n{}\n{}",
                    prefixed("- ", &old),
                    prefixed("+ ", &new)
                )),
                _ => json(),
            },
        ),
        "Write" => (
            "to write this file?",
            match (field("file_path"), field("content")) {
                (Some(path), Some(content)) => Some(format!("{path}\n\n{content}")),
                _ => json(),
            },
        ),
        "WebFetch" => ("to fetch this page?", field("url")),
        _ if let Some(patch) = rampant_view::chat::patch::Patch::parse(tool, input) => {
            ("to edit these files?", Some(patch.text(dirs)))
        }
        _ => (GENERIC_VERB, json()),
    };
    (verb, text.map(|t| (tool == "Bash", t)))
}

fn prefixed(prefix: &str, text: &str) -> String {
    (text.lines().map(|l| format!("{prefix}{l}")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The always-allow an approval offers: its action's words and what it
/// grants.
pub struct AlwaysLabel {
    pub action: String,
    pub grants: Vec<String>,
}

pub fn always_label(req: &Request) -> Option<AlwaysLabel> {
    if let Some(grant) = SessionGrant::offered(req) {
        return Some(AlwaysLabel {
            action: rampant_model::ALLOW_FOR_SESSION.to_owned(),
            grants: grant.grants.into_iter().map(|g| g.name).collect(),
        });
    }
    match req {
        Request::Approval {
            always: Some(AlwaysOffer::Option { label, .. }),
            ..
        } => {
            const ALWAYS: &str = "Always allow";
            let (action, grant) = match label.strip_prefix(ALWAYS) {
                Some(rest) => {
                    let grant = rest.replace('`', "");
                    (
                        ALWAYS.to_owned(),
                        Some(grant.trim().to_owned()).filter(|s| !s.is_empty()),
                    )
                }
                None if label.trim().is_empty() => (ALWAYS.to_owned(), None),
                None => (label.clone(), None),
            };
            Some(AlwaysLabel {
                action,
                grants: grant.into_iter().collect(),
            })
        }
        _ => None,
    }
}

/// The request digit keys answer: the first open question.
pub fn key_target(open: &[OpenRequest]) -> Option<&OpenRequest> {
    open.iter()
        .find(|r| matches!(r.req, Request::Question { .. }))
}

/// The question digit keys pick for: the one the user opened, else the
/// first without an answer, or once each has one, the last.
fn pick_target(
    questions: &[Question],
    picks: Option<&Vec<Vec<String>>>,
    form: Option<&Form>,
) -> usize {
    form.and_then(|f| f.open)
        .filter(|&qi| qi < questions.len())
        .or_else(|| (0..questions.len()).find(|&qi| !answered(picks, form, qi)))
        .unwrap_or(questions.len().saturating_sub(1))
}

fn answered(picks: Option<&Vec<Vec<String>>>, form: Option<&Form>, qi: usize) -> bool {
    picks.is_some_and(|p| p.get(qi).is_some_and(|p| !p.is_empty()))
        || form.is_some_and(|f| f.own.get(qi).is_some_and(|o| !o.trim().is_empty()))
}
