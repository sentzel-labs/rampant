//! Review comments, as the GUI's panel has them: written on a line or a
//! range of a file's diff, kept per worktree until sent, following their
//! lines as the files change, and sent all at once, or the one being
//! written by itself, as one prompt ([`comments::prompt`]) queued to the
//! chat who gets them.

use std::cell::RefCell;
use std::collections::HashMap;

use rampant_model::ActionId;
use rampant_protocol::{ActResult, Action, SendMode, WorktreeRef};
use rampant_view::actions::draft::describe;
use rampant_view::changes::comments::{self, Comment};
use rampant_view::changes::drafts::Drafting;
use rampant_view::changes::items::Item;
use rampant_view::changes::review;

use super::ChangesView;
use super::rows::{Patch, Rows};
use crate::pickers::input::Input;
use crate::status::Tone;
use crate::views::{Ctx, Out};

thread_local! {
    /// The comments of each worktree not yet sent, and the last comment
    /// ID, kept while no panel shows the worktree.
    static KEPT: RefCell<HashMap<WorktreeRef, (Vec<Comment>, u64)>> = RefCell::default();
}

/// The comments kept of `worktree`, and the last ID given.
pub(super) fn take_kept(worktree: &WorktreeRef) -> (Vec<Comment>, u64) {
    KEPT.with(|k| k.borrow_mut().remove(worktree))
        .unwrap_or_default()
}

pub(super) fn keep(worktree: &WorktreeRef, comments: Vec<Comment>, next_id: u64) {
    KEPT.with(|k| k.borrow_mut().insert(worktree.clone(), (comments, next_id)));
}

/// The comment being written: where, and its text.
pub(super) struct Draft {
    pub drafting: Drafting,
    pub input: Input,
}

/// Comments sent and not yet acknowledged.
pub(super) struct Sending {
    id: ActionId,
    to: String,
    comments: Vec<Comment>,
    /// Where among the saved comments they go back if refused.
    at: usize,
}

impl ChangesView {
    /// The rows of the file at `path`, if read.
    fn rows_at(&self, path: &str) -> Option<&Rows> {
        self.patches.get(path).and_then(Patch::rows)
    }

    /// Where `anchor` shows in `rows`, if its lines are there as written.
    fn placed(rows: &Rows, anchor: &review::Anchor) -> Option<review::Placed> {
        review::place(rows, anchor)
            .filter(|p| !p.stale)
            .or_else(|| review::place_new(rows, anchor).filter(|p| !p.stale))
    }

    /// The saved comments on the file at `index` that show, by the row they
    /// end on, and their IDs.
    pub(super) fn cards_on(&self, index: usize) -> Vec<(usize, u64)> {
        let Some(file) = self.files().get(index) else {
            return Vec::new();
        };
        let Some(rows) = self.rows_at(&file.path) else {
            return Vec::new();
        };
        let editing = self.draft.as_ref().and_then(|d| d.drafting.edit);
        (self.comments.iter())
            .filter(|c| c.path == file.path && !c.lost && Some(c.id) != editing)
            .filter_map(|c| Some((Self::placed(rows, &c.anchor)?.b, c.id)))
            .collect()
    }

    /// The row the comment being written on the file at `index` ends on.
    pub(super) fn draft_end(&self, index: usize) -> Option<usize> {
        let draft = self.draft.as_ref()?;
        let file = self.files().get(index)?;
        if draft.drafting.path != file.path {
            return None;
        }
        let rows = self.rows_at(&file.path)?;
        Some(Self::placed(rows, &draft.drafting.anchor)?.b)
    }

    /// Row `row` of the file at `index` is a line of a comment there.
    pub(super) fn commented(&self, index: usize, row: usize) -> bool {
        let Some(file) = self.files().get(index) else {
            return false;
        };
        let Some(rows) = self.rows_at(&file.path) else {
            return false;
        };
        let anchors = (self.comments.iter())
            .filter(|c| c.path == file.path && !c.lost)
            .map(|c| &c.anchor)
            .chain(
                (self.draft.iter().map(|d| &d.drafting))
                    .filter(|d| d.path == file.path)
                    .map(|d| &d.anchor),
            );
        anchors
            .filter_map(|a| Some((Self::placed(rows, a)?, a.side)))
            .any(|(placed, side)| review::covers(rows, placed, side, row, None))
    }

