//! A session's effective attention in the Index, from real fake-claude
//! runs: the same after a restart and after the cache is lost, read from
//! the Index alone. And its attention edges, each after its row, none for
//! what a restart or a rebuilt cache finds.

use crate::support;

use std::fs;
use std::time::Instant;

use rampant_client::ctl::{Request as Ctl, Response};
use rampant_client::{Event, View};
use rampant_fake::claude;
use rampant_model::{Harness, RequestId, RunSeq, SessionId, TurnId};
use rampant_protocol::{
    Action, AttentionReason, DraftRev, Key, Row, SessionStatus, SessionSummary, Topic,
};
use support::app::App;
use support::live::Live;

const INIT: &str =
    r#"{"type":"control_request","request_id":"init","request":{"subtype":"initialize"}}"#;
const INIT_OK: &str = r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{"models":[]}}}"#;
const SYSTEM: &str = r#"{"type":"system","subtype":"init","cwd":"/tmp/project","session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915","tools":["Bash"],"model":"claude-haiku-5-5","permissionMode":"default","uuid":"0e7d9a51-3b6f-4c22-8f14-6a0b9d2c7e31"}"#;
/// When the scripted rate limit resets: 2100-01-01, in seconds.
const RESETS_AT: i64 = 4_102_444_800;

fn user(n: u32, text: &str) -> String {
    format!(
        r#"{{"type":"user","session_id":"","parent_tool_use_id":null,"uuid":"00000000-0000-4000-8000-00000000000{n}","message":{{"role":"user","content":"{text}"}}}}"#
    )
}

fn echo(n: u32, text: &str) -> String {
    format!(
        r#"{{"type":"user","message":{{"role":"user","content":"{text}"}},"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915","parent_tool_use_id":null,"uuid":"00000000-0000-4000-8000-00000000000{n}","isReplay":true}}"#
    )
}

fn result(fields: &str) -> String {
    format!(
        r#"{{"type":"result",{fields},"num_turns":1,"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915"}}"#
    )
}

fn rate_limit(status: &str) -> String {
    format!(
        r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"{status}","resetsAt":{RESETS_AT}}},"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915"}}"#
    )
}

/// A run that completes a turn, then dies during the next.
fn crash_script() -> String {
    let success = result(
        r#""subtype":"success","is_error":false,"result":"done","terminal_reason":"completed""#,
    );
    [
        format!(">>> {INIT}"),
        INIT_OK.to_owned(),
        format!(">>> {}", user(1, "one")),
        SYSTEM.to_owned(),
        echo(1, "one"),
        success,
        format!(">>> {}", user(2, "two")),
        echo(2, "two"),
        "### kill".to_owned(),
    ]
    .join("\n")
        + "\n"
}

/// A client with the Index topic's snapshot, welcomed, so it hears every
/// edge from then on.
fn index(live: &Live) -> (App, rampant_client::TopicHandle) {
    let mut app = App::new(live);
    let handle = app.subscribe(Topic::Index {});
    app.wait("the index snapshot", |app| {
        app.store
            .get(handle)
            .is_some_and(|t| !matches!(t.view, View::Empty))
    });
    (app, handle)
}

/// Waits for the session's row to satisfy `cond` and returns it.
fn row(
    app: &mut App,
    handle: rampant_client::TopicHandle,
    session: SessionId,
    what: &str,
    cond: impl Fn(&SessionSummary) -> bool,
) -> SessionSummary {
    app.wait(what, |app| {
        app.summary(handle, session).is_some_and(|s| cond(&s))
    });
    app.summary(handle, session).unwrap()
}

fn reason(row: &SessionSummary) -> Option<&AttentionReason> {
    row.effective_attention.as_ref().map(|a| &a.reason)
}

/// A run that reports the plan's five-hour window `used` (a fraction) used
/// after its first turn, then waits.
fn usage_script(used: f64) -> String {
    let success = result(
        r#""subtype":"success","is_error":false,"result":"done","terminal_reason":"completed""#,
    );
    let usage = format!(
        r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"allowed","unifiedWindows":{{"five_hour":{{"utilization":{used},"resetsAt":{RESETS_AT}}}}}}},"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915"}}"#
    );
    [
        format!(">>> {INIT}"),
        INIT_OK.to_owned(),
        format!(">>> {}", user(1, "one")),
        SYSTEM.to_owned(),
        echo(1, "one"),
        usage,
        success,
        "### hang".to_owned(),
    ]
    .join("\n")
        + "\n"
}

/// The Index's plan usage for Claude, as a whole percentage.
fn claude_usage(app: &App, handle: rampant_client::TopicHandle) -> Option<u16> {
    harness_usage(app, handle, Harness::Claude)
}

