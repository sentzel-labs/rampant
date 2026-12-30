//! What the agents this chat's agent started wait on the user for, a
//! card each in the dock: an approval with Allow and Deny, sent as from
//! this chat (`chat: Some(lead)`), or what only the worker's own chat
//! answers, with the key that opens it.
//!
//! The workers are the sessions the `Index` names this one the parent of,
//! as the sidebar nests them. What a request asks is fetched once, whole.
//! As in the desktop app, a key answers a row only once it has shown for
//! [`SETTLE`](super::SETTLE).

use std::cell::Cell;
use std::collections::HashMap;
use std::time::Instant;

use rampant_model::{ActionId, Harness, Request, RequestId, SessionId};
use rampant_protocol::{
    ActResult, Action, AttentionReason, FetchBody, FetchError, FetchId, FetchReq, Key as IndexKey,
    Row, SessionSummary,
};
use ratatui::text::Span;

use super::SETTLE;
use crate::chat::timeline::lines::Lines;
use crate::keys::is;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Key, Out, Ui};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Request(RequestId),
    /// A secret, which only its chat takes.
    Secret,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Sent,
}

#[derive(Debug)]
pub struct WorkerRow {
    pub worker: SessionId,
    pub ask: Ask,
    pub name: String,
    /// "wants to run a command".
    pub wants: String,
    pub text: String,
    pub shell: bool,
    /// An approval, which Allow and Deny answer from here.
    pub answerable: bool,
    pub state: State,
    /// When it first showed.
    pub shown: Cell<Option<Instant>>,
}

/// A request asked about: the fetch's ID once known, and its worker's
/// harness and directories, which say how it reads.
type Asking = (Option<FetchId>, Harness, Vec<String>);

pub struct Workers {
    lead: SessionId,
    pub rows: Vec<WorkerRow>,
    /// The requests asked about, with the fetch's ID once known.
    asking: HashMap<(SessionId, RequestId), Asking>,
    sent: HashMap<ActionId, (SessionId, RequestId)>,
}

impl Workers {
    pub fn new(lead: SessionId) -> Self {
        Self {
            lead,
            rows: Vec::new(),
            asking: HashMap::new(),
            sent: HashMap::new(),
        }
    }

