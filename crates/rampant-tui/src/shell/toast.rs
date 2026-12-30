//! Toasts that offer to undo what was just done, as the desktop app's
//! toasts with an Undo or Restore button do (`rampant-app`'s
//! `shell/toasts.rs`): a rebase ("Rebased … · Undo"), a rewind, a removed
//! worktree ("Removed … · Restore"). The snoozes' and archives' undo is
//! [`FocusActions`](rampant_view::actions::focus::FocusActions)'; the
//! newest of the two is the one shown in the corner and the one the undo
//! key takes: `u` in the sidebar, and `u` or ⌃Z wherever the focused view
//! leaves them, as the desktop app's undo key past every field that keeps
//! it does.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rampant_model::{ActionId, SessionId};
use rampant_protocol::{ActResult, Action, GitAct, ProjectId, WorktreeRef};
use rampant_view::actions::draft::describe;
use rampant_view::actions::focus::UNDO_WINDOW;

use crate::app::App;
use crate::status::Tone;
use crate::views::Out;

/// How long a toast with an action shows, as the desktop app's.
pub const SHOWN: Duration = Duration::from_secs(8);

/// What a toast's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Puts a branch back to before a rebase, or brings back what a
    /// discard took.
    Git {
        worktree: WorktreeRef,
        id: ActionId,
        rebase: bool,
    },
    /// Takes back the session's latest rewind.
    Rewind {
        session: SessionId,
        rewind: ActionId,
    },
    /// Restores a removed worktree from its snapshot.
    Restore {
        project: ProjectId,
        snapshot: String,
        name: String,
    },
}

impl Offer {
    /// Its button's label.
    pub fn label(&self) -> &'static str {
        match self {
            Offer::Restore { .. } => "Restore",
            Offer::Git { .. } | Offer::Rewind { .. } => "Undo",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub offer: Offer,
    /// When it showed: the newest undo is the one taken.
    pub shown: Instant,
    pub expires: Instant,
    /// Its action is on its way.
    pub undoing: bool,
}

impl Toast {
    pub fn new(text: impl Into<String>, offer: Offer, now: Instant) -> Self {
        Self {
            text: text.into(),
            offer,
            shown: now,
            expires: now + SHOWN,
            undoing: false,
        }
    }
}

/// The toast on offer, the latest replacing the one before, and the
/// undos on their way.
#[derive(Debug, Default)]
pub struct Toasts {
    toast: Option<Toast>,
    /// What each undo sent did, for its result's message.
    sent: HashMap<ActionId, String>,
}

impl Toasts {
    pub fn offer(&mut self, toast: Toast) {
        self.toast = Some(toast);
    }

    pub fn current(&self) -> Option<&Toast> {
        self.toast.as_ref()
    }

    /// Lets one whose time is up go; whether one did.
    pub fn expire(&mut self, now: Instant) -> bool {
        let gone = self.toast.as_ref().is_some_and(|t| t.expires <= now);
        if gone {
            self.toast = None;
        }
        gone
    }

    /// Sends a toast offering `offer` away: what it undoes changed.
    pub fn retire(&mut self, offer: &Offer) {
        if self.toast.as_ref().is_some_and(|t| t.offer == *offer) {
            self.toast = None;
        }
    }
}

/// What the corner shows: the newest of the toasts and the snooze or
/// archive undo, as its text, its button and whether it is on its way.
pub fn shown(app: &App) -> Option<(String, &'static str, bool)> {
    let focus = app.shell.focus_actions.undo_offer().map(|o| {
        let mut text = o.text();
        if let Some(stopped) = o.stopped() {
            text = format!("{text} · {stopped}");
        }
        (o.expires - UNDO_WINDOW, (text, "Undo", o.undoing))
    });
    let toast = (app.shell.toasts.current())
        .map(|t| (t.shown, (t.text.clone(), t.offer.label(), t.undoing)));
    match (focus, toast) {
        (Some(f), Some(t)) if f.0 > t.0 => Some(f.1),
        (_, Some(t)) => Some(t.1),
        (f, None) => f.map(|f| f.1),
    }
}

/// When the corner next changes by itself.
pub fn deadline(app: &App) -> Option<Instant> {
    app.shell.toasts.current().map(|t| t.expires)
}

/// Takes the newest undo on offer, a toast's or a snooze's or archive's.
/// Returns false when there is none.
pub fn undo_latest(app: &mut App, now: Instant, out: &mut Out) -> bool {
    app.shell.toasts.expire(now);
    let focus = (app.shell.focus_actions.undo_offer())
        .filter(|o| o.expires > now)
        .map(|o| (o.expires - UNDO_WINDOW, o.token()));
    let toast = (app.shell.toasts.current()).filter(|t| !t.undoing);
    match (toast, focus) {
        (Some(t), focus) if focus.is_none_or(|(offered, _)| t.shown >= offered) => {
            let offer = t.offer.clone();
            take(app, offer, out);
            true
        }
        (_, Some((_, token))) => {
            app.shell.focus_actions.undo(token, now);
            true
        }
        (_, None) => false,
    }
}

/// Does what the toast offered.
fn take(app: &mut App, offer: Offer, out: &mut Out) {
    let (action, what) = match offer {
        Offer::Git {
            worktree,
            id,
            rebase,
        } => (
            Action::Git {
                worktree,
                act: match rebase {
                    true => GitAct::UndoRebase { rebase: id },
                    false => GitAct::UndoDiscard { discard: id },
                },
            },
            "Couldn't undo it",
        ),
        Offer::Rewind { session, rewind } => (
            Action::UndoRewind { session, rewind },
            "Couldn't undo the rewind",
        ),
        Offer::Restore {
            project,
            snapshot,
            name,
        } => {
            app.shell.toasts.toast = None;
            let restore = crate::worktree::Do::Restore {
                project,
                snapshot,
                name,
                former: None,
            };
            return crate::worktree::run(app, restore, out);
        }
    };
    if let Some(t) = &mut app.shell.toasts.toast {
        t.undoing = true;
    }
    let id = out.act(action);
    app.shell.toasts.sent.insert(id, what.to_owned());
}

/// Takes the result of an undo a toast sent. Returns whether it was one.
pub fn acked(app: &mut App, id: ActionId, result: &ActResult, out: &mut Out) -> bool {
    let Some(what) = app.shell.toasts.sent.remove(&id) else {
        return false;
    };
    app.shell.toasts.toast = None;
    match result {
        ActResult::Done { .. } => out.message(Tone::Good, "Undone"),
        ActResult::Rejected { reason } => {
            out.message(Tone::Bad, format!("{what}: {}", describe(reason)))
        }
    }
    true
}