/// The Index's plan usage for `harness`, as a whole percentage.
fn harness_usage(app: &App, handle: rampant_client::TopicHandle, harness: Harness) -> Option<u16> {
    let View::Index(rows) = &app.store.get(handle)?.view else {
        return None;
    };
    let Some(Row::Daemon(daemon)) = rows.get(&Key::Daemon {}) else {
        return None;
    };
    let usage = daemon.usage.iter().find(|u| u.harness == harness)?;
    Some(usage.usage.windows.first()?.used_pct)
}

/// The Index shows the active profile's usage, not the newest of every
/// profile's: a switch shows the other's, and a restart the active one's
/// again before any run reports.
#[test]
fn the_index_shows_the_active_profiles_plan_usage_after_a_switch_and_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let config = format!(
        "terminal:\n  shell: /bin/sh\nprofiles:\n  \
         work:\n    roots: ['{b}/work']\n    claude_dir: '{b}/.claude-work'\n  \
         personal:\n    default: true\n    roots: ['{b}/code']\n    claude_dir: '{b}/.claude-personal'\n",
        b = base.display()
    );
    for dir in [".claude-work", ".claude-personal", "work/a", "code/b"] {
        fs::create_dir_all(base.join(dir)).unwrap();
    }
    let mut live = Live::with_config(&[&usage_script(0.4), &usage_script(0.25)], &[], &config);
    let start = |live: &Live, dir: &str| {
        let Response::SessionStarted { session_id, .. } = live.ctl(Ctl::SessionNew {
            cwd: base.join(dir),
            harness: Harness::Claude,
            ask_approvals: false,
        }) else {
            panic!("no session\n{}", live.log());
        };
        live.sent(&session_id, INIT);
        live.sent(&session_id, &user(1, "one"));
    };
    let (mut app, handle) = index(&live);

    // Personal is active: its session's report shows, and a later report
    // of work's does not replace it.
    start(&live, "code/b");
    app.wait("personal's usage", |app| {
        claude_usage(app, handle) == Some(40)
    });
    start(&live, "work/a");
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(claude_usage(&app, handle), Some(40));

    let activate = |profile: &str| Action::SetActiveProfile {
        profile: profile.into(),
    };
    app.act(activate("work"));
    app.wait("work's usage", |app| claude_usage(app, handle) == Some(25));
    app.act(activate("personal"));
    app.wait("personal's usage again", |app| {
        claude_usage(app, handle) == Some(40)
    });
    drop(app);

    // The active profile's usage is not lost to a restart.
    let mut app = App::new(&live);
    app.act(activate("work"));
    drop(app);
    live.kill9();
    lose_cache(&live);
    live.start();
    let (mut app, handle) = index(&live);
    app.wait("the active profile's usage after a restart", |app| {
        claude_usage(app, handle) == Some(25)
    });
}

/// Deletes the stopped rampantd's cache, so it rebuilds it from the runs.
fn lose_cache(live: &Live) {
    let dir = &live.env.paths.data_dir;
    fs::remove_file(dir.join("cache.sqlite")).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(dir.join(format!("cache.sqlite{suffix}")));
    }
}

/// A run whose first turn plays `after` once prompted.
fn one_turn(after: &[String]) -> String {
    let mut lines = vec![
        format!(">>> {INIT}"),
        INIT_OK.to_owned(),
        format!(">>> {}", user(1, "one")),
        SYSTEM.to_owned(),
        echo(1, "one"),
    ];
    lines.extend(after.iter().cloned());
    lines.join("\n") + "\n"
}

#[test]
fn seeing_a_failed_turn_clears_attention_but_keeps_the_failure_across_restart() {
    let failed = result(
        r#""subtype":"success","is_error":true,"result":"API Error: overloaded","terminal_reason":"completed""#,
    );
    let mut live = Live::new(&[&one_turn(&[failed, "### exit 0".into()])]);
    let (a, _) = live.new_session();
    let session = a.parse().unwrap();
    let (mut app, handle) = index(&live);
    live.sent(&a, INIT);
    live.sent(&a, &user(1, "one"));
    row(&mut app, handle, session, "unseen turn failure", |s| {
        matches!(s.status, SessionStatus::Ended { .. })
            && matches!(reason(s), Some(AttentionReason::TurnFailed { .. }))
            && s.unseen
    });
    app.act(Action::MarkSeen {
        session,
        turn: live.live_state(&a).last_turn,
    });
    let seen =
        |s: &SessionSummary| s.last_turn_failed && !s.unseen && s.effective_attention.is_none();
    row(&mut app, handle, session, "seen failure", seen);
    drop(app);
    live.kill9();
    live.start();
    let (mut app, handle) = index(&live);
    row(
        &mut app,
        handle,
        session,
        "seen failure after restart",
        seen,
    );
}

