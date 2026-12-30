//! What a notice offers, as the desktop's buttons on it: Try again on the
//! error that ended the latest turn (`r` on its row), Undo on the latest
//! rewind (`u`). Both are worked out from the transcript and `Live`. And
//! where a status item's card stands, as the bar lists the item and as
//! its removal from the card went.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use rampant_client::TimelineView;
use rampant_model::{Attachment, ItemBody, ItemId, Notice, SessionId, TurnOutcome, TurnState};
use rampant_protocol::{
    ActResult, FetchBody, FetchError, FetchId, FetchReq, FindingId, LiveSnapshot, StatusItemRow,
    WatchFinding,
};
use rampant_view::chat::findings;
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

/// The finding cards opened to show every item, with the full copies
/// fetched of those whose snapshot holds only the first few.
#[derive(Default)]
pub struct Expanded {
    open: HashSet<FindingId>,
    full: HashMap<FindingId, WatchFinding>,
    /// Full copies on their way, with their fetch's ID once known.
    asked: HashMap<FindingId, Option<FetchId>>,
}

impl Expanded {
    /// Opens `card` to show all it found; the fetch of its full copy, if
    /// it holds fewer items than it found and none is had or on its way.
    pub fn expand(&mut self, session: SessionId, card: &WatchFinding) -> Option<FetchReq> {
        let id = card.id;
        self.open.insert(id);
        let short = card.items.len() < findings::found(card);
        if !short || self.full.contains_key(&id) || self.asked.contains_key(&id) {
            return None;
        }
        self.asked.insert(id, None);
        // The newest card older than the one after it is the card itself.
        Some(FetchReq::WatchFindings {
            session,
            watch: Some(card.watch.clone()),
            before: Some(FindingId(id.0 + 1)),
            limit: 1,
        })
    }

    pub fn fetch_sent(&mut self, fetch: FetchId, req: &FetchReq) {
        if let FetchReq::WatchFindings {
            before: Some(before),
            limit: 1,
            ..
        } = req
            && let Some(slot @ None) = self.asked.get_mut(&FindingId(before.0.wrapping_sub(1)))
        {
            *slot = Some(fetch);
        }
    }

    /// A fetch came back; whether it was a full copy's.
    pub fn fetched(&mut self, fetch: FetchId, body: &Result<FetchBody, FetchError>) -> bool {
        let Some(id) = (self.asked.iter())
            .find(|(_, f)| **f == Some(fetch))
            .map(|(id, _)| *id)
        else {
            return false;
        };
        self.asked.remove(&id);
        if let Ok(FetchBody::WatchFindings { findings, .. }) = body
            && let Some(card) = findings.iter().find(|c| c.id == id)
        {
            self.full.insert(id, card.clone());
        }
        true
    }

    /// The copy of `card` to show, and whether it shows every item it holds.
    pub fn card<'a>(&'a self, card: &'a WatchFinding) -> (&'a WatchFinding, bool) {
        let open = self.open.contains(&card.id);
        match self.full.get(&card.id).filter(|_| open) {
            Some(full) => (full, true),
            None => (card, open),
        }
    }
}
