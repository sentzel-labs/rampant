//! The chat model's projections applied to a GPUI list: a row that stays
//! keeps its place and offset as pages and streamed text arrive.

use gpui::{ListAlignment, ListOffset, ListState, px};
use rampant_client::{Event, Store, TimelineView, TopicHandle, View};
use rampant_model::{Item, ItemBody, ItemId, ItemStatus, ScopeId, ToolKind};
use rampant_protocol::{
    ItemRev, Op, PageCursor, Row as WireRow, ServerMsg, SubId, TimelinePos, TimelineRow, Topic,
    TopicSnapshot,
};

use super::model::{ChatModel, Gap, Patch, Row, RowKey, Splice, Tail, diff};

const H: TopicHandle = TopicHandle(1);

fn session() -> rampant_model::SessionId {
    "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap()
}

fn item(pos: u64, body: ItemBody) -> TimelineRow {
    TimelineRow {
        pos: TimelinePos(pos),
        rev: ItemRev { epoch: 1, n: 1 },
        item: Item {
            id: ItemId::user(&format!("i{pos}")),
            scope: ScopeId::Main {},
            parent: None,
            turn: None,
            status: ItemStatus::Complete,
            at_ms: 0,
            body,
        },
        text_total: None,
    }
}

fn text(pos: u64) -> TimelineRow {
    item(
        pos,
        ItemBody::AssistantText {
            text: format!("text {pos}"),
            resume_at: None,
        },
    )
}

fn tool(pos: u64) -> TimelineRow {
    item(
        pos,
        ItemBody::ToolCall {
            tool: ToolKind::Bash,
            name: "Bash".into(),
            input: serde_json::json!({"command": "ls"}),
            result: None,
            ended_ms: None,
            live_tail: None,
        },
    )
}

/// A store tracking a main-scope timeline, fed by `msgs` in turn.
struct Feed {
    store: Store,
    seq: u64,
}

impl Feed {
    fn new(rows: Vec<TimelineRow>, len: u64, older: Option<u64>) -> Self {
        let mut store = Store::new();
        store.track(
            H,
            Topic::Timeline {
                session: session(),
                scope: ScopeId::Main {},
                tail: 100,
            },
        );
        let mut feed = Self { store, seq: 0 };
        feed.store
            .apply(Event::Resubscribed {
                handle: H,
                sub: SubId(1),
            })
            .unwrap();
        feed.send(ServerMsg::Snapshot {
            sub: SubId(1),
            seq: 0,
            body: TopicSnapshot::Timeline {
                rows,
                len,
                older: older.map(cursor),
            },
        });
        feed
    }

    fn send(&mut self, mut msg: ServerMsg) {
        match &mut msg {
            ServerMsg::Snapshot { seq, .. }
            | ServerMsg::Delta { seq, .. }
            | ServerMsg::PageAdded { seq, .. } => *seq = self.seq,
            _ => {}
        }
        self.seq += 1;
        self.store.apply(Event::Topic { handle: H, msg }).unwrap();
    }

    fn delta(&mut self, ops: Vec<Op>) {
        self.send(ServerMsg::Delta {
            sub: SubId(1),
            seq: 0,
            ops,
        });
    }

    fn page(&mut self, rows: Vec<TimelineRow>, older: Option<u64>) {
        self.send(ServerMsg::PageAdded {
            sub: SubId(1),
            seq: 0,
            rows,
            older: older.map(cursor),
        });
    }

    fn view(&self) -> &TimelineView {
        match &self.store.get(H).unwrap().view {
            View::Timeline(v) => v,
            v => panic!("{v:?}"),
        }
    }

    fn project(&self, model: &mut ChatModel) -> Vec<Row> {
        self.project_with(model, &Tail::default())
    }

    fn project_with(&self, model: &mut ChatModel, tail: &Tail) -> Vec<Row> {
        let view = self.view();
        model.project(Some(view), tail)
    }
}

fn cursor(before: u64) -> PageCursor {
    PageCursor {
        epoch: 1,
        before: TimelinePos(before),
    }
}

fn upsert(row: TimelineRow) -> Op {
    Op::Upsert(Box::new(WireRow::Item(row)))
}

fn keys(rows: &[Row]) -> Vec<RowKey> {
    rows.iter().map(|r| r.key.clone()).collect()
}

