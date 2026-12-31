//! Actions end to end: a real rampantd and fake-claude runs, driven by a
//! `rampant-client` as the app drives them.

use crate::support;

use std::fs;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rampant_client::View;
use rampant_daemon::outbox;
use rampant_fake::claude;
use rampant_model::{
    Item, ItemBody, PromptSource, RampantSource, RequestId, Resolution, RunSeq, SessionId,
    TurnState,
};
use rampant_protocol::{
    ActResult, Action, Created, Draft, DraftRev, FetchBody, FetchReq, HistoryHit, Rejection,
    SendMode, Topic,
};
use rampant_run::session_dir::{self, IN_LOG, InRecord};
use rampant_shim_protocol as shim;
use rusqlite::OptionalExtension as _;
use support::app::App;
use support::live::{HISTORY_TICK, Live, link_script, now_ns};
use support::wait_until;

const INIT: &str =
    r#"{"type":"control_request","request_id":"init","request":{"subtype":"initialize"}}"#;
pub(crate) const SID: &str = "3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915";

fn new_session(live: &Live, app: &mut App) -> SessionId {
    let cwd = project(live);
    match app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    }) {
        ActResult::Done {
            created: Some(Created::Session { session }),
            ..
        } => session,
        other => panic!("{other:?}\n{}", live.log()),
    }
}

fn project(live: &Live) -> PathBuf {
    let cwd = live.env.home.path().join(format!("proj-{}", now_ns()));
    fs::create_dir(&cwd).unwrap();
    cwd
}

pub(crate) fn send(session: SessionId, text: &str, mode: SendMode) -> Action {
    Action::Send {
        attachments: Vec::new(),
        session,
        text: text.into(),
        mode,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    }
}

fn done(draft_rev: Option<u64>) -> ActResult {
    ActResult::Done {
        created: None,
        draft_rev: draft_rev.map(DraftRev),
    }
}

fn rejected(reason: Rejection) -> ActResult {
    ActResult::Rejected { reason }
}

/// The writes accepted into the run's `in.log`, but for the context
/// probes rampantd sends between turns.
fn accepted(live: &Live, session: &str, run: &str) -> Vec<(u128, Vec<u8>)> {
    accepted_all(live, session, run)
        .into_iter()
        .filter(|(_, payload)| !is_probe(payload) && !asks_commands(payload))
        .collect()
}

fn accepted_all(live: &Live, session: &str, run: &str) -> Vec<(u128, Vec<u8>)> {
    let log = session_dir::scan_log::<InRecord>(&live.dir(session, run).join(IN_LOG)).unwrap();
    log.records
        .into_iter()
        .filter_map(|r| match r {
            InRecord::Accepted {
                req_id, payload, ..
            } => Some((req_id, payload)),
            _ => None,
        })
        .collect()
}

fn is_probe(payload: &[u8]) -> bool {
    String::from_utf8_lossy(payload).contains("get_context_usage")
}