    /// Keeps the rows to what the `Index` lists, asking what each new
    /// request asks.
    pub fn sync(&mut self, rows: &HashMap<IndexKey, Row>, out: &mut Out) {
        let lead = self.lead;
        let mut listed: Vec<(SessionId, Ask, String, Harness, Vec<String>)> = Vec::new();
        for worker in rows.values().filter_map(|row| worker_of(row, lead)) {
            let name = name(rows, worker);
            let mut dirs = vec![worker.cwd.clone()];
            dirs.extend(worker.worktree.as_ref().map(|w| w.path.clone()));
            for id in &worker.open_request_ids {
                let ask = Ask::Request(id.clone());
                listed.push((worker.id, ask, name.clone(), worker.harness, dirs.clone()));
            }
            if let Some(cause) = &worker.effective_attention
                && cause.reason == (AttentionReason::Secret {})
            {
                listed.push((worker.id, Ask::Secret, name.clone(), worker.harness, dirs));
            }
        }
        listed.sort_by_key(|(id, ..)| *id);
        self.rows.retain(|r| {
            listed
                .iter()
                .any(|(w, a, ..)| *w == r.worker && *a == r.ask)
        });
        self.asking.retain(|(w, r), _| {
            (listed.iter()).any(|(lw, la, ..)| lw == w && *la == Ask::Request(r.clone()))
        });
        for (worker, ask, name, harness, dirs) in listed {
            if let Some(row) = self
                .rows
                .iter_mut()
                .find(|r| r.worker == worker && r.ask == ask)
            {
                row.name = name;
                continue;
            }
            match ask {
                Ask::Secret => self.rows.push(WorkerRow {
                    worker,
                    ask: Ask::Secret,
                    name,
                    wants: "needs private input".into(),
                    text: "Type it in its chat, where only the command gets it.".into(),
                    shell: false,
                    answerable: false,
                    state: State::Open,
                    shown: Cell::new(None),
                }),
                Ask::Request(request) => {
                    let key = (worker, request.clone());
                    if let std::collections::hash_map::Entry::Vacant(e) = self.asking.entry(key) {
                        e.insert((None, harness, dirs));
                        out.fetch(FetchReq::RequestOutcome {
                            session: worker,
                            request,
                            whole: true,
                        });
                    }
                }
            }
        }
    }

    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let FetchReq::RequestOutcome {
            session, request, ..
        } = req
            && let Some((slot, ..)) = self.asking.get_mut(&(*session, request.clone()))
            && slot.is_none()
        {
            *slot = Some(id);
        }
    }

    /// A request's outcome came: an open one gets its row.
    pub fn fetched(
        &mut self,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        _: &mut Out,
    ) -> bool {
        let Some(key) = (self.asking.iter())
            .find(|(_, (f, ..))| *f == Some(id))
            .map(|(k, _)| k.clone())
        else {
            return false;
        };
        let Some((_, harness, dirs)) = self.asking.remove(&key) else {
            return false;
        };
        let Ok(FetchBody::RequestOutcome(outcome)) = body else {
            return true;
        };
        if outcome.resolution.is_some() {
            return true;
        }
        let (worker, request) = key;
        let (wants, text, shell, answerable) = describe(&outcome.req, harness, &dirs);
        self.rows.push(WorkerRow {
            worker,
            ask: Ask::Request(request),
            name: String::new(),
            wants,
            text,
            shell,
            answerable,
            state: State::Open,
            shown: Cell::new(None),
        });
        true
    }

    pub fn acked(&mut self, id: ActionId, result: &ActResult, out: &mut Out) -> bool {
        let Some((worker, request)) = self.sent.remove(&id) else {
            return false;
        };
        if !matches!(result, ActResult::Done { .. }) {
            if let Some(row) = (self.rows.iter_mut())
                .find(|r| r.worker == worker && r.ask == Ask::Request(request.clone()))
            {
                row.state = State::Open;
            }
            out.message(Tone::Bad, "Couldn't send the answer.");
        }
        true
    }

    /// `y` allows and `n` denies row `ix`'s approval; `o` opens its chat.
    pub fn key(&mut self, ix: usize, key: &Key, now: Instant, out: &mut Out) -> bool {
        let lead = self.lead;
        let Some(row) = self.rows.get_mut(ix) else {
            return false;
        };
        let p = key.pressed;
        if is(p, "o") {
            out.ui(Ui::Select(Item::Session(row.worker)));
            return true;
        }
        let allow = is(p, "y");
        if !(allow || is(p, "n")) {
            return false;
        }
        let Ask::Request(request) = row.ask.clone() else {
            return false;
        };
        if !row.answerable || row.state != State::Open {
            return true;
        }
        if row
            .shown
            .get()
            .is_none_or(|at| now.duration_since(at) < SETTLE)
        {
            out.message(
                Tone::Busy,
                "The request only just appeared. Read it, then press again.",
            );
            return true;
        }
        let session = row.worker;
        let action = match allow {
            true => Action::Approve {
                session,
                request: request.clone(),
                mode: None,
                from: None,
                chat: Some(lead),
            },
            false => Action::Deny {
                session,
                request: request.clone(),
                message: None,
                from: None,
                chat: Some(lead),
            },
        };
        let id = out.act(action);
        self.sent.insert(id, (session, request));
        row.state = State::Sent;
        true
    }

    pub fn lines(
        &self,
        ix: usize,
        data: &crate::chat::Data,
        theme: &crate::theme::Theme,
        out: &mut Lines,
    ) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        if row.shown.get().is_none() {
            row.shown.set(Some(data.now));
        }
        let name = match row.name.is_empty() {
            true => (data.index)
                .and_then(
                    |rows| match rows.get(&IndexKey::Session { id: row.worker }) {
                        Some(Row::Session(s)) => Some(name(rows, s)),
                        _ => None,
                    },
                )
                .unwrap_or_else(|| "another agent".into()),
            false => row.name.clone(),
        };
        out.line(vec![
            Span::styled("◆ ".to_owned(), theme.fg(theme.scheme.wait)),
            Span::styled(name, theme.accent()),
            Span::styled(format!(" {}", row.wants), theme.strong()),
        ]);
        let lead = if row.shell { "$ " } else { "  " };
        for line in row.text.lines().take(5) {
            out.verbatim(
                line,
                theme.text(),
                &[Span::styled(lead.to_owned(), theme.faint())],
            );
        }
        let keys = match (row.answerable, &row.state) {
            (_, State::Sent) => vec![Span::styled("Sending…".to_owned(), theme.muted())],
            (true, State::Open) => vec![
                Span::styled(" y ".to_owned(), theme.key()),
                Span::styled(" Allow  ".to_owned(), theme.text()),
                Span::styled(" n ".to_owned(), theme.key()),
                Span::styled(" Deny  ".to_owned(), theme.text()),
                Span::styled(" o ".to_owned(), theme.key()),
                Span::styled(" Open its chat".to_owned(), theme.text()),
            ],
            (false, State::Open) => vec![
                Span::styled(" o ".to_owned(), theme.key()),
                Span::styled(" Open its chat to answer".to_owned(), theme.text()),
            ],
        };
        out.line(keys);
    }
}

