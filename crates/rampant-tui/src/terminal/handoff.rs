//! What one view hands another through [`Env`](crate::views::Env), shared
//! by them all: a terminal's text for a chat's draft ([`super::to_chat`]),
//! a command popup's result for the composer or terminal it was opened
//! from ([`super::command`]), and the scripts on their way to rampantd.
//! A view takes what is for it when it next hears from the loop, which
//! the giver wakes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rampant_model::config::Paste;
use rampant_model::{ActionId, Attachment, SessionId, TerminalId};
use rampant_protocol::{FetchId, FetchReq, WorktreeRef};

use crate::remote::ServerId;
use crate::views::Ctx;

/// Who something for a chat waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum For {
    Session(SessionId),
    /// The first new agent in `worktree` made since `after_ms`.
    New {
        worktree: WorktreeRef,
        after_ms: i64,
    },
}

/// What a chat's composer takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForChat {
    /// An attachment for the draft.
    Attachment(Attachment),
    /// Text for the caret.
    Text(String),
}

#[derive(Debug, Default)]
struct Inner {
    chats: Vec<(For, ForChat)>,
    terminals: Vec<(TerminalId, String, Paste)>,
    /// Scripts asked of rampantd, by name, until it is sent and then
    /// answered.
    scripts: Vec<(FetchReq, String)>,
    scripts_sent: HashMap<FetchId, String>,
    /// What waits for the agent an action places, by its ID and the
    /// server it went to.
    placed: Vec<(ActionId, Option<ServerId>, ForChat)>,
    /// The `RunPopup`s of popups closed before rampantd named their
    /// terminals, which close once it does.
    popups_left: Vec<ActionId>,
}

#[derive(Clone, Debug, Default)]
pub struct Handoffs(Rc<RefCell<Inner>>);

impl Handoffs {
    pub fn for_chat(&self, to: For, what: ForChat) {
        self.0.borrow_mut().chats.push((to, what));
    }

    pub fn for_terminal(&self, id: TerminalId, text: String, paste: Paste) {
        self.0.borrow_mut().terminals.push((id, text, paste));
    }

    /// Whether nothing waits for a chat.
    pub fn no_chat_waits(&self) -> bool {
        self.0.borrow().chats.is_empty()
    }

    /// Takes what waits for `session`'s composer.
    pub fn take_for_chat(&self, ctx: &Ctx, session: SessionId) -> Vec<ForChat> {
        if self.no_chat_waits() {
            return Vec::new();
        }
        let agent = ctx.sidebar.agent(session);
        let mine = |to: &For| match to {
            For::Session(s) => *s == session,
            For::New { worktree, after_ms } => agent.is_some_and(|a| {
                a.worktree.as_ref() == Some(worktree) && a.created_ms >= *after_ms && a.unprompted
            }),
        };
        let mut inner = self.0.borrow_mut();
        let (taken, kept) = std::mem::take(&mut inner.chats)
            .into_iter()
            .partition(|(to, _)| mine(to));
        inner.chats = kept;
        taken.into_iter().map(|(_, what)| what).collect()
    }

    /// Takes what waits for terminal `id`.
    pub fn take_for_terminal(&self, id: TerminalId) -> Vec<(String, Paste)> {
        let mut inner = self.0.borrow_mut();
        if inner.terminals.is_empty() {
            return Vec::new();
        }
        let (taken, kept) = std::mem::take(&mut inner.terminals)
            .into_iter()
            .partition(|(t, _, _)| *t == id);
        inner.terminals = kept;
        taken
            .into_iter()
            .map(|(_, text, paste)| (text, paste))
            .collect()
    }

    /// Notes that `req`, script `name`'s, is on its way.
    pub fn script_asked(&self, req: FetchReq, name: String) {
        self.0.borrow_mut().scripts.push((req, name));
    }

    /// `req` went as `id`: a script's, its answer is the script's.
    pub fn fetch_sent(&self, id: FetchId, req: &FetchReq) {
        let mut inner = self.0.borrow_mut();
        if let Some(at) = inner.scripts.iter().position(|(r, _)| r == req) {
            let (_, name) = inner.scripts.remove(at);
            inner.scripts_sent.insert(id, name);
        }
    }

    /// Keeps `what` for the agent the action `id`, sent to `server`'s
    /// rampantd, places.
    pub fn for_placed(&self, id: ActionId, server: Option<ServerId>, what: ForChat) {
        self.0.borrow_mut().placed.push((id, server, what));
    }

    /// Takes what waits for the agent the action `id`, sent to `server`'s
    /// rampantd, places.
    pub fn take_placed(&self, id: ActionId, server: Option<&ServerId>) -> Option<ForChat> {
        let mut inner = self.0.borrow_mut();
        let at = (inner.placed.iter())
            .position(|(placed, to, _)| *placed == id && to.as_ref() == server)?;
        Some(inner.placed.remove(at).2)
    }

    /// Notes that the popup whose `RunPopup` went as `id` closed before
    /// its terminal was named.
    pub fn popup_left(&self, id: ActionId) {
        self.0.borrow_mut().popups_left.push(id);
    }

    /// Whether `id` is the `RunPopup` of a popup closed before it was
    /// answered; it isn't asked again.
    pub fn popup_named(&self, id: ActionId) -> bool {
        let mut inner = self.0.borrow_mut();
        let at = inner.popups_left.iter().position(|left| *left == id);
        at.map(|at| inner.popups_left.remove(at)).is_some()
    }

    /// The script whose answer `id` is, if it is one's.
    pub fn script_answered(&self, id: FetchId) -> Option<String> {
        self.0.borrow_mut().scripts_sent.remove(&id)
    }
}
