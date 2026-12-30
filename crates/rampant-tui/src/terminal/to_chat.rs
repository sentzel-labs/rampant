//! `terminal-add-to-chat`: the text selected in a terminal (with the mouse
//! or in copy mode) goes to a chat's draft as a terminal text attachment,
//! as the desktop's terminal-to-chat does.
//!
//! The chat is chosen as the command runs: an agent beside the terminal in
//! its tab, else the one active last in its worktree, else a new agent
//! there. The text waits in [`Waiting`] until that chat's composer has its
//! draft from rampantd, which then takes it and the keyboard.

use std::cell::RefCell;
use std::rc::Rc;

use rampant_model::{Attachment, SessionId, TerminalId, TerminalSource};
use rampant_protocol::WorktreeRef;
use rampant_view::workspace::{self, Selection};

use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Out, Ui};

/// Where a terminal's text goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddTo {
    Chat {
        session: SessionId,
        title: String,
    },
    /// A new agent in the worktree, if there is one.
    New(Option<WorktreeRef>),
}

/// Who a text waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum For {
    Session(SessionId),
    /// The first new agent in `worktree` made since `after_ms`.
    New {
        worktree: WorktreeRef,
        after_ms: i64,
    },
}

/// Texts on their way to chats' drafts, shared by the views through
/// [`Env`](crate::views::Env).
#[derive(Clone, Debug, Default)]
pub struct Waiting(Rc<RefCell<Vec<(For, Attachment)>>>);

impl Waiting {
    fn add(&self, to: For, text: Attachment) {
        self.0.borrow_mut().push((to, text));
    }

    /// Has `text` wait for `session`, as [`add`] does.
    #[cfg(test)]
    pub fn wait_for(&self, session: SessionId, text: Attachment) {
        self.add(For::Session(session), text);
    }

    /// Whether anything waits.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }
}

/// Takes the texts that wait for `session`'s composer.
pub fn take(ctx: &Ctx, session: SessionId) -> Vec<Attachment> {
    let waiting = &ctx.env.to_chat;
    if waiting.is_empty() {
        return Vec::new();
    }
    let agent = ctx.sidebar.agent(session);
    let mine = |to: &For| match to {
        For::Session(s) => *s == session,
        For::New { worktree, after_ms } => agent.is_some_and(|a| {
            a.worktree.as_ref() == Some(worktree) && a.created_ms >= *after_ms && a.unprompted
        }),
    };
    let mut all = waiting.0.borrow_mut();
    let (taken, kept) = std::mem::take(&mut *all)
        .into_iter()
        .partition(|(to, _)| mine(to));
    *all = kept;
    taken.into_iter().map(|(_, text)| text).collect()
}

/// The chat terminal `id`'s text goes to: an agent beside it in its tab,
/// else the one active last in its worktree, else a new agent there.
pub fn chat_beside(ctx: &Ctx, id: TerminalId) -> AddTo {
    let model = ctx.sidebar;
    let alive = |s: SessionId| {
        model
            .agent(s)
            .filter(|a| !a.archived() && a.side_chat_of.is_none())
    };
    let beside = (ctx.sync.workspace())
        .and_then(|view| {
            let place = workspace::find(view, Selection::Terminal(id))?;
            let layout = view.layouts.get(&place.worktree)?;
            let window = layout.windows.iter().find(|w| w.id == place.window)?;
            Some(window.root.leaves())
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, binding)| Selection::from(binding).agent())
        .filter_map(alive)
        .max_by_key(|a| a.last_activity_ms);
    let worktree = model.any_shell(id).map(|s| s.worktree.clone());
    let there = || {
        let worktree = worktree.as_ref()?;
        (model.agents())
            .filter(|a| a.worktree.as_ref() == Some(worktree))
            .filter(|a| alive(a.id).is_some())
            .max_by_key(|a| a.last_activity_ms)
    };
    match beside.or_else(there) {
        Some(chat) => AddTo::Chat {
            session: chat.id,
            title: rampant_view::sidebar::model::agent_name(Some(chat)),
        },
        None => AddTo::New(worktree.filter(|w| model.worktree(w).is_some())),
    }
}

/// Stores `text`, selected in terminal `id`, and sends it to `to`: shows
/// that chat, or starts a new agent for it.
pub fn add(ctx: &Ctx, id: TerminalId, text: &str, to: AddTo, out: &mut Out) {
    if text.trim().is_empty() {
        return out.message(Tone::Plain, "The selection has no text.");
    }
    let Some(paths) = &ctx.env.paths else {
        return out.message(
            Tone::Bad,
            "Nothing was added: no channel to keep the text in",
        );
    };
    let row = ctx.sidebar.any_shell(id);
    let name = row.map_or("shell", |r| r.name());
    let dir = row.map_or("", |r| r.cwd.as_ref().unwrap_or(&r.worktree.path));
    let blob = match rampant_core::attachments::store(paths, text.as_bytes()) {
        Ok(id) => id,
        Err(e) => return out.message(Tone::Bad, format!("Nothing was added: {e}")),
    };
    let Ok(blob) = blob.parse() else {
        return out.message(Tone::Bad, "Nothing was added: the text wasn't kept");
    };
    let attachment = Attachment::Text {
        blob,
        bytes: text.len() as u64,
        lines: text.lines().count().max(1) as u32,
        terminal: Some(TerminalSource::new(name, dir)),
    };
    match to {
        AddTo::Chat { session, title } => {
            ctx.env.to_chat.add(For::Session(session), attachment);
            out.ui(Ui::Select(Item::Session(session)));
            out.message(Tone::Good, format!("Added to {title}"));
        }
        AddTo::New(Some(worktree)) => {
            let after_ms = rampant_view::sidebar::now_ms();
            ctx.env.to_chat.add(
                For::New {
                    worktree: worktree.clone(),
                    after_ms,
                },
                attachment,
            );
            out.ui(Ui::Shell(crate::shell::Pick::Work(Box::new(
                crate::worktree::Do::NewAgent {
                    worktree,
                    form: false,
                },
            ))));
        }
        AddTo::New(None) => out.message(
            Tone::Plain,
            "No chat to add it to: this terminal is in no listed worktree",
        ),
    }
}