    /// The comments' lines follow `old`'s rows of the file at `path` to
    /// `new`, which they went to as `carried` says.
    pub(super) fn follow(&mut self, path: &str, old: &Rows, new: &Rows, carried: &[Option<usize>]) {
        let scope = self.scope.clone();
        for comment in self.comments.iter_mut().filter(|c| c.path == path) {
            let placed = review::place(old, &comment.anchor).filter(|p| !p.stale);
            comment.follow(placed.map(|p| (old, p)), Some(carried), new, &scope);
        }
        if let Some(draft) = self.draft.as_mut().filter(|d| d.drafting.path == path) {
            draft.drafting.follow(Some(old), Some(carried), new);
        }
    }

    /// The row the keys are on in the diff, and the file.
    fn line_at(&self) -> Option<(usize, usize)> {
        match self.items().get(self.diff_at)? {
            Item::Row(f, row) => Some((*f, *row)),
            _ => None,
        }
    }

    /// Opens a comment on the line the keys are on, or on the lines from the
    /// mark to it.
    pub(super) fn start_comment(&mut self, out: &mut Out) {
        let Some((f, row)) = self.line_at() else {
            return;
        };
        let Some(file) = self.files().get(f) else {
            return;
        };
        let path = file.path.clone();
        let Some(rows) = self.rows_at(&path) else {
            return;
        };
        let from = self.mark.map_or(row, |m| review::reach(rows, row, m));
        let (a, b) = (from.min(row), from.max(row));
        let Some(anchor) = review::anchor(rows, a, b, None) else {
            out.message(Tone::Plain, "There is no line to comment on there");
            return;
        };
        let press = anchor.first;
        self.mark = None;
        self.draft = Some(Draft {
            drafting: Drafting {
                path,
                anchor,
                press,
                edit: None,
                scope: self.scope_label(),
                home: Some(self.scope.clone()),
                lost: false,
            },
            input: Input::default(),
        });
        self.diff_at_draft();
    }

    /// Edits the saved comment `id`.
    pub(super) fn edit_comment(&mut self, id: u64) {
        let Some(comment) = self.comments.iter().find(|c| c.id == id) else {
            return;
        };
        self.draft = Some(Draft {
            drafting: Drafting {
                path: comment.path.clone(),
                anchor: comment.anchor.clone(),
                press: comment.anchor.first,
                edit: Some(id),
                scope: comment.scope.clone(),
                home: comment.home.clone(),
                lost: comment.lost,
            },
            input: Input::new(comment.text.clone()),
        });
        self.diff_at_draft();
    }

    /// Puts the keys on the comment being written.
    fn diff_at_draft(&mut self) {
        if let Some(at) = self
            .items()
            .iter()
            .position(|i| matches!(i, Item::Draft(_)))
        {
            self.diff_at = at;
        }
    }

    pub(super) fn delete_comment(&mut self, id: u64) {
        self.comments.retain(|c| c.id != id);
        if self
            .draft
            .as_ref()
            .is_some_and(|d| d.drafting.edit == Some(id))
        {
            self.draft = None;
        }
        self.clamp_diff();
    }

    /// The comment being written as one to save or send.
    fn drafted(&self) -> Option<Comment> {
        let draft = self.draft.as_ref()?;
        let text = draft.input.text().trim();
        if text.is_empty() {
            return None;
        }
        let d = &draft.drafting;
        Some(Comment {
            id: d.edit.unwrap_or(self.next_id + 1),
            scope: d.scope.clone(),
            path: d.path.clone(),
            anchor: d.anchor.clone(),
            text: text.to_owned(),
            home: d.home.clone(),
            lost: d.lost,
        })
    }

    /// Saves the comment being written with the others.
    pub(super) fn add_comment(&mut self) {
        let Some(comment) = self.drafted() else {
            return;
        };
        self.next_id = self.next_id.max(comment.id);
        match self.comments.iter_mut().find(|c| c.id == comment.id) {
            Some(saved) => *saved = comment,
            None => self.comments.push(comment),
        }
        self.close_draft();
    }

