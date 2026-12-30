//! What the composer's send does while the agent waits on a request, as
//! the desktop's follow-up: answers a lone question in the user's own
//! words, or denies an approval with the text as the reason (Claude), or
//! denies it and sends the text as a prompt after. The composer's footer
//! and placeholder say which.
//!
//! A follow-up answers only the request it was begun for: one that had
//! been in view for [`SETTLE`] when the empty composer got its first text.
//! One there as the chat opens counts as read. A request that comes later,
//! or takes the place of that one, stays open and the text goes as a
//! prompt.

use std::time::Instant;

use rampant_model::RequestId;

use super::dock::SETTLE;
use super::dock::follow_up::{self, Does};
use super::{ChatView, Data};
use crate::views::{Ctx, Key, Out};

/// The request a follow-up begun now would be for, and since when it
/// showed.
#[derive(Default)]
pub struct Shown {
    request: Option<RequestId>,
    since: Option<Instant>,
    /// The chat has heard from rampantd since it opened.
    heard: bool,
}

impl ChatView {
    /// Notes the request a follow-up would be for now, after a change.
    pub(super) fn note_request(&mut self, ctx: &Ctx) {
        let data = self.data(ctx);
        let request = follow_up::wanted(&data)
            .map(|r| r.id.clone())
            .filter(|id| !self.dock.answer_taken(&data, id));
        let heard = data.live.is_some();
        drop(data);
        if self.shown.request != request {
            // One there as the chat opens has been read.
            let since = match self.shown.heard {
                true => ctx.now,
                false => ctx.now.checked_sub(SETTLE).unwrap_or(ctx.now),
            };
            self.shown.since = request.is_some().then_some(since);
            self.shown.request = request;
        }
        self.shown.heard |= heard;
    }

    /// The composer's draft got its first text, or lost the last of it.
    pub(super) fn draft_began(&mut self, now: Instant, was_empty: bool) {
        if self.composer.text().is_empty() && self.composer.attachments().is_empty() {
            self.follow_up = None;
        } else if was_empty {
            self.follow_up = (self.shown.request.clone()).filter(|_| {
                self.shown
                    .since
                    .is_some_and(|s| now.duration_since(s) >= SETTLE)
            });
        }
    }

    /// Whether the composer is empty.
    pub(super) fn draft_empty(&self) -> bool {
        self.composer.text().is_empty() && self.composer.attachments().is_empty()
    }

    /// What sending now does to a request; `None` if it is a prompt like
    /// any other.
    pub(super) fn on_send(&self, data: &Data) -> Option<(RequestId, Does)> {
        if self.composer.editing_queued() {
            return None;
        }
        // An empty composer says what a text begun now would do.
        let id = match self.draft_empty() {
            true => self.shown.request.as_ref()?,
            false => self.follow_up.as_ref()?,
        };
        let attached = !self.composer.attachments().is_empty();
        let does = self.dock.on_send(data, id, attached)?;
        Some((id.clone(), does))
    }

    /// Tells the composer what its send does now.
    pub(super) fn show_on_send(&mut self, ctx: &Ctx) {
        let data = self.data(ctx);
        let does = self.on_send(&data).map(|(_, does)| does);
        drop(data);
        self.composer.on_send = does.map(|d| (d.label(), d.placeholder()));
    }

    /// Has a send key do to the request what [`Self::on_send`] says.
    /// Whether that took the send; if not, the text still goes as a prompt.
    pub(super) fn follow_up_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if !self.composer.sends(ctx, key) || self.draft_empty() {
            return false;
        }
        let Some((request, does)) = self.on_send(&self.data(ctx)) else {
            return false;
        };
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        let text = self.composer.text().trim().to_owned();
        let took = match does {
            Does::Answer { qi, .. } => {
                self.dock.answer_own(&data, &request, qi, text, out);
                true
            }
            Does::Deny { reason: true, .. } => {
                self.dock.deny(&request, Some(text), out);
                true
            }
            Does::Deny { reason: false, .. } => {
                self.dock.deny(&request, None, out);
                false
            }
        };
        drop(data);
        if took {
            self.composer.set_text(ctx, "", out);
            self.follow_up = None;
        }
        took
    }
}
