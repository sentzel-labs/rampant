//! agy sessions end to end: a real rampantd whose agy runs are fake-agy
//! playing `rampant_agy`'s scenarios, driven as the app drives them.

use crate::support;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use rampant_fake::agy as scenario;
use rampant_model::{
    ActionId, AgentMode, ApprovalMode, Handshake, Harness, Item, ItemBody, Request, RunSeq,
    RunState, SessionId, TurnState,
};
use rampant_protocol::{ActResult, Action, Created, QuestionAnswer, Rejection, SendMode};
use rampant_run::session_dir::{self, IN_LOG, InRecord};
use serde_json::Value;
use support::app::App;
use support::live::{Live, now_ns};
use support::wait_until;

fn scripts(name: &str) -> Vec<String> {
    scenario::scripts(name).unwrap()
}

/// The directory agy runs get rampant's skill from.
fn guide_dir(live: &Live) -> PathBuf {
    live.env
        .paths
        .data_dir
        .join(rampant_daemon::plugin::AGY.dir)
}

fn project(live: &Live) -> PathBuf {
    let cwd = live.env.home.path().join(format!("proj-{}", now_ns()));
    fs::create_dir(&cwd).unwrap();
    cwd
}

fn new_session(live: &Live, app: &mut App, ask_approvals: bool) -> SessionId {
    let cwd = project(live);
    match app.act(Action::NewSession {
        parent: None,
        harness: Harness::Agy,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals,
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

fn send(app: &mut App, session: SessionId, text: &str) -> ActionId {
    let id = rampant_client::new_action_id();
    let action = Action::Send {
        attachments: Vec::new(),
        session,
        text: text.into(),
        mode: SendMode::Queue,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    };
    assert!(
        matches!(app.act_as(id, action), ActResult::Done { .. }),
        "the send is taken"
    );
    id
}

fn wait_turn(live: &Live, session: &str, run: RunSeq, n: u32) {
    wait_until(&format!("turn {n} of run {run} to end"), || {
        let state = live.live_state(session);
        state.turn == TurnState::Idle {}
            && state.last_turn.is_some_and(|t| t.run == run && t.n >= n)
    });
}

fn wait_request(live: &Live, session: &str) -> rampant_model::OpenRequest {
    wait_until("a request", || {
        !live.live_state(session).open_requests.is_empty()
    });
    live.live_state(session).open_requests[0].clone()
}

fn in_log(live: &Live, session: &str, run: &str) -> Vec<InRecord> {
    session_dir::scan_log::<InRecord>(&live.dir(session, run).join(IN_LOG))
        .unwrap()
        .records
}

/// The JSON rampant wrote to the run, in order.
fn written(live: &Live, session: &str, run: &str) -> Vec<Value> {
    in_log(live, session, run)
        .into_iter()
        .filter_map(|r| match r {
            InRecord::Accepted { payload, .. } => Some(serde_json::from_slice(&payload).unwrap()),
            _ => None,
        })
        .collect()
}

fn methods(writes: &[Value]) -> Vec<String> {
    writes
        .iter()
        .map(|w| match w["method"].as_str() {
            Some(method) => method.to_owned(),
            None => format!("reply {}", w["id"]),
        })
        .collect()
}

/// Every write was accepted once, whatever rampantd went through.
fn no_duplicates(live: &Live, session: &str, run: &str) {
    let counts = support::accepted_counts(&in_log(live, session, run));
    let twice: HashMap<_, _> = counts.into_iter().filter(|(_, n)| *n > 1).collect();
    assert!(twice.is_empty(), "written twice: {twice:?}");
}

fn texts(items: &[(u64, Item)]) -> Vec<(String, String)> {
    items
        .iter()
        .filter_map(|(_, item)| match &item.body {
            ItemBody::UserMessage { text, .. } => Some(("user".into(), text.clone())),
            ItemBody::AssistantText { text, .. } => Some(("agent".into(), text.clone())),
            _ => None,
        })
        .collect()
}

/// Deletes the stopped rampantd's cache, so it rebuilds it from the runs.
fn lose_cache(live: &Live) {
    let dir = &live.env.paths.data_dir;
    fs::remove_file(dir.join(rampant_daemon::cache::CACHE_FILE)).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(dir.join(format!("{}{suffix}", rampant_daemon::cache::CACHE_FILE)));
    }
}

/// A send opens the agy session and then prompts it; the turn streams
/// into the timeline, the prompt attributed to its send, and a cache
/// rebuilt from the run shows the same timeline.
#[test]
fn a_send_opens_the_session_and_runs_a_turn() {
    let mut live = Live::agy(&scripts("simple-turn"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    let sent = send(&mut app, session, "What is 2+2? Plan it first.");
    wait_turn(&live, &session_id, RunSeq(1), 1);

    let writes = written(&live, &session_id, "1");
    assert_eq!(
        methods(&writes),
        ["initialize", "session/new", "session/prompt"]
    );
    // This agy doesn't offer to append to its system prompt.
    assert_eq!(writes[1]["params"].get("_meta"), None, "{}", writes[1]);
    for write in &writes {
        assert!(
            write["id"].as_str().unwrap().starts_with("rampant-"),
            "{write}"
        );
    }
    let state = live.live_state(&session_id);
    assert_eq!(
        state.handshake.map(|h| h.stage),
        Some(Handshake::Ready {
            session: "5c1f0e2a-7b44-4d0e-9a51-3f2d8c6b1e07".into()
        })
    );
    let timeline = live.timeline(&session_id);
    assert_eq!(
        texts(&timeline),
        [
            ("user".into(), "What is 2+2? Plan it first.".into()),
            ("agent".into(), "2+2 = 4".into())
        ]
    );
    let prompt = timeline
        .iter()
        .find_map(|(_, item)| match &item.body {
            ItemBody::UserMessage { action, .. } => Some(*action),
            _ => None,
        })
        .unwrap();
    assert_eq!(prompt, Some(sent), "the prompt names its send");

    // agy runs with its provider's settings only, skipping permissions,
    // and with rampant's skill.
    let record = live.agy_record(0);
    let args: Vec<&str> = record["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let guide = guide_dir(&live);
    assert_eq!(
        args,
        [
            "acp",
            "--disable-telemetry",
            "--dangerously-skip-permissions",
            "--add-dir",
            guide.to_str().unwrap(),
            "--add-dir",
            rampant_core::attachments::texts_dir(&live.env.paths.data_dir)
                .to_str()
                .unwrap()
        ]
    );
    let skill = fs::read_to_string(guide.join(".agents/skills/rampant/SKILL.md")).unwrap();
    assert_eq!(skill, rampant_daemon::skill::SKILL_MD);
    assert_eq!(record["env"]["AGY_CLI_DISABLE_AUTO_UPDATE"], "true");
    assert!(record["env"].get(support::live::API_KEY.0).is_none());

    drop(app);
    live.kill9();
    lose_cache(&live);
    live.start();
    wait_turn(&live, &session_id, RunSeq(1), 1);
    assert_eq!(live.timeline(&session_id), timeline, "the rebuilt timeline");
    no_duplicates(&live, &session_id, "1");
}

/// A session that asks for approvals runs agy without skipping them; an
/// approval open across a rampantd restart is answered after it, and an
/// answer whose rampantd dies right after taking it is written once.
#[test]
fn an_approval_survives_restarts_and_is_written_once() {
    let mut live = Live::agy(&scripts("approval-always"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, true);
    let session_id = session.to_string();
    send(&mut app, session, "Run git status.");
    let open = wait_request(&live, &session_id);
    let Request::Approval {
        options, always, ..
    } = &open.req
    else {
        panic!("{open:?}");
    };
    let options = options.clone().unwrap();
    assert_eq!(
        (options.allow.as_deref(), options.reject.as_deref()),
        (Some("allow"), Some("deny"))
    );
    assert!(always.is_some(), "agy's always-allow option is offered");
    let args = live.agy_record(0)["args"].clone();
    assert!(
        !args
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "--dangerously-skip-permissions"),
        "{args}"
    );

    // Mid-approval.
    drop(app);
    live.kill9();
    live.start();
    let app = App::new(&live);
    assert_eq!(wait_request(&live, &session_id), open, "still open");
    let id = rampant_client::new_action_id();
    let approve = Action::ApproveAlways {
        session,
        request: open.id.clone(),
        from: None,
    };
    app.client.act_with_id(id, approve.clone());
    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    assert!(matches!(
        app.act_as(id, approve.clone()),
        ActResult::Done { .. }
    ));
    wait_turn(&live, &session_id, RunSeq(1), 1);
    let replies: Vec<_> = written(&live, &session_id, "1")
        .into_iter()
        .filter(|w| w["id"] == "1")
        .collect();
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_eq!(replies[0]["result"]["outcome"]["optionId"], "allow_always");
    no_duplicates(&live, &session_id, "1");
    assert_eq!(
        texts(&live.timeline(&session_id)).last().unwrap().1,
        "The working tree is clean."
    );
}

/// A form question is answered by its questions' texts, then a later
/// prompt goes out once the turn ends.
#[test]
fn a_form_question_is_answered() {
    let live = Live::agy(&scripts("question"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    send(
        &mut app,
        session,
        "In a single ask_question call, ask me two questions",
    );
    let open = wait_request(&live, &session_id);
    let Request::Question { questions } = &open.req else {
        panic!("{open:?}");
    };
    // In reverse: answers go by their questions' texts.
    let answers = vec![
        QuestionAnswer {
            question: questions[1].question.clone(),
            labels: vec!["Cats".into()],
            text: None,
        },
        QuestionAnswer {
            question: questions[0].question.clone(),
            labels: vec!["Red".into()],
            text: None,
        },
    ];
    let answered = app.act(Action::Answer {
        session,
        request: open.id.clone(),
        answers,
        from: None,
    });
    assert!(matches!(answered, ActResult::Done { .. }), "{answered:?}");
    wait_turn(&live, &session_id, RunSeq(1), 1);
    let reply = written(&live, &session_id, "1")
        .into_iter()
        .find(|w| w["id"] == "1")
        .unwrap();
    assert_eq!(
        reply["result"],
        serde_json::json!({"action": "accept", "content": {"q1": "1", "q2": ["1"]}})
    );
}

/// An interrupt cancels the agy session's turn; the next prompt goes out
/// once it ended.
#[test]
fn an_interrupt_cancels_the_turn() {
    let live = Live::agy(&scripts("cancel-mid-tool"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, true);
    let session_id = session.to_string();
    send(&mut app, session, "Run the shell command `sleep 30`");
    let open = wait_request(&live, &session_id);
    let approved = app.act(Action::Approve {
        session,
        request: open.id,
        mode: None,
        from: None,
        chat: None,
    });
    assert!(matches!(approved, ActResult::Done { .. }), "{approved:?}");
    let turn = live.live_state(&session_id).turn;
    let TurnState::Running { turn, .. } = turn else {
        panic!("{turn:?}");
    };
    send(&mut app, session, "Reply with only the word READY.");
    let interrupted = app.act(Action::Interrupt { session, turn });
    assert!(
        matches!(interrupted, ActResult::Done { .. }),
        "{interrupted:?}"
    );
    wait_turn(&live, &session_id, RunSeq(1), 2);
    assert_eq!(
        methods(&written(&live, &session_id, "1")),
        [
            "initialize",
            "session/new",
            "session/prompt",
            "reply \"1\"",
            "session/cancel",
            "session/prompt"
        ]
    );
}

/// A send to a session whose agy exited resumes its agy session in a new
/// run, with `session/resume`; one whose agy died mid-turn too.
#[test]
fn a_send_after_agy_exits_resumes_its_session() {
    for (name, first) in [
        ("resume", "Remember the code word PELICAN."),
        ("crash-mid-turn", "Run the shell command `sleep 20`"),
    ] {
        let mut runs = scripts(name);
        if name == "resume" {
            runs[0].push_str("{\"do\": \"exit\", \"code\": 0}\n");
        }
        let live = Live::agy(&runs);
        let mut app = App::new(&live);
        let session = new_session(&live, &mut app, false);
        let session_id = session.to_string();
        send(&mut app, session, first);
        wait_until("the run to end", || {
            matches!(live.live_state(&session_id).run, RunState::Ended { .. })
        });
        send(&mut app, session, "And now?");
        wait_turn(&live, &session_id, RunSeq(2), 1);
        let writes = written(&live, &session_id, "2");
        assert_eq!(
            methods(&writes),
            ["initialize", "session/resume", "session/prompt"],
            "{name}"
        );
        let resumed = live.live_state(&session_id).provider_session;
        assert_eq!(
            writes[1]["params"]["sessionId"].as_str(),
            resumed.as_deref(),
            "{name}"
        );
        // Each agy appends rampant's hint to its session's system prompt.
        let hint = serde_json::json!({"antigravity": {"systemPrompt": {
            "append": rampant_daemon::skill::HINT}}});
        let first = written(&live, &session_id, "1");
        assert_eq!(first[1]["method"], "session/new", "{name}");
        for open in [&first[1], &writes[1]] {
            assert_eq!(open["params"]["_meta"], hint, "{name}: {open}");
        }
        // The resumed agy gets rampant's skill too.
        let guide = guide_dir(&live);
        let args = live.agy_record(1)["args"].as_array().unwrap().clone();
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == guide.to_str().unwrap()),
            "{name}: {args:?}"
        );
    }
}

/// A handshake agy refuses (signed out) or rampant does (agy too old) stops
/// the run before any prompt goes out, with the reason in the timeline.
#[test]
fn a_failed_handshake_stops_the_run() {
    for (name, wrote, why) in [
        (
            "signed-out",
            &["initialize", "session/new"][..],
            "SignedOut",
        ),
        ("old-version", &["initialize"][..], "1.4.0"),
    ] {
        let live = Live::agy(&scripts(name));
        let mut app = App::new(&live);
        let session = new_session(&live, &mut app, false);
        let session_id = session.to_string();
        send(&mut app, session, "hello");
        wait_until("the run to end", || {
            matches!(live.live_state(&session_id).run, RunState::Ended { .. })
        });
        assert_eq!(methods(&written(&live, &session_id, "1")), wrote, "{name}");
        let state = live.live_state(&session_id);
        assert_eq!(
            state.handshake.map(|h| h.stage),
            Some(Handshake::Failed {}),
            "{name}"
        );
        let timeline = format!("{:?}", live.timeline(&session_id));
        assert!(timeline.contains(why), "{name}: {timeline}");
    }
}

/// Without agy installed a new agy session is refused before anything is
/// made for it.
#[test]
fn agy_not_installed_gets_no_session() {
    let live = Live::with_vars(&[], &[(rampant_agy::launch::BIN_ENV, "/nonexistent/agy")]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    let refused = app.act(Action::NewSession {
        parent: None,
        harness: Harness::Agy,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    });
    let ActResult::Rejected {
        reason: Rejection::HarnessUnavailable { harness, reason },
    } = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(harness, Harness::Agy);
    assert!(reason.starts_with("agy is not installed"), "{reason}");
    let started = live.ctl(rampant_client::ctl::Request::SessionNew {
        cwd,
        harness: Harness::Agy,
        ask_approvals: false,
    });
    assert!(
        matches!(&started, rampant_client::ctl::Response::Error(e) if e.starts_with("agy is not installed")),
        "{started:?}"
    );
}

/// agy bypasses permissions by skipping approvals at launch; any other
/// mode asks for them, in agy's own mode.
#[test]
fn bypassing_permissions_is_agy_skipping_approvals() {
    let live = Live::agy(&scripts("resume"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, true);
    assert!(matches!(
        app.act(Action::SetMode {
            session,
            mode: AgentMode::Auto
        }),
        ActResult::Rejected {
            reason: rampant_protocol::Rejection::Unsupported {}
        }
    ));
    let index = app.subscribe(rampant_protocol::Topic::Index {});
    for (mode, approvals) in [
        (AgentMode::Bypass, ApprovalMode::Skip),
        (AgentMode::Plan, ApprovalMode::Ask),
    ] {
        let set = app.act(Action::SetMode { session, mode });
        assert!(matches!(set, ActResult::Done { .. }), "{set:?}");
        app.wait("the mode published", |app| {
            app.summary(index, session)
                .is_some_and(|s| s.mode == Some(mode) && s.approvals == approvals)
        });
    }
}
