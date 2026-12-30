//! Since departure: what changed in a worktree whose files came from
//! another machine, since they left it, as the GUI's toolbar toggle
//! shows ([`ChangeScope::From`]). Where they came from is what the move
//! recorded in this machine's data folder ([`TransferOriginStore`]).
//! Shown, a note over the changes says how far the branch the files left,
//! in this machine's repository, has moved on since
//! ([`rampant_view::changes::departure`]), read by git on a thread of its
//! own.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rampant_protocol::{ChangeScope, ProjectKind, Row};
use rampant_remote::hosts::HostId;
use rampant_remote::transfer::origin::{TransferOrigin, TransferOriginStore};

use super::ChangesView;
use crate::status::Tone;
use crate::views::{Ctx, Out};

/// Where the worktree's files came from, and how far the branch they left
/// has moved on.
#[derive(Debug, Default)]
pub(super) struct Departure {
    origin: Option<TransferOrigin>,
    /// The note, once read.
    note: Option<String>,
    /// Where the thread reading it puts the note, while it reads.
    reading: Option<Arc<Mutex<Option<String>>>>,
}

impl ChangesView {
    /// Reads where the worktree's files came from, if they did.
    pub(super) fn read_departure(&mut self, ctx: &Ctx) {
        let at = match &ctx.env.server {
            Some(files) => (files.local()).map(|p| (HostId::Remote(files.id().clone()), p)),
            None => (ctx.env.paths.as_ref()).map(|p| (HostId::Local, p)),
        };
        let origin = at.and_then(|(host, paths)| {
            TransferOriginStore::in_dir(&paths.data_dir)
                .get(&host, &self.worktree)
                .cloned()
        });
        if origin != self.departure.origin {
            self.departure = Departure {
                origin,
                ..Departure::default()
            };
        }
    }

    /// The changes since the files left, if what they were then is known:
    /// nothing, such as `main`, stands in for it.
    fn departure_scope(&self) -> Option<ChangeScope> {
        let commit = self.departure.origin.as_ref()?.departure_tip.clone()?;
        Some(ChangeScope::From { commit })
    }

    /// Whether the panel shows what changed since the files left.
    pub(super) fn since_departure(&self) -> bool {
        Some(&self.scope) == self.departure_scope().as_ref()
    }

    /// How far the branch the files left has moved on, while the changes
    /// since show.
    pub(super) fn departure_note(&self) -> Option<&str> {
        (self.departure.note.as_deref()).filter(|_| self.since_departure())
    }

    /// Why there are no changes to show, as rampantd said it.
    pub(super) fn unavailable(&self, why: &str) -> String {
        match self.since_departure() {
            true => format!("What changed since the files left can't be shown: {why}."),
            false => why.to_owned(),
        }
    }

    /// Shows what changed since the files left, or everything again.
    pub(super) fn toggle_departure(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.since_departure() {
            return self.set_scope(ChangeScope::Branch {}, out);
        }
        self.read_departure(ctx);
        match self.departure_scope() {
            Some(scope) => {
                self.read_divergence(ctx);
                self.set_scope(scope, out);
            }
            None => out.message(Tone::Plain, "These files didn't come from another machine"),
        }
    }

    /// Finds, on a thread, how far the branch the files left has moved on
    /// since.
    fn read_divergence(&mut self, ctx: &Ctx) {
        self.departure.note = None;
        self.departure.reading = None;
        let Some(origin) = self.departure.origin.clone() else {
            return;
        };
        let Some(head) = origin.local_head_at_departure.clone() else {
            return;
        };
        let Some(root) = local_root(ctx, &origin) else {
            let branch = origin.local_branch.as_deref().unwrap_or("local branch");
            let short = rampant_view::changes::short_oid(&head);
            self.departure.note = Some(format!(
                "Departed from {branch} at {short} (local branch divergence unavailable: local repository not found)."
            ));
            return;
        };
        let slot = Arc::new(Mutex::new(None));
        self.departure.reading = Some(slot.clone());
        let waker = ctx.env.waker.clone();
        std::thread::spawn(move || {
            let note = rampant_view::changes::departure::local_branch_divergence(
                &root,
                origin.local_branch.as_deref(),
                &head,
            );
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(note);
            waker.wake();
        });
    }

    /// Takes the note the thread read, if it is done, as it wakes the
    /// loop. Returns whether it was.
    pub(super) fn poll_departure(&mut self) -> bool {
        let Some(slot) = &self.departure.reading else {
            return false;
        };
        let note = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if note.is_none() {
            return false;
        }
        self.departure.reading = None;
        self.departure.note = note;
        true
    }
}

/// The root of the repository on this machine the files left, from this
/// machine's index (never a server's).
fn local_root(ctx: &Ctx, origin: &TransferOrigin) -> Option<PathBuf> {
    let project = origin.local_project.as_ref()?;
    ctx.sync.index()?.values().find_map(|r| match r {
        Row::Project(p) if p.id == *project && p.kind == ProjectKind::Git => {
            Some(PathBuf::from(&p.root))
        }
        _ => None,
    })
}