/// Whether `payload` is rampantd's own `initialize`, asking a run for its
/// commands.
fn asks_commands(payload: &[u8]) -> bool {
    let text = String::from_utf8_lossy(payload);
    text.contains(r#""subtype":"initialize""#) && text.contains(r#""request_id":"rampant-"#)
}

fn user_texts(items: &[(u64, Item)]) -> Vec<String> {
    items
        .iter()
        .filter_map(|(_, item)| match &item.body {
            ItemBody::UserMessage { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn typed_rampant_commands_send_their_guide_and_keep_the_typed_prompt() {
    let live = Live::new(&["### respond"; 5]);
    let mut app = App::new(&live);
    for (typed, guide) in [
        ("/merge -k", rampant_core::skill::MERGE),
        ("/rebase origin/main", rampant_core::skill::REBASE),
        ("/pr --draft", rampant_core::skill::PR),
        ("/worktree add a footer", rampant_core::skill::WORKTREE),
        (
            "/coordinator fix the crash",
            rampant_core::skill::COORDINATOR_ROLE,
        ),
    ] {
        let session = new_session(&live, &mut app);
        let id = session.to_string();
        assert_eq!(app.act(send(session, typed, SendMode::Queue)), done(None));
        wait_until("the typed command in the transcript", || {
            user_texts(&live.timeline(&id)) == [typed]
        });
        let writes = accepted(&live, &id, "1");
        let message = writes
            .iter()
            .find_map(|(_, bytes)| {
                let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
                value["message"]["content"].as_str().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(message, format!("{guide}\nUser invocation: {typed}"));
    }
}

/// A draft is stashed, swapped with the composer's on restore, deleted,
/// and kept across a restart of rampantd.
#[test]
fn drafts_are_stashed_restored_and_dropped() {
    let mut live = Live::new(&[]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the snapshot", |app| app.live(handle).is_some());
    let stash = |app: &App| -> Vec<String> {
        app.live(handle)
            .unwrap()
            .stash
            .into_iter()
            .map(|d| d.text)
            .collect()
    };
    let draft = |app: &App| app.live(handle).unwrap().draft;
    let stash_draft = |text: &str, consumes: Option<u64>| Action::StashDraft {
        session,
        text: text.into(),
        attachments: Vec::new(),
        consumes_draft_rev: consumes.map(DraftRev),
    };
    let set = |text: &str, base: u64| Action::SetDraft {
        attachments: Vec::new(),
        session,
        text: text.into(),
        base_rev: DraftRev(base),
    };

    // Stashing what the composer holds clears the draft it was typed over.
    assert_eq!(app.act(set("long prompt", 0)), done(Some(1)));
    let first = rampant_client::new_action_id();
    assert_eq!(
        app.act_as(first, stash_draft("long prompt, edited", Some(1))),
        done(Some(2))
    );
    assert_eq!(stash(&app), ["long prompt, edited"]);
    assert_eq!(draft(&app).text, "");
    // A stale revision keeps the draft and stashes nothing; a blank draft
    // has nothing to stash.
    assert!(matches!(
        app.act(stash_draft("other", Some(1))),
        ActResult::Rejected {
            reason: Rejection::DraftConflict { .. }
        }
    ));
    assert_eq!(
        app.act(stash_draft(" \n", None)),
        rejected(Rejection::NotFound {})
    );
    assert_eq!(stash(&app), ["long prompt, edited"]);

    // Restoring swaps it with the draft, which goes onto the stash under
    // the restore's ID.
    assert_eq!(app.act(set("quick one", 2)), done(Some(3)));
    let restore = rampant_client::new_action_id();
    let action = Action::RestoreStashed {
        session,
        stash: first,
        base_rev: DraftRev(3),
    };
    assert_eq!(app.act_as(restore, action.clone()), done(Some(4)));
    assert_eq!(draft(&app).text, "long prompt, edited");
    assert_eq!(stash(&app), ["quick one"]);
    assert_eq!(app.live(handle).unwrap().stash[0].id, restore);
    // A retry gets its receipt; the entry is gone for another.
    assert_eq!(app.act_as(restore, action.clone()), done(Some(4)));
    assert_eq!(
        app.act(Action::RestoreStashed {
            session,
            stash: first,
            base_rev: DraftRev(4),
        }),
        rejected(Rejection::NotFound {})
    );
    // A stale revision leaves both the stash and the draft.
    assert!(matches!(
        app.act(Action::RestoreStashed {
            session,
            stash: restore,
            base_rev: DraftRev(3),
        }),
        ActResult::Rejected {
            reason: Rejection::DraftConflict { .. }
        }
    ));
    assert_eq!(stash(&app), ["quick one"]);

    // Stashed drafts stay through a restart, newest first.
    assert_eq!(app.act(stash_draft("another", None)), done(None));
    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the snapshot", |app| app.live(handle).is_some());
    let texts: Vec<String> = app
        .live(handle)
        .unwrap()
        .stash
        .into_iter()
        .map(|d| d.text)
        .collect();
    assert_eq!(texts, ["another", "quick one"]);

    let drop_stashed = Action::DropStashed {
        session,
        stash: restore,
    };
    assert_eq!(app.act(drop_stashed.clone()), done(None));
    assert_eq!(app.act(drop_stashed), rejected(Rejection::NotFound {}));
    let texts: Vec<String> = app
        .live(handle)
        .unwrap()
        .stash
        .into_iter()
        .map(|d| d.text)
        .collect();
    assert_eq!(texts, ["another"]);
}

#[test]
fn receipts_drafts_and_marks() {
    let live = Live::new(&[]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let handle = app.subscribe(Topic::Live { session });
    let index = app.subscribe(Topic::Index {});
    app.wait("the snapshots", |app| {
        app.live(handle).is_some() && app.summary(index, session).is_some()
    });
    assert_eq!(app.live(handle).unwrap().draft.rev, DraftRev(0));

    // The draft is published, and previewed in the index, before the ack.
    let id = rampant_client::new_action_id();
    let set = |text: &str, base: u64| Action::SetDraft {
        attachments: Vec::new(),
        session,
        text: text.into(),
        base_rev: DraftRev(base),
    };
    assert_eq!(app.act_as(id, set("hello", 0)), done(Some(1)));
    let preview = app.summary(index, session).unwrap().draft_preview;
    assert_eq!(preview.as_deref(), Some("hello"));
    let snapshot = app.live(handle).unwrap();
    assert_eq!(
        snapshot.draft,
        Draft {
            attachments: Vec::new(),
            rev: DraftRev(1),
            text: "hello".into()
        }
    );

    // A retry gets the stored result, another payload under its ID is
    // refused, and a stale revision conflicts.
    assert_eq!(app.act_as(id, set("hello", 0)), done(Some(1)));
    assert_eq!(
        app.act_as(id, set("bye", 0)),
        rejected(Rejection::PayloadMismatch {})
    );
    let conflict = rejected(Rejection::DraftConflict {
        current: Draft {
            attachments: Vec::new(),
            rev: DraftRev(1),
            text: "hello".into(),
        },
    });
    assert_eq!(app.act(set("other", 0)), conflict);
    let stale = Action::Send {
        attachments: Vec::new(),
        session,
        text: "hello".into(),
        mode: SendMode::Queue,
        consumes_draft_rev: Some(DraftRev(0)),
        from: None,
        no_report: false,
    };
    assert_eq!(app.act(stale), conflict);
    assert!(app.live(handle).unwrap().queued.is_empty());

    // Nothing to mark seen or answer in a session with no turns.
    let turn = rampant_model::TurnId {
        run: RunSeq(1),
        n: 1,
    };
    assert_eq!(
        app.act(Action::MarkSeen {
            session,
            turn: Some(turn)
        }),
        rejected(Rejection::NotFound {})
    );
    let request = RequestId {
        run: RunSeq(1),
        provider: "perm-1".into(),
    };
    assert_eq!(
        app.act(Action::Approve {
            session,
            request,
            mode: None,
            from: None,
            chat: None,
        }),
        rejected(Rejection::NotFound {})
    );
    assert_eq!(
        app.act(Action::Interrupt { session, turn }),
        rejected(Rejection::NotCurrentTurn {})
    );

    // Receipts survive a restart.
    drop(app);
    let mut live = live;
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    assert_eq!(app.act_as(id, set("hello", 0)), done(Some(1)));
    let unknown = SessionId("01JF0000000000000000000000".parse().unwrap());
    assert_eq!(
        app.act(set_draft(unknown)),
        rejected(Rejection::NotFound {})
    );
}

fn set_draft(session: SessionId) -> Action {
    Action::SetDraft {
        attachments: Vec::new(),
        session,
        text: "x".into(),
        base_rev: DraftRev(0),
    }
}

#[test]
fn secret_cleanup_precedes_reattaching_to_a_surviving_shim() {
    use rampant_protocol::secret::{Answer, Label, Reply, Request};
    let script = fs::read_to_string(claude::dir("approval-pending").join("script-0")).unwrap();
    let mut live = Live::new(&[&script]);
    let (sid, _) = live.new_session();
    let session = sid.parse().unwrap();
    live.sent(&sid, INIT);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let handle = app.subscribe(Topic::Live { session });
    assert_eq!(
        app.act(send(session, "list the files", SendMode::Queue)),
        done(None)
    );
    app.wait("approval", |a| {
        a.live(handle)
            .is_some_and(|l| !l.state.open_requests.is_empty())
    });
    let mut cli = App::with_kind(&live, rampant_protocol::ClientKind::Ctl);
    let ready = cli.subscribe(Topic::Live { session });
    cli.wait("connected caller", |c| c.live(ready).is_some());
    let req = cli.ask(FetchReq::Secret {
        session,
        request: Request::Start(Label {
            name: "TOKEN".into(),
            purpose: "Test".into(),
        }),
    });
    app.wait("secret beside approval", |a| {
        a.live(handle).is_some_and(|l| l.secret.is_some())
            && a.summary(index, session).is_some_and(|s| {
                matches!(
                    s.effective_attention.map(|e| e.reason),
                    Some(rampant_protocol::AttentionReason::Approval { .. })
                )
            })
    });
    let id = app.live(handle).unwrap().secret.unwrap().id;
    let submit = FetchReq::Secret {
        session,
        request: Request::Provide {
            id,
            answer: Answer::try_from("synthetic".to_owned()).unwrap(),
        },
    };
    assert_eq!(
        app.fetch(submit.clone()),
        Ok(FetchBody::Secret(Reply::Settled))
    );
    let Ok(FetchBody::Secret(Reply::Path(path))) = cli.answers(&[req]).remove(0) else {
        panic!("missing path")
    };
    drop(cli);
    drop(app);
    live.kill9();
    assert!(Path::new(&path).exists());
    live.start();
    assert!(!Path::new(&path).exists());
    assert_eq!(live.live_state(&sid).open_requests.len(), 1);
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Live { session });
    app.wait("reconnected", |a| a.live(handle).is_some());
    assert_eq!(app.fetch(submit), Ok(FetchBody::Secret(Reply::Failed)));
}

/// The approval-pending scenario, approved with rampantd killed while the
/// approval is decided and written: whatever point it died at, the answer
/// reaches the run once.
#[test]
fn an_approval_is_written_once_across_a_crash() {
    let script = fs::read_to_string(claude::dir("approval-pending").join("script-0")).unwrap();
    for delay_ms in [0, 2, 5, 20] {
        let mut live = Live::new(&[&script]);
        let (session_id, run) = live.new_session();
        let session: SessionId = session_id.parse().unwrap();
        live.sent(&session_id, INIT);
        let mut app = App::new(&live);
        assert_eq!(
            app.act(send(session, "list the files", SendMode::Queue)),
            done(None)
        );
        wait_until("the approval request", || {
            !live.live_state(&session_id).open_requests.is_empty()
        });
        let request = live.live_state(&session_id).open_requests[0].id.clone();
        assert_eq!(request.provider, "perm-1");

        let id = rampant_client::new_action_id();
        app.client.act_with_id(
            id,
            Action::Approve {
                session,
                request: request.clone(),
                mode: None,
                from: None,
                chat: None,
            },
        );
        std::thread::sleep(Duration::from_millis(delay_ms));
        live.kill9();
        drop(app);
        live.start();

        let mut app = App::new(&live);
        let approve = Action::Approve {
            session,
            request,
            mode: None,
            from: None,
            chat: None,
        };
        // Decided before the kill or after, the action is done once.
        assert_eq!(app.act_as(id, approve.clone()), done(None));
        assert_eq!(app.act_as(id, approve), done(None), "a retry");
        wait_until("the turn to end", || {
            let state = live.live_state(&session_id);
            state.last_turn.is_some() && state.turn == TurnState::Idle {}
        });
        let answers: Vec<_> = accepted(&live, &session_id, &run)
            .into_iter()
            .filter(|(_, payload)| payload.windows(6).any(|w| w == b"perm-1"))
            .collect();
        assert_eq!(answers.len(), 1, "delay {delay_ms}ms: {answers:?}");
    }
}

pub(crate) fn user_line(uuid: &str, text: &str) -> String {
    format!(
        r#"{{"type":"user","session_id":"","parent_tool_use_id":null,"uuid":"{uuid}","message":{{"role":"user","content":"{text}"}}}}"#
    )
}

pub(crate) fn replay(uuid: &str, text: &str) -> String {
    format!(
        r#"{{"type":"user","message":{{"role":"user","content":"{text}"}},"session_id":"{SID}","parent_tool_use_id":null,"uuid":"{uuid}","isReplay":true}}"#
    )
}

pub(crate) fn assistant(id: &str, text: &str) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"model":"m","id":"{id}","type":"message","role":"assistant","content":[{{"type":"text","text":"{text}"}}]}},"parent_tool_use_id":null,"session_id":"{SID}","uuid":"{id}-u"}}"#
    )
}

pub(crate) fn result() -> String {
    format!(
        r#"{{"type":"result","subtype":"success","is_error":false,"result":"ok","stop_reason":"end_turn","num_turns":1,"session_id":"{SID}"}}"#
    )
}

pub(crate) fn system_init() -> String {
    format!(
        r#"{{"type":"system","subtype":"init","cwd":"/tmp","session_id":"{SID}","tools":[],"model":"m","permissionMode":"default","uuid":"init-u"}}"#
    )
}

/// A turn that waits for a steer before it ends, then one turn per queued
/// prompt. A prompt written at the wrong time fails the script.
fn steer_script(init: bool) -> String {
    let mut s = String::new();
    if init {
        s += &format!(
            ">>> {INIT}\n{}\n",
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#
        );
    }
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    s += &format!(">>> {}\n", user_line(&u(1), "first"));
    s += &format!("{}\n{}\n", system_init(), replay(&u(1), "first"));
    s += &format!("{}\n", assistant("msg_1", "working"));
    s += &format!(">>> {}\n", user_line(&u(2), "steer"));
    s += &format!(
        "{}\n{}\n{}\n",
        replay(&u(2), "steer"),
        assistant("msg_2", "steered"),
        result()
    );
    for (n, text) in [(3, "queued one"), (4, "queued two")] {
        s += &format!(">>> {}\n", user_line(&u(n), text));
        s += &format!("{}\n", replay(&u(n), text));
        s += &format!("{}\n{}\n", assistant(&format!("msg_{n}"), "done"), result());
    }
    s += "### eof\n";
    s
}

#[test]
fn queued_prompts_wait_for_the_turn_and_a_steer_lands_in_it() {
    let live = Live::new(&[&steer_script(true)]);
    let (session_id, run) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    live.sent(&session_id, INIT);
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Live { session });
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("the first turn", || {
        matches!(live.live_state(&session_id).turn, TurnState::Running { .. })
    });

    for text in ["queued one", "queued two"] {
        assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
    }
    // Both wait, published before their acks.
    let queued: Vec<String> = app
        .live(handle)
        .unwrap()
        .queued
        .into_iter()
        .map(|q| q.text)
        .collect();
    assert_eq!(queued, ["queued one", "queued two"]);
    assert_eq!(app.act(send(session, "steer", SendMode::Steer)), done(None));

    wait_until("every prompt to run", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == 3)
    });
    assert_eq!(
        user_texts(&live.timeline(&session_id)),
        ["first", "steer", "queued one", "queued two"]
    );
    // Written prompts leave Live: the transcript has them.
    app.wait("the queue and outbox to empty", |app| {
        app.live(handle)
            .is_some_and(|l| l.queued.is_empty() && l.outbox.is_empty())
    });
    // Each turn's end asks once for the context's breakdown.
    let probes = || {
        accepted_all(&live, &session_id, &run)
            .into_iter()
            .filter(|(_, payload)| is_probe(payload))
            .count()
    };
    wait_until("a probe per turn", || probes() == 3);

    // One write each, and each prompt's user message is its action's.
    let writes = accepted(&live, &session_id, &run);
    assert_eq!(writes.len(), 5, "{writes:?}");
    let db = live.env.db();
    let dispatched: i64 = db
        .query_row(
            "SELECT count(*) FROM prompts WHERE session_id = ?1 AND status = 'dispatched'",
            [&session_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dispatched, 4);
    // Queued while the run ran: none asks for a resume.
    let marked: i64 = db
        .query_row(
            "SELECT count(*) FROM prompts WHERE session_id = ?1 AND resume_from IS NOT NULL",
            [&session_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(marked, 0);
    wait_until("every write settled", || {
        outbox_rows(&live, &session_id)
            .iter()
            .all(|row| row.status == outbox::Status::Written)
    });

    // Seen marks move only forward, and the index row is seen once the
    // latest turn is.
    let index = app.subscribe(Topic::Index {});
    app.wait("the session unseen", |app| {
        app.summary(index, session)
            .is_some_and(|s| s.unseen && s.completed && s.queued == 0)
    });
    let turn = |n| rampant_model::TurnId { run: RunSeq(1), n };
    assert_eq!(
        app.act(Action::MarkSeen {
            session,
            turn: Some(turn(3))
        }),
        done(None)
    );
    assert!(!app.summary(index, session).unwrap().unseen);
    assert_eq!(
        app.act(Action::MarkSeen {
            session,
            turn: Some(turn(1))
        }),
        done(None)
    );
    let seen: i64 = db
        .query_row(
            "SELECT turn FROM seen_marks WHERE session_id = ?1",
            [&session_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seen, 3);
    assert_eq!(
        app.act(Action::MarkSeen {
            session,
            turn: Some(turn(4))
        }),
        rejected(Rejection::NotFound {})
    );

    // Marked unread, the latest turn shows unseen, and finished, again;
    // marked seen with no turn named, it is seen up to the latest.
    assert_eq!(app.act(Action::MarkUnread { session }), done(None));
    app.wait("the session unread again", |app| {
        app.summary(index, session).is_some_and(|s| {
            s.unseen
                && s.effective_attention.as_ref().map(|a| a.rank)
                    == Some(rampant_protocol::AttentionRank::FinishedUnread)
        })
    });
    assert_eq!(
        app.act(Action::MarkSeen {
            session,
            turn: None
        }),
        done(None)
    );
    app.wait("the session seen again", |app| {
        app.summary(index, session)
            .is_some_and(|s| !s.unseen && s.effective_attention.is_none())
    });
}

fn outbox_rows(live: &Live, session: &str) -> Vec<outbox::Summary> {
    outbox::summaries(&live.env.db())
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == session)
        .collect()
}

/// The hits of a history search once there are at least `at_least` (one
/// or more), waiting for the index to read what changed: rampantd may index
/// transcripts written while it runs in separate passes.
fn search_history(app: &mut App, query: &str, at_least: usize) -> Vec<HistoryHit> {
    assert!((1..=10).contains(&at_least), "searches return 1 to 10 hits");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let body = app.fetch(FetchReq::SearchHistory {
            query: query.into(),
            limit: 10,
            profile: None,
        });
        match body {
            Ok(FetchBody::SearchHistory { hits, .. }) if hits.len() >= at_least => {
                return hits;
            }
            Ok(FetchBody::SearchHistory { .. }) => {}
            // Sent before the client connected.
            Err(rampant_protocol::FetchError::Internal { message })
                if message == "disconnected" => {}
            other => panic!("{other:?}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fewer than {at_least} found for {query:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Writes a Claude transcript of session `sid` in `cwd`, as Claude leaves
/// one run outside rampant: a prompt at `minute`, a reply, a subagent's
/// reply on a side chain after it, and a tool call cut off unanswered.
fn past_claude_session(live: &Live, sid: &str, cwd: &std::path::Path, minute: u32, prompt: &str) {
    let path = live
        .fake
        .path()
        .join("projects/-p")
        .join(format!("{sid}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let cwd = cwd.display();
    let lines = [
        format!(
            r#"{{"type":"user","sessionId":"{sid}","uuid":"{sid}-u","cwd":"{cwd}","timestamp":"2026-01-01T00:{minute:02}:00Z","message":{{"role":"user","content":"{prompt}"}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","sessionId":"{sid}","uuid":"{sid}-a","cwd":"{cwd}","timestamp":"2026-01-01T00:{minute:02}:01Z","message":{{"id":"m-{sid}","role":"assistant","content":[{{"type":"text","text":"**done** with {prompt}"}}]}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","isSidechain":true,"sessionId":"{sid}","uuid":"{sid}-side","cwd":"{cwd}","timestamp":"2026-01-01T00:{minute:02}:02Z","message":{{"id":"s-{sid}","role":"assistant","content":[{{"type":"text","text":"side"}}]}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","sessionId":"{sid}","uuid":"{sid}-call","cwd":"{cwd}","timestamp":"2026-01-01T00:{minute:02}:03Z","message":{{"id":"c-{sid}","role":"assistant","content":[{{"type":"tool_use","id":"t-{sid}","name":"Bash","input":{{}}}}]}}}}"#
        ),
    ];
    fs::write(&path, lines.join("\n") + "\n").unwrap();
}

/// Deleting a past session moves its transcript, and Claude's directory
/// of the same name, to the Trash and drops it from search, for good:
/// rampantd restarted doesn't find it again. One written to just now, or
/// that a rampant session is about to resume, isn't deleted.
#[test]
fn a_deleted_past_session_goes_to_the_trash_and_stays_gone() {
    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    const C: &str = "00000000-0000-4000-8000-00000000000c";
    let trash = tempfile::tempdir().unwrap();
    let dir: &'static str = Box::leak(trash.path().to_str().unwrap().to_owned().into_boxed_str());
    let mut live = Live::with_vars(&[], &[("RAMPANT_TEST_TRASH", dir), HISTORY_TICK]);
    let cwd = project(&live);
    let projects = live.fake.path().join("projects/-p");
    let an_hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
    let age = |path: PathBuf| {
        fs::File::open(&path)
            .unwrap()
            .set_modified(an_hour_ago)
            .unwrap()
    };
    for (sid, minute, prompt) in [(A, 1, "untangle the yak parser"), (B, 2, "shave the yak")] {
        past_claude_session(&live, sid, &cwd, minute, prompt);
        age(projects.join(format!("{sid}.jsonl")));
    }
    fs::create_dir_all(projects.join(A).join("subagents")).unwrap();
    fs::write(projects.join(A).join("subagents/agent-1.jsonl"), "").unwrap();
    let mut app = App::new(&live);
    assert_eq!(search_history(&mut app, "yak", 2).len(), 2);
    let hit = search_history(&mut app, "untangle", 1).remove(0);
    assert_eq!(Path::new(&hit.path), projects.join(format!("{A}.jsonl")));

    let ask = |sid: &str| FetchReq::HistoryDeletion {
        harness: rampant_model::Harness::Claude,
        native_id: sid.to_owned(),
    };
    let delete = |sid: &str, confirmed: &rampant_protocol::HistoryDeletion| Action::DeleteHistory {
        harness: rampant_model::Harness::Claude,
        native_id: sid.to_owned(),
        paths: confirmed.paths.clone(),
        archived: confirmed.archived,
    };
    // A subagent of it written to just now may still be running.
    let Ok(FetchBody::HistoryDeletion { deletion }) = app.fetch(ask(A)) else {
        panic!("no deletion\n{}", live.log());
    };
    assert!(
        deletion.refused.as_deref().unwrap().contains("written to"),
        "{deletion:?}"
    );
    for path in ["subagents/agent-1.jsonl", "subagents", ""] {
        age(projects.join(A).join(path));
    }
    let Ok(FetchBody::HistoryDeletion { deletion }) = app.fetch(ask(A)) else {
        panic!("no deletion");
    };
    assert_eq!(deletion.refused, None);
    assert_eq!(deletion.archived, 0);
    let names: Vec<_> = (deletion.paths.iter())
        .map(|p| {
            Path::new(p)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(names, [format!("{A}.jsonl"), A.to_owned()]);
    // Confirmed on what it no longer does, it isn't deleted.
    let stale = rampant_protocol::HistoryDeletion {
        paths: deletion.paths[..1].to_vec(),
        ..deletion.clone()
    };
    assert!(matches!(
        app.act(delete(A, &stale)),
        ActResult::Rejected { reason: Rejection::CannotDelete { reason } } if reason.contains("changed")
    ));
    assert!(projects.join(format!("{A}.jsonl")).is_file());
    assert_eq!(app.act(delete(A, &deletion)), done(None));
    assert!(trash.path().join(format!("{A}.jsonl")).is_file());
    assert!(
        trash
            .path()
            .join(A)
            .join("subagents/agent-1.jsonl")
            .is_file()
    );
    assert!(!projects.join(format!("{A}.jsonl")).exists());
    let ids = |hits: Vec<HistoryHit>| hits.into_iter().map(|h| h.native_id).collect::<Vec<_>>();
    assert_eq!(ids(search_history(&mut app, "yak", 1)), [B]);
    assert!(matches!(
        app.fetch(FetchReq::HistoryMessages {
            harness: rampant_model::Harness::Claude,
            native_id: A.into(),
            before: None,
            limit: 10,
            until: None
        }),
        Err(rampant_protocol::FetchError::NotFound {})
    ));
    // Done again, as there's nothing left to delete.
    assert_eq!(app.act(delete(A, &deletion)), done(None));

    // Written to just now, it may be running outside Rampant.
    past_claude_session(&live, C, &cwd, 3, "groom the yak");
    search_history(&mut app, "groom", 1);
    let Ok(FetchBody::HistoryDeletion { deletion }) = app.fetch(ask(C)) else {
        panic!("no deletion");
    };
    assert!(
        deletion.refused.as_deref().unwrap().contains("written to"),
        "{deletion:?}"
    );
    assert!(matches!(
        app.act(delete(C, &deletion)),
        ActResult::Rejected {
            reason: Rejection::CannotDelete { .. }
        }
    ));
    assert!(projects.join(format!("{C}.jsonl")).is_file());

    // A rampant session about to resume it holds it.
    let resumed = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: Some(B.to_owned()),
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    });
    assert!(matches!(resumed, ActResult::Done { .. }), "{resumed:?}");
    let Ok(FetchBody::HistoryDeletion { deletion }) = app.fetch(ask(B)) else {
        panic!("no deletion");
    };
    assert!(
        deletion
            .refused
            .as_deref()
            .unwrap()
            .contains("open in rampant"),
        "{deletion:?}"
    );
    assert!(matches!(
        app.act(delete(B, &deletion)),
        ActResult::Rejected {
            reason: Rejection::CannotDelete { .. }
        }
    ));

    // Restarted, rampantd indexes again and doesn't find it.
    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    search_history(&mut app, "groom", 1);
    let mut found = ids(search_history(&mut app, "yak", 2));
    found.sort();
    assert_eq!(found, [B, C]);
}

/// Browsing lists every past session a page at a time, filtered, and a
/// session's indexed messages load a page at a time from the newest.
#[test]
fn past_sessions_browse_in_pages_and_preview_their_messages() {
    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    let live = Live::with_vars(&[], &[HISTORY_TICK]);
    let cwd = project(&live);
    past_claude_session(&live, A, &cwd, 1, "untangle the yak parser");
    past_claude_session(&live, B, &cwd, 2, "shave the yak");
    let mut app = App::new(&live);
    search_history(&mut app, "yak", 2);
    let browse = |after, filter| FetchReq::BrowseHistory {
        query: "yak".into(),
        filter,
        after,
        limit: 1,
        order: Default::default(),
    };
    let page = |body| match body {
        Ok(FetchBody::BrowseHistory { hits, next, .. }) => (hits, next),
        other => panic!("{other:?}"),
    };
    let (first, next) = page(app.fetch(browse(None, Default::default())));
    assert_eq!(first[0].native_id, B);
    assert!(next.is_some());
    let (second, last) = page(app.fetch(browse(next, Default::default())));
    assert_eq!(second[0].native_id, A);
    assert_eq!(
        second[0].snippet.as_ref().unwrap().text,
        "done with untangle the yak parser"
    );
    assert_eq!(last, None);
    // Another place's sessions only: none.
    let elsewhere = rampant_protocol::HistoryFilter {
        scope: Some(rampant_protocol::HistoryScope {
            include: vec!["/nowhere".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(page(app.fetch(browse(None, elsewhere))), (vec![], None));

    let messages = |before, limit| FetchReq::HistoryMessages {
        harness: rampant_model::Harness::Claude,
        native_id: A.into(),
        before,
        limit,
        until: None,
    };
    // The tool call it ended on, then its reply and prompt.
    let Ok(FetchBody::HistoryMessages {
        messages: newest,
        earlier: true,
    }) = app.fetch(messages(None, 1))
    else {
        panic!("no messages");
    };
    assert_eq!(newest.len(), 1);
    let call = newest[0].tool.as_ref().expect("a tool call");
    assert_eq!(
        (call.tool, call.name.as_str()),
        (rampant_model::ToolKind::Bash, "Bash")
    );
    assert!(newest[0].text.is_empty() && !newest[0].user);
    let Ok(FetchBody::HistoryMessages {
        messages: older,
        earlier: false,
    }) = app.fetch(messages(Some(newest[0].id), 10))
    else {
        panic!("no earlier messages");
    };
    let older: Vec<(bool, &str)> = older.iter().map(|m| (m.user, m.text.as_str())).collect();
    assert_eq!(
        older,
        [
            (true, "untangle the yak parser"),
            (false, "**done** with untangle the yak parser")
        ]
    );
    let missing = app.fetch(FetchReq::HistoryMessages {
        harness: rampant_model::Harness::Pi,
        native_id: A.into(),
        before: None,
        limit: 10,
        until: None,
    });
    assert_eq!(missing, Err(rampant_protocol::FetchError::NotFound {}));

    // Requests of other kinds don't supersede each other; a later one of
    // the same kind may.
    let answers = app.fetch_all(vec![
        browse(None, Default::default()),
        FetchReq::SearchHistory {
            query: "yak".into(),
            limit: 10,
            profile: None,
        },
        messages(None, 1),
        browse(None, Default::default()),
    ]);
    assert!(
        matches!(answers[1], Ok(FetchBody::SearchHistory { .. })),
        "{answers:?}"
    );
    assert!(
        matches!(answers[2], Ok(FetchBody::HistoryMessages { .. })),
        "{answers:?}"
    );
    assert!(
        matches!(answers[3], Ok(FetchBody::BrowseHistory { .. })),
        "{answers:?}"
    );
}

/// A session forked from a reply shows the conversation up to it, and its
/// first run resumes the source's Claude session forked at that reply's
/// transcript entry; the source keeps its own timeline and Claude session.
#[test]
fn a_fork_continues_from_a_reply_and_leaves_the_source() {
    const FORKED: &str = "9b1e7c2d-0a4f-4c3e-8e21-5d7a3f6b0c18";
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let transcript = format!("$FAKE_CLAUDE_DIR/projects/-p/{SID}.jsonl");
    let entry =
        |uuid: &str| format!(r#"{{"type":"assistant","sessionId":"{SID}","uuid":"{uuid}"}}"#);
    let mut source = String::new();
    for (n, (prompt, reply)) in [("first", "one"), ("second", "two")].iter().enumerate() {
        let n = n as u32 + 1;
        source += &format!(">>> {}\n", user_line(&u(n), prompt));
        if n == 1 {
            source += &format!("{}\n", system_init());
        }
        source += &format!("{}\n", replay(&u(n), prompt));
        source += &format!("### append {transcript} {}\n", entry(&format!("msg_{n}-u")));
        source += &format!("{}\n{}\n", assistant(&format!("msg_{n}"), reply), result());
    }
    source += "### eof\n";
    let forked = |line: String| line.replace(SID, FORKED);
    let fork = format!(
        "### args --resume {SID} --fork-session --resume-session-at msg_1-u\n>>> {}\n{}\n{}\n{}\n{}\n### eof\n",
        user_line(&u(3), "and then"),
        forked(system_init()),
        forked(replay(&u(3), "and then")),
        forked(assistant("msg_f", "forked")),
        forked(result()),
    );
    let live = Live::new(&[&source, &fork]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let source_id = session.to_string();
    for (n, text) in [(1, "first"), (2, "second")] {
        assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
        wait_until("the turn to end", || {
            let state = live.live_state(&source_id);
            state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
        });
    }
    let before = live.timeline(&source_id);
    let reply = |items: &[(u64, Item)], text: &str| {
        items
            .iter()
            .find(|(_, i)| matches!(&i.body, ItemBody::AssistantText { text: t, .. } if t == text))
            .map(|(_, i)| i.clone())
            .unwrap()
    };
    let one = reply(&before, "one");
    assert!(matches!(
        &one.body,
        ItemBody::AssistantText { resume_at: Some(at), .. } if at == "msg_1-u"
    ));

    let ActResult::Done {
        created: Some(Created::Session { session: fork }),
        ..
    } = app.act(Action::ForkSession {
        session,
        at: Some(one.id.clone()),
    })
    else {
        panic!("no fork\n{}", live.log());
    };
    let fork_id = fork.to_string();
    // It shows the conversation up to the reply, and nothing after it.
    let shown = live.timeline(&fork_id);
    assert_eq!(user_texts(&shown), ["first"]);
    assert!(
        shown
            .iter()
            .all(|(_, i)| i.id != one.id && i.turn.is_none())
    );
    assert!(matches!(
        shown.last().map(|(_, i)| &i.body),
        Some(ItemBody::Notice {
            notice: rampant_model::Notice::Forked { from, .. }
        }) if *from == session
    ));
    assert!(
        !shown
            .iter()
            .any(|(_, i)| matches!(&i.body, ItemBody::AssistantText { text, .. } if text == "two"))
    );
    assert_eq!(
        live.live_state(&fork_id).first_prompt.as_deref(),
        Some("first (fork)")
    );

    // Its first run forks Claude's session at that reply; the script
    // checks the arguments.
    assert_eq!(app.act(send(fork, "and then", SendMode::Queue)), done(None));
    wait_until("the fork's turn to end", || {
        let state = live.live_state(&fork_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some()
    });
    assert_eq!(user_texts(&live.timeline(&fork_id)), ["first", "and then"]);
    assert_eq!(
        live.live_state(&fork_id).provider_session.as_deref(),
        Some(FORKED)
    );
    // The source is as it was, and Claude's session stays its own.
    assert_eq!(live.timeline(&source_id), before);
    let owner = |sid: &str| -> String {
        live.env
            .db()
            .query_row(
                "SELECT session_id FROM provider_sessions WHERE provider_session_id = ?1",
                [sid],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(owner(SID), source_id);
    assert_eq!(owner(FORKED), fork_id);

    // Only a reply is a place to fork from.
    let prompt = before
        .iter()
        .find(|(_, i)| matches!(&i.body, ItemBody::UserMessage { .. }))
        .map(|(_, i)| i.id.clone())
        .unwrap();
    let refused = app.act(Action::ForkSession {
        session,
        at: Some(prompt),
    });
    assert!(
        matches!(
            &refused,
            ActResult::Rejected {
                reason: Rejection::CannotFork { .. }
            }
        ),
        "{refused:?}"
    );
}

/// A prompt steered into a running turn can be rewound to: Claude goes
/// back to before the turn it joined, and the next prompt carries that turn
/// up to the steer, and nothing before it. Undone, the steer is back.
#[test]
fn a_rewind_to_a_steer_forks_claude_before_its_turn_and_carries_the_turn() {
    const FORKED: &str = "9b1e7c2d-0a4f-4c3e-8e21-5d7a3f6b0c18";
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let transcript = format!("$FAKE_CLAUDE_DIR/projects/-p/{SID}.jsonl");
    let entry = |kind: &str, uuid: &str, parent: &str| {
        let parent = match parent {
            "" => "null".to_owned(),
            p => format!("\"{p}\""),
        };
        format!(
            "### append {transcript} {{\"type\":\"{kind}\",\"sessionId\":\"{SID}\",\
             \"uuid\":\"{uuid}\",\"parentUuid\":{parent}}}\n"
        )
    };
    let mut first = String::new();
    first += &format!(">>> {}\n", user_line(&u(1), "before"));
    first += &format!("{}\n{}\n", system_init(), replay(&u(1), "before"));
    first += &entry("user", &u(1), "");
    first += &entry("assistant", "msg_1-u", &u(1));
    first += &format!("{}\n{}\n", assistant("msg_1", "did before"), result());
    first += &format!(">>> {}\n", user_line(&u(2), "start"));
    first += &format!("{}\n", replay(&u(2), "start"));
    first += &entry("user", &u(2), "msg_1-u");
    first += &format!("{}\n", assistant("msg_2", "working on start"));
    first += &entry("assistant", "msg_2-u", &u(2));
    first += &format!(">>> {}\n", user_line(&u(3), "steer"));
    first += &format!("{}\n", replay(&u(3), "steer"));
    first += &entry("user", &u(3), "msg_2-u");
    first += &format!("{}\n{}\n", assistant("msg_3", "steered"), result());
    first += "### eof\n";
    let forked = |line: String| line.replace(SID, FORKED);
    let fork = format!(
        "### args --resume {SID} --fork-session --resume-session-at msg_1-u\n\
         ### prompt {}\n{}\n{}\n{}\n{}\n### eof\n",
        u(4),
        forked(system_init()),
        forked(replay(&u(4), "again")),
        forked(assistant("msg_4", "again done")),
        forked(result()),
    );
    let live = Live::new(&[&first, &fork]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let id = session.to_string();
    let idle_after = |n: u32| {
        let state = live.live_state(&id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
    };
    assert_eq!(
        app.act(send(session, "before", SendMode::Queue)),
        done(None)
    );
    wait_until("the first turn to end", || idle_after(1));
    assert_eq!(app.act(send(session, "start", SendMode::Queue)), done(None));
    wait_until("the second turn to work", || {
        live.timeline(&id).iter().any(|(_, i)| {
            matches!(&i.body, ItemBody::AssistantText { text, .. } if text == "working on start")
        })
    });
    assert_eq!(app.act(send(session, "steer", SendMode::Steer)), done(None));
    wait_until("the steered turn to end", || idle_after(2));
    let steer = live
        .timeline(&id)
        .into_iter()
        .find(|(_, i)| matches!(&i.body, ItemBody::UserMessage { text, .. } if text == "steer"))
        .map(|(_, i)| i.id)
        .unwrap();

    let Ok(FetchBody::RewindPreview { preview }) = app.fetch(FetchReq::RewindPreview {
        session,
        to: steer.clone(),
    }) else {
        panic!("no preview");
    };
    assert_eq!(preview.refused, None, "{preview:?}");
    assert_eq!(preview.prompts, 1, "{preview:?}");
    assert!(preview.joined_turn && !preview.context, "{preview:?}");

    let rewind_to_steer = || Action::Rewind {
        session,
        to: steer.clone(),
        files: false,
    };
    let rewind = rampant_client::new_action_id();
    assert_eq!(app.act_as(rewind, rewind_to_steer()), done(None));
    wait_until("the rewind to show", || {
        user_texts(&live.timeline(&id)) == ["before", "start"]
    });
    assert_eq!(draft_text(&live, &id), "steer");
    // Undone: the steer is back, and out of the draft.
    assert_eq!(app.act(Action::UndoRewind { session, rewind }), done(None));
    wait_until("the undo to show", || {
        user_texts(&live.timeline(&id)) == ["before", "start", "steer"]
    });
    assert_eq!(draft_text(&live, &id), "");

    // Taken once the first rewind's stop of the run lands, as the app
    // retries.
    let mut again = app.act(rewind_to_steer());
    while again == rejected(Rejection::StopPending {}) {
        std::thread::sleep(Duration::from_millis(50));
        again = app.act(rewind_to_steer());
    }
    assert_eq!(again, done(None));
    wait_until("the rewind to show again", || {
        user_texts(&live.timeline(&id)) == ["before", "start"]
    });
    let mut sent = app.act(send(session, "again", SendMode::Queue));
    while sent == rejected(Rejection::StopPending {}) {
        std::thread::sleep(Duration::from_millis(50));
        sent = app.act(send(session, "again", SendMode::Queue));
    }
    assert_eq!(sent, done(None));
    wait_until("the forked turn to end", || {
        user_texts(&live.timeline(&id)) == ["before", "start", "again"]
            && live.live_state(&id).turn == TurnState::Idle {}
    });
    assert_eq!(
        live.live_state(&id).provider_session.as_deref(),
        Some(FORKED)
    );
    // The fork has the turn before; the prompt carries the turn the steer
    // joined, up to it.
    let run = live
        .env
        .db()
        .query_row(
            "SELECT current_run FROM sessions WHERE session_id = ?1",
            [&id],
            |r| r.get::<_, String>(0),
        )
        .unwrap();
    let prompt = accepted(&live, &id, &run)
        .into_iter()
        .map(|(_, payload)| String::from_utf8(payload).unwrap())
        .find(|p| p.contains("again"))
        .unwrap();
    assert!(prompt.contains("<earlier-conversation>"), "{prompt}");
    assert!(prompt.contains("partway through a turn"), "{prompt}");
    assert!(prompt.contains("User: start"), "{prompt}");
    assert!(prompt.contains("Assistant: working on start"), "{prompt}");
    assert!(!prompt.contains("User: before"), "{prompt}");
    assert!(!prompt.contains("steered"), "{prompt}");
}

/// The script of a run playing turns `prompts`, numbered from `first`,
/// each writing `file` and appending to the transcript as claude does.
fn rewind_turns(sid: &str, prompts: &[&str], first: u32, file: &Path, parent: &str) -> String {
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let transcript = format!("$FAKE_CLAUDE_DIR/projects/-p/{sid}.jsonl");
    let mut s = String::new();
    let mut parent = parent.to_owned();
    for (i, prompt) in prompts.iter().enumerate() {
        let n = first + i as u32;
        let with = |line: String| line.replace(SID, sid);
        s += &format!(">>> {}\n", user_line(&u(n), prompt));
        if i == 0 {
            s += &format!("{}\n", with(system_init()));
        }
        s += &format!("{}\n", with(replay(&u(n), prompt)));
        let parent_json = match parent.as_str() {
            "" => "null".to_owned(),
            p => format!("\"{p}\""),
        };
        s += &format!(
            "### append {transcript} {{\"type\":\"user\",\"sessionId\":\"{sid}\",\"uuid\":\"{}\",\"parentUuid\":{parent_json}}}\n",
            u(n)
        );
        s += &format!(
            "### append {transcript} {{\"type\":\"assistant\",\"sessionId\":\"{sid}\",\"uuid\":\"msg_{n}-u\",\"parentUuid\":\"{}\"}}\n",
            u(n)
        );
        s += &format!("### write {} \"{prompt}\"\n", file.display());
        s += &format!(
            "{}\n{}\n",
            with(assistant(&format!("msg_{n}"), &format!("did {prompt}"))),
            with(result())
        );
        parent = format!("msg_{n}-u");
    }
    s + "### eof\n"
}

fn draft_text(live: &Live, session: &str) -> String {
    live.env
        .db()
        .query_row(
            "SELECT text FROM drafts WHERE session_id = ?1",
            [session],
            |r| r.get(0),
        )
        .unwrap_or_default()
}

fn rewound(items: &[(u64, Item)]) -> Vec<(String, rampant_model::RewoundFiles)> {
    items
        .iter()
        .filter_map(|(_, i)| match &i.body {
            ItemBody::Notice {
                notice: rampant_model::Notice::Rewound { prompt, files, .. },
            } => Some((prompt.clone(), files.clone())),
            _ => None,
        })
        .collect()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// Time from asking for a file's patch to its answer, per scope, on a
/// seeded repository: printed rather than asserted. Run with
/// `scripts/nextest --target-dir target/test -p rampant-daemon --test daemon --run-ignored ignored-only -E 'test(timing)' --no-capture`.
#[test]
#[ignore = "timing, not a check"]
fn timing_of_a_file_patch_per_scope() {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("proj");
    fs::create_dir(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap();
    git(&cwd, &["init", "-q"]);
    for i in 0..3000 {
        let dir = cwd.join(format!("src/d{}", i % 60));
        fs::create_dir_all(&dir).unwrap();
        let body: String = (0..40).map(|l| format!("line {l} of {i}\n")).collect();
        fs::write(dir.join(format!("f{i}.rs")), body).unwrap();
    }
    let file = cwd.join("notes.txt");
    fs::write(&file, "before\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "base"]);
    let script = rewind_turns(SID, &["first", "second"], 1, &file, "");
    let live = Live::new(&[&script]);
    let mut app = App::new(&live);
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("no session\n{}", live.log());
    };
    let id = session.to_string();
    for (n, text) in [(1, "first"), (2, "second")] {
        assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
        wait_until("the turn to end", || {
            let state = live.live_state(&id);
            state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
        });
    }
    let mut paths = Vec::new();
    for i in 0..40 {
        let path = format!("src/d{}/f{}.rs", i % 60, i);
        let lines = if i % 10 == 0 { 20_000 } else { 60 };
        let body: String = (0..lines)
            .map(|l| format!("changed {l} of {i}\n"))
            .collect();
        fs::write(cwd.join(&path), body).unwrap();
        paths.push(path);
    }
    for i in 0..5 {
        let path = format!("new{i}.txt");
        fs::write(cwd.join(&path), "fresh\n".repeat(200)).unwrap();
        paths.push(path);
    }
    let mut project = None;
    wait_until("the project to register", || {
        project = live
            .env
            .db()
            .query_row("SELECT project_id FROM projects", [], |r| {
                r.get::<_, String>(0)
            })
            .ok();
        project.is_some()
    });
    let worktree = rampant_protocol::WorktreeRef {
        project: rampant_protocol::ProjectId(project.unwrap()),
        path: cwd.to_str().unwrap().to_owned(),
    };
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: rampant_protocol::ChangeScope::Uncommitted {},
        turns_of: Some(session),
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    let latest = changes.turns[0].prompt;
    let first = changes.turns[1].prompt;
    let scopes = [
        ("uncommitted", rampant_protocol::ChangeScope::Uncommitted {}),
        ("branch", rampant_protocol::ChangeScope::Branch {}),
        (
            "turn (live end)",
            rampant_protocol::ChangeScope::Turn {
                session,
                prompt: latest,
            },
        ),
        (
            "turn (checkpoint end)",
            rampant_protocol::ChangeScope::Turn {
                session,
                prompt: first,
            },
        ),
    ];
    for (name, scope) in scopes {
        let start = std::time::Instant::now();
        let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
            worktree: worktree.clone(),
            scope: scope.clone(),
            turns_of: Some(session),
            ignore_whitespace: false,
        }) else {
            panic!("no changes");
        };
        println!(
            "{name}: list ({} files) {:?}",
            changes.files.len(),
            start.elapsed()
        );
        let listed: Vec<_> = changes.files.iter().map(|f| f.path.clone()).collect();
        let mut times = Vec::new();
        for path in paths.iter().filter(|p| listed.contains(p)) {
            let start = std::time::Instant::now();
            let patch = app.fetch(FetchReq::ChangedFile {
                worktree: worktree.clone(),
                scope: scope.clone(),
                path: path.clone(),
                old_path: None,
                ignore_whitespace: false,
            });
            assert!(patch.is_ok(), "{patch:?}");
            times.push((start.elapsed(), path.clone()));
        }
        if times.is_empty() {
            continue;
        }
        let total: Duration = times.iter().map(|t| t.0).sum();
        let first_time = times[0].0;
        times.sort();
        println!(
            "{name}: patch first {first_time:?} min {:?} median {:?} max {:?} mean {:?} (n={})",
            times[0].0,
            times[times.len() / 2].0,
            times[times.len() - 1].0,
            total / times.len() as u32,
            times.len()
        );
        // The same file again, as a click back on it.
        let again = std::time::Instant::now();
        let _ = app.fetch(FetchReq::ChangedFile {
            worktree: worktree.clone(),
            scope: scope.clone(),
            path: times[0].1.clone(),
            old_path: None,
            ignore_whitespace: false,
        });
        println!("{name}: same file again {:?}", again.elapsed());
    }
}

/// A turn another began after keeps the files and patches it had, however
/// the files change later and however often it is asked, while the latest
/// turn, whose end is the files now, follows them.
#[test]
fn an_ended_turn_keeps_its_diff_and_the_running_one_follows_the_files() {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("proj");
    fs::create_dir(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap();
    git(&cwd, &["init", "-q"]);
    let file = cwd.join("notes.txt");
    fs::write(&file, "before\n").unwrap();
    fs::write(cwd.join("a.txt"), "a\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "base"]);
    let script = rewind_turns(SID, &["first", "second", "third"], 1, &file, "");
    let live = Live::new(&[&script]);
    let mut app = App::new(&live);
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("no session\n{}", live.log());
    };
    let id = session.to_string();
    for (n, text) in [(1, "first"), (2, "second"), (3, "third")] {
        assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
        wait_until("the turn to end", || {
            let state = live.live_state(&id);
            state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
        });
        // What the turn left, which the next one's checkpoint finds.
        fs::write(cwd.join("a.txt"), format!("a after {n}\n")).unwrap();
    }
    let mut project = None;
    wait_until("the project to register", || {
        project = live
            .env
            .db()
            .query_row("SELECT project_id FROM projects", [], |r| {
                r.get::<_, String>(0)
            })
            .ok();
        project.is_some()
    });
    let worktree = rampant_protocol::WorktreeRef {
        project: rampant_protocol::ProjectId(project.unwrap()),
        path: cwd.to_str().unwrap().to_owned(),
    };
    let list = |app: &mut App, scope: rampant_protocol::ChangeScope| {
        let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
            worktree: worktree.clone(),
            scope,
            turns_of: Some(session),
            ignore_whitespace: false,
        }) else {
            panic!("no changes");
        };
        changes
    };
    let patch_a = |app: &mut App, scope: rampant_protocol::ChangeScope| -> Vec<String> {
        let Ok(FetchBody::ChangedFile { patch }) = app.fetch(FetchReq::ChangedFile {
            worktree: worktree.clone(),
            scope,
            path: "a.txt".into(),
            old_path: None,
            ignore_whitespace: false,
        }) else {
            panic!("no patch");
        };
        match patch {
            rampant_protocol::FilePatch::Hunks { hunks, .. } => {
                hunks.into_iter().flat_map(|h| h.lines).collect()
            }
            other => vec![format!("{other:?}")],
        }
    };
    let turns = list(&mut app, rampant_protocol::ChangeScope::Uncommitted {}).turns;
    let turn = |n: usize| rampant_protocol::ChangeScope::Turn {
        session,
        prompt: turns[n].prompt,
    };
    // Latest first: 0 is the third turn, 2 the first.
    let (latest, first) = (turn(0), turn(2));
    assert_eq!(patch_a(&mut app, first.clone()), ["-a", "+a after 1"]);
    assert_eq!(patch_a(&mut app, turn(1)), ["-a after 1", "+a after 2"]);
    // The latest turn goes on to the files now.
    wait_until("the latest turn to show its edit", || {
        patch_a(&mut app, latest.clone()) == ["-a after 2", "+a after 3"]
    });
    fs::write(cwd.join("a.txt"), "a changed again\n").unwrap();
    fs::write(cwd.join("b.txt"), "b\n").unwrap();
    wait_until("the latest turn to follow the files", || {
        patch_a(&mut app, latest.clone()) == ["-a after 2", "+a changed again"]
    });
    let files: Vec<_> = list(&mut app, latest.clone())
        .files
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert!(files.contains(&"b.txt".to_owned()), "{files:?}");
    // The turns before it are as they were, listed and patched, though
    // the files they ran from changed since.
    for _ in 0..2 {
        assert_eq!(patch_a(&mut app, first.clone()), ["-a", "+a after 1"]);
        assert_eq!(patch_a(&mut app, turn(1)), ["-a after 1", "+a after 2"]);
        let listed: Vec<_> = list(&mut app, first.clone())
            .files
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(listed, ["a.txt", "notes.txt"]);
        let listed = list(&mut app, turn(1));
        assert!(!listed.live);
        assert!(!listed.files.iter().any(|f| f.path == "b.txt"));
    }
}

/// Time to switch between turns, each of which changed several files, one
/// of them large: the list of a turn's files, then every file's patch, going
/// from the latest turn back to the first and forward again. Printed, not
/// asserted. Run with `scripts/nextest --target-dir target/test -p rampant-daemon
/// --test daemon --run-ignored ignored-only -E 'test(timing_of_switching)'
/// --no-capture`.
#[test]
#[ignore = "timing, not a check"]
fn timing_of_switching_turns() {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("proj");
    fs::create_dir(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap();
    git(&cwd, &["init", "-q"]);
    for i in 0..1500 {
        let dir = cwd.join(format!("src/d{}", i % 40));
        fs::create_dir_all(&dir).unwrap();
        let body: String = (0..40).map(|l| format!("line {l} of {i}\n")).collect();
        fs::write(dir.join(format!("f{i}.rs")), body).unwrap();
    }
    let file = cwd.join("notes.txt");
    fs::write(&file, "before\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "base"]);
    let turns = 10;
    let prompts: Vec<String> = (1..=turns).map(|n| format!("turn {n}")).collect();
    let refs: Vec<&str> = prompts.iter().map(String::as_str).collect();
    // A long conversation: each turn says a lot before it ends.
    let bulk: usize = std::env::var("BULK")
        .ok()
        .and_then(|b| b.parse().ok())
        .unwrap_or(300);
    let filler = "word ".repeat(300);
    let script: String = rewind_turns(SID, &refs, 1, &file, "")
        .lines()
        .flat_map(|line| {
            let mut out = Vec::new();
            if line.starts_with(r#"{"type":"assistant""#) && line.contains("did turn") {
                let n = line
                    .split("msg_")
                    .nth(1)
                    .unwrap_or("0")
                    .split('\"')
                    .next()
                    .unwrap();
                for j in 0..bulk {
                    out.push(assistant(&format!("bulk_{n}_{j}"), &filler));
                }
            }
            out.push(line.to_owned());
            out
        })
        .map(|l| l + "\n")
        .collect();
    let live = Live::new(&[&script]);
    let mut app = App::new(&live);
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("no session\n{}", live.log());
    };
    let id = session.to_string();
    for n in 1..=turns {
        assert_eq!(
            app.act(send(session, &format!("turn {n}"), SendMode::Queue)),
            done(None)
        );
        wait_until("the turn to end", || {
            let state = live.live_state(&id);
            state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
        });
        // What the turn left, as the next one's checkpoint finds it.
        for k in 0..6 {
            let lines = if k == 0 { 400 } else { 20 };
            let body: String = (0..lines)
                .map(|l| format!("turn {n} file {k} line {l}\n"))
                .collect();
            fs::write(cwd.join(format!("src/d{k}/f{k}.rs")), body).unwrap();
        }
    }
    let mut project = None;
    wait_until("the project to register", || {
        project = live
            .env
            .db()
            .query_row("SELECT project_id FROM projects", [], |r| {
                r.get::<_, String>(0)
            })
            .ok();
        project.is_some()
    });
    let worktree = rampant_protocol::WorktreeRef {
        project: rampant_protocol::ProjectId(project.unwrap()),
        path: cwd.to_str().unwrap().to_owned(),
    };
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: rampant_protocol::ChangeScope::Uncommitted {},
        turns_of: Some(session),
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    // Latest first.
    let prompts: Vec<_> = changes.turns.iter().map(|t| t.prompt).collect();
    let order: Vec<usize> = (1..prompts.len()).rev().chain(0..prompts.len()).collect();
    for (visit, &at) in order.iter().enumerate() {
        let scope = rampant_protocol::ChangeScope::Turn {
            session,
            prompt: prompts[at],
        };
        let start = std::time::Instant::now();
        let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
            worktree: worktree.clone(),
            scope: scope.clone(),
            turns_of: Some(session),
            ignore_whitespace: false,
        }) else {
            panic!("no changes");
        };
        let list = start.elapsed();
        let start = std::time::Instant::now();
        let mut first = None;
        for f in &changes.files {
            let one = std::time::Instant::now();
            let patch = app.fetch(FetchReq::ChangedFile {
                worktree: worktree.clone(),
                scope: scope.clone(),
                path: f.path.clone(),
                old_path: f.old_path.clone(),
                ignore_whitespace: false,
            });
            assert!(patch.is_ok(), "{patch:?}");
            first.get_or_insert(one.elapsed());
        }
        println!(
            "{} turn {}: list {list:?} ({} files), patches first {:?} all {:?}",
            if visit < prompts.len() - 1 {
                "cold"
            } else {
                "again"
            },
            prompts.len() - at,
            changes.files.len(),
            first.unwrap_or_default(),
            start.elapsed()
        );
    }
}

/// A session rewound to its second prompt shows the conversation before
/// it, its files as they were then and the prompt in the draft; its next
/// run forks Claude's session at the entry before the prompt. A rewind
/// taken back before that shows everything again.
#[test]
fn a_rewind_goes_back_to_before_a_prompt_and_can_be_undone() {
    const FORKED: &str = "9b1e7c2d-0a4f-4c3e-8e21-5d7a3f6b0c18";
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("proj");
    fs::create_dir(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap();
    git(&cwd, &["init", "-q"]);
    let file = cwd.join("notes.txt");
    fs::write(&file, "before").unwrap();
    let first = rewind_turns(SID, &["first", "second", "third"], 1, &file, "");
    let undone = rewind_turns(SID, &["fourth"], 4, &file, "msg_3-u");
    let fork = format!(
        "### args --resume {SID} --fork-session --resume-session-at msg_1-u\n{}",
        rewind_turns(FORKED, &["again"], 5, &file, "msg_1-u")
    );
    let mut live = Live::new(&[&first, &undone, &fork]);
    let mut app = App::new(&live);
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("no session\n{}", live.log());
    };
    let id = session.to_string();
    let turns = |live: &Live, n: u32| {
        let state = live.live_state(&id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
    };
    for (n, text) in [(1, "first"), (2, "second"), (3, "third")] {
        assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
        wait_until("the turn to end", || turns(&live, n));
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "third");
    let tail = app.subscribe(Topic::Timeline {
        session,
        scope: rampant_model::ScopeId::Main {},
        tail: 100,
    });
    let prompts = |app: &App| {
        app.rows(tail).map_or(0, |rows| {
            rows.iter()
                .filter(|i| matches!(i.body, ItemBody::UserMessage { .. }))
                .count()
        })
    };
    app.wait("the timeline", |app| prompts(app) == 3);
    let second = live
        .timeline(&id)
        .into_iter()
        .find(|(_, i)| matches!(&i.body, ItemBody::UserMessage { text, .. } if text == "second"))
        .map(|(_, i)| i.id)
        .unwrap();

    let Ok(FetchBody::RewindPreview { preview }) = app.fetch(FetchReq::RewindPreview {
        session,
        to: second.clone(),
    }) else {
        panic!("no preview");
    };
    assert_eq!(preview.prompts, 2, "{preview:?}");
    assert_eq!(preview.refused, None);
    // Claude goes on in its own session as it was before the prompt.
    assert!(!preview.context, "{preview:?}");
    assert!(
        matches!(
            &preview.files,
            rampant_protocol::RewindFiles::Available { paths, sharing, .. }
                if paths == &[('M', "notes.txt".to_owned())] && sharing.is_empty()
        ),
        "{preview:?}"
    );

    // A session there without a prompt yet is named, not shown by its ID.
    let ActResult::Done {
        created: Some(Created::Session { session: twin }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("no second session\n{}", live.log());
    };
    let Ok(FetchBody::RewindPreview { preview }) = app.fetch(FetchReq::RewindPreview {
        session,
        to: second.clone(),
    }) else {
        panic!("no preview");
    };
    assert!(
        matches!(
            &preview.files,
            rampant_protocol::RewindFiles::Available { sharing, .. }
                if sharing == &[rampant_model::UNTITLED.to_owned()]
        ),
        "{preview:?}"
    );
    // Archived and quiet, it isn't in the way of the rest.
    let archived = app.act(Action::Archive {
        session: twin,
        force: false,
    });
    assert!(matches!(archived, ActResult::Done { .. }), "{archived:?}");

    let rewind = rampant_client::new_action_id();
    assert_eq!(
        app.act_as(
            rewind,
            Action::Rewind {
                session,
                to: second.clone(),
                files: true,
            }
        ),
        done(None)
    );
    // Files back as they were before the second prompt, the prompt in the
    // draft, and the timeline cut there, together once the files went.
    wait_until("the rewind to show", || {
        !rewound(&live.timeline(&id)).is_empty()
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), "first");
    assert_eq!(draft_text(&live, &id), "second");
    let shown = live.timeline(&id);
    assert_eq!(user_texts(&shown), ["first"]);
    assert_eq!(
        rewound(&shown),
        [(
            "second".to_owned(),
            rampant_model::RewoundFiles::Restored { paths: 1 }
        )]
    );
    // A subscriber is reset to it.
    app.wait("the reset timeline", |app| prompts(app) == 1);

    // Undone: the files and the whole conversation are back.
    assert_eq!(app.act(Action::UndoRewind { session, rewind }), done(None));
    assert_eq!(fs::read_to_string(&file).unwrap(), "third");
    // The prompt the rewind put into the draft leaves it again.
    assert_eq!(draft_text(&live, &id), "");
    wait_until("the undo to show", || {
        user_texts(&live.timeline(&id)).len() == 3
    });
    assert!(rewound(&live.timeline(&id)).is_empty());
    // A resumed run continues Claude's session where it was.
    let mut sent = app.act(send(session, "fourth", SendMode::Queue));
    while sent == rejected(Rejection::StopPending {}) {
        std::thread::sleep(Duration::from_millis(50));
        sent = app.act(send(session, "fourth", SendMode::Queue));
    }
    assert_eq!(sent, done(None));
    wait_until("the fourth turn to end", || turns(&live, 1));
    assert_eq!(
        user_texts(&live.timeline(&id)),
        ["first", "second", "third", "fourth"]
    );
    // An undo once a prompt was sent since is too late.
    assert_eq!(
        app.act(Action::UndoRewind { session, rewind }),
        rejected(Rejection::NotFound {})
    );

    // Rewound again, without the files: the next run forks Claude's
    // session at the entry before the prompt; the script checks it.
    let second = live
        .timeline(&id)
        .into_iter()
        .find(|(_, i)| matches!(&i.body, ItemBody::UserMessage { text, .. } if text == "second"))
        .map(|(_, i)| i.id)
        .unwrap();
    let rewind = rampant_client::new_action_id();
    assert_eq!(
        app.act_as(
            rewind,
            Action::Rewind {
                session,
                to: second,
                files: false,
            }
        ),
        done(None)
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "fourth");
    wait_until("the rewind to show", || {
        user_texts(&live.timeline(&id)) == ["first"]
    });
    // Sent once the rewind's stop of the run lands, as the app retries.
    let mut sent = app.act(send(session, "again", SendMode::Queue));
    while sent == rejected(Rejection::StopPending {}) {
        std::thread::sleep(Duration::from_millis(50));
        sent = app.act(send(session, "again", SendMode::Queue));
    }
    assert_eq!(sent, done(None));
    wait_until("the forked turn to end", || {
        user_texts(&live.timeline(&id)) == ["first", "again"]
            && live.live_state(&id).turn == TurnState::Idle {}
    });
    assert_eq!(
        live.live_state(&id).provider_session.as_deref(),
        Some(FORKED)
    );
    assert_eq!(
        rewound(&live.timeline(&id)),
        [("second".to_owned(), rampant_model::RewoundFiles::Kept {})]
    );
    // Too late to undo now.
    assert_eq!(
        app.act(Action::UndoRewind { session, rewind }),
        rejected(Rejection::CannotRewind {
            reason: "the rewind can't be undone: a prompt was sent since".into()
        })
    );

    // Once it can't be undone, retention deletes the checkpoints of the
    // prompts it discarded; those of the prompts kept stay. The undone
    // rewind's undo ref went with its undo.
    let refs = || {
        let out = std::process::Command::new("git")
            .current_dir(&cwd)
            .args([
                "for-each-ref",
                "--format=%(refname)",
                "refs/rampant/checkpoints/",
            ])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let prompt_actions = |texts: &[&str]| -> Vec<String> {
        let db = live.env.db();
        texts
            .iter()
            .map(|t| {
                db.query_row(
                    "SELECT action_id FROM prompts WHERE session_id = ?1 AND text = ?2",
                    [&id, *t],
                    |r| r.get(0),
                )
                .unwrap()
            })
            .collect()
    };
    let before = refs();
    assert!(!before.contains("/undo-"), "{before}");
    assert_eq!(before.lines().count(), 5, "{before}");
    match live.ctl(rampant_client::ctl::Request::Prune) {
        rampant_client::ctl::Response::Pruned(p) => assert_eq!(p.checkpoints, 2, "{p:?}"),
        other => panic!("{other:?}"),
    }
    // The first prompt discarded stays: the turn before it ends there.
    let after = refs();
    for kept in prompt_actions(&["first", "second", "again"]) {
        assert!(after.contains(&kept), "{after}");
    }
    assert_eq!(after.lines().count(), 3, "{after}");

    // So the turn kept before the cut shows its own edit, not the edits
    // the discarded turns left in the files.
    let project: String = live
        .env
        .db()
        .query_row("SELECT project_id FROM projects", [], |r| r.get(0))
        .unwrap();
    let worktree = rampant_protocol::WorktreeRef {
        project: rampant_protocol::ProjectId(project),
        path: cwd.to_str().unwrap().to_owned(),
    };
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: rampant_protocol::ChangeScope::Uncommitted {},
        turns_of: Some(session),
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    let titles: Vec<_> = changes.turns.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["again", "first"]);
    let first = rampant_protocol::ChangeScope::Turn {
        session,
        prompt: changes.turns[1].prompt,
    };
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: first.clone(),
        turns_of: Some(session),
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    assert_eq!((changes.unavailable, changes.live), (None, false));
    let Ok(FetchBody::ChangedFile { patch }) = app.fetch(FetchReq::ChangedFile {
        worktree: worktree.clone(),
        scope: first.clone(),
        path: "notes.txt".into(),
        old_path: None,
        ignore_whitespace: false,
    }) else {
        panic!("no patch");
    };
    let rampant_protocol::FilePatch::Hunks { hunks, .. } = patch else {
        panic!("{patch:?}");
    };
    assert_eq!(hunks[0].lines, ["-before", "+first"]);

    // A turn the rewind discarded is gone, said so with the turns left.
    let second: rampant_model::ActionId = prompt_actions(&["second"])[0].parse().unwrap();
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: rampant_protocol::ChangeScope::Turn {
            session,
            prompt: second,
        },
        turns_of: Some(session),
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    assert!(changes.turn_gone && changes.files.is_empty(), "{changes:?}");
    assert_eq!(changes.turns.len(), 2);
    // The branch's changes don't need the turns: a session that can't be
    // read lists none.
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: rampant_protocol::ChangeScope::Uncommitted {},
        turns_of: Some("01ARZ3NDEKRSV4RRFFQ69G5FAV".parse().unwrap()),
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    assert!(
        changes.turns.is_empty() && !changes.turn_gone,
        "{changes:?}"
    );

    // A client showing the changes learns when the files change.
    let files_moved = |app: &mut App, seen| match app.fetch(FetchReq::FilesMoved {
        worktree: worktree.clone(),
        seen,
    }) {
        Ok(FetchBody::FilesMoved { moved }) => moved,
        other => panic!("{other:?}"),
    };
    let seen = files_moved(&mut app, 0);
    let writing = {
        let file = cwd.join("moved.txt");
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            fs::write(file, "moved\n").unwrap();
        })
    };
    let started = std::time::Instant::now();
    assert_ne!(files_moved(&mut app, seen), seen);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    writing.join().unwrap();
    fs::remove_file(cwd.join("moved.txt")).unwrap();

    // While a rewind puts files back in the worktree, the files there are
    // not shown; a turn between two checkpoints still is.
    let fence = |db: &rusqlite::Connection| {
        db.execute(
            "INSERT INTO rewind_files \
             (action_id, kind, session_id, rewind, top, target, keep, started_at) \
             VALUES ('fence', 'rewind', ?1, 'r', ?2, 't', 'k', 0)",
            rusqlite::params![id, cwd.to_str().unwrap()],
        )
        .unwrap();
    };
    fence(&live.env.db());
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: rampant_protocol::ChangeScope::Uncommitted {},
        turns_of: None,
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    assert!(
        changes
            .unavailable
            .as_deref()
            .is_some_and(|u| u.contains("rewind")),
        "{changes:?}"
    );
    let Ok(FetchBody::Changes { changes }) = app.fetch(FetchReq::Changes {
        worktree: worktree.clone(),
        scope: first,
        turns_of: None,
        ignore_whitespace: false,
    }) else {
        panic!("no changes");
    };
    assert_eq!((changes.unavailable, changes.files.len()), (None, 1));
    live.env
        .db()
        .execute("DELETE FROM rewind_files WHERE action_id = 'fence'", [])
        .unwrap();

    // A wait the client ends is answered at once, as it was.
    let now = files_moved(&mut app, 0);
    let started = std::time::Instant::now();
    let waiting = app.ask(FetchReq::FilesMoved {
        worktree: worktree.clone(),
        seen: now,
    });
    let end = app.ask(FetchReq::FilesMovedEnd { req: waiting });
    assert_eq!(
        app.answers(&[waiting, end]),
        [
            Ok(FetchBody::FilesMoved { moved: now }),
            Ok(FetchBody::FilesMovedEnded {})
        ]
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(5));

    // A rewind of the conversation alone moves no file, but the turns: a
    // client waiting on the changes learns of it.
    let again = (live.timeline(&id).into_iter())
        .find(|(_, i)| matches!(&i.body, ItemBody::UserMessage { text, .. } if text == "again"))
        .map(|(_, i)| i.id)
        .unwrap();
    let started = std::time::Instant::now();
    let waiting = app.ask(FetchReq::FilesMoved {
        worktree: worktree.clone(),
        seen: now,
    });
    let rewound = app.act(Action::Rewind {
        session,
        to: again,
        files: false,
    });
    assert_eq!(rewound, done(None));
    let [Ok(FetchBody::FilesMoved { moved })] = &app.answers(&[waiting])[..] else {
        panic!("no answer");
    };
    assert_ne!(*moved, now);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));

    // The timeline is a function of the runs and the rewinds: a lost cache
    // gives it back the same.
    let shown = live.timeline(&id);
    drop(app);
    live.kill9();
    let dir = &live.env.paths.data_dir;
    fs::remove_file(dir.join("cache.sqlite")).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(dir.join(format!("cache.sqlite{suffix}")));
    }
    live.start();
    assert_eq!(live.timeline(&id), shown);
}

/// A Claude session in a git repository of its own, with prompts
/// "first", "second" and "third" sent and their turns ended. `scripts`
/// gets the file the turns write.
struct Rewinding {
    /// Before `live`: a client still connecting once the channel has
    /// ended would make its runtime directory again.
    app: App,
    live: Live,
    session: SessionId,
    id: String,
    cwd: PathBuf,
    file: PathBuf,
    _home: tempfile::TempDir,
}

impl Rewinding {
    fn new(
        scripts: impl FnOnce(&Path) -> Vec<String>,
        vars: &[(&'static str, &'static str)],
    ) -> Self {
        let home = tempfile::tempdir().unwrap();
        let cwd = home.path().join("proj");
        fs::create_dir(&cwd).unwrap();
        let cwd = cwd.canonicalize().unwrap();
        git(&cwd, &["init", "-q"]);
        let file = cwd.join("notes.txt");
        fs::write(&file, "before").unwrap();
        let scripts = scripts(&file);
        let scripts: Vec<&str> = scripts.iter().map(String::as_str).collect();
        let live = Live::with_vars(&scripts, vars);
        let mut app = App::new(&live);
        let session = Self::claude(&live, &mut app, &cwd);
        let id = session.to_string();
        for (n, text) in [(1, "first"), (2, "second"), (3, "third")] {
            assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
            wait_until("the turn to end", || {
                let state = live.live_state(&id);
                state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
            });
        }
        Self {
            live,
            app,
            session,
            id,
            cwd,
            file,
            _home: home,
        }
    }

    /// A new Claude session in `cwd`.
    fn claude(live: &Live, app: &mut App, cwd: &Path) -> SessionId {
        let ActResult::Done {
            created: Some(Created::Session { session }),
            ..
        } = app.act(Action::NewSession {
            parent: None,
            harness: rampant_model::Harness::Claude,
            cwd: cwd.to_str().unwrap().to_owned(),
            resume: None,
            fork: false,
            ask_approvals: false,
            model: None,
            effort: None,
            mode: None,
            last_picked: false,
        })
        else {
            panic!("no session\n{}", live.log());
        };
        session
    }

    fn prompt(&self, text: &str) -> rampant_model::ItemId {
        self.live
            .timeline(&self.id)
            .into_iter()
            .find(|(_, i)| matches!(&i.body, ItemBody::UserMessage { text: t, .. } if t == text))
            .map(|(_, i)| i.id)
            .unwrap()
    }

    /// Rewinds to `text`'s prompt, files and all, as `action`.
    fn rewind(&mut self, action: rampant_model::ActionId, text: &str) -> ActResult {
        let to = self.prompt(text);
        self.app.act_as(
            action,
            Action::Rewind {
                session: self.session,
                to,
                files: true,
            },
        )
    }

    fn notes(&self) -> String {
        fs::read_to_string(&self.file).unwrap()
    }

    fn rewound(&self) -> Vec<(String, rampant_model::RewoundFiles)> {
        rewound(&self.live.timeline(&self.id))
    }
}

impl Rewinding {
    /// rampantd ended at a kill point: starts it again, without it, with a
    /// new client, the old one dropped with whatever it would resend.
    fn restart(&mut self) {
        self.restart_with(|_| {});
    }

    /// [`Self::restart`], doing `meanwhile` while rampantd is down.
    fn restart_with(&mut self, meanwhile: impl FnOnce(&Self)) {
        self.live.wait_exit();
        meanwhile(self);
        self.live.vars.retain(|(k, _)| *k != "RAMPANT_TEST_KILL_AT");
        drop(std::mem::replace(&mut self.app, App::new(&self.live)));
        self.live.start();
    }

    fn draft(&self) -> String {
        draft_text(&self.live, &self.id)
    }

    fn steps(&self) -> u32 {
        self.live
            .env
            .db()
            .query_row("SELECT COUNT(*) FROM rewind_files", [], |r| r.get(0))
            .unwrap()
    }
}

fn three_turns(file: &Path) -> Vec<String> {
    vec![rewind_turns(
        SID,
        &["first", "second", "third"],
        1,
        file,
        "",
    )]
}

/// A rewind's files go back after its acknowledgement; rampantd stopping
/// before they did finishes them when it starts again, and only then is
/// the rewind recorded, so the timeline never says they weren't restored.
#[test]
fn a_rewind_cut_short_putting_files_back_finishes_on_restart() {
    let mut r = Rewinding::new(three_turns, &[("RAMPANT_TEST_KILL_AT", "rewind-files")]);
    let rewind = rampant_client::new_action_id();
    let action = Action::Rewind {
        session: r.session,
        to: r.prompt("second"),
        files: true,
    };
    r.app.client.act_with_id(rewind, action.clone());
    r.restart();
    wait_until("the rewind to finish", || r.steps() == 0);
    assert_eq!(r.notes(), "first");
    assert_eq!(r.draft(), "second");
    assert_eq!(
        r.rewound(),
        [(
            "second".to_owned(),
            rampant_model::RewoundFiles::Restored { paths: 1 }
        )]
    );
    assert_eq!(user_texts(&r.live.timeline(&r.id)), ["first"]);
    // The rewind was acknowledged, and is again.
    assert_eq!(r.app.act_as(rewind, action), done(None));
}

/// A rewind or an undo doesn't put files back in a worktree a setup runs
/// in: its hook would write between the copy of the files and their
/// restore.
#[test]
fn files_dont_go_back_while_a_worktree_operation_runs_there() {
    let mut r = Rewinding::new(three_turns, &[]);
    let rewind = rampant_client::new_action_id();
    assert_eq!(r.rewind(rewind, "second"), done(None));
    wait_until("the rewind to show", || !r.rewound().is_empty());
    let setup = |r: &Rewinding, running: bool| {
        let db = r.live.env.db();
        match running {
            true => db.execute(
                "INSERT INTO worktree_ops (op_id, kind, project_id, state, plan, request, step, \
                 started_at, updated_at, path) \
                 VALUES ('op', 'create', 'p', 'running', '{}', '{}', 0, 0, 0, ?1)",
                [r.cwd.to_string_lossy()],
            ),
            false => db.execute("DELETE FROM worktree_ops", []),
        }
        .unwrap();
    };
    setup(&r, true);
    let undo = Action::UndoRewind {
        session: r.session,
        rewind,
    };
    assert_eq!(
        r.app.act(undo.clone()),
        rejected(Rejection::WorktreeBusy {})
    );
    setup(&r, false);
    assert_eq!(r.app.act(undo), done(None));
    assert_eq!(r.notes(), "third");
    wait_until("the undo to show", || r.rewound().is_empty());
    setup(&r, true);
    let again = r.rewind(rampant_client::new_action_id(), "second");
    assert_eq!(again, rejected(Rejection::WorktreeBusy {}));
    assert_eq!(r.steps(), 0);
    assert_eq!(r.notes(), "third");
    setup(&r, false);
}

/// An undo whose files can't be put back is refused, and leaves the
/// rewind, the draft and the files as they were.
#[test]
fn an_undo_that_cannot_put_the_files_back_is_refused() {
    let mut r = Rewinding::new(three_turns, &[]);
    let rewind = rampant_client::new_action_id();
    assert_eq!(r.rewind(rewind, "second"), done(None));
    wait_until("the rewind to show", || !r.rewound().is_empty());
    assert_eq!(r.notes(), "first");
    // The copy of the files the rewind found is gone.
    let kept = format!("refs/rampant/checkpoints/{}/undo-{rewind}", r.id);
    git(&r.cwd, &["update-ref", "-d", &kept]);
    let undo = r.app.act(Action::UndoRewind {
        session: r.session,
        rewind,
    });
    assert!(
        matches!(&undo, ActResult::Rejected { reason: Rejection::CannotRewind { reason } }
            if reason.contains("can't be put back")),
        "{undo:?}"
    );
    assert_eq!(r.notes(), "first");
    assert_eq!(r.draft(), "second");
    assert_eq!(user_texts(&r.live.timeline(&r.id)), ["first"]);
    assert_eq!(r.rewound().len(), 1);
    assert_eq!(r.steps(), 0);
}

/// An undo cut short after putting the files back, before it was
/// recorded, is rolled back when rampantd starts again: the rewind stands,
/// files and all, and the undo sent again goes through.
#[test]
fn an_undo_cut_short_is_rolled_back_on_restart() {
    let mut r = Rewinding::new(three_turns, &[("RAMPANT_TEST_KILL_AT", "undo-files")]);
    let rewind = rampant_client::new_action_id();
    assert_eq!(r.rewind(rewind, "second"), done(None));
    wait_until("the rewind to show", || !r.rewound().is_empty());
    let undo = rampant_client::new_action_id();
    let action = Action::UndoRewind {
        session: r.session,
        rewind,
    };
    r.app.client.act_with_id(undo, action.clone());
    r.restart();
    wait_until("the undo to roll back", || r.steps() == 0);
    assert_eq!(r.notes(), "first");
    assert_eq!(r.draft(), "second");
    assert_eq!(user_texts(&r.live.timeline(&r.id)), ["first"]);
    assert_eq!(r.app.act_as(undo, action), done(None));
    assert_eq!(r.notes(), "third");
    assert_eq!(r.draft(), "");
    wait_until("the undo to show", || {
        user_texts(&r.live.timeline(&r.id)).len() == 3
    });
}

/// `NewSession` allocates a session with no run; its first `Send` starts
/// run 1, and the prompt goes out once rampantd attaches to it.
#[test]
fn a_new_session_starts_its_run_on_its_first_send() {
    let live = Live::new(&[&steer_script(false)]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let session_id = session.to_string();
    assert!(!live.dir(&session_id, "1").exists());
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    assert_eq!(app.act(send(session, "steer", SendMode::Steer)), done(None));
    wait_until("the steered turn to end", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == 1)
    });
    assert_eq!(user_texts(&live.timeline(&session_id)), ["first", "steer"]);
}

/// The Index's daemon row says that the disk is full while it is.
#[test]
fn a_full_disk_shows_in_the_daemon_row() {
    let tmp = tempfile::tempdir().unwrap();
    let mark = tmp.path().join("full");
    fs::write(&mark, "").unwrap();
    let path: &'static str = mark.to_str().unwrap().to_owned().leak();
    let vars = [
        ("RAMPANT_TEST_DISK_FULL", path),
        ("RAMPANT_TEST_DISK_TICK_MS", "20"),
    ];
    let live = Live::with_vars(&[], &vars);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let full = |app: &App| -> Option<bool> {
        let View::Index(rows) = &app.store.get(index)?.view else {
            return None;
        };
        match rows.get(&rampant_protocol::Key::Daemon {}) {
            Some(rampant_protocol::Row::Daemon(d)) => Some(d.disk_full),
            _ => None,
        }
    };
    app.wait("the full disk", |app| full(app) == Some(true));
    fs::remove_file(&mark).unwrap();
    app.wait("room on the disk", |app| full(app) == Some(false));
}

/// A prompt sent to an ended session asks for the resume durably: a rampantd
/// that dies before resuming leaves it to the next, which resumes the
/// session for it. Here the first resume fails, as rampantd can't find the
/// shim, and rampantd is killed before trying again.
#[test]
fn a_send_to_an_ended_session_resumes_it_after_a_crash() {
    let first = fs::read_to_string(claude::dir("resume").join("script-0")).unwrap();
    let u = "00000000-0000-4000-8000-000000000001";
    let second = format!(
        "### args --resume {SID}\n>>> {}\n{}\n{}\n{}\n### eof\n",
        user_line(u, "again"),
        replay(u, "again"),
        assistant("msg_r", "back"),
        result()
    );
    let mut live = Live::new(&[&first, &second]);
    let (session_id, _) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    for line in first.lines().filter_map(|l| l.strip_prefix(">>> ")) {
        live.sent(&session_id, line);
    }
    wait_until("the run to end", || {
        matches!(
            live.live_state(&session_id).run,
            rampant_model::RunState::Ended { .. }
        )
    });
    live.kill9();
    // The restarted rampantd dies as it is about to resume for the prompt, so
    // the mark the send leaves is what the next rampantd finds, however the
    // two are scheduled.
    live.vars
        .push(("RAMPANT_TEST_KILL_AT", "resume-for-prompt"));
    live.start();
    let app = App::new(&live);
    app.client.act_with_id(
        rampant_client::new_action_id(),
        send(session, "again", SendMode::Queue),
    );
    let marked = |live: &Live| -> Option<String> {
        live.env
            .db()
            .query_row(
                "SELECT resume_from FROM prompts WHERE session_id = ?1",
                [&session_id],
                |r| r.get(0),
            )
            .optional()
            .unwrap()
            .flatten()
    };
    wait_until("the send to mark its prompt", || {
        marked(&live).as_deref() == Some("1")
    });
    drop(app);
    live.kill9();
    live.vars.pop();
    live.start();

    wait_until("the resumed turn to end", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.run == RunSeq(2))
    });
    assert_eq!(accepted(&live, &session_id, "2").len(), 1);
    assert_eq!(marked(&live), None, "the mark is cleared once tried");

    // A tail of the first run still reads it, and reports its end.
    let rampant_client::ctl::Response::Tail(first) = live.ctl(rampant_client::ctl::Request::Tail {
        session_id: session_id.clone(),
        from_offset: 0,
        run_id: Some("1".into()),
    }) else {
        panic!("not a tail");
    };
    assert_eq!(first.run_id, "1");
    assert!(first.ended.is_some());
    // A run the session doesn't have is refused, not tailed as empty.
    for run in ["3", "../2", "/etc"] {
        let response = live.ctl(rampant_client::ctl::Request::Tail {
            session_id: session_id.clone(),
            from_offset: 0,
            run_id: Some(run.into()),
        });
        assert!(
            matches!(response, rampant_client::ctl::Response::Error(_)),
            "{run}: {response:?}"
        );
    }
}

/// A prompt Claude has, but hasn't started a turn for: it holds its first
/// response, as it does while its SessionStart hooks run. Stopping it then
/// interrupts its turn as soon as Claude starts it, naming its message.
#[test]
fn stopping_a_written_prompt_interrupts_its_turn_once_it_starts() {
    let u = "00000000-0000-4000-8000-000000000001";
    let script = format!(
        "### prompt {u}\n### await $FAKE_CLAUDE_DIR/go\n{}\n{}\n### hang\n",
        system_init(),
        replay(u, "first"),
    );
    let live = Live::new(&[&script]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let session_id = session.to_string();
    let prompt = rampant_client::new_action_id();
    assert_eq!(
        app.act_as(prompt, send(session, "first", SendMode::Queue)),
        done(None)
    );
    let writes = || {
        accepted(&live, &session_id, "1")
            .into_iter()
            .map(|(_, p)| serde_json::from_slice::<serde_json::Value>(&p).unwrap())
            .collect::<Vec<_>>()
    };
    wait_until("the prompt written", || {
        writes().iter().any(|w| w["type"] == "user")
    });
    assert_eq!(live.live_state(&session_id).turn, TurnState::Idle {});

    let stop = Action::StopPrompt { session, prompt };
    assert_eq!(app.act(stop.clone()), done(None));
    assert_eq!(draft_text(&live, &session_id), "");
    let interrupts = || {
        writes()
            .into_iter()
            .filter(|w| w["request"]["subtype"] == "interrupt")
            .collect::<Vec<_>>()
    };
    assert!(interrupts().is_empty(), "no turn to interrupt yet");

    fs::write(live.fake.path().join("go"), "").unwrap();
    wait_until("the interrupt", || !interrupts().is_empty());
    assert_eq!(
        interrupts()[0]["request"]["for_user_message_uuids"],
        serde_json::json!([prompt.user_uuid()])
    );
    assert!(matches!(
        live.live_state(&session_id).turn,
        TurnState::Running { .. }
    ));
    // Its turn has started: Interrupt stops it from now on.
    assert_eq!(app.act(stop), rejected(Rejection::AlreadyResolved {}));
    let stopping: Option<String> = live
        .env
        .db()
        .query_row(
            "SELECT stop_action FROM prompts WHERE action_id = ?1",
            [prompt.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stopping, None, "interrupted once");
    assert_eq!(interrupts().len(), 1);
}

/// A run another controller took over can't take a write: an interrupt
/// for it is rejected as that run's, and the connection's other actions go
/// on without waiting for a daemon readiness that never changes.
#[test]
fn an_unavailable_run_holds_up_only_its_own_actions() {
    let u = "00000000-0000-4000-8000-000000000001";
    let script = format!(
        ">>> {}\n{}\n{}\n{}\n### hang\n",
        user_line(u, "first"),
        system_init(),
        replay(u, "first"),
        assistant("msg_1", "working")
    );
    let live = Live::new(&[&script]);
    let mut app = App::new(&live);
    let other = new_session(&live, &mut app);
    let (session_id, run) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("the turn", || {
        matches!(live.live_state(&session_id).turn, TurnState::Running { .. })
    });
    let TurnState::Running { turn, .. } = live.live_state(&session_id).turn else {
        unreachable!()
    };

    let socket = live.env.paths.shim_socket_path(&session_id, &run).unwrap();
    let mut takeover = UnixStream::connect(socket).unwrap();
    takeover.set_read_timeout(Some(support::TIMEOUT)).unwrap();
    let hello = shim::Request::Hello {
        protocol: shim::PROTOCOL,
        channel: live.env.paths.channel.to_string(),
        epoch: u64::MAX,
        role: shim::Role::Controller,
        frames: false,
        session_id: Some(session_id.clone()),
        run_id: Some(run.clone()),
        features: shim::Features::EMPTY,
    };
    shim::write_msg(&mut takeover, &hello).unwrap();
    let mut reader = BufReader::new(takeover.try_clone().unwrap());
    assert!(matches!(
        shim::read_msg::<shim::Event>(&mut reader).unwrap(),
        Some(shim::Event::HelloAck { .. })
    ));
    wait_until("the run to be blocked", || {
        support::run_state(&live.env.status().unwrap(), &run).state
            == rampant_client::ctl::RunState::Blocked
    });

    assert_eq!(
        app.act(Action::Interrupt { session, turn }),
        rejected(Rejection::RunUnavailable {})
    );
    assert_eq!(app.act(set_draft(other)), done(Some(1)));
    drop((takeover, reader));
}

/// A replayed or rejected NewSession leaves no session directory behind.
#[test]
fn only_a_recorded_new_session_keeps_a_directory() {
    let live = Live::new(&[]);
    let mut app = App::new(&live);
    let sessions = live.env.paths.data_dir.join(rampant_run::SESSIONS_DIR);
    let dirs = || -> Vec<String> {
        let mut dirs: Vec<String> = fs::read_dir(&sessions)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        dirs
    };
    let cwd = project(&live).to_str().unwrap().to_owned();
    let action = Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.clone(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    };
    let id = rampant_client::new_action_id();
    let first = app.act_as(id, action.clone());
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = first
    else {
        panic!("{first:?}");
    };
    assert_eq!(dirs(), [session.to_string()]);
    assert_eq!(app.act_as(id, action), first, "replayed from its receipt");
    // The same ID for another payload is refused.
    let other = Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: format!("{cwd}/."),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    };
    assert_eq!(
        app.act_as(id, other),
        ActResult::Rejected {
            reason: Rejection::PayloadMismatch {}
        }
    );
    assert_eq!(dirs(), [session.to_string()]);
}

/// A session of a harness rampantd can't start is refused before anything
/// is made for it, whether allocated or started at once.
#[test]
fn a_harness_that_cannot_start_gets_no_session() {
    use rampant_model::Harness;
    for (harness, var, bin) in [
        (
            Harness::Codex,
            rampant_codex::launch::BIN_ENV,
            "/nonexistent/codex",
        ),
        (Harness::Claude, "RAMPANT_CLAUDE_BIN", "/nonexistent/claude"),
    ] {
        let not_installed = format!("{harness} is not installed ({bin} is not an executable)");
        let live = Live::with_vars(&[], &[(var, bin)]);
        let mut app = App::new(&live);
        let sessions = live.env.paths.data_dir.join(rampant_run::SESSIONS_DIR);
        let cwd = project(&live);
        let refused = app.act(Action::NewSession {
            parent: None,
            harness,
            cwd: cwd.to_str().unwrap().to_owned(),
            resume: None,
            fork: false,
            ask_approvals: false,
            model: None,
            effort: None,
            mode: None,
            last_picked: false,
        });
        assert_eq!(
            refused,
            ActResult::Rejected {
                reason: Rejection::HarnessUnavailable {
                    harness,
                    reason: not_installed.clone(),
                }
            }
        );
        let started = live.ctl(rampant_client::ctl::Request::SessionNew {
            cwd,
            harness,
            ask_approvals: false,
        });
        assert_eq!(started, rampant_client::ctl::Response::Error(not_installed));
        assert!(
            fs::read_dir(&sessions).map_or(true, |mut d| d.next().is_none()),
            "no session directory"
        );
        let index = app.subscribe(Topic::Index {});
        app.wait("the harness shown missing", |app| {
            let Some(View::Index(rows)) = app.store.get(index).map(|t| &t.view) else {
                return false;
            };
            let Some(rampant_protocol::Row::Daemon(d)) =
                rows.get(&rampant_protocol::Key::Daemon {})
            else {
                return false;
            };
            d.harnesses.iter().any(|h| {
                h.harness == harness
                    && h.availability
                        == rampant_protocol::Availability::Missing {
                            path: String::new(),
                        }
            })
        });
    }
}

/// While the cache can't be written the session's items stay with its
/// actor, so the timeline it serves holds them all; once the cache can be
/// written again they reach it.
#[test]
fn items_a_failed_cache_commit_left_out_are_still_served() {
    let u = "00000000-0000-4000-8000-000000000001";
    let script = format!(
        ">>> {}\n{}\n{}\n{}\n{}\n### hang\n",
        user_line(u, "first"),
        system_init(),
        replay(u, "first"),
        assistant("msg_1", "done"),
        result()
    );
    let live = Live::new(&[&script]);
    let (session_id, _) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    let cache = rusqlite::Connection::open(
        live.env
            .paths
            .data_dir
            .join(rampant_daemon::cache::CACHE_FILE),
    )
    .unwrap();
    cache
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON projection_meta \
             BEGIN SELECT RAISE(ABORT, 'no room'); END;",
        )
        .unwrap();
    let cached = || -> i64 {
        cache
            .query_row(
                "SELECT count(*) FROM timeline_items WHERE session_id = ?1",
                [&session_id],
                |r| r.get(0),
            )
            .unwrap()
    };

    let mut app = App::new(&live);
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("the turn to end", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some()
    });
    let items = live.timeline(&session_id);
    assert_eq!(user_texts(&items), ["first"]);
    assert_eq!(cached(), 0, "no commit got through");

    cache.execute_batch("DROP TRIGGER fail").unwrap();
    // The next look at the session commits what is pending.
    wait_until("the items to be cached", || {
        live.live_state(&session_id);
        cached() == items.len() as i64
    });
    assert_eq!(live.timeline(&session_id), items);
}

/// The stored UI state reaches `Workspace` subscribers before the ack, and
/// survives a restart.
#[test]
fn ui_state_is_stored_and_published() {
    let mut live = Live::new(&[]);
    let mut app = App::new(&live);
    let workspace = app.subscribe(Topic::Workspace {});
    let ui_state = |app: &App| match app.store.get(workspace).map(|t| &t.view) {
        Some(View::Workspace(view)) => Some(view.ui_state.clone()),
        _ => None,
    };
    app.wait("the snapshot", |app| ui_state(app).is_some());
    assert_eq!(ui_state(&app), Some(None));

    let set = |blob: &str| Action::SetUiState {
        ui_state: blob.into(),
        profile: None,
    };
    assert_eq!(app.act(set("one")), done(None));
    assert_eq!(ui_state(&app), Some(Some("one".into())));
    assert_eq!(app.act(set("two")), done(None));
    assert_eq!(ui_state(&app), Some(Some("two".into())));

    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    let workspace = app.subscribe(Topic::Workspace {});
    app.wait("the snapshot", |app| {
        matches!(app.store.get(workspace).map(|t| &t.view), Some(View::Workspace(v)) if v.as_deref() == Some("two"))
    });
}

fn can_use_tool(id: &str, command: &str, suggestions: &str) -> String {
    format!(
        r#"{{"type":"control_request","request_id":"{id}","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"{command}"}},"permission_suggestions":{suggestions}}}}}"#
    )
}

/// Always allow answers with the request's offered allow rules, kept to
/// the session; a request that offers none takes Allow once only.
#[test]
fn always_allow_adds_the_offered_rules_for_the_session() {
    let u = "00000000-0000-4000-8000-000000000001";
    let offered = r#"[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test"}],"behavior":"allow","destination":"localSettings"},{"type":"setMode","mode":"acceptEdits","destination":"session"}]"#;
    let script = [
        format!(">>> {INIT}"),
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#.into(),
        format!(">>> {}", user_line(u, "test it")),
        system_init(),
        replay(u, "test it"),
        can_use_tool("perm-1", "ls", "[]"),
        r#">>> {"type":"control_response","response":{"subtype":"success","request_id":"perm-1","response":{"behavior":"allow","updatedInput":{"command":"ls"}}}}"#.into(),
        can_use_tool("perm-2", "cargo test", offered),
        r#">>> {"type":"control_response","response":{"subtype":"success","request_id":"perm-2","response":{"behavior":"allow","updatedInput":{"command":"cargo test"},"updatedPermissions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test"}],"behavior":"allow","destination":"session"}]}}}"#.into(),
        result(),
        "### eof".into(),
    ]
    .join("\n");
    let live = Live::new(&[&script]);
    let (session_id, _) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    live.sent(&session_id, INIT);
    let mut app = App::new(&live);
    assert_eq!(
        app.act(send(session, "test it", SendMode::Queue)),
        done(None)
    );
    let open = |provider: &str| {
        wait_until("the approval request", || {
            live.live_state(&session_id)
                .open_requests
                .iter()
                .any(|r| r.id.provider == provider)
        });
        RequestId {
            run: RunSeq(1),
            provider: provider.into(),
        }
    };
    let request = open("perm-1");
    assert_eq!(
        app.act(Action::ApproveAlways {
            session,
            request: request.clone(),
            from: None,
        }),
        rejected(Rejection::NotFound {})
    );
    assert_eq!(
        app.act(Action::Approve {
            session,
            request,
            mode: None,
            from: None,
            chat: None,
        }),
        done(None)
    );
    let request = open("perm-2");
    assert_eq!(
        app.act(Action::ApproveAlways {
            session,
            request: request.clone(),
            from: None,
        }),
        done(None)
    );
    // One answer per request, whichever button.
    assert_eq!(
        app.act(Action::Approve {
            session,
            request,
            mode: None,
            from: None,
            chat: None,
        }),
        rejected(Rejection::AlreadyResolved {})
    );
    wait_until("the turn to end", || {
        let state = live.live_state(&session_id);
        state.last_turn.is_some() && state.turn == TurnState::Idle {}
    });
}

/// A turn that runs until a steer lands in it, then one turn for the
/// prompt left on the queue.
fn queue_script() -> String {
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    [
        format!(">>> {INIT}"),
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#.into(),
        format!(">>> {}", user_line(&u(1), "first")),
        system_init(),
        replay(&u(1), "first"),
        assistant("msg_1", "working"),
        format!(">>> {}", user_line(&u(2), "four")),
        replay(&u(2), "four"),
        assistant("msg_2", "steered"),
        result(),
        format!(">>> {}", user_line(&u(3), "one")),
        replay(&u(3), "one"),
        assistant("msg_3", "done"),
        result(),
        "### eof".into(),
    ]
    .join("\n")
}

/// Queued prompts are removed or sent now as a steer, each receipt-backed,
/// until they go to the agent.
#[test]
fn queued_prompts_are_sent_now_or_removed() {
    let live = Live::new(&[&queue_script()]);
    let (session_id, _) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    live.sent(&session_id, INIT);
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Live { session });
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("the first turn", || {
        matches!(live.live_state(&session_id).turn, TurnState::Running { .. })
    });
    let mut ids = Vec::new();
    for text in ["one", "two", "three", "four"] {
        let id = rampant_client::new_action_id();
        assert_eq!(
            app.act_as(id, send(session, text, SendMode::Queue)),
            done(None)
        );
        ids.push(id);
    }
    let [one, two, three, four] = ids[..] else {
        unreachable!()
    };
    let queued = |app: &App| -> Vec<String> {
        app.live(handle)
            .unwrap()
            .queued
            .into_iter()
            .map(|q| q.text)
            .collect()
    };

    // Removed, published before the ack; a retry gets its receipt, another
    // action finds nothing.
    let remove = rampant_client::new_action_id();
    let action = Action::RemoveQueued {
        session,
        prompt: two,
    };
    assert_eq!(app.act_as(remove, action.clone()), done(None));
    assert_eq!(queued(&app), ["one", "three", "four"]);
    assert_eq!(app.act_as(remove, action.clone()), done(None));
    assert_eq!(app.act(action), rejected(Rejection::NotFound {}));

    assert_eq!(
        app.act(Action::RemoveQueued {
            session,
            prompt: three
        }),
        done(None)
    );
    assert_eq!(queued(&app), ["one", "four"]);

    // Sent now: it steers the running turn ahead of the older prompt; the
    // script fails on any other order.
    assert_eq!(
        app.act(Action::SendQueuedNow {
            session,
            prompt: four
        }),
        done(None)
    );
    wait_until("both prompts to run", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == 2)
    });
    assert_eq!(
        user_texts(&live.timeline(&session_id)),
        ["first", "four", "one"]
    );
    // Gone to the agent, they are resolved.
    for action in [
        Action::SendQueuedNow {
            session,
            prompt: one,
        },
        Action::RemoveQueued {
            session,
            prompt: four,
        },
        Action::EditQueued {
            session,
            prompt: one,
        },
    ] {
        assert_eq!(app.act(action), rejected(Rejection::AlreadyResolved {}));
    }
}

#[test]
fn claude_interaction_dialog_and_form_are_typed_and_private() {
    use rampant_protocol::interaction::{Decision, Kind};
    let u = "00000000-0000-4000-8000-000000000001";
    let script=[
        format!(">>> {}",user_line(u,"test it")),system_init(),replay(u,"test it"),
        r#"{"type":"control_response","response":{"request_id":"rampant-example","subtype":"success","pending_elicitation_requests":[{"url":"private-form"}],"response":{"user_output_styles_dir":"/fixture/output-styles"}}}"#.into(),
        r#"{"type":"control_response","response":{"request_id":"rampant-test","subtype":"error","error":"unavailable","pending_user_dialog_requests":[{"payload":"private-form"}]}}"#.into(),
        r#"{"type":"control_request","request_id":"other","request":{"subtype":"request_user_dialog","dialog_kind":"unknown","payload":{}}}"#.into(),
        r#"{"type":"control_request","request_id":"resume","request":{"subtype":"request_user_dialog","dialog_kind":"resume_return","payload":{"sessionAgeMinutes":30,"estimatedTokens":200000,"hasPrecomputedSummary":true}}}"#.into(),
        r#">>> {"type":"control_response","response":{"request_id":"resume","subtype":"success","response":{"behavior":"completed","result":"continue"}}}"#.into(),
        r#"{"type":"control_request","request_id":"fallback","request":{"subtype":"request_user_dialog","dialog_kind":"refusal_fallback_prompt","payload":{"originalModel":"model-a","fallbackModel":"model-b","guidanceText":"private-guidance"}}}"#.into(),
        r#">>> {"type":"control_response","response":{"request_id":"fallback","subtype":"success","response":{"behavior":"completed","result":"retry_fallback"}}}"#.into(),
        r#"{"type":"control_request","request_id":"form","request":{"subtype":"elicitation","mcp_server_name":"docs","message":"private-form","requested_schema":{"type":"object","properties":{"pick":{"type":"boolean"}},"required":["pick"]}}}"#.into(),
        r#">>> {"type":"control_response","response":{"request_id":"form","subtype":"success","response":{"action":"accept","content":{"pick":false}}}}"#.into(),
        r#"{"type":"control_response","response":{"request_id":"form","subtype":"success","response":{"action":"accept","content":{"pick":false}}}}"#.into(),
        result(),"### eof".into()
    ].join("\n");
    let live = Live::new(&[&script]);
    let (id, run) = live.new_session();
    let session = id.parse().unwrap();
    let mut app = App::new(&live);
    assert_eq!(
        app.act(send(session, "test it", SendMode::Queue)),
        done(None)
    );
    let current = || {
        live.live_state(&id)
            .open_requests
            .first()
            .map(|r| r.id.clone())
    };
    wait_until("resume prompt", || current().is_some());
    let first = current().unwrap();
    let fetch = |decision| FetchReq::Interaction {
        session,
        request: first.clone(),
        decision,
    };
    let Ok(FetchBody::Interaction {
        prompt: Some(prompt),
        ..
    }) = app.fetch(fetch(Decision::Inspect))
    else {
        panic!("missing resume prompt")
    };
    assert!(matches!(prompt.kind, Kind::Dialog(_)));
    assert!(
        app.fetch(fetch(Decision::Choose("unexpected".into())))
            .is_err()
    );
    app.fetch(fetch(Decision::Choose("continue".into())))
        .unwrap();
    wait_until("fallback prompt", || {
        current().is_some_and(|id| id != first)
    });
    let fallback = current().unwrap();
    let choose = |decision| FetchReq::Interaction {
        session,
        request: fallback.clone(),
        decision,
    };
    let Ok(FetchBody::Interaction {
        prompt: Some(prompt),
        ..
    }) = app.fetch(choose(Decision::Inspect))
    else {
        panic!("missing fallback prompt")
    };
    for text in ["model-a", "model-b", "private-guidance"] {
        assert!(prompt.message.contains(text));
    }
    assert!(
        app.fetch(choose(Decision::Choose("continue".into())))
            .is_err()
    );
    app.fetch(choose(Decision::Choose("retry_fallback".into())))
        .unwrap();
    wait_until("form prompt", || current().is_some_and(|id| id != fallback));
    app.fetch(FetchReq::Interaction {
        session,
        request: current().unwrap(),
        decision: Decision::Submit(serde_json::json!({"pick":false})),
    })
    .unwrap();
    wait_until("submitted", || live.live_state(&id).last_turn_end.is_some());
    for file in [IN_LOG, session_dir::OUT, "err.bin"] {
        let bytes = fs::read(live.dir(&id, &run).join(file)).unwrap();
        let data = String::from_utf8_lossy(&bytes);
        assert!(
            !data.contains("private-form")
                && !data.contains("pick")
                && !data.contains("private-guidance")
                && !data.contains("retry_fallback")
        );
        if file == session_dir::OUT {
            assert!(data.contains("/fixture/output-styles"));
        }
    }
}

#[test]
fn claude_interaction_does_not_wait_for_mcp_status() {
    use rampant_protocol::interaction::Decision;
    let u = "00000000-0000-4000-8000-000000000001";
    let script=[
        format!(">>> {}",user_line(u,"test it")),system_init(),replay(u,"test it"),
        r#">>> {"type":"control_request","request_id":"poll","request":{"subtype":"mcp_status","liveReply":true}}"#.into(),
        r#"{"type":"control_request","request_id":"private","request":{"subtype":"elicitation","mcp_server_name":"docs","message":"Continue?"}}"#.into(),
        r#">>> {"type":"control_response","response":{"request_id":"private","subtype":"success","response":{"action":"decline"}}}"#.into(),
        r#"{"type":"control_response","response":{"request_id":"poll","subtype":"success","response":{"mcpServers":[]}}}"#.into(),
        result(),"### eof".into()
    ].join("\n");
    let live = Live::new(&[&script]);
    let (id, _) = live.new_session();
    let session = id.parse().unwrap();
    let mut app = App::new(&live);
    assert_eq!(
        app.act(send(session, "test it", SendMode::Queue)),
        done(None)
    );
    wait_until("running", || {
        matches!(
            live.live_state(&id).turn,
            rampant_model::TurnState::Running { .. }
        )
    });
    let poll = app.ask(FetchReq::Mcp {
        session,
        run: RunSeq(1),
        sign_in: None,
        callback: None,
    });
    wait_until("private request", || {
        !live.live_state(&id).open_requests.is_empty()
    });
    let request = live.live_state(&id).open_requests[0].id.clone();
    let answer = app.ask(FetchReq::Interaction {
        session,
        request,
        decision: Decision::Decline,
    });
    assert!(app.answers(&[poll, answer]).iter().all(Result::is_ok));
}

#[test]
fn claude_interaction_open_is_private_and_cancel_is_not_acceptance() {
    use rampant_protocol::interaction::Decision;
    let u = "00000000-0000-4000-8000-000000000001";
    let script=[
        format!(">>> {}",user_line(u,"test it")),system_init(),replay(u,"test it"),
        r#"{"type":"control_request","request_id":"auth","request":{"subtype":"elicitation","mcp_server_name":"docs","mode":"url","elicitation_id":"e","message":"private-url","url":"https://login.example.invalid/?state=private-url"}}"#.into(),
        r#">>> {"type":"control_response","response":{"request_id":"auth","subtype":"success","response":{"action":"cancel"}}}"#.into(),
        result(),"### eof".into()
    ].join("\n");
    let live = Live::new(&[&script]);
    let (id, run) = live.new_session();
    let session = id.parse().unwrap();
    let mut app = App::new(&live);
    assert_eq!(
        app.act(send(session, "test it", SendMode::Queue)),
        done(None)
    );
    wait_until("URL prompt", || {
        !live.live_state(&id).open_requests.is_empty()
    });
    let request = live.live_state(&id).open_requests[0].id.clone();
    let fetch = |decision| FetchReq::Interaction {
        session,
        request: request.clone(),
        decision,
    };
    let Ok(FetchBody::Interaction {
        prompt: Some(prompt),
        browser: None,
    }) = app.fetch(fetch(Decision::Inspect))
    else {
        panic!("missing browser prompt")
    };
    assert_eq!(prompt.message, "https://login.example.invalid");
    assert!(app.fetch(fetch(Decision::Allow)).is_err());
    let Ok(FetchBody::Interaction {
        browser: Some(browser),
        ..
    }) = app.fetch(fetch(Decision::Open))
    else {
        panic!("missing handoff")
    };
    assert!(browser.as_str().contains("private-url"));
    app.fetch(fetch(Decision::Cancel)).unwrap();
    wait_until("cancelled", || live.live_state(&id).last_turn_end.is_some());
    assert!(app.fetch(fetch(Decision::Open)).is_err());
    for file in [IN_LOG, session_dir::OUT, "err.bin"] {
        let bytes = fs::read(live.dir(&id, &run).join(file)).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private-url"));
    }
}

#[test]
fn claude_mcp_status_and_login_are_private() {
    use rampant_protocol::McpStatus;
    let live = Live::new(&["### respond"]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let handle = app.subscribe(Topic::Live { session });
    assert_eq!(
        app.act(send(session, "MCP fixture", SendMode::Queue)),
        done(None)
    );
    wait_until("Claude to answer", || {
        live.live_state(&session.to_string())
            .last_turn_end
            .is_some()
    });
    let request = |sign_in| FetchReq::Mcp {
        session,
        run: RunSeq(1),
        sign_in,
        callback: None,
    };
    assert_eq!(
        app.fetch(request(None)),
        Ok(FetchBody::Mcp {
            browser: None,
            callback_expected: false
        })
    );
    app.wait("Claude's MCP list", |a| {
        a.live(handle).is_some_and(|s| s.mcp.len() == 4)
    });
    let rows = app.live(handle).unwrap().mcp;
    assert_eq!(
        rows.iter().map(|r| r.status).collect::<Vec<_>>(),
        [
            McpStatus::NeedsSignIn,
            McpStatus::NeedsSignIn,
            McpStatus::Connecting,
            McpStatus::Failed
        ]
    );
    assert_eq!(
        rows.iter().map(|r| r.account).collect::<Vec<_>>(),
        [false, true, false, false]
    );
    assert!(app.fetch(request(Some(rows[2].key.clone()))).is_err());
    let Ok(FetchBody::Mcp {
        browser: Some(browser),
        callback_expected: true,
    }) = app.fetch(request(Some(rows[0].key.clone())))
    else {
        panic!("missing browser handoff")
    };
    assert!(browser.as_str().contains("private-fixture"));
    assert!(!format!("{browser:?}{rows:?}").contains("private-fixture"));
    let callback = |key| FetchReq::Mcp {
        session,
        run: RunSeq(1),
        sign_in: Some(key),
        callback: Some(
            rampant_protocol::BrowserAuth::try_from(
                "http://127.0.0.1:7777/callback?code=private-fixture".to_owned(),
            )
            .unwrap(),
        ),
    };
    assert!(app.fetch(callback(rows[2].key.clone())).is_err());
    let redirect = callback(rows[0].key.clone());
    assert!(!format!("{redirect:?}").contains("private-fixture"));
    assert!(app.fetch(redirect.clone()).is_ok());
    assert!(app.fetch(redirect).is_err());
    assert_eq!(
        app.fetch(request(Some(rows[0].key.clone()))),
        Ok(FetchBody::Mcp {
            browser: None,
            callback_expected: false
        })
    );
    app.wait("silent login to reconnect", |a| {
        a.live(handle)
            .is_some_and(|s| s.mcp[0].status == McpStatus::Connecting)
    });
    let results = app.fetch_all(vec![request(None), request(None)]);
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    app.wait("Claude connected", |a| {
        a.live(handle)
            .is_some_and(|s| s.mcp[0].status == McpStatus::Connected)
    });
    for file in [IN_LOG, session_dir::OUT] {
        let bytes = fs::read(live.dir(&session.to_string(), "1").join(file)).unwrap();
        let data = String::from_utf8_lossy(&bytes);
        assert!(!data.contains("private-fixture") && !data.contains("rampant-private-"));
    }
}

/// The composer recalls the prompts sent to the sessions it names, each
/// session's newest first, a repeated or blank prompt once.
#[test]
fn prompt_history_lists_sessions_prompts_newest_first() {
    let live = Live::new(&["### respond"; 4]);
    let mut app = App::new(&live);
    let own = new_session(&live, &mut app);
    let other = new_session(&live, &mut app);
    for (session, n, text) in [
        (other, 1, "older elsewhere"),
        (own, 1, "first"),
        (own, 2, "second\nline"),
        (own, 3, "first"),
        (other, 2, "second\nline"),
    ] {
        assert_eq!(app.act(send(session, text, SendMode::Queue)), done(None));
        let id = session.to_string();
        wait_until("the turn to end", || {
            let state = live.live_state(&id);
            state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n == n)
        });
    }
    let recall = |app: &mut App, sessions: Vec<SessionId>, limit| match app
        .fetch(FetchReq::PromptHistory { sessions, limit })
    {
        Ok(FetchBody::PromptHistory { prompts }) => prompts,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        recall(&mut app, vec![own, other], 10),
        ["first", "second\nline", "older elsewhere"]
    );
    assert_eq!(recall(&mut app, vec![own, other], 1), ["first"]);
    assert_eq!(
        recall(&mut app, vec![other], 10),
        ["second\nline", "older elsewhere"]
    );
}

/// A mode and effort chosen before the first prompt reach Claude ahead of
/// it, so its turn starts in them; another mode chosen later goes to the
/// next turn. Only the harness's own modes and efforts are taken.
#[test]
fn mode_and_effort_choices_reach_the_agent_before_its_next_turn() {
    let live = Live::new(&["### respond"]);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let session = new_session(&live, &mut app);
    let session_id = session.to_string();
    let mode = |mode| Action::SetMode { session, mode };
    let effort = |effort: &str| Action::SetEffort {
        session,
        effort: effort.into(),
        picked: false,
    };

    assert_eq!(app.act(mode(rampant_model::AgentMode::Plan)), done(None));
    assert_eq!(app.act(effort("high")), done(None));
    assert_eq!(
        app.act(effort("extreme")),
        rejected(Rejection::Unsupported {})
    );
    app.wait("the choices published", |app| {
        app.summary(index, session).is_some_and(|s| {
            s.mode == Some(rampant_model::AgentMode::Plan) && s.effort.as_deref() == Some("high")
        })
    });
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("the first turn to end in plan mode", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {}
            && state.last_turn.is_some_and(|t| t.n == 1)
            && state.mode.as_deref() == Some("plan")
            && state.effort.as_deref() == Some("high")
    });
    let writes: Vec<String> = accepted(&live, &session_id, "1")
        .into_iter()
        .map(|(_, p)| String::from_utf8_lossy(&p).into_owned())
        .collect();
    let at = |needles: &[&str]| {
        writes
            .iter()
            .position(|w| needles.iter().all(|n| w.contains(n)))
    };
    let prompt = at(&[r#""type":"user""#]).expect("the prompt");
    let plan = at(&["set_permission_mode", r#""mode":"plan""#]);
    assert!(plan.is_some_and(|i| i < prompt), "{writes:?}");
    let high = at(&["apply_flag_settings", r#""effortLevel":"high""#]);
    assert!(high.is_some_and(|i| i < prompt), "{writes:?}");

    // Given, the choices are the agent's to report.
    app.wait("the choices given", |app| {
        app.summary(index, session)
            .is_some_and(|s| s.mode.is_none() && s.effort.is_none())
    });
    assert_eq!(
        app.act(mode(rampant_model::AgentMode::AcceptEdits)),
        done(None)
    );
    assert_eq!(
        app.act(send(session, "second", SendMode::Queue)),
        done(None)
    );
    wait_until("the second turn to end accepting edits", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {}
            && state.last_turn.is_some_and(|t| t.n == 2)
            && state.mode.as_deref() == Some("acceptEdits")
    });
    // Each choice went to the run once.
    let modes = accepted(&live, &session_id, "1")
        .into_iter()
        .filter(|(_, p)| String::from_utf8_lossy(p).contains("set_permission_mode"))
        .count();
    assert_eq!(modes, 2);
}

fn stopped_auto(refuse: bool) -> (Live, App, SessionId, String) {
    use rampant_client::ctl::{Request, Response};
    use rampant_model::{AgentMode, RunState};
    let live = Live::new(&["### respond"; 4]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let id = session.to_string();
    if refuse {
        assert_eq!(
            app.act(send(session, "before", SendMode::Queue)),
            done(None)
        );
        wait_until("the first turn", || {
            let state = live.live_state(&id);
            state.last_turn.is_some() && state.turn == TurnState::Idle {}
        });
        fs::write(
            live.fake.path().join("settings.json"),
            r#"{"permissions":{"disableAutoMode":"disable"}}"#,
        )
        .unwrap();
    }
    assert_eq!(
        app.act(Action::SetMode {
            session,
            mode: AgentMode::Auto
        }),
        done(None)
    );
    if !refuse {
        assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    }
    wait_until("Auto", || {
        let state = live.live_state(&id);
        if refuse {
            return state.auto_unavailable.is_some();
        }
        state.last_turn.is_some()
            && state.turn == TurnState::Idle {}
            && state.mode.as_deref() == Some("auto")
    });
    assert!(matches!(
        live.ctl(Request::StopRun {
            session_id: id.clone(),
            run_id: "1".into()
        }),
        Response::StopRequested(_)
    ));
    wait_until("stopped", || {
        matches!(live.live_state(&id).run, RunState::Ended { .. })
            && live
                .env
                .db()
                .query_row(
                    "SELECT completed_ms IS NOT NULL FROM stop_intents WHERE session_id = ?1",
                    [&id],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
    });
    (live, app, session, id)
}

#[test]
fn claude_takes_auto_on_launch_and_resume_and_can_leave_it_mid_turn() {
    use rampant_model::{AgentMode, RunState};
    let (live, mut app, session, id) = stopped_auto(false);
    let mode = |mode| Action::SetMode { session, mode };
    assert_eq!(app.act(send(session, "work", SendMode::Queue)), done(None));
    let working_in = |mode| {
        let state = live.live_state(&id);
        matches!(state.run, RunState::Running { run: RunSeq(2) })
            && matches!(state.turn, TurnState::Running { .. })
            && state.mode.as_deref() == Some(mode)
    };
    wait_until("the resumed turn in Auto", || working_in("auto"));
    for (mode_name, expected) in [(AgentMode::Default, "default"), (AgentMode::Auto, "auto")] {
        assert_eq!(app.act(mode(mode_name)), done(None));
        wait_until("Claude to switch during the turn", || working_in(expected));
    }
}

/// A session in plan mode with its agent asking to carry out a plan:
/// the plan's request.
fn proposed_plan(live: &Live, app: &mut App, session: SessionId) -> RequestId {
    let session_id = session.to_string();
    let plan = Action::SetMode {
        session,
        mode: rampant_model::AgentMode::Plan,
    };
    assert_eq!(app.act(plan), done(None));
    assert_eq!(app.act(send(session, "plan", SendMode::Queue)), done(None));
    wait_until("the plan's approval", || {
        let state = live.live_state(&session_id);
        state.mode.as_deref() == Some("plan") && !state.open_requests.is_empty()
    });
    live.live_state(&session_id).open_requests[0].id.clone()
}

/// The resolution of the transcript's request `request`, once it has one.
fn resolution_of(live: &Live, session: &str, request: &RequestId) -> Option<Resolution> {
    live.timeline(session)
        .into_iter()
        .find_map(|(_, item)| match item.body {
            rampant_model::ItemBody::Request { id, resolution, .. } if id == *request => resolution,
            _ => None,
        })
}

/// Feedback on a plan keeps Claude in plan mode: it revises the plan by
/// it and asks again, and approving the revision leaves plan mode.
#[test]
fn feedback_on_a_plan_keeps_planning() {
    let live = Live::new(&["### respond"]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    let session_id = session.to_string();
    let first = proposed_plan(&live, &mut app, session);
    let deny = Action::Deny {
        session,
        request: first.clone(),
        message: Some("Add a test step.".into()),
        from: None,
        chat: None,
    };
    assert_eq!(app.act(deny), done(None));
    wait_until("the revised plan", || {
        let state = live.live_state(&session_id);
        state.mode.as_deref() == Some("plan") && state.open_requests.iter().any(|r| r.id != first)
    });
    let revised = live.live_state(&session_id).open_requests[0].clone();
    assert!(
        matches!(&revised.req, rampant_model::Request::Approval { input, .. }
            if input["plan"].as_str().is_some_and(|p| p.contains("Add a test step."))),
        "{revised:?}"
    );
    assert!(matches!(
        resolution_of(&live, &session_id, &first),
        Some(Resolution::Denied { message: Some(m), .. }) if m == "Add a test step."
    ));
    let approve = Action::Approve {
        session,
        request: revised.id,
        mode: None,
        from: None,
        chat: None,
    };
    assert_eq!(app.act(approve), done(None));
    wait_until("plan mode left", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.mode.as_deref() == Some("default")
    });
}

/// Approving a plan takes Claude out of plan mode, and spends the choice
/// of it: the session shows no mode chosen, and its next run isn't put
/// back in plan mode.
#[test]
fn approving_a_plan_spends_the_plan_mode_choice() {
    let live = Live::new(&["### respond"]);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let session = new_session(&live, &mut app);
    let session_id = session.to_string();
    let plan = Action::SetMode {
        session,
        mode: rampant_model::AgentMode::Plan,
    };
    assert_eq!(app.act(plan), done(None));
    assert_eq!(app.act(send(session, "plan", SendMode::Queue)), done(None));
    wait_until("the plan's approval", || {
        let state = live.live_state(&session_id);
        state.mode.as_deref() == Some("plan") && !state.open_requests.is_empty()
    });
    let request = live.live_state(&session_id).open_requests[0].id.clone();
    assert_eq!(
        app.act(Action::Approve {
            session,
            request,
            mode: None,
            from: None,
            chat: None,
        }),
        done(None)
    );
    wait_until("plan mode left", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.mode.as_deref() == Some("default")
    });
    app.wait("the choice spent", |app| {
        app.summary(index, session)
            .is_some_and(|s| s.mode.is_none())
    });
}

/// A run idle for `agents.idle_stop` is stopped without archiving its
/// session, which still shows as idle with nothing in its timeline to
/// mark the stop; the next prompt resumes its provider session in a new
/// run. A run that hasn't idled that long, or whose turn runs, is left.
#[test]
fn an_idle_run_is_stopped_and_the_next_prompt_resumes_it() {
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let transcript = format!("$FAKE_CLAUDE_DIR/projects/-tmp-project/{SID}.jsonl");
    let first = format!(
        ">>> {INIT}\n{}\n>>> {}\n{}\n{}\n### append {transcript} {}\n{}\n{}\n### hang\n",
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#,
        user_line(&u(1), "remember 7"),
        system_init().replace(r#""cwd":"/tmp""#, r#""cwd":"/tmp/project""#),
        replay(&u(1), "remember 7"),
        format_args!(r#"{{"type":"user","sessionId":"{SID}","uuid":"{}"}}"#, u(1)),
        assistant("msg_1", "noted"),
        result(),
    );
    let second = format!(
        "### args --resume {SID}\n>>> {}\n{}\n{}\n{}\n### hang\n",
        user_line(&u(2), "what was it"),
        replay(&u(2), "what was it"),
        assistant("msg_2", "7"),
        result()
    );
    let live = Live::new(&[&first, &second]);
    let (session_id, _) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    live.sent(&session_id, INIT);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let idle_stop = |now_ms| match live.ctl(rampant_client::ctl::Request::IdleStop {
        now_ms: Some(now_ms),
    }) {
        rampant_client::ctl::Response::IdleStopped(stopped) => stopped,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        app.act(send(session, "remember 7", SendMode::Queue)),
        done(None)
    );
    wait_until("the first turn to end", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some()
    });
    let ended = live.live_state(&session_id).last_turn_end.unwrap().at_ms;
    let hour = 3_600_000;
    assert!(idle_stop(ended + hour - 1).is_empty());
    assert_eq!(idle_stop(ended + hour), [session_id.as_str()]);
    wait_until("the run to end", || {
        matches!(
            live.live_state(&session_id).run,
            rampant_model::RunState::Ended {
                outcome: rampant_model::RunOutcome::IdleStopped {},
                ..
            }
        )
    });
    app.wait("the row to show the session stopped while idle", |app| {
        app.summary(index, session).is_some_and(|s| {
            matches!(
                s.status,
                rampant_protocol::SessionStatus::Ended {
                    outcome: rampant_model::RunOutcome::IdleStopped {},
                    stopped: false,
                    ..
                }
            ) && s.stop.is_none()
                && s.effective_attention
                    .as_ref()
                    .is_none_or(|a| a.reason == rampant_protocol::AttentionReason::TurnCompleted {})
                && s.disposition.is_none()
        })
    });
    assert!(
        !live
            .timeline(&session_id)
            .iter()
            .any(|(_, i)| matches!(i.body, ItemBody::Notice { .. })),
        "the stop shows nowhere in the timeline"
    );
    // An ended run isn't stopped again.
    assert!(idle_stop(ended + 2 * hour).is_empty());

    assert_eq!(
        app.act(send(session, "what was it", SendMode::Queue)),
        done(None)
    );
    wait_until("the resumed turn to end", || {
        let state = live.live_state(&session_id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.run == RunSeq(2))
    });
    assert_eq!(
        user_texts(&live.timeline(&session_id)),
        ["remember 7", "what was it"]
    );
}

/// A turn a rate limit fails, then one turn for the prompt `next`, if any:
/// either answers with `reply`, or fails again.
fn limited_script(next: Option<&str>, reply: Option<&str>) -> String {
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let rejected = format!(
        r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"rejected","resetsAt":{LIMIT_RESETS_AT}}},"session_id":"{SID}"}}"#
    );
    let failed = format!(
        r#"{{"type":"result","subtype":"success","is_error":true,"result":"API Error: rate limited","terminal_reason":"completed","num_turns":1,"session_id":"{SID}"}}"#
    );
    let mut s = format!(
        ">>> {INIT}\n{}\n>>> {}\n{}\n{}\n{rejected}\n{failed}\n",
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#,
        user_line(&u(1), "go"),
        system_init(),
        replay(&u(1), "go"),
    );
    if let Some(next) = next {
        s += &format!(">>> {}\n{}\n", user_line(&u(2), next), replay(&u(2), next));
        s += &match reply {
            Some(reply) => format!("{}\n{}\n", assistant("msg_2", reply), result()),
            None => format!("{failed}\n"),
        };
    }
    s + "### hang\n"
}

/// When [`limited_script`]'s limit resets, in seconds: 2100-01-01.
const LIMIT_RESETS_AT: i64 = 4_102_444_800;

/// Turns a rate limit failed are continued by rampant once it resets, a few
/// seconds apart and once each, unless the session is snoozed or the user
/// sent anything since.
#[test]
fn turns_a_rate_limit_failed_are_continued_once_it_resets() {
    let text = rampant_daemon::auto_continue::TEXT;
    let continued = limited_script(Some(text), Some("continuing"));
    let user_sent = limited_script(Some("again"), None);
    let live = Live::new(&[&continued, &continued, &user_sent]);
    let mut app = App::new(&live);
    let auto_continue = |now_ms| match live.ctl(rampant_client::ctl::Request::AutoContinue {
        now_ms: Some(now_ms),
    }) {
        rampant_client::ctl::Response::AutoContinued(session) => session,
        other => panic!("{other:?}"),
    };
    let failed = |session: &str, n: u32| {
        wait_until("the limit to fail the turn", || {
            let state = live.live_state(session);
            state.turn == TurnState::Idle {}
                && state.rate_limit_rejection.is_some()
                && state.last_turn_end.is_some_and(|end| {
                    end.turn.n == n
                        && matches!(end.outcome, rampant_model::TurnOutcome::Error { .. })
                })
        });
    };
    // One at a time: fake-claude plays the scripts in the order their
    // processes start.
    let mut sessions = Vec::new();
    for _ in 0..3 {
        let (session_id, _) = live.new_session();
        live.sent(&session_id, INIT);
        let session: SessionId = session_id.parse().unwrap();
        assert_eq!(app.act(send(session, "go", SendMode::Queue)), done(None));
        failed(&session_id, 1);
        sessions.push(session_id);
    }
    let user_sent = &sessions[2];
    assert_eq!(
        app.act(send(user_sent.parse().unwrap(), "again", SendMode::Queue)),
        done(None)
    );
    failed(user_sent, 2);

    let reset = LIMIT_RESETS_AT * 1000;
    let slack = 10_000;
    assert_eq!(auto_continue(reset + slack - 1), None, "too soon");
    let first = auto_continue(reset + slack).expect("one continued");
    assert_eq!(auto_continue(reset + slack + 4_999), None, "staggered");
    let other = if first == sessions[0] {
        &sessions[1]
    } else {
        &sessions[0]
    };
    assert!(first == sessions[0] || first == sessions[1], "{first}");
    let snoozed: SessionId = other.parse().unwrap();
    assert_eq!(
        app.act(Action::Snooze {
            session: snoozed,
            until: rampant_protocol::SnoozeUntil::UntilNeeded {},
        }),
        done(None)
    );
    assert_eq!(auto_continue(reset + slack + 5_000), None, "snoozed");
    assert_eq!(app.act(Action::Wake { session: snoozed }), done(None));
    assert_eq!(auto_continue(reset + slack + 5_001).as_ref(), Some(other));
    for session in &sessions[..2] {
        wait_until("the continued turn to end", || {
            live.live_state(session)
                .last_turn_end
                .is_some_and(|end| end.turn.n == 2)
        });
        let sent: Vec<_> = live
            .timeline(session)
            .into_iter()
            .filter_map(|(_, item)| match item.body {
                ItemBody::UserMessage { text, source, .. } => Some((text, source)),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            [
                ("go".to_owned(), None),
                (
                    text.to_owned(),
                    Some(PromptSource::Rampant {
                        reason: RampantSource::RateLimit {}
                    })
                )
            ]
        );
    }
    // Each was continued once, and the session the user sent to not at all.
    assert_eq!(auto_continue(reset + slack + 60_000), None);
}

fn heartbeat(session: SessionId, cadence: rampant_protocol::HeartbeatCadence) -> Action {
    Action::AddHeartbeat {
        session,
        prompt: "Check CI.".into(),
        name: None,
        cadence,
        expires_in_ms: None,
        max_runs: None,
        from: None,
    }
}

fn heartbeats(app: &mut App, session: SessionId) -> Vec<rampant_protocol::Heartbeat> {
    match app.fetch(FetchReq::Heartbeats { session }) {
        Ok(rampant_protocol::FetchBody::Heartbeats { heartbeats }) => heartbeats,
        other => panic!("{other:?}"),
    }
}

/// A turn that waits for a steer, then one for whatever prompt follows:
/// what a wake waits behind and then goes in as.
fn wake_script() -> String {
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    format!(
        ">>> {INIT}\n{}\n>>> {}\n{}\n{}\n{}\n>>> {}\n{}\n{}\n{}\n### prompt {}\n{}\n{}\n{}\n### hang\n",
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}"#,
        user_line(&u(1), "first"),
        system_init(),
        replay(&u(1), "first"),
        assistant("msg_1", "working"),
        user_line(&u(2), "steer"),
        replay(&u(2), "steer"),
        assistant("msg_2", "steered"),
        result(),
        u(3),
        replay(&u(3), "wake"),
        assistant("msg_3", "woke"),
        result(),
    )
}

#[test]
fn ci_watch_wakes_once_after_busy_turn() {
    use rampant_client::ctl::{Request as Ctl, Response};
    use rampant_protocol::{CiCommand, FetchBody};
    let stub = tempfile::tempdir().unwrap();
    let gh = stub.path().join("gh");
    link_script(
        &gh,
        r#"#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
 *'pullRequests(headRefName:$branch'*) echo '{"data":{"repository":{"pullRequests":{"pageInfo":{"hasNextPage":false},"nodes":[{"number":7,"headRepository":{"nameWithOwner":"acme/widget"}}]}}}}';;
 *'pullRequest(number:7)'*) echo read >> reads
 if mv hold reading 2>/dev/null; then
   cat reading
   while test -e reading; do sleep 0.02; done
 else
   cat answer
 fi;;
 *) echo '{}';;
esac
"#,
    );
    let answer = |state: &str, conclusion: &str| {
        let data = serde_json::json!({"data":{"repository":{"pullRequest":{"state":"OPEN","headRefOid":"a".repeat(40),"statusCheckRollup":{"state":state,"contexts":{"totalCount":1,"pageInfo":{"hasNextPage":false},"nodes":[{"name":"linux","checkSuite":{"id":"suite"},"id":"run","status":if state=="PENDING"{"IN_PROGRESS"}else{"COMPLETED"},"conclusion":conclusion}]}}}}}});
        fs::write(stub.path().join("answer"), data.to_string()).unwrap();
    };
    answer("PENDING", "");
    let mut live = Live::with_config(
        &[&wake_script(), &wake_script()],
        &[
            (
                rampant_daemon::publish::pr::GH_BIN_ENV,
                Box::leak(gh.to_str().unwrap().to_string().into_boxed_str()),
            ),
            ("RAMPANT_TEST_PR_UNIT_MS", "10"),
        ],
        "",
    );
    let cwd = live.env.home.path().canonicalize().unwrap().join("widget");
    fs::create_dir(&cwd).unwrap();
    for args in [
        &["init", "-q", "-b", "feature"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
        &["remote", "add", "origin", "git@github.com:acme/widget.git"],
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&cwd)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(matches!(
        live.ctl(Ctl::ProjectAdd {
            path: cwd.clone(),
            name: None,
        }),
        Response::ProjectAdded { .. }
    ));
    let main = cwd;
    let cwd = main.with_file_name("linked");
    for args in [
        vec!["checkout", "-qb", "main"],
        vec!["worktree", "add", "-q", cwd.to_str().unwrap(), "feature"],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&main)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let nested = cwd.join("nested");
    fs::create_dir(&nested).unwrap();
    let Response::SessionStarted { session_id, .. } = live.ctl(Ctl::SessionNew {
        cwd: nested.clone(),
        harness: rampant_model::Harness::Claude,
        ask_approvals: false,
    }) else {
        panic!()
    };
    let session = session_id.parse().unwrap();
    live.sent(&session_id, INIT);
    let mut app = App::new(&live);
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("busy", || {
        matches!(live.live_state(&session_id).turn, TurnState::Running { .. })
    });
    let watch = FetchReq::Ci {
        session,
        command: CiCommand::Watch {
            head: None,
            success: None,
            after_run: None,
            takeover: None,
        },
    };
    let project_file = nested.join(".rampant.yaml");
    let root_file = cwd.join(".rampant.yaml");
    let stop = FetchReq::Ci {
        session,
        command: CiCommand::Stop { generation: None },
    };
    assert!(
        matches!(app.fetch(watch.clone()),Ok(FetchBody::Ci{text}) if text.contains("success false"))
    );
    app.fetch(stop.clone()).unwrap();
    fs::write(main.join(".rampant.yaml"), "ci: {notify_success: true}").unwrap();
    assert!(
        matches!(app.fetch(watch.clone()),Ok(FetchBody::Ci{text}) if text.contains("success true"))
    );
    app.fetch(stop.clone()).unwrap();
    fs::write(&root_file, "ci: {notify_success: true}").unwrap();
    fs::write(&project_file, "ci: {notify_success: [widget]}").unwrap();
    assert!(
        matches!(app.fetch(watch.clone()),Err(rampant_protocol::FetchError::Internal{message}) if message.contains("nested/.rampant.yaml:1: ci.notify_success"))
    );
    fs::write(&project_file, "ci: {notify_success: false}").unwrap();
    let scope = rampant_worktree::config::metadata(&cwd).unwrap();
    fs::write(&scope, r#""""#).unwrap();
    assert!(
        matches!(app.fetch(watch.clone()),Ok(FetchBody::Ci{text}) if text.contains("success true"))
    );
    app.fetch(stop.clone()).unwrap();
    fs::remove_file(scope).unwrap();
    let mut opt_in = watch.clone();
    if let FetchReq::Ci {
        command: CiCommand::Watch { success, .. },
        ..
    } = &mut opt_in
    {
        *success = Some(true)
    }
    assert!(matches!(app.fetch(opt_in),Ok(FetchBody::Ci{text}) if text.contains("success true")));
    app.fetch(stop.clone()).unwrap();
    assert!(
        matches!(app.fetch(watch.clone()),Ok(FetchBody::Ci{text}) if text.contains("success false"))
    );
    app.fetch(stop).unwrap();
    fs::remove_file(&project_file).unwrap();
    fs::remove_file(stub.path().join("reads")).unwrap();
    let result = app.fetch(watch.clone());
    assert!(
        matches!(&result,Ok(FetchBody::Ci{text}) if text.contains("1 running") && text.contains("success true")),
        "{result:?} {}",
        live.log()
    );
    let status = |app: &mut App| match app
        .fetch(FetchReq::Ci {
            session,
            command: CiCommand::Status,
        })
        .unwrap()
    {
        FetchBody::Ci { text } => text,
        _ => panic!(),
    };
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(&cwd)
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    };
    fs::write(&root_file, "ci: {notify_success: false}").unwrap();
    assert!(status(&mut app).contains("success true"));
    fs::write(&root_file, "ci: {notify_success: true}").unwrap();
    std::thread::sleep(Duration::from_millis(180));
    assert_eq!(
        fs::read_to_string(stub.path().join("reads"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    git(&["checkout", "--detach", "-q"]);
    assert!(status(&mut app).contains("paused"));
    fs::remove_file(stub.path().join("answer")).unwrap();
    git(&["checkout", "feature", "-q"]);
    wait_until("outage", || status(&mut app).contains("interrupted"));
    answer("FAILURE", "FAILURE");
    wait_until(
        "pending failure",
        || matches!(app.fetch(FetchReq::Ci{session,command:CiCommand::Status}),Ok(FetchBody::Ci{text}) if text.contains("1 failed")),
    );
    assert!(rampant_prompts(&live.timeline(&session_id)).is_empty());
    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    app.wait("session after restart", |a| {
        a.summary(index, session).is_some()
    });
    assert!(status(&mut app).contains("1 failed"));
    assert_eq!(app.act(send(session, "steer", SendMode::Steer)), done(None));
    wait_until("CI wake", || {
        live.live_state(&session_id)
            .last_turn_end
            .is_some_and(|e| e.turn.n == 2)
    });
    assert!(matches!(
        rampant_prompts(&live.timeline(&session_id)).as_slice(),
        [rampant_model::RampantSource::Ci {}]
    ));
    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    app.wait("session after restart", |a| {
        a.summary(index, session).is_some()
    });
    let generation = || {
        live.env
            .db()
            .query_row("SELECT generation FROM ci_watches", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    let old = generation();
    let mut opt_out = watch.clone();
    if let FetchReq::Ci {
        command: CiCommand::Watch { success, .. },
        ..
    } = &mut opt_out
    {
        *success = Some(false)
    }
    app.fetch(opt_out).unwrap();
    assert!(status(&mut app).contains("success false"));
    app.fetch(watch.clone()).unwrap();
    assert!(status(&mut app).contains("success false"));
    assert!(
        app.fetch(FetchReq::Ci {
            session,
            command: CiCommand::Stop {
                generation: Some(old)
            }
        })
        .is_err()
    );
    let Response::SessionStarted {
        session_id: second, ..
    } = live.ctl(Ctl::SessionNew {
        cwd,
        harness: rampant_model::Harness::Claude,
        ask_approvals: false,
    })
    else {
        panic!()
    };
    let other = second.parse().unwrap();
    let transfer = |takeover| FetchReq::Ci {
        session: other,
        command: CiCommand::Watch {
            head: None,
            success: Some(true),
            after_run: None,
            takeover,
        },
    };
    assert!(app.fetch(transfer(None)).is_err());
    assert!(app.fetch(transfer(Some(second.clone()))).is_err());
    // Hold a stale merge read while another session takes ownership.
    let hold = || {
        fs::write(
            stub.path().join("hold"),
            r#"{"data":{"repository":{"pullRequest":{"state":"MERGED"}}}}"#,
        )
        .unwrap();
        wait_until("blocked GitHub read", || {
            stub.path().join("reading").exists()
        });
    };
    let release = || fs::remove_file(stub.path().join("reading")).unwrap();
    hold();
    assert!(app.fetch(transfer(Some(session_id.clone()))).is_ok());
    release();
    assert_eq!(status(&mut app), "Not watching CI");
    assert_eq!(
        live.env
            .db()
            .query_row(
                "SELECT count(*) FROM ci_notices WHERE text LIKE '%transferred%'",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
        2
    );
    hold();
    let archived = app.act(Action::Archive {
        session: other,
        force: true,
    });
    assert!(matches!(archived, ActResult::Done { .. }), "{archived:?}");
    release();
    assert!(app.fetch(watch.clone()).is_ok());
    fs::write(
        stub.path().join("answer"),
        r#"{"data":{"repository":{"pullRequest":{"state":"MERGED"}}}}"#,
    )
    .unwrap();
    wait_until("merge stops monitoring", || {
        status(&mut app) == "Not watching CI"
    });
    answer("FAILURE", "FAILURE");
    assert!(app.fetch(watch).is_ok());
    assert_eq!(rampant_prompts(&live.timeline(&session_id)).len(), 1);
    hold();
    assert!(
        app.fetch(FetchReq::Ci {
            session,
            command: CiCommand::Stop { generation: None }
        })
        .is_ok()
    );
    release();
    assert_eq!(status(&mut app), "Not watching CI");
}

fn rampant_prompts(items: &[(u64, Item)]) -> Vec<rampant_model::RampantSource> {
    items
        .iter()
        .filter_map(|(_, item)| match &item.body {
            ItemBody::UserMessage {
                source: Some(PromptSource::Rampant { reason }),
                ..
            } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

/// A heartbeat at clock times is due at the next one, keeps its schedule
/// across a restart, and wakes once for the slots missed while the
/// session was busy, its next slot the first one after now.
#[test]
fn a_cron_heartbeat_wakes_at_its_clock_times() {
    use rampant_protocol::{HeartbeatCadence, Repeat};
    let mut live = Live::new(&[&wake_script()]);
    let (session_id, _) = live.new_session();
    let session: SessionId = session_id.parse().unwrap();
    live.sent(&session_id, INIT);
    let mut app = App::new(&live);
    assert_eq!(app.act(send(session, "first", SendMode::Queue)), done(None));
    wait_until("the first turn to run", || {
        matches!(live.live_state(&session_id).turn, TurnState::Running { .. })
    });
    let cron = |cron: &str| HeartbeatCadence::Cron { cron: cron.into() };
    for bad in ["0 0 9 * * 1-5", "0 9 30 2 *", "nope"] {
        assert!(
            matches!(
                app.act(heartbeat(session, cron(bad))),
                ActResult::Rejected {
                    reason: Rejection::BadHeartbeat { .. }
                }
            ),
            "{bad}"
        );
    }
    // An expiry before the first slot would never wake.
    let mut short = heartbeat(session, cron("0 9 * * 1-5"));
    if let Action::AddHeartbeat { expires_in_ms, .. } = &mut short {
        *expires_in_ms = Some(1);
    }
    assert!(matches!(
        app.act(short),
        ActResult::Rejected {
            reason: Rejection::BadHeartbeat { .. }
        }
    ));
    assert!(matches!(
        app.act(heartbeat(session, cron("  0 9  * * 1-5 "))),
        ActResult::Done {
            created: Some(Created::Heartbeat { .. }),
            ..
        }
    ));
    let weekdays = Repeat::Cron {
        cron: "0 9 * * 1-5".into(),
    };
    let next = |after| weekdays.next_after(0, after, &chrono::Local).unwrap();
    let beat = heartbeats(&mut app, session).remove(0);
    assert_eq!(
        beat.cadence,
        cron("0 9 * * 1-5"),
        "stored as written, spaced"
    );
    let first = beat.next_ms.unwrap();
    assert_eq!(first, next(beat.created_ms));

    live.kill9();
    drop(app);
    live.start();
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the snapshot", |app| app.live(handle).is_some());
    let beat = heartbeats(&mut app, session).remove(0);
    assert_eq!(
        (beat.cadence.clone(), beat.next_ms),
        (cron("0 9 * * 1-5"), Some(first))
    );

    // Three weeks of slots pass: one wake, for the first.
    let later = first + 21 * 86_400_000 + 5;
    live.ctl(rampant_client::ctl::Request::Heartbeats {
        now_ms: Some(later),
    });
    let beat = heartbeats(&mut app, session).remove(0);
    assert!(beat.pending_ms == Some(first) || beat.runs == 1, "{beat:?}");
    assert_eq!(beat.next_ms, Some(next(later)));
}

#[test]
fn a_side_chats_link_to_its_parent_is_published_from_its_row() {
    let mut live = Live::new(&[]);
    let mut app = App::new(&live);
    let parent = new_session(&live, &mut app);
    let side = new_session(&live, &mut app);
    drop(app);
    live.kill9();
    let db = live.env.db();
    db.execute(
        "UPDATE sessions SET side_chat_of = ?1, generated_title = 'private tangent' WHERE session_id = ?2",
        [parent.to_string(), side.to_string()],
    )
    .unwrap();
    // A draft keeps it from being discarded as unused on start.
    db.execute(
        "INSERT INTO drafts (session_id, rev, text) VALUES (?1, 1, 'and?')",
        [side.to_string()],
    )
    .unwrap();
    drop(db);
    live.start();
    let mut app = App::new(&live);
    let ix = app.subscribe(Topic::Index {});
    app.wait("both sessions", |app| {
        app.summary(ix, parent).is_some() && app.summary(ix, side).is_some()
    });
    assert_eq!(app.summary(ix, side).unwrap().side_chat_of, Some(parent));
    assert_eq!(app.summary(ix, parent).unwrap().side_chat_of, None);
    assert_eq!(
        app.act(Action::RenameSession {
            session: parent,
            title: format!("ask @session:{side}")
        }),
        done(None)
    );
    app.wait("the parent title", |app| {
        app.summary(ix, parent)
            .and_then(|s| s.title)
            .is_some_and(|t| t.starts_with("ask "))
    });
    assert!(
        !app.summary(ix, parent)
            .unwrap()
            .title
            .unwrap()
            .contains("private tangent")
    );
}

const FLAGGED: &str = "Dangerous rm operation on possibly-empty variable path: $S/*.png in \
     `rm -f $S/*.png` (rewrite it as \"${S:?}\"/*.png or use a literal path)";

/// A Claude session bypassing permissions, or in its default mode, run by
/// the responding fake.
fn flagging(bypass: bool) -> (Live, App, SessionId) {
    let config = match bypass {
        true => "agents:\n  default_mode:\n    claude: bypassPermissions\n",
        false => "",
    };
    let live = Live::with_config(&["### respond"], &[], config);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app);
    (live, app, session)
}

/// The session's requests, oldest first: whether a subagent asked, and how
/// each was answered.
fn requests(live: &Live, session: SessionId) -> Vec<(bool, Option<Resolution>)> {
    (live.timeline(&session.to_string()).into_iter())
        .filter_map(|(_, item)| match item.body {
            ItemBody::Request {
                req, resolution, ..
            } => Some((req.subagent().is_some(), resolution)),
            _ => None,
        })
        .collect()
}

fn ended(live: &Live, session: SessionId) {
    wait_until("the turn to end", || {
        let state = live.live_state(&session.to_string());
        state.last_turn.is_some() && state.turn == TurnState::Idle {}
    });
}

/// Waits for a request to reach the user.
fn asked(live: &Live, session: SessionId) -> RequestId {
    wait_until("the user to be asked", || {
        !live
            .live_state(&session.to_string())
            .open_requests
            .is_empty()
    });
    live.live_state(&session.to_string()).open_requests[0]
        .id
        .clone()
}

/// An answer given before rampantd has passed the message on doesn't
/// overtake it.
#[test]
fn answers_dont_overtake_a_message_still_on_its_way() {
    message_beside_questions(&[("RAMPANT_TEST_STEER_DELAY_MS", "500")]);
}

fn message_beside_questions(vars: &[(&'static str, &'static str)]) {
    for answered in [true, false] {
        let live = Live::with_vars(&["### respond"], vars);
        let (session_id, _) = live.new_session();
        let session: SessionId = session_id.parse().unwrap();
        let mut app = App::new(&live);
        assert_eq!(app.act(send(session, "form", SendMode::Queue)), done(None));
        let request = asked(&live, session);
        let text = "> each version\n\nNot sure about this";
        assert_eq!(app.act(send(session, text, SendMode::Steer)), done(None));
        let stored: i64 = (live.env.db())
            .query_row(
                "SELECT count(*) FROM prompts WHERE session_id = ?1 AND text = ?2",
                [&session_id, text],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 1);
        let open = &live.live_state(&session_id).open_requests[0];
        let rampant_model::Request::Question { questions } = &open.req else {
            panic!("{open:?}");
        };
        let reply = match answered {
            true => Action::Answer {
                session,
                request,
                answers: (questions.iter())
                    .map(|q| rampant_protocol::QuestionAnswer {
                        question: q.question.clone(),
                        labels: vec![q.options[0].label.clone()],
                        text: None,
                    })
                    .collect(),
                from: None,
            },
            false => Action::Deny {
                session,
                request,
                message: None,
                from: None,
                chat: None,
            },
        };
        assert_eq!(app.act(reply), done(None));
        wait_until("the turn to end", || {
            live.live_state(&session_id).turn == TurnState::Idle {}
        });
        let state = live.live_state(&session_id);
        assert_eq!(state.last_turn.map(|t| t.n), Some(1), "one turn");
        let timeline = live.timeline(&session_id);
        assert_eq!(user_texts(&timeline), ["form", text]);
        let request = timeline.iter().find_map(|(_, i)| match &i.body {
            ItemBody::Request { resolution, .. } => resolution.clone(),
            _ => None,
        });
        let request = format!("{request:?}");
        assert_eq!(request.contains("ubuntu-latest"), answered, "{request}");
        assert!(!request.contains("Not sure"), "{request}");
    }
}

/// A delete Claude's safety check flags while Claude bypasses permissions
/// goes back to Claude, which writes it another way in the same turn. The
/// user is never asked.
#[test]
fn a_flagged_command_goes_back_to_claude_when_bypassing_permissions() {
    let (live, mut app, session) = flagging(true);
    let index = app.subscribe(Topic::Index {});
    assert_eq!(
        app.act(send(session, "flagged", SendMode::Queue)),
        done(None)
    );
    ended(&live, session);
    let asked = requests(&live, session);
    let [
        (
            false,
            Some(Resolution::Denied {
                action: None,
                message: Some(message),
                sent_back: true,
            }),
        ),
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    assert!(message.contains(FLAGGED), "{message}");
    assert!(message.starts_with("Rampant sent this command back automatically"));
    // The session goes on to a finished turn as if nothing had asked.
    app.wait("the finished turn", |app| {
        app.summary(index, session).is_some_and(|s| {
            matches!(
                s.effective_attention.as_ref().map(|a| &a.reason),
                Some(rampant_protocol::AttentionReason::TurnCompleted {})
            )
        })
    });
}

/// Continuing a Claude session that rampant didn't start brings the images
/// its transcript holds, into the session's own directory.
#[test]
fn a_resumed_session_brings_the_images_of_its_transcript() {
    use base64::Engine as _;
    let live = Live::with_vars(&["### hang\n"], &[HISTORY_TICK]);
    let cwd = project(&live);
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x20\0\0\0\x10".to_vec();
    // Longer than a line of text a transcript has.
    png.extend(vec![7; 1_500_000]);
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    let records = [
        serde_json::json!({"type": "user", "uuid": "e1", "parentUuid": null, "sessionId": SID,
            "cwd": cwd, "timestamp": "2026-01-01T00:00:00Z",
            "message": {"role": "user", "content": "inspect the walrus picture"}}),
        serde_json::json!({"type": "assistant", "uuid": "e2", "parentUuid": "e1",
            "timestamp": "2026-01-01T00:00:05Z", "message": {"id": "m1", "role": "assistant",
            "content": [{"type": "tool_use", "id": "tu_1", "name": "Read",
                "input": {"file_path": "/gone/walrus.png"}}]}}),
        serde_json::json!({"type": "user", "uuid": "e3", "parentUuid": "e2",
            "timestamp": "2026-01-01T00:00:06Z", "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "tu_1", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png",
                    "data": data}}]}]}}),
        serde_json::json!({"type": "assistant", "uuid": "e4", "parentUuid": "e3",
            "timestamp": "2026-01-01T00:00:09Z", "message": {"id": "m2", "role": "assistant",
            "content": [{"type": "text", "text": "A walrus."}]}}),
    ];
    let transcript = (live.fake.path().join("projects/-p")).join(format!("{SID}.jsonl"));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    let lines: String = records.iter().map(|r| format!("{r}\n")).collect();
    fs::write(&transcript, lines).unwrap();
    let mut app = App::new(&live);
    search_history(&mut app, "walrus", 1);
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: rampant_model::Harness::Claude,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: Some(SID.to_owned()),
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("no session\n{}", live.log());
    };
    let mut call = None;
    wait_until("the earlier read", || {
        call = (live.timeline(&session.to_string()).into_iter())
            .find(|(_, item)| matches!(item.body, ItemBody::ToolCall { .. }))
            .map(|(_, item)| item.id);
        call.is_some()
    });
    let got = app.fetch(FetchReq::ToolImage {
        session,
        item: call.unwrap(),
        index: 0,
    });
    let Ok(FetchBody::ToolImage { path }) = got else {
        panic!("{got:?}\n{}", live.log());
    };
    assert_eq!(path.file_name().unwrap(), "walrus.png");
    assert!(fs::read(&path).unwrap() == png);
    let dir = live.env.paths.data_dir.join("sessions");
    assert!(path.starts_with(dir.join(session.to_string())), "{path:?}");
}