fn worker_of(row: &Row, lead: SessionId) -> Option<&SessionSummary> {
    match row {
        Row::Session(s)
            if s.parent == Some(lead) && s.side_chat_of.is_none() && s.disposition.is_none() =>
        {
            Some(s)
        }
        _ => None,
    }
}

fn name(rows: &HashMap<IndexKey, Row>, worker: &SessionSummary) -> String {
    rampant_view::chat::facts::sender_name(rows, worker.id)
        .unwrap_or_else(|| "another agent".to_owned())
}

/// What `req` asks, as a row says it: what it wants, its text, whether
/// that is a command, and whether Allow and Deny answer it here.
fn describe(req: &Request, harness: Harness, dirs: &[String]) -> (String, String, bool, bool) {
    match req {
        Request::Approval { tool, input, .. }
            if tool == "ExitPlanMode" && harness == Harness::Claude =>
        {
            let plan = input.get("plan").and_then(|p| p.as_str()).unwrap_or("");
            let first = (plan.lines())
                .map(|line| line.trim_start_matches('#').trim())
                .find(|line| !line.is_empty());
            let text = first.unwrap_or("Read the plan in its chat.").to_owned();
            ("wants its plan approved".into(), text, false, false)
        }
        Request::Approval {
            tool,
            input,
            subagent,
            ..
        } => {
            let (verb, text) = super::approval_text(tool, input, dirs);
            let mut wants = match (tool.as_str(), verb) {
                ("Bash", _) => "wants to run a command".to_owned(),
                ("Edit", _) => "wants to change a file".to_owned(),
                ("Write", _) => "wants to write a file".to_owned(),
                ("WebFetch", _) => "wants to fetch a page".to_owned(),
                (_, super::GENERIC_VERB) => format!("wants to use {tool}"),
                _ => "wants to edit files".to_owned(),
            };
            if subagent.is_some() {
                wants.push_str(" in a subagent");
            }
            let (shell, text) = text.unwrap_or((false, tool.clone()));
            (wants, text, shell, true)
        }
        Request::Question { questions } => {
            let heading = |q: &rampant_model::Question| super::asked_parts(&q.question).0;
            let text = match questions.as_slice() {
                [one] => heading(one),
                [first, rest @ ..] => format!("{} (+{} more)", heading(first), rest.len()),
                [] => "Read the question in its chat.".to_owned(),
            };
            ("asks".into(), text, false, false)
        }
        Request::Interactive {} => (
            "has a private request".into(),
            "Answer it in its chat.".into(),
            false,
            false,
        ),
        Request::Unsupported { subtype, .. } => (
            "asked something Rampant can't show".into(),
            format!("{subtype} request"),
            false,
            false,
        ),
    }
}
