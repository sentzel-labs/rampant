//! Review comments, as the GUI's panel has them: written on a line or a
//! range of a file's diff, kept per worktree until sent, following their
//! lines as the files change, and sent all at once, or the one being
//! written by itself, as one prompt ([`comments::prompt`]) queued to the
//! chat who gets them.

use rampant_model::ActionId;
use rampant_protocol::{ActResult, Action, Created, SendMode, WorktreeRef};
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

/// The comments kept of `worktree`, and the last ID given: kept while no
/// panel shows the worktree, and across a restart ([`crate::kept`]).
pub(super) fn take_kept(worktree: &WorktreeRef) -> (Vec<Comment>, u64) {
    crate::kept::take_comments(worktree).unwrap_or_default()
}

pub(super) fn keep(worktree: &WorktreeRef, comments: Vec<Comment>, next_id: u64) {
    crate::kept::leave_comments(worktree, comments, next_id);
}

/// The comment being written: where, and its text.
pub(super) struct Draft {
    pub drafting: Drafting,
    pub input: Input,
}

/// Comments sent and not yet acknowledged.
pub(super) struct Sending {
    id: ActionId,
    pub(super) to: String,
    /// A new chat is starting for them: they go once it has.
    starting: bool,
    comments: Vec<Comment>,
    /// Where among the saved comments they go back if refused.
    at: usize,
}

impl ChangesView {
    /// The rows of the file at `path`, if read.
    fn rows_at(&self, path: &str) -> Option<&Rows> {
        self.patches.get(path).and_then(Patch::rows)
    }

    /// Whether `anchor` shows in `rows`.
    pub(super) fn placed_in(rows: &Rows, anchor: &review::Anchor) -> bool {
        Self::placed(rows, anchor).is_some()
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
        self.line_of(*self.items().get(self.diff_at)?)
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
        let Some(to) = self.comments_go(ctx) else {
            return Err("no chat can get them here");
        };
        if !ctx.sync.state().connected() {
            return Err("it can't be sent now");
        }
        let (id, name, starting) = match to {
            super::tray::Goes::Chat(chat) => {
                let id = out.act(Action::Send {
                    session: chat.id,
                    text: comments::prompt(&comments),
                    attachments: Vec::new(),
                    mode: SendMode::Queue,
                    consumes_draft_rev: None,
                    from: None,
                    no_report: false,
                });
                (id, chat.title.clone(), false)
            }
            // Started as the user's own new chat starts, the comments its
            // first prompt once it has.
            super::tray::Goes::New(harness) => {
                let id = out.act(Action::NewSession {
                    cwd: self.worktree.path.clone(),
                    harness,
                    resume: None,
                    fork: false,
                    ask_approvals: false,
                    parent: None,
                    model: None,
                    effort: None,
                    mode: None,
                    last_picked: true,
                });
                (id, "a new chat".to_owned(), true)
            }
        };
        self.sending = Some(Sending {
            id,
            to: name,
            starting,
            comments,
            at,
        });
        Ok(())
    }

    pub(super) fn comments_acked(&mut self, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(mut sending) = self.sending.take_if(|s| s.id == id) else {
            return;
        };
        let refused = match result {
            ActResult::Done {
                created: Some(Created::Session { session }),
                ..
            } if sending.starting => {
                // If its prompt is refused, sending again goes to this chat
                // rather than starting another.
                self.picked = Some(super::tray::SendTo::Chat(*session));
                sending.id = out.act(Action::Send {
                    session: *session,
                    text: comments::prompt(&sending.comments),
                    attachments: Vec::new(),
                    mode: SendMode::Queue,
                    consumes_draft_rev: None,
                    from: None,
                    no_report: false,
                });
                sending.starting = false;
                self.sending = Some(sending);
                return;
            }
            ActResult::Done { .. } if sending.starting => {
                Some("Not sent: no chat was started".to_owned())
            }
            ActResult::Done { .. } => None,
            ActResult::Rejected { reason } => Some(match sending.starting {
                true => format!("Not sent, as no chat started: {}", describe(reason)),
                false => format!("Not sent: {}", describe(reason)),
            }),
        };
        match refused {
            None => {
                let sent = rampant_core::fmt::plural(sending.comments.len(), "comment", "comments");
                self.picked = None;
                out.message(Tone::Good, format!("Sent {sent} to {}.", sending.to));
            }
            Some(why) => {
                let at = sending.at.min(self.comments.len());
                self.comments.splice(at..at, sending.comments);
                out.message(Tone::Bad, why);
            }
        }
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