#[test]
fn each_parked_cause_is_the_same_after_restart_and_without_a_cache() {
    let success = result(
        r#""subtype":"success","is_error":false,"result":"done","terminal_reason":"completed""#,
    );
    let aborted = result(
        r#""subtype":"error_during_execution","is_error":false,"result":"","terminal_reason":"aborted_streaming""#,
    );
    let failed = result(
        r#""subtype":"success","is_error":true,"result":"API Error: overloaded","terminal_reason":"completed""#,
    );
    let tool = r#"{"type":"assistant","message":{"model":"claude-haiku-5-5","id":"msg_a1","type":"message","role":"assistant","content":[{"type":"tool_use","id":"toolu_a1","name":"Bash","input":{"command":"ls"}}]},"parent_tool_use_id":null,"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915","uuid":"msg_a1-u"}"#.to_owned();
    let request = r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"toolu_a1"}}"#.to_owned();
    let hang = "### hang".to_owned();
    // Each session's run, with the reason its row should end up showing.
    let cases: Vec<(String, Option<AttentionReason>)> = vec![
        (
            one_turn(&[success.clone(), hang.clone()]),
            Some(AttentionReason::TurnCompleted {}),
        ),
        (one_turn(&[aborted, hang.clone()]), None),
        (
            one_turn(&[failed, hang.clone()]),
            Some(AttentionReason::TurnFailed {
                message: "API Error: overloaded".into(),
            }),
        ),
        (
            one_turn(&[rate_limit("rejected"), success.clone(), hang.clone()]),
            Some(AttentionReason::TurnCompleted {}),
        ),
        (
            one_turn(&[tool, request, hang]),
            Some(AttentionReason::Approval {
                tool: "Bash".into(),
            }),
        ),
        // Ended runs, which the cache rebuild reaches only by catching up.
        (
            one_turn(&[success, "### exit 0".to_owned()]),
            Some(AttentionReason::TurnCompleted {}),
        ),
        (
            crash_script(),
            Some(AttentionReason::RunLost { interrupt: None }),
        ),
    ];
    let scripts: Vec<&str> = cases.iter().map(|(s, _)| s.as_str()).collect();
    let mut live = Live::new(&scripts);
    let (mut app, handle) = index(&live);
    let mut expected = Vec::new();
    // One at a time: fake-claude plays the scripts in the order their
    // processes start.
    for (script, reason_wanted) in &cases {
        let (session, _) = live.new_session();
        let session = &session;
        let id: SessionId = session.parse().unwrap();
        for line in script.lines().filter_map(|l| l.strip_prefix(">>> ")) {
            live.sent(session, line);
        }
        // Its first turn started, and the row shows what it left.
        let got = row(&mut app, handle, id, &format!("{reason_wanted:?}"), |s| {
            s.unseen
                && !matches!(s.status, SessionStatus::Working {} | SessionStatus::New {})
                && reason(s) == reason_wanted.as_ref()
        });
        expected.push((id, got.effective_attention));
    }
    drop(app);

    let check = |live: &Live, when: &str| {
        let (mut app, handle) = index(live);
        for (id, attention) in &expected {
            row(&mut app, handle, *id, when, |s| {
                s.unseen && &s.effective_attention == attention
            });
        }
    };
    live.kill9();
    live.start();
    check(&live, "the same causes after a restart");
    live.kill9();
    lose_cache(&live);
    live.start();
    check(&live, "the same causes without a cache");
}

/// An attention edge as the test compares it.
#[derive(Clone, Debug, PartialEq)]
enum Edge {
    Raised(String),
    Cleared(String),
}

/// Acts without waiting, so [`edges`] sees what the action causes.
fn send(app: &App, action: Action) {
    app.client
        .act_with_id(rampant_client::new_action_id(), action);
}

/// Applies events until `want` edges arrived, checking that each raised
/// cause's row came first, and returns every edge seen.
#[track_caller]
fn edges(app: &mut App, handle: rampant_client::TopicHandle, want: usize) -> Vec<Edge> {
    let deadline = Instant::now() + support::TIMEOUT;
    let mut seen = Vec::new();
    while seen.len() < want {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(event) = app.events.recv_timeout(left) else {
            panic!("timed out waiting for {want} edges, got {seen:?}");
        };
        let _ = app.store.apply(event.clone());
        match event {
            Event::Attention {
                cause_id,
                session,
                reason,
                ..
            } => {
                // Each cause here is its session's most pressing.
                let row = app.summary(handle, session).expect("the row first");
                let shown = row.effective_attention.expect("a cause shown");
                assert_eq!(shown.cause_id, cause_id, "the row shows the cause first");
                assert_eq!(Some(shown.reason), reason);
                seen.push(Edge::Raised(cause_id));
            }
            Event::AttentionCleared {
                cause_id, session, ..
            } => {
                let row = app.summary(handle, session).expect("the row first");
                let shown = row.effective_attention.map(|a| a.cause_id);
                assert_ne!(shown, Some(cause_id.clone()), "the row shows it gone");
                seen.push(Edge::Cleared(cause_id));
            }
            _ => {}
        }
    }
    seen
}

