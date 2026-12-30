//! What the panel asks rampantd, and what it does with the answers, as the
//! GUI's panel does:
//!
//! - the worktree's state ([`FetchReq::GitState`]) first, one at a time,
//!   then the history and the files' list read after it, each keeping the
//!   state it was read after, which the writes name;
//! - the patch of the file selected and of those beside it, a few at a
//!   time ([`FETCHES`]), kept by path and read again once the files
//!   changed;
//! - a [`FetchReq::FilesMoved`] kept asked while the panel is open, which
//!   reads everything again when the count it answers grows, and is asked
//!   again a while after it fails ([`WATCH_RETRY`]); closing the panel
//!   ends it ([`FetchReq::FilesMovedEnd`]).

use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rampant_protocol::{ChangeScope, Changes, FetchBody, FetchError, FetchId, FetchReq, GitState};
use rampant_view::changes::acting::Source;
use rampant_view::changes::reading;

use super::rows::Patch;
use super::{ChangesView, Listing, settled};
use crate::views::{Ctx, Out};

/// Patches asked for at once.
pub(super) const FETCHES: usize = 3;

/// Files either side of the selected one whose patches are asked for
/// ahead of a pick.
const PREFETCH: usize = 2;

/// How long the panel waits to ask again for the files to change after
/// asking failed.
const WATCH_RETRY: Duration = Duration::from_secs(5);

/// What a fetch was asked for.
#[derive(Clone, Debug)]
enum Kind {
    State,
    History,
    Listing,
    Patch {
        generation: u64,
        seen: Option<Rc<GitState>>,
    },
    Watch,
    /// Unchanged lines between hunks ([`super::unchanged`]).
    Lines,
}

#[derive(Debug)]
struct Asked {
    req: FetchReq,
    kind: Kind,
    /// Its ID once the runtime sent it.
    id: Option<FetchId>,
}

/// The fetches out and the states the reads were made after.
#[derive(Debug, Default)]
pub(super) struct Reads {
    asked: Vec<Asked>,
    /// The state as rampantd told it last.
    pub state: Option<Rc<GitState>>,
    /// The state was wanted again after it was asked: asks again.
    again: bool,
    history_due: bool,
    files_due: bool,
    history_after: Option<Rc<GitState>>,
    listing_after: Option<Rc<GitState>>,
    /// The states told before the history and the list shown.
    pub history_seen: Option<Rc<GitState>>,
    pub listing_seen: Option<Rc<GitState>>,
    /// The list was wanted again while it was asked.
    listing_dirty: bool,
    /// Patches waiting their turn, by file index.
    wanted: Vec<usize>,
    /// rampantd's count of the changes to the files, as last told.
    moved: Option<u64>,
}

impl Reads {
    pub(super) fn sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(asked) = (self.asked.iter_mut()).find(|a| a.id.is_none() && a.req == *req) {
            asked.id = Some(id);
        }
    }

    fn asking(&self, pred: impl Fn(&Kind) -> bool) -> bool {
        self.asked.iter().any(|a| pred(&a.kind))
    }

    fn patches_out(&self) -> usize {
        (self.asked.iter())
            .filter(|a| matches!(a.kind, Kind::Patch { .. }))
            .count()
    }

    /// Whether `req` is out.
    pub(super) fn is_asked(&self, req: &FetchReq) -> bool {
        self.asked.iter().any(|a| a.req == *req)
    }
}

impl ChangesView {
    fn ask(&mut self, req: FetchReq, kind: Kind, out: &mut Out) {
        out.fetch(req.clone());
        self.reads.asked.push(Asked {
            req,
            kind,
            id: None,
        });
    }

    /// Reads the state, then the commits and the scope's files again.
    pub(super) fn refresh(&mut self, out: &mut Out) {
        self.reads.again |= self.reads.asking(|k| matches!(k, Kind::State));
        self.reads.history_due = true;
        self.ask_state(out);
        self.refresh_files(out);
        self.watch(out);
    }

