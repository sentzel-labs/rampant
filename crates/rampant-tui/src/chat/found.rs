//! Opening the chat at a message a search of past sessions found, with
//! find open on what matched there, as the desktop app's chat does.
//!
//! rampantd says which item of the transcript shows the message
//! ([`FetchReq::FindMessage`]); older pages load until it is among the
//! rows; then the transcript has the keyboard and find opens on the first
//! matched phrase from that row on. A message the transcript doesn't have,
//! as after a rewind, leaves the chat as it opens otherwise.

use rampant_model::{ItemId, ScopeId};
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq, TimelinePos};
use rampant_view::chat::model::RowKey;
use rampant_view::intent::FoundMessage;

use super::timeline::Timeline;
use super::{ChatView, Data, Part};
use crate::app::Effect;
use crate::status::Tone;
use crate::views::{Ctx, Out};

/// A message on its way into view.
pub struct Seek {
    /// What find opens on there, if anything.
    query: String,
    stage: Stage,
}

enum Stage {
    /// The question waits for its ID.
    Waiting,
    /// rampantd looks for its item.
    Asking(FetchId),
    /// The item is on its way.
    Loading { item: ItemId, pos: TimelinePos },
}

impl ChatView {
    /// Goes to `found`, once rampantd says where it is.
    pub(super) fn start_seek(&mut self, found: FoundMessage, out: &mut Out) {
        out.fetch(FetchReq::FindMessage {
            session: self.session,
            harness: found.harness,
            native_id: found.native_id.clone(),
            message: found.message,
            find: found.find.clone(),
        });
        self.seek = Some(Seek {
            query: found.find.first().cloned().unwrap_or_default(),
            stage: Stage::Waiting,
        });
    }

    /// Goes to `item` at `pos`, a prompt the list picked, loading pages
    /// until it is there.
    pub(super) fn seek_item(&mut self, ctx: &Ctx, item: ItemId, pos: TimelinePos, out: &mut Out) {
        self.seek = Some(Seek {
            query: String::new(),
            stage: Stage::Loading { item, pos },
        });
        self.seek_on(ctx, out);
    }

    pub(super) fn seek_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let (
            Some(Seek {
                stage: stage @ Stage::Waiting,
                ..
            }),
            FetchReq::FindMessage { .. },
        ) = (&mut self.seek, req)
        {
            *stage = Stage::Asking(id);
        }
    }

    pub(super) fn seek_fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        let Some(seek) = &mut self.seek else {
            return;
        };
        if !matches!(seek.stage, Stage::Asking(asked) if asked == id) {
            return;
        }
        match body {
            Ok(FetchBody::FindMessage { item, pos }) => {
                seek.stage = Stage::Loading {
                    item: item.clone(),
                    pos: *pos,
                };
                self.seek_on(ctx, out);
            }
            Err(FetchError::Superseded {}) => {}
            _ => {
                self.seek = None;
                out.message(Tone::Plain, "That message isn't in this chat any more.");
            }
        }
    }

    /// Loads older pages until the item is among the rows, then shows it.
    pub(super) fn seek_on(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(Seek {
            query,
            stage: Stage::Loading { item, pos },
        }) = &self.seek
        else {
            return;
        };
        let (item, pos, query) = (item.clone(), *pos, query.clone());
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        let Some(view) = data.main else {
            return;
        };
        if view.get(&item).is_none() {
            if pos < view.low() && view.older.is_some() {
                out.effect(Effect::LoadOlder(Timeline::topic(self.session)));
            } else if pos.0 >= view.len {
                // Not published yet, as while a resumed session's
                // transcript is read in: it comes with a change.
            } else {
                drop(data);
                self.seek = None;
            }
            return;
        }
        self.timeline.project(&data, out);
        // The row that shows the item, or the last before it: a run folds
        // its items into its first's row.
        let at_or_before = |key: &RowKey| {
            let id = match key {
                RowKey::Item(ScopeId::Main {}, id)
                | RowKey::Part(ScopeId::Main {}, id, _)
                | RowKey::Run(ScopeId::Main {}, id) => id,
                _ => return false,
            };
            view.get(id).is_some_and(|row| row.pos <= pos)
        };
        let ix = (self.timeline.rows.iter()).rposition(|r| at_or_before(&r.key));
        let ix = ix.unwrap_or(0);
        if let Some(row) = self.timeline.rows.get(ix) {
            self.timeline.cursor = Some(row.key.clone());
        }
        self.timeline.reveal(&data, ctx.theme, ix, out);
        if query.is_empty() {
            // A prompt gone to shows at the top.
            self.timeline.scroll = super::timeline::Scroll::At {
                key: self.timeline.rows[ix].key.clone(),
                line: 0,
            };
            self.timeline.settle(&data, ctx.theme);
        } else {
            self.timeline.find_from(&data, ctx.theme, &query, ix, out);
        }
        drop(data);
        self.seek = None;
        self.part = Part::Timeline;
    }
}