#[test]
fn edges_follow_rows_and_stay_silent_for_what_a_restart_finds() {
    let approval = fs::read_to_string(claude::dir("approval-pending").join("script-0"))
        .unwrap()
        .replace("### eof", "### hang");
    let tool = r#"{"type":"assistant","message":{"model":"claude-haiku-5-5","id":"msg_a1","type":"message","role":"assistant","content":[{"type":"tool_use","id":"toolu_a1","name":"Bash","input":{"command":"ls"}}]},"parent_tool_use_id":null,"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915","uuid":"msg_a1-u"}"#.to_owned();
    let request = r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"toolu_a1"}}"#.to_owned();
    let success = result(
        r#""subtype":"success","is_error":false,"result":"done","terminal_reason":"completed""#,
    );
    let hang = "### hang".to_owned();
    let allow = r#"{"type":"control_response","response":{"subtype":"success","request_id":"perm-1","response":{"behavior":"allow","updatedInput":{"command":"ls"}}}}"#;
    let blocked = one_turn(&[
        tool,
        request,
        format!(">>> {allow}"),
        allow.to_owned(),
        success.clone(),
        hang.clone(),
    ]);
    let completes = one_turn(&[success, hang]);
    let mut live = Live::new(&[&approval, &blocked, &completes, &completes]);
    let start = |live: &Live, script: &str| -> SessionId {
        let (session, _) = live.new_session();
        for line in script.lines().filter_map(|l| l.strip_prefix(">>> ")) {
            if !line.contains("control_response") {
                live.sent(&session, line);
            }
        }
        session.parse().unwrap()
    };
    let req = |s: SessionId| format!("req:{s}:1:perm-1");
    let turn = |s: SessionId| format!("turn:{s}:1:1");
    let first = TurnId {
        run: RunSeq(1),
        n: 1,
    };
    let (mut app, handle) = index(&live);

    // A new blocker raises once; approving it clears it, and the turn it
    // lets complete raises its own.
    let a = start(&live, &approval);
    assert_eq!(edges(&mut app, handle, 1), [Edge::Raised(req(a))]);
    let request = RequestId {
        run: RunSeq(1),
        provider: "perm-1".into(),
    };
    send(
        &app,
        Action::Approve {
            session: a,
            request,
            mode: None,
            from: None,
            chat: None,
        },
    );
    assert_eq!(
        edges(&mut app, handle, 2),
        [Edge::Cleared(req(a)), Edge::Raised(turn(a))]
    );

    // A blocker that stays open; a draft beside it changes no cause.
    let b = start(&live, &blocked);
    assert_eq!(edges(&mut app, handle, 1), [Edge::Raised(req(b))]);
    app.act(Action::SetDraft {
        attachments: Vec::new(),
        session: b,
        text: "later".into(),
        base_rev: DraftRev(0),
    });
    // As one launched here from another machine is recorded.
    live.env
        .db()
        .execute(
            "INSERT INTO launch_requests \
             (request_id, digest, state, project_id, worktree_path, \
              session_id, prompt_action_id, created_at, updated_at) \
             VALUES ('01ARZ3NDEKTSV4RRFFQ69G5FA1', 'd', 'accepted', 'p1', '/wt/r', \
                     ?1, '01ARZ3NDEKTSV4RRFFQ69G5FA2', 1, 1)",
            [b.to_string()],
        )
        .unwrap();
    drop(app);

    // A restart finds both open causes and raises neither: the next edge
    // is a new session's. Seeing it clears it.
    live.kill9();
    live.start();
    let (mut app, handle) = index(&live);
    let c = start(&live, &completes);
    assert_eq!(edges(&mut app, handle, 1), [Edge::Raised(turn(c))]);
    send(
        &app,
        Action::MarkSeen {
            session: c,
            turn: Some(first),
        },
    );
    assert_eq!(edges(&mut app, handle, 1), [Edge::Cleared(turn(c))]);
    drop(app);

    // Nor does a rampantd that rebuilds its cache from the runs.
    live.kill9();
    lose_cache(&live);
    live.start();
    let (mut app, handle) = index(&live);
    let d = start(&live, &completes);
    assert_eq!(edges(&mut app, handle, 1), [Edge::Raised(turn(d))]);
    // The blocker found open clears when approved, and the turn it lets
    // complete raises.
    let request = RequestId {
        run: RunSeq(1),
        provider: "perm-1".into(),
    };
    send(
        &app,
        Action::Approve {
            session: b,
            request,
            mode: None,
            from: None,
            chat: None,
        },
    );
    assert_eq!(
        edges(&mut app, handle, 2),
        [Edge::Cleared(req(b)), Edge::Raised(turn(b))]
    );
}
