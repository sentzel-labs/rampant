//! The "New" mark: where what came since the reader last saw a chat
//! begins, as the desktop's chat marks it on return.
//!
//! As a chat goes out of view it notes its transcript's end, a
//! [`Departure`]. Back in view, the first row past that end that the agent
//! wrote is the first new one ([`first_new`]); a reply that grew meanwhile
//! is marked at the part that changed. A chat opened for the first time
//! with an unread turn marks that turn's first row the agent wrote.

use std::collections::BTreeMap;

use rampant_model::{ItemBody, ItemId, ScopeId, TurnId};
use rampant_protocol::{TimelinePos, TimelineRow};

use super::markdown::Parsed;
use super::model::{Row, RowKey};

/// The main transcript's end as the reader left it: empty, or its last
/// row, and of a reply its length then, its last part and that part's
/// content version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Departure {
    Empty,
    Tail {
        pos: TimelinePos,
        id: ItemId,
        reply: Option<(u64, usize, Option<u64>)>,
    },
}

/// The first new row: an item, and of a reply the part it starts at.
pub type Boundary = (ItemId, usize);

fn reply_len(row: &TimelineRow) -> Option<u64> {
    match &row.item.body {
        ItemBody::AssistantText { text, .. } => Some(row.text_total.unwrap_or(text.len() as u64)),
        _ => None,
    }
}

/// Where the transcript `rows` ends, `parsed` saying how a reply is cut
/// into parts.
pub fn departure(
    rows: &BTreeMap<TimelinePos, TimelineRow>,
    parsed: impl Fn(&ItemId) -> Option<Parsed>,
) -> Departure {
    match rows.last_key_value() {
        None => Departure::Empty,
        Some((&pos, row)) => {
            let id = row.item.id.clone();
            let reply = reply_len(row).map(|len| {
                let parsed = parsed(&id).unwrap_or_default();
                let part = parsed.parts.len().saturating_sub(1);
                (len, part, parsed.content_version(part))
            });
            Departure::Tail { pos, id, reply }
        }
    }
}

/// The first row of `rows` new since `departure`, or with none, of the
/// unread turn `unread`.
pub fn first_new(
    rows: &BTreeMap<TimelinePos, TimelineRow>,
    departure: Option<&Departure>,
    unread: Option<TurnId>,
    parsed: impl Fn(&ItemId) -> Option<Parsed>,
) -> Option<Boundary> {
    let get = |id: &ItemId| rows.values().find(|r| r.item.id == *id);
    let (after, turn) = match departure {
        Some(Departure::Empty) => (None, None),
        Some(Departure::Tail { pos, id, reply }) => {
            if let Some((len, part, version)) = reply
                && let Some(row) = get(id)
                && reply_len(row).is_some_and(|now| now > *len)
            {
                // A continuation belongs above its changed paragraph; if
                // that paragraph settled intact, at the next.
                let next = parsed(id)
                    .is_some_and(|p| version.is_some() && p.content_version(*part) == *version);
                return Some((id.clone(), part + usize::from(next)));
            }
            (Some(get(id).map_or(*pos, |r| r.pos)), None)
        }
        None => (None, Some(unread?)),
    };
    rows.values()
        .find(|r| {
            after.is_none_or(|pos| r.pos > pos)
                && turn.is_none_or(|t| r.item.turn == Some(t))
                && !matches!(
                    r.item.body,
                    ItemBody::UserMessage { .. } | ItemBody::SkillInstructions { .. }
                )
        })
        .map(|r| (r.item.id.clone(), 0))
}

/// The row of the projected `rows` that shows `boundary`: the item's, a
/// run's it is folded into, or its reply's part.
pub fn row_of(rows: &[Row], boundary: &Boundary) -> Option<usize> {
    let (id, part) = boundary;
    let start = rows.iter().position(|row| match &row.key {
        RowKey::Item(ScopeId::Main {}, item) => item == id,
        RowKey::Run(ScopeId::Main {}, _) | RowKey::Live(ScopeId::Main {}, _) => {
            row.members.contains(id)
        }
        _ => false,
    })?;
    let parts = rows[start + 1..]
        .iter()
        .take(*part)
        .take_while(|r| matches!(&r.key, RowKey::Part(_, item, _) if item == id))
        .count();
    Some(start + parts)
}

#[cfg(test)]
mod tests {
    use rampant_model::{Item, ItemStatus, RunSeq};
    use rampant_protocol::ItemRev;

    use super::*;

    fn turn(n: u32) -> TurnId {
        TurnId { run: RunSeq(1), n }
    }

    fn row(pos: u64, body: ItemBody, t: u32) -> TimelineRow {
        TimelineRow {
            pos: TimelinePos(pos),
            rev: ItemRev { epoch: 1, n: 1 },
            item: Item {
                id: ItemId::user(&format!("i{pos}")),
                scope: ScopeId::Main {},
                parent: None,
                turn: Some(turn(t)),
                status: ItemStatus::Complete,
                at_ms: 0,
                body,
            },
            text_total: None,
        }
    }

    fn prompt(pos: u64, t: u32) -> TimelineRow {
        let body = ItemBody::UserMessage {
            text: "do it".into(),
            action: None,
            attachments: Vec::new(),
            source: None,
            steers: None,
        };
        row(pos, body, t)
    }

    fn reply(pos: u64, text: &str, t: u32) -> TimelineRow {
        let body = ItemBody::AssistantText {
            text: text.into(),
            resume_at: None,
        };
        row(pos, body, t)
    }

    fn rows(rows: Vec<TimelineRow>) -> BTreeMap<TimelinePos, TimelineRow> {
        rows.into_iter().map(|r| (r.pos, r)).collect()
    }

    #[test]
    fn the_first_row_the_agent_wrote_past_the_end_left_is_new() {
        let before = rows(vec![prompt(1, 1), reply(2, "a", 1)]);
        let left = departure(&before, |_| None);
        assert_eq!(first_new(&before, Some(&left), None, |_| None), None);
        let after = rows(vec![
            prompt(1, 1),
            reply(2, "a", 1),
            prompt(3, 2),
            reply(4, "b", 2),
        ]);
        let new = first_new(&after, Some(&left), None, |_| None);
        assert_eq!(new, Some((ItemId::user("i4"), 0)));
    }

    #[test]
    fn an_unread_turn_marks_its_first_reply_and_a_grown_reply_its_part() {
        let all = rows(vec![
            prompt(1, 1),
            reply(2, "a", 1),
            prompt(3, 2),
            reply(4, "b", 2),
        ]);
        let new = first_new(&all, None, Some(turn(2)), |_| None);
        assert_eq!(new, Some((ItemId::user("i4"), 0)));
        assert_eq!(first_new(&all, None, None, |_| None), None);
        let short = rows(vec![prompt(1, 1), reply(2, "one", 1)]);
        let left = departure(&short, |_| None);
        let long = rows(vec![prompt(1, 1), reply(2, "one\n\ntwo", 1)]);
        let new = first_new(&long, Some(&left), None, |_| None);
        assert_eq!(new, Some((ItemId::user("i2"), 0)));
    }
}