    pub(super) fn close_draft(&mut self) {
        self.draft = None;
        self.clamp_diff();
    }

    /// Sends the comment being written by itself, leaving the saved ones
    /// but the one it edits, which goes with it.
    pub(super) fn send_comment(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(comment) = self.drafted() else {
            return;
        };
        let saved = self.comments.iter().position(|c| c.id == comment.id);
        let at = saved.unwrap_or(self.comments.len());
        if let Err(why) = self.dispatch(ctx, vec![comment.clone()], at, out) {
            out.message(Tone::Bad, format!("Not sent: {why}."));
            return;
        }
        self.next_id = self.next_id.max(comment.id);
        if let Some(at) = saved {
            self.comments.remove(at);
        }
        self.close_draft();
    }

    /// Sends the worktree's comments as one prompt. They leave the list
    /// while on their way, and come back if rampantd refuses them.
    pub(super) fn send_all(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.comments.is_empty() {
            out.message(Tone::Plain, "There are no comments to send");
            return;
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|d| d.drafting.edit.is_some())
        {
            return;
        }
        let comments = std::mem::take(&mut self.comments);
        if let Err(why) = self.dispatch(ctx, comments.clone(), 0, out) {
            self.comments = comments;
            out.message(Tone::Bad, format!("Not sent: {why}."));
        }
        self.clamp_diff();
    }

    /// Sends `comments` as one prompt to who gets them, queued while it
    /// works.
    fn dispatch(
        &mut self,
        ctx: &Ctx,
        comments: Vec<Comment>,
        at: usize,
        out: &mut Out,
    ) -> Result<(), &'static str> {
        if self.sending.is_some() {
            return Err("other comments are still on their way");
        }
        let Some(to) = self.goes(ctx) else {
            return Err("no agent works in this worktree");
        };
        if !ctx.sync.state().connected() {
            return Err("it can't be sent now");
        }
        let id = out.act(Action::Send {
            session: to.id,
            text: comments::prompt(&comments),
            attachments: Vec::new(),
            mode: SendMode::Queue,
            consumes_draft_rev: None,
            from: None,
            no_report: false,
        });
        self.sending = Some(Sending {
            id,
            to: to.title.clone(),
            comments,
            at,
        });
        Ok(())
    }

    pub(super) fn comments_acked(&mut self, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(sending) = self.sending.take_if(|s| s.id == id) else {
            return;
        };
        match result {
            ActResult::Done { .. } => {
                let sent = rampant_core::fmt::plural(sending.comments.len(), "comment", "comments");
                self.picked = None;
                out.message(Tone::Good, format!("Sent {sent} to {}.", sending.to));
            }
            ActResult::Rejected { reason } => {
                let at = sending.at.min(self.comments.len());
                self.comments.splice(at..at, sending.comments);
                out.message(Tone::Bad, format!("Not sent: {}", describe(reason)));
            }
        }
    }

    /// Picks the next chat of the worktree to get the comments.
    pub(super) fn choose_recipient(&mut self, ctx: &Ctx, out: &mut Out) {
        let chats = self.chats(ctx);
        if chats.is_empty() {
            out.message(Tone::Plain, "No agent works in this worktree");
            return;
        }
        let now = self.goes(ctx).map(|s| s.id);
        let at = chats.iter().position(|s| Some(s.id) == now);
        let next = chats[at.map_or(0, |a| (a + 1) % chats.len())];
        self.picked = Some(next.id);
        out.message(Tone::Plain, format!("Comments go to {}", next.title));
    }

    /// The text of comment `id`.
    pub(super) fn comment(&self, id: u64) -> Option<&Comment> {
        self.comments.iter().find(|c| c.id == id)
    }

    /// The rows the keys are on, and the mark, don't point past the items.
    pub(super) fn clamp_diff(&mut self) {
        let len = self.items().len();
        self.diff_at = self.diff_at.min(len.saturating_sub(1));
    }

    /// The comments that show nowhere in this file's rows now.
    pub(super) fn unplaced(&self) -> usize {
        (self.comments.iter())
            .filter(|c| {
                c.lost
                    || self
                        .rows_at(&c.path)
                        .is_none_or(|rows| Self::placed(rows, &c.anchor).is_none())
            })
            .count()
    }
}
