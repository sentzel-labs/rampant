//! `terminal-add-to-chat`: the text selected in a terminal (with the mouse
//! or in copy mode) goes to a chat's draft as a terminal text attachment,
//! as the desktop's terminal-to-chat does.
//!
//! The chat is chosen as the command runs: an agent beside the terminal in
//! its tab, else the one active last in its worktree, else a new agent
//! there. The text waits in [`Handoffs`](super::handoff::Handoffs) until that chat's composer has its
//! draft from rampantd, which then takes it and the keyboard.
//!
//! A server's terminal's text goes to a chat on that server: kept in this
//! machine's attachment store, it goes to the server's as the chat's
//! composer takes it, as a pasted file does there. A new agent for it is
//! placed in a new tab of the server's worktree, and shown once the server
//! names it ([`placed`]).

use rampant_model::{ActionId, Attachment, SessionId, TerminalId, TerminalSource};
use rampant_protocol::layout::{LayoutAction, Placed, Placement};
use rampant_protocol::{ActResult, Action, Created, WorktreeRef};
use rampant_view::workspace::{self, Selection};

use super::handoff::{For, ForChat};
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

/// Takes the texts that wait for `session`'s composer.
pub fn take(ctx: &Ctx, session: SessionId) -> Vec<ForChat> {
    ctx.env.handoffs.take_for_chat(ctx, session)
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
    let Some(paths) = crate::chat::composer::pasted::store(ctx) else {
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
            ctx.env
                .handoffs
                .for_chat(For::Session(session), ForChat::Attachment(attachment));
            out.ui(Ui::Select(Item::Session(session)));
            out.message(Tone::Good, format!("Added to {title}"));
        }
        // The server places the agent and names it.
        AddTo::New(Some(worktree)) if ctx.env.server.is_some() => {
            let id = out.act(Action::Layout(LayoutAction::Place {
                target: workspace::target(&worktree),
                resource: crate::shell::pick::new_agent(),
                at: Placement::NewTab {
                    name: None,
                    activate: true,
                },
            }));
            let server = ctx.env.server.as_ref().map(|s| s.id().clone());
            (ctx.env.handoffs).for_placed(id, server, ForChat::Attachment(attachment));
            out.message(crate::status::Tone::Busy, "Starting an agent for it…");
        }
        AddTo::New(Some(worktree)) => {
            let after_ms = rampant_view::sidebar::now_ms();
            ctx.env.handoffs.for_chat(
                For::New {
                    worktree: worktree.clone(),
                    after_ms,
                },
                ForChat::Attachment(attachment),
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

/// Gives what waits for the agent placed by `id` to it and shows it, once
/// placed. Returns whether `id` placed one for a terminal's text.
pub fn placed(ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) -> bool {
    let server = ctx.env.server.as_ref().map(|s| s.id());
    let Some(what) = ctx.env.handoffs.take_placed(id, server) else {
        return false;
    };
    match result {
        ActResult::Done {
            created:
                Some(Created::Placed {
                    resource: Placed::Agent { session },
                    ..
                }),
            ..
        } => {
            ctx.env.handoffs.for_chat(For::Session(*session), what);
            out.ui(Ui::Select(Item::Session(*session)));
        }
        ActResult::Done { .. } => {
            out.message(Tone::Bad, "No agent was started: nothing was added");
        }
        ActResult::Rejected { reason } => {
            let why = rampant_view::actions::draft::describe(reason);
            out.message(Tone::Bad, format!("No agent was started: {why}"));
        }
    }
    true
}
