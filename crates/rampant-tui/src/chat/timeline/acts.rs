//! What a notice offers, as the desktop's buttons on it: Try again on the
//! error that ended the latest turn (`r` on its row), Undo on the latest
//! rewind (`u`). Both are worked out from the transcript and `Live`. And
//! where a status item's card stands, as the bar lists the item and as
//! its removal from the card went.

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use rampant_client::TimelineView;
use rampant_model::{Attachment, ItemBody, ItemId, Notice, TurnOutcome, TurnState};
use rampant_protocol::{ActResult, LiveSnapshot, StatusItemRow};
use rampant_view::chat::status_items::{Listed, Removal};

/// The prompt to send again for the failed turn whose error is `notice`:
/// while the agent is idle after that turn failed, nothing follows the
/// error, the draft is empty and no prompt is on its way.
pub fn retry(
    view: &TimelineView,
    live: &LiveSnapshot,
    sending: bool,
    notice: &ItemId,
) -> Option<(String, Vec<Attachment>)> {
    if !matches!(live.state.turn, TurnState::Idle {}) {
        return None;
    }
    // Errors outside a turn's end, such as a refused speed or mode change,
    // have no prompt of theirs to send.
    let failed = (live.state.last_turn_end.as_ref())
        .filter(|end| matches!(end.outcome, TurnOutcome::Error { .. }))
        .map(|end| end.turn)?;
    // A turn's diff, drawn with its files card, may come after.
    let last = view.rows.values().rev().find(|r| {
        !matches!(
            r.item.body,
            ItemBody::TurnDiff { .. } | ItemBody::SkillInstructions { .. }
        )
    })?;
    if last.item.id != *notice || last.item.turn != Some(failed) {
        return None;
    }
    let draft = &live.draft;
    if sending || !draft.text.trim().is_empty() || !draft.attachments.is_empty() {
        return None;
    }
    if !live.queued.is_empty() {
        return None;
    }
    let mut prompt = None;
    let mut seen = false;
    for r in view.rows.values() {
        match &r.item.body {
            ItemBody::UserMessage { .. } if seen => return None,
            ItemBody::UserMessage {
                text, attachments, ..
            } => prompt = Some((text.clone(), attachments.clone())),
            _ if r.item.id == *notice => seen = true,
            _ => {}
        }
    }
    prompt.filter(|_| seen)
}

/// Whether the rewind `notice` tells of can be undone: no prompt and no
/// other rewind came after it.
pub fn undoable(view: &TimelineView, notice: &ItemId) -> bool {
    let mut seen = false;
    for r in view.rows.values() {
        match &r.item.body {
            _ if r.item.id == *notice => seen = true,
            ItemBody::UserMessage { .. }
            | ItemBody::Notice {
                notice: Notice::Rewound { .. },
            } if seen => return false,
            _ => {}
        }
    }
    seen
}

/// What a notice offers now.
#[derive(Clone, Debug, PartialEq)]
pub enum Offer {
    /// Try again: this prompt, sent again.
    Retry(String, Vec<Attachment>),
    /// Undo the rewind this action made.
    Undo(rampant_model::ActionId),
}

impl Offer {
    /// The key that takes it, and what it does in words.
    pub fn key(&self) -> (&'static str, &'static str) {
        match self {
            Self::Retry(..) => ("r", "try again"),
            Self::Undo(_) => ("u", "undo"),
        }
    }
}

/// What the notice `id` of `view` offers, if anything.
pub fn offer(
    view: &TimelineView,
    live: Option<&LiveSnapshot>,
    sending: bool,
    id: &ItemId,
) -> Option<Offer> {
    match &view.get(id)?.item.body {
        ItemBody::Notice {
            notice: Notice::Error { .. },
        } => retry(view, live?, sending, id).map(|(text, a)| Offer::Retry(text, a)),
        ItemBody::Notice {
            notice: Notice::Rewound { rewind, .. },
        } => undoable(view, id).then_some(Offer::Undo(*rewind)),
        _ => None,
    }
}

/// How the removals of status items asked from their cards went, by
/// file, as the desktop's cards keep them.
#[derive(Default)]
pub struct Removals {
    by_file: HashMap<String, (Removal, Option<Instant>)>,
    asked: HashMap<rampant_model::ActionId, String>,
}

impl Removals {
    /// Removal of `file` was asked as `id`.
    pub fn asked(&mut self, id: rampant_model::ActionId, file: String) {
        self.by_file.insert(file.clone(), (Removal::Asked, None));
        self.asked.insert(id, file);
    }

    /// The result of `id`, if it was a removal. Returns whether it was.
    pub fn acked(&mut self, id: rampant_model::ActionId, result: &ActResult, now: Instant) -> bool {
        let Some(file) = self.asked.remove(&id) else {
            return false;
        };
        let removal = match result {
            ActResult::Done { .. } => (Removal::Done, Some(now)),
            ActResult::Rejected { reason } => (
                Removal::Refused(rampant_view::actions::draft::describe(reason)),
                None,
            ),
        };
        self.by_file.insert(file, removal);
        true
    }

    /// How the removal of `file` stands at `now`: one done a while ago is
    /// over, so an item of the name is another.
    pub fn of(&self, file: &str, now: Instant) -> Option<Removal> {
        let (removal, at) = self.by_file.get(file)?;
        Some(match (removal, at) {
            (Removal::Done, Some(at))
                if now.duration_since(*at) >= rampant_view::status::SETTLE =>
            {
                Removal::Over
            }
            (removal, _) => removal.clone(),
        })
    }
}

/// What the card of the status item `file` says, whether it offers Remove,
/// and whether it tells of something wrong. `items` is the bar's items as
/// rampantd listed them, `None` until it did.
pub fn status_card(
    file: &str,
    items: Option<&BTreeMap<String, StatusItemRow>>,
    removal: Option<&Removal>,
) -> (String, bool, bool) {
    let listed = match items {
        Some(items) => Listed::of(items.get(file)),
        None => Listed::Unknown,
    };
    let (says, removes) = listed.words(removal);
    let bad = listed.bad(removal, removes);
    (says, removes, bad)
}