    /// Asks for the scope's files again, once the list asked for before is
    /// answered.
    pub(super) fn refresh_files(&mut self, out: &mut Out) {
        if self.reads.asking(|k| matches!(k, Kind::Listing)) {
            self.reads.listing_dirty = true;
            return;
        }
        if matches!(self.listing, Listing::Failed(_)) {
            self.listing = Listing::Loading;
        }
        if settled(&self.scope) {
            self.reads.files_due = false;
            self.reads.listing_after = None;
            return self.ask_files(out);
        }
        self.reads.files_due = true;
        self.ask_state(out);
    }

    fn ask_state(&mut self, out: &mut Out) {
        if self.reads.asking(|k| matches!(k, Kind::State)) {
            return;
        }
        self.reads.again = false;
        let req = FetchReq::GitState {
            worktree: self.worktree.clone(),
        };
        self.ask(req, Kind::State, out);
    }

    fn listing_want(&self) -> FetchReq {
        FetchReq::Changes {
            worktree: self.worktree.clone(),
            scope: self.scope.clone(),
            turns_of: self.recipient,
            ignore_whitespace: self.ignore_whitespace,
        }
    }

    fn ask_files(&mut self, out: &mut Out) {
        let req = self.listing_want();
        self.ask(req, Kind::Listing, out);
    }

    fn ask_history(&mut self, out: &mut Out) {
        let req = FetchReq::WorktreeHistory {
            worktree: self.worktree.clone(),
            session: self.recipient,
        };
        if !self.reads.is_asked(&req) {
            self.ask(req, Kind::History, out);
        }
    }

    /// Asks for unchanged lines between a file's hunks.
    pub(super) fn ask_lines(&mut self, req: FetchReq, out: &mut Out) {
        self.ask(req, Kind::Lines, out);
    }

    /// Keeps a wait for the files to change asked, unless it is already.
    pub(super) fn watch(&mut self, out: &mut Out) {
        if self.reads.asking(|k| matches!(k, Kind::Watch)) {
            return;
        }
        let req = FetchReq::FilesMoved {
            worktree: self.worktree.clone(),
            seen: self.reads.moved.unwrap_or(0),
        };
        self.ask(req, Kind::Watch, out);
    }

    /// Ends the wait for the files to change, if one is out.
    pub(super) fn unwatch(&mut self, out: &mut Out) {
        let at = (self.reads.asked.iter()).position(|a| matches!(a.kind, Kind::Watch));
        if let Some(at) = at {
            let asked = self.reads.asked.remove(at);
            if let Some(req) = asked.id {
                out.fetch(FetchReq::FilesMovedEnd { req });
            }
        }
    }

    /// Shows `scope`, reading its files.
    pub(super) fn set_scope(&mut self, scope: ChangeScope, out: &mut Out) {
        if scope == self.scope {
            return self.refresh(out);
        }
        self.scope = scope;
        self.listing = Listing::Loading;
        self.patches.clear();
        self.reads.wanted.clear();
        self.reads.listing_seen = None;
        self.diff_at = 0;
        self.top.set(0);
        self.mark = None;
        self.refresh_files(out);
    }

    /// The patch of the file at `index` as the panel asks for it.
    pub(super) fn patch_want(&self, index: usize) -> Option<FetchReq> {
        let file = self.files().get(index)?;
        Some(FetchReq::ChangedFile {
            worktree: self.worktree.clone(),
            scope: self.scope.clone(),
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            ignore_whitespace: self.ignore_whitespace,
        })
    }

    /// Asks for the patch of the file at `index` unless it has one read
    /// since the files changed, or it is asked already; past [`FETCHES`] it
    /// waits its turn.
    pub(super) fn want(&mut self, index: usize, out: &mut Out) {
        let Some(file) = self.files().get(index) else {
            return;
        };
        if self.ignore_whitespace && file.whitespace_only {
            return;
        }
        if file.lines.is_none() {
            let note = Patch::Note("A binary file: its changes aren't shown.".into());
            self.patches.insert(file.path.clone(), note);
            return;
        }
        let Some(req) = self.patch_want(index) else {
            return;
        };
        if self.patches.get(&file.path).is_some_and(Patch::is_current) || self.reads.is_asked(&req)
        {
            return;
        }
        if self.reads.patches_out() >= FETCHES {
            if !self.reads.wanted.contains(&index) {
                self.reads.wanted.push(index);
            }
            return;
        }
        let kind = Kind::Patch {
            generation: self.generation,
            seen: self.reads.state.clone(),
        };
        self.ask(req, kind, out);
    }