#[cfg(test)]
mod tests {
    use rampant_model::{Harness, ItemId};
    use rampant_protocol::{FetchBody, FetchId, FetchReq, PageCursor, TimelinePos};
    use rampant_view::intent::FoundMessage;

    use super::super::Part;
    use super::super::tests::{World, live, prompt, reply};
    use crate::app::Effect;
    use crate::views::{Out, View};

    fn found() -> FoundMessage {
        FoundMessage {
            harness: Harness::Claude,
            native_id: "n1".into(),
            message: 5,
            find: vec!["flaky".into()],
        }
    }

    /// Asks where the message is and answers it is `item` at `pos`.
    fn seek(world: &mut World, item: &str, pos: u64) -> Out {
        let mut out = Out::default();
        let ctx = crate::views::Ctx {
            now: world.now,
            ..world.parts.ctx()
        };
        assert!(world.chat.seek(&ctx, found(), &mut out));
        let req = out.effects.iter().find_map(|e| match e {
            Effect::Fetch(req @ FetchReq::FindMessage { .. }) => Some(req.clone()),
            _ => None,
        });
        let req = req.expect("asked where it is");
        assert!(
            matches!(&req, FetchReq::FindMessage { message: 5, native_id, find, .. } if native_id == "n1" && find == &["flaky"]),
            "{req:?}"
        );
        world.chat.fetch_sent(FetchId(7), &req);
        let mut out = Out::default();
        let answer = Ok(FetchBody::FindMessage {
            item: ItemId::user(item),
            pos: TimelinePos(pos),
        });
        world.chat.fetched(&ctx, FetchId(7), &answer, &mut out);
        out
    }

    #[test]
    fn the_chat_opens_at_the_message_with_find_on_what_matched() {
        let rows = vec![
            prompt(1, "first"),
            reply(2, "the flaky test is fixed"),
            prompt(3, "and then"),
            reply(4, "done"),
        ];
        let mut world = World::new(live(), rows);
        world.screen(60, 20);
        seek(&mut world, "r2", 2);
        assert_eq!(world.chat.part, Part::Timeline);
        let find = world.chat.timeline.find.as_ref().expect("find opens");
        assert_eq!(find.query, "flaky");
        assert!(find.current().is_some());
    }

    #[test]
    fn older_pages_load_until_the_message_is_there() {
        let older = PageCursor {
            epoch: 1,
            before: TimelinePos(10),
        };
        let mut world = World::new(live(), Vec::new());
        world.serve_timeline(vec![prompt(10, "late"), reply(11, "later")], Some(older));
        let out = seek(&mut world, "r2", 2);
        assert!(
            out.effects
                .iter()
                .any(|e| matches!(e, Effect::LoadOlder(_))),
            "{:?}",
            out.effects
        );
        assert!(world.chat.timeline.find.is_none());
    }
}