/// Applies `patch` to `old`'s keys the way the list applies it, filling
/// spliced-in slots from `new`.
fn replay(old: &[Row], new: &[Row], patch: &Patch) -> Vec<Option<RowKey>> {
    let mut keys: Vec<Option<RowKey>> = old.iter().map(|r| Some(r.key.clone())).collect();
    for s in &patch.splices {
        keys.splice(s.old.clone(), std::iter::repeat_n(None, s.count));
    }
    assert_eq!(keys.len(), new.len());
    for (slot, row) in keys.iter_mut().zip(new) {
        match slot {
            Some(k) => assert_eq!(k, &row.key, "a kept row moved"),
            None => *slot = Some(row.key.clone()),
        }
    }
    keys
}

fn list_with(rows: &[Row]) -> ListState {
    ListState::new(rows.len(), ListAlignment::Bottom, px(600.))
}

fn apply(list: &ListState, patch: &Patch) {
    for s in &patch.splices {
        list.splice(s.old.clone(), s.count);
    }
    for r in &patch.remeasure {
        list.remeasure_items(r.clone());
    }
}

#[test]
fn a_page_and_a_stream_in_one_batch_keep_the_top_row() {
    let mut model = ChatModel::default();
    let rows: Vec<_> = (10..20).map(text).collect();
    let mut streaming = text(20);
    streaming.item.status = ItemStatus::Streaming;
    let mut all = rows.clone();
    all.push(streaming.clone());
    let mut feed = Feed::new(all, 30, Some(10));
    let old = feed.project(&mut model);
    assert_eq!(old[0].key, RowKey::Older(ScopeId::Main {}));

    // The reader is 17 px into the item at position 13.
    let list = list_with(&old);
    let top = old
        .iter()
        .position(|r| r.key == RowKey::Item(ScopeId::Main {}, ItemId::user("i13")))
        .unwrap();
    list.scroll_to(ListOffset {
        item_ix: top,
        offset_in_item: px(17.),
    });

    // One batch: a page arrives, the streaming item grows, a new item.
    feed.page((2..10).map(text).collect(), Some(2));
    feed.delta(vec![
        Op::Append {
            id: streaming.item.id.clone(),
            rev: ItemRev { epoch: 1, n: 2 },
            base_len: "text 20".len() as u32,
            text: " more".into(),
        },
        upsert(text(21)),
        Op::Len { len: 31 },
    ]);
    let new = feed.project(&mut model);
    let patch = diff(&old, &new);
    replay(&old, &new, &patch);
    // No splice touches the top row.
    for s in &patch.splices {
        assert!(!s.old.contains(&top), "{s:?}");
    }
    apply(&list, &patch);
    assert_eq!(list.item_count(), new.len());
    let after = list.logical_scroll_top();
    assert_eq!(new[after.item_ix].key, old[top].key);
    assert_eq!(after.offset_in_item, px(17.));
    // The streaming row is remeasured, not replaced.
    let streaming_ix = new
        .iter()
        .position(|r| r.key == RowKey::Item(ScopeId::Main {}, streaming.item.id.clone()))
        .unwrap();
    assert!(patch.remeasure.iter().any(|r| r.contains(&streaming_ix)));
}

#[test]
fn a_page_never_extends_a_shown_run() {
    let mut model = ChatModel::default();
    let mut feed = Feed::new(vec![tool(5), tool(6)], 7, Some(5));
    let old = feed.project(&mut model);
    let run = RowKey::Run(ScopeId::Main {}, ItemId::user("i5"));
    assert_eq!(old[1].key, run);
    let list = list_with(&old);
    list.scroll_to(ListOffset {
        item_ix: 1,
        offset_in_item: px(4.),
    });

    // The page ends in a tool call of the same turn: a run of its own.
    feed.page(vec![text(2), tool(3), tool(4)], Some(2));
    let new = feed.project(&mut model);
    assert_eq!(
        keys(&new),
        vec![
            RowKey::Older(ScopeId::Main {}),
            RowKey::Item(ScopeId::Main {}, ItemId::user("i2")),
            RowKey::Run(ScopeId::Main {}, ItemId::user("i3")),
            run.clone(),
        ]
    );
    let patch = diff(&old, &new);
    // The shown run only moves closer to the run above it.
    assert_eq!(
        patch.splices,
        vec![Splice {
            old: 1..1,
            count: 2
        }]
    );
    assert_eq!(new[3].gap, Gap::Tight);
    apply(&list, &patch);
    assert_eq!(
        list.logical_scroll_top(),
        ListOffset {
            item_ix: 3,
            offset_in_item: px(4.)
        }
    );
}