    /// Asks for the selected file's patch, then those beside it.
    pub(super) fn want_selected(&mut self, out: &mut Out) {
        let Some(selected) = self.selected else {
            return;
        };
        self.reads.wanted.retain(|i| *i != selected);
        self.want(selected, out);
        let order = self.listed_order();
        let Some(at) = order.iter().position(|i| *i == selected) else {
            return;
        };
        for step in 1..=PREFETCH {
            for i in [at.checked_add(step), at.checked_sub(step)]
                .into_iter()
                .flatten()
            {
                if self.reads.patches_out() + 1 >= FETCHES {
                    return;
                }
                if let Some(&index) = order.get(i)
                    && !(self.files().get(index))
                        .is_some_and(|f| self.patches.contains_key(&f.path))
                {
                    self.want(index, out);
                }
            }
        }
    }

    fn pump(&mut self, out: &mut Out) {
        while self.reads.patches_out() < FETCHES && !self.reads.wanted.is_empty() {
            let index = self.reads.wanted.remove(0);
            self.want(index, out);
        }
    }

    /// Takes the answer to fetch `id`, if it is one of the panel's.
    pub(super) fn took(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        let Some(at) = self.reads.asked.iter().position(|a| a.id == Some(id)) else {
            return;
        };
        let asked = self.reads.asked.remove(at);
        match asked.kind {
            Kind::State => self.state_told(body, out),
            Kind::History => {
                self.reads.history_seen = self.reads.history_after.take();
                match body {
                    Ok(FetchBody::WorktreeHistory { history }) => {
                        self.history = Some((**history).clone());
                        self.history_error = None;
                    }
                    Ok(other) => self.history_error = Some(format!("rampantd answered {other:?}")),
                    Err(e) => self.history_error = Some(fetch_error(e)),
                }
                let _ = ctx;
            }
            Kind::Listing => {
                let dirty = std::mem::take(&mut self.reads.listing_dirty);
                if asked.req != self.listing_want() {
                    return self.refresh_files(out);
                }
                self.reads.listing_seen = self.reads.listing_after.take();
                match body {
                    Ok(FetchBody::Changes { changes }) => self.listed(changes.clone(), out),
                    Ok(other) => self.failed(format!("rampantd answered {other:?}")),
                    Err(e) => self.failed(fetch_error(e)),
                }
                if dirty {
                    self.refresh_files(out);
                }
            }
            Kind::Patch { generation, seen } => {
                // What came in above the keys moves nothing in view.
                let was = self.items().get(self.diff_at).copied();
                let offset = self.diff_at.saturating_sub(self.top.get());
                self.patched(&asked.req, generation, seen, body);
                if self.all_files {
                    self.keep_place(was, offset);
                }
                self.pump(out);
                self.want_selected(out);
            }
            Kind::Lines => self.lines_came(&asked.req, body),
            Kind::Watch => match body {
                Ok(FetchBody::FilesMoved { moved }) => {
                    if self.reads.moved.replace(*moved) != Some(*moved) {
                        self.refresh(out);
                    }
                    self.watch(out);
                }
                Ok(FetchBody::FilesMovedEnded {}) => {}
                _ => {
                    self.reads.moved = None;
                    let retry = self.retry.clone();
                    let waker = ctx.env.waker.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(WATCH_RETRY);
                        retry.store(true, Ordering::SeqCst);
                        waker.wake();
                    });
                }
            },
        }
    }

    fn state_told(&mut self, body: &Result<FetchBody, FetchError>, out: &mut Out) {
        if std::mem::take(&mut self.reads.again) {
            return self.ask_state(out);
        }
        let (state, moved) = match body {
            Ok(FetchBody::GitState { state, moved }) => (Some(Rc::new((**state).clone())), *moved),
            _ => (None, None),
        };
        self.reads.state = state;
        if self.reads.moved.is_none()
            && let Some(moved) = moved
        {
            // Everything shown is read after this count: a wait past it
            // misses nothing.
            self.reads.moved = Some(moved);
            self.unwatch(out);
            self.watch(out);
        }
        if std::mem::take(&mut self.reads.history_due) {
            self.reads.history_after = self.reads.state.clone();
            self.ask_history(out);
        }
        if std::mem::take(&mut self.reads.files_due) {
            self.reads.listing_after = self.reads.state.clone();
            self.ask_files(out);
        }
        self.say_finished(out);
    }

    fn failed(&mut self, why: String) {
        self.listing = Listing::Failed(why);
        self.patches.clear();
        self.tree.clear();
        self.shown.clear();
        self.selected = None;
    }

    /// The files' list came: the file shown stays shown while it is listed,
    /// and every patch shows as read until read again.
    fn listed(&mut self, changes: Changes, out: &mut Out) {
        if changes.turn_gone {
            // A rewind discarded the turn shown: the branch's changes.
            return self.set_scope(ChangeScope::Branch {}, out);
        }
        let path = self.selected_file().map(|f| f.path.clone());
        self.generation += 1;
        let fixed = settled(&self.scope);
        let listed: std::collections::HashSet<&str> =
            changes.files.iter().map(|f| f.path.as_str()).collect();
        self.patches.retain(|path, patch| {
            if let Patch::Ready { stale, .. } = patch {
                *stale |= !fixed;
            }
            matches!(patch, Patch::Ready { .. }) && listed.contains(path.as_str())
        });
        self.reads.wanted.clear();
        self.listing = Listing::Ready(changes);
        self.selected = path.and_then(|p| self.files().iter().position(|f| f.path == p));
        self.retree();
        self.want_selected(out);
    }

    /// A patch came back: kept if it is still the one the panel would ask
    /// for, as read before a change if the files changed since.
    fn patched(
        &mut self,
        req: &FetchReq,
        generation: u64,
        seen: Option<Rc<GitState>>,
        body: &Result<FetchBody, FetchError>,
    ) {
        let FetchReq::ChangedFile { path, .. } = req else {
            return;
        };
        let Some(index) = self.files().iter().position(|f| f.path == *path) else {
            return;
        };
        if self.patch_want(index).as_ref() != Some(req) {
            return;
        }
        let stale = generation != self.generation && !settled(&self.scope);
        let mut patch = match body {
            Ok(FetchBody::ChangedFile { patch }) => {
                let was = self.patches.get(path);
                let mut ready = Patch::keeping(patch, was, self.ignore_whitespace);
                if let Patch::Ready { source, .. } = &mut ready
                    && self.scope == (ChangeScope::Uncommitted {})
                    && !self.ignore_whitespace
                {
                    *source = Source::of(patch, seen);
                }
                ready
            }
            Ok(other) => Patch::Note(format!("rampantd answered {other:?}")),
            Err(e) => Patch::Note(format!("It can't be shown: {}", fetch_error(e))),
        };
        if let Patch::Ready { stale: s, .. } = &mut patch {
            *s = stale;
        }
        let old = self.patches.insert(path.clone(), patch);
        // The lines comments are on follow the rows to where they went.
        let (Some(Patch::Ready { rows: old, .. }), Some(Patch::Ready { rows: new, .. })) =
            (old.as_ref(), self.patches.get(path))
        else {
            return;
        };
        let carried = reading::carry(old, new);
        let new = new.clone();
        self.follow(path, old, &new, &carried);
    }
}

/// A fetch's failure in words, as the GUI's sheets say it.
pub(super) fn fetch_error(e: &FetchError) -> String {
    match e {
        FetchError::NotFound {} => "it isn't there any more".into(),
        FetchError::Superseded {} => "another request replaced it".into(),
        FetchError::Unsupported {} => "this server doesn't support that request".into(),
        FetchError::InvalidInput { message } | FetchError::Internal { message } => message.clone(),
    }
}
