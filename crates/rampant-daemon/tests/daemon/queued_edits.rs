//! Edits of queued prompts end to end: the prompt keeps its place, the
//! queue waits for the edit, and no way out of the queue loses its text.

use crate::support;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use rampant_client::{TopicHandle, new_action_id};
use rampant_model::{ActionId, ItemBody, SessionId, TurnState};
use rampant_protocol::{
    ActResult, Action, DraftRev, LiveSnapshot, QueuePlace, Rejection, SendMode, Topic,
};
use support::app::App;
use support::live::Live;
use support::wait_until;

use crate::commands::{assistant, replay, result, send, system_init, user_line};

const INIT: &str =
    r#"{"type":"control_request","request_id":"init","request":{"subtype":"initialize"}}"#;

/// Long enough for a prompt that shouldn't go to have gone.
const SETTLED: Duration = Duration::from_millis(800);

/// A session in its first turn, which ends once [`Queue::end_turn`] says
/// so, with prompts queued behind it. The agent then takes only the
/// prompts it expects, in their order.
struct Queue {
    live: Live,
    app: App,
    handle: TopicHandle,
    session: SessionId,
    ids: Vec<ActionId>,
    go: PathBuf,
    _dir: tempfile::TempDir,
}

impl Queue {
    fn new(queued: &[&str], expected: &[&str], vars: &[(&'static str, &'static str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let u = |n: usize| format!("00000000-0000-4000-8000-{n:012}");
        let mut script = vec![
            format!(">>> {INIT}"),
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#.into(),
            format!(">>> {}", user_line(&u(1), "first")),
            system_init(),
            replay(&u(1), "first"),
            format!("### await {}", go.display()),
            assistant("msg_1", "done"),
            result(),
        ];
        for (n, text) in expected.iter().enumerate() {
            script.extend([
                format!(">>> {}", user_line(&u(n + 2), text)),
                replay(&u(n + 2), text),
                assistant(&format!("msg_{}", n + 2), "done"),
                result(),
            ]);
        }
        script.push("### eof".into());
        let live = Live::with_vars(&[&script.join("\n")], vars);
        let (session_id, _) = live.new_session();
        let session: SessionId = session_id.parse().unwrap();
        live.sent(&session_id, INIT);
        let mut app = App::new(&live);
        let handle = app.subscribe(Topic::Live { session });
        ok(app.act(send(session, "first", SendMode::Queue)));
        wait_until("the first turn", || {
            matches!(live.live_state(&session_id).turn, TurnState::Running { .. })
        });
        let mut this = Self {
            live,
            app,
            handle,
            session,
            ids: Vec::new(),
            go,
            _dir: dir,
        };
        for text in queued {
            let id = new_action_id();
            ok(this.app.act_as(id, send(session, text, SendMode::Queue)));
            this.ids.push(id);
        }
        this
    }

    fn live(&self) -> LiveSnapshot {
        self.app.live(self.handle).unwrap()
    }

    fn queued(&self) -> Vec<String> {
        self.live().queued.into_iter().map(|q| q.text).collect()
    }

    fn stash(&self) -> Vec<String> {
        self.live().stash.into_iter().map(|s| s.text).collect()
    }

    /// Opens the edit of queued prompt `n`.
    fn edit(&mut self, n: usize) -> ActionId {
        let (session, prompt) = (self.session, self.ids[n]);
        let id = new_action_id();
        ok(self.app.act_as(id, Action::EditQueued { session, prompt }));
        let edit = self.live().edit.unwrap();
        assert_eq!((edit.id, edit.prompt, edit.holds), (id, prompt, true));
        id
    }

    fn set(&mut self, edit: ActionId, text: &str, base: u64) -> ActResult {
        self.app.act(Action::SetQueuedEdit {
            session: self.session,
            edit,
            text: text.into(),
            attachments: Vec::new(),
            base_rev: DraftRev(base),
        })
    }

    fn save(&mut self, edit: ActionId, text: &str, base: u64) -> ActResult {
        self.app.act(Action::SaveQueuedEdit {
            session: self.session,
            edit,
            text: text.into(),
            attachments: Vec::new(),
            base_rev: DraftRev(base),
        })
    }

    fn end_turn(&self) {
        fs::write(&self.go, "").unwrap();
    }

    fn sent(&self) -> Vec<String> {
        (self.live.timeline(&self.session.to_string()).into_iter())
            .filter_map(|(_, item)| match item.body {
                ItemBody::UserMessage { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// Waits until the agent took exactly `sent` and is idle again.
    fn wait_sent(&mut self, sent: &[&str]) {
        let session = self.session.to_string();
        wait_until(&format!("{sent:?} to go"), || {
            let state = self.live.live_state(&session);
            state.turn == TurnState::Idle {}
                && state.last_turn.is_some_and(|t| t.n as usize == sent.len())
        });
        assert_eq!(self.sent(), sent);
        // The client hears of it.
        let handle = self.handle;
        self.app.wait("the queue as rampantd has it", |app| {
            app.live(handle).is_some_and(|l| {
                l.state
                    .last_turn
                    .is_some_and(|t| t.n as usize == sent.len())
                    && l.state.turn == TurnState::Idle {}
                    && l.outbox.is_empty()
            })
        });
    }

    /// The agent was sent `sent` and nothing more follows for a while.
    fn stays_at(&mut self, sent: &[&str]) {
        self.wait_sent(sent);
        self.app.holds_within(SETTLED, |_| false);
        assert_eq!(self.sent(), sent);
    }
}

#[track_caller]
fn ok(result: ActResult) {
    assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
}

fn rejected(reason: Rejection) -> ActResult {
    ActResult::Rejected { reason }
}

/// An edit left without a change lets the queue go on with the prompt as
/// it was, never half an edit, whose text goes to the stash. What is typed
/// after that goes there too.
#[test]
fn an_abandoned_edit_lets_the_queue_go_on_and_keeps_its_text() {
    let mut q = Queue::new(
        &["one", "two"],
        &["one", "two"],
        &[("RAMPANT_TEST_EDIT_HOLD_MS", "1500")],
    );
    let edit = q.edit(0);
    ok(q.set(edit, "half an ed", 1));
    q.app.wait("the edit to let go", |app| {
        app.live(q.handle)
            .is_some_and(|l| l.edit.is_some_and(|e| !e.holds))
    });
    // Still open while its prompt is queued; a change holds it again.
    ok(q.set(edit, "half an edit", 2));
    assert!(q.live().edit.unwrap().holds);
    q.end_turn();
    q.wait_sent(&["first", "one", "two"]);
    assert_eq!(q.live().edit, None);
    assert_eq!(q.stash(), ["half an edit"]);
    // Too late to save; the text typed since takes the stashed one's place.
    assert_eq!(
        q.save(edit, "half an edit more", 3),
        rejected(Rejection::NotFound {})
    );
    ok(q.set(edit, "half an edit more", 3));
    assert_eq!(q.stash(), ["half an edit more"]);
}

/// An edit, what it holds and how long it holds its prompt survive
/// rampantd's crash.
#[test]
fn an_edit_survives_a_crash_of_rampantd() {
    let mut q = Queue::new(&["one"], &["one, edited"], &[]);
    let session = q.session;
    ok(q.app.act(Action::SetDraft {
        session,
        text: "my own draft".into(),
        attachments: Vec::new(),
        base_rev: DraftRev(0),
    }));
    let edit = q.edit(0);
    ok(q.set(edit, "one, edit", 1));
    q.live.kill9();
    q.end_turn();
    q.live.start();
    q.stays_at(&["first"]);
    let mut app = App::with_kind(&q.live, rampant_protocol::ClientKind::Ctl);
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the session", |app| app.live(handle).is_some());
    let live = app.live(handle).unwrap();
    let open = live.edit.unwrap();
    assert_eq!((open.id, open.holds), (edit, true));
    assert_eq!(open.draft.text, "one, edit");
    assert_eq!(live.draft.text, "my own draft");
    ok(app.act(Action::SaveQueuedEdit {
        session,
        edit,
        text: "one, edited".into(),
        attachments: Vec::new(),
        base_rev: open.draft.rev,
    }));
    q.wait_sent(&["first", "one, edited"]);
}

/// Moved, the edited prompt holds the queue from its new place. Sent now
/// or removed, it goes as it was, and the edit's text to the stash.
#[test]
fn an_edited_prompt_is_moved_sent_now_and_removed() {
    let mut q = Queue::new(&["one", "two", "three"], &["two", "one", "three"], &[]);
    let session = q.session;
    let (one, two) = (q.ids[0], q.ids[1]);
    let edit = q.edit(0);
    ok(q.set(edit, "one more", 1));
    ok(q.app.act(Action::MoveQueued {
        session,
        prompt: one,
        to: QueuePlace::After(two),
    }));
    assert_eq!(q.queued(), ["two", "one", "three"]);
    q.end_turn();
    q.stays_at(&["first", "two"]);
    ok(q.app.act(Action::SendQueuedNow {
        session,
        prompt: one,
    }));
    q.wait_sent(&["first", "two", "one", "three"]);
    assert_eq!(q.live().edit, None);
    assert_eq!(q.stash(), ["one more"]);

    let mut q = Queue::new(&["one", "two"], &["two"], &[]);
    let edit = q.edit(0);
    ok(q.set(edit, "one more", 1));
    let (session, prompt) = (q.session, q.ids[0]);
    ok(q.app.act(Action::RemoveQueued { session, prompt }));
    assert_eq!(q.live().edit, None);
    assert_eq!(q.stash(), ["one more"]);
    q.end_turn();
    q.wait_sent(&["first", "two"]);
}
