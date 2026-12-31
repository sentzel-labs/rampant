//! Codex sessions end to end: a real rampantd whose Codex runs are fake-codex
//! playing `rampant_codex`'s scenarios and recordings, driven as the app
//! drives them.

use crate::support;

use std::fs;
use std::path::PathBuf;

use rampant_client::ctl::{self, Request as Ctl, Response};
use rampant_fake::codex as scenario;
use rampant_model::{
    ActionId, Handshake, Harness, Item, ItemBody, Request, RunSeq, RunState, SessionId, ToolKind,
    ToolOutcome, TurnState,
};
use rampant_protocol::{ActResult, Action, Created, Rejection, SendMode};
use rampant_run::session_dir::{self, IN_LOG, InRecord};
use serde_json::Value;
use support::app::App;
use support::live::{Live, now_ns};
use support::wait_until;

/// The thread `session`'s and `resume`'s scripts open.
const THREAD: &str = "01a24df0-4e49-7532-a01e-c4730af5d480";

fn scripts(name: &str) -> Vec<String> {
    scenario::scripts(name).unwrap()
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
        harness: Harness::Codex,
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

fn send_as(app: &mut App, session: SessionId, text: &str, mode: SendMode) -> ActionId {
    let id = rampant_client::new_action_id();
    let action = Action::Send {
        attachments: Vec::new(),
        session,
        text: text.into(),
        mode,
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

fn send(app: &mut App, session: SessionId, text: &str) -> ActionId {
    send_as(app, session, text, SendMode::Queue)
}

fn done(result: ActResult) {
    assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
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

/// The JSON rampant wrote to the run, in order, each with how much of
/// Codex's output there was as it was written.
fn accepted(live: &Live, session: &str, run: &str) -> Vec<(u64, Value)> {
    let log = live.dir(session, run).join(IN_LOG);
    session_dir::scan_log::<InRecord>(&log)
        .unwrap()
        .records
        .into_iter()
        .filter_map(|r| match r {
            InRecord::Accepted {
                payload,
                out_offset,
                ..
            } => Some((out_offset, payload)),
            _ => None,
        })
        // A write may hold more than one message.
        .flat_map(|(at, payload)| {
            payload
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .map(|l| (at, serde_json::from_slice::<Value>(l).unwrap()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn written(live: &Live, session: &str, run: &str) -> Vec<Value> {
    accepted(live, session, run)
        .into_iter()
        .map(|(_, w)| w)
        .collect()
}

/// The methods of what rampant wrote, a reply to Codex as `reply`.
fn methods(writes: &[Value]) -> Vec<String> {
    writes
        .iter()
        .map(|w| w["method"].as_str().unwrap_or("reply").to_owned())
        .collect()
}

/// Where Codex's output holds the line `pred` picks, from its end.
fn out_end(live: &Live, session: &str, run: &str, pred: impl Fn(&Value) -> bool) -> u64 {
    let out = fs::read(live.dir(session, run).join(session_dir::OUT)).unwrap();
    let mut end = 0;
    for line in out.split_inclusive(|b| *b == b'\n') {
        end += line.len() as u64;
        if let Ok(msg) = serde_json::from_slice::<Value>(line)
            && pred(&msg)
        {
            return end;
        }
    }
    panic!("no such line from Codex")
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

#[test]
fn codex_mcp_scopes_status_and_sign_in_to_the_thread_and_environment() {
    use rampant_protocol::{FetchBody, FetchReq, McpStatus, Topic};
    let mut script = scripts("unsupported").remove(0);
    script.push_str(r#"
{"dir":"in","msg":{"id":"a","method":"mcpServerStatus/list"},"match":{"params":{"threadId":"01a24def-bd19-7ba1-b239-cfdfe316bbf7","detail":"toolsAndAuthOnly"}}}
{"dir":"out","msg":{"id":"a","result":{"data":[{"name":"docs","runtimeStatus":"connected","authStatus":"notLoggedIn"}],"nextCursor":"page2"}}}
{"dir":"in","msg":{"id":"b","method":"mcpServerStatus/list"},"match":{"params":{"cursor":"page2"}}}
{"dir":"out","msg":{"id":"b","result":{"data":[{"name":"docs","environmentId":"remote","runtimeStatus":"authenticationRequired","authStatus":"notLoggedIn","httpUrl":"private-fixture"}]}}}
{"dir":"in","msg":{"id":"c","method":"mcpServer/oauth/login"},"match":{"params":{"name":"docs","environmentId":"remote","threadId":"01a24def-bd19-7ba1-b239-cfdfe316bbf7"}}}
{"dir":"out","msg":{"id":"c","result":{"authorizationUrl":"https://example.invalid/?state=private-fixture","loginId":"login"}}}
{"do":"wait","file":"complete"}
{"dir":"out","msg":{"method":"mcpServer/oauthLogin/completed","params":{"threadId":"01a24def-bd19-7ba1-b239-cfdfe316bbf7","name":"docs","loginId":"login","success":false,"error":"private-fixture"}}}
{"dir":"out","msg":{"method":"mcpServer/startupStatus/updated","params":{"threadId":"01a24def-bd19-7ba1-b239-cfdfe316bbf7","name":"docs","status":"failed","error":"private-fixture"}}}
"#);
    let live = Live::codex(&[script]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let handle = app.subscribe(Topic::Live { session });
    send(&mut app, session, "MCP fixture");
    wait_turn(&live, &session.to_string(), RunSeq(1), 1);
    let request = |sign_in| FetchReq::Mcp {
        session,
        run: RunSeq(1),
        sign_in,
        callback: None,
    };
    app.fetch(request(None)).unwrap();
    app.wait("MCP pages", |a| {
        a.live(handle).is_some_and(|s| s.mcp.len() == 2)
    });
    let rows = app.live(handle).unwrap().mcp;
    assert_eq!(rows[0].status, McpStatus::Connected);
    assert_eq!(rows[1].status, McpStatus::NeedsSignIn);
    let Ok(FetchBody::Mcp {
        browser: Some(browser),
        callback_expected: false,
    }) = app.fetch(request(Some(rows[1].key.clone())))
    else {
        panic!("no sign-in")
    };
    assert!(browser.as_str().contains("private-fixture"));
    fs::write(live.codex_dir().join("complete"), "").unwrap();
    app.wait("MCP notifications", |a| {
        a.live(handle)
            .is_some_and(|s| s.mcp[0].status == McpStatus::Failed && s.mcp[1].sign_in_failed)
    });
    let out =
        fs::read_to_string(live.dir(&session.to_string(), "1").join(session_dir::OUT)).unwrap();
    assert!(!out.contains("private-fixture"));
}

fn args(live: &Live, n: usize) -> Vec<String> {
    live.codex_record(n)["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect()
}

/// A session that asks for approvals runs Codex read-only and on request:
/// the command Codex asks to run is an approval card, approved, and the
/// command's call and the reply show in the timeline. rampant's skill is
/// Codex's extra skills root.
#[test]
fn a_command_codex_asks_to_run_is_approved() {
    let live = Live::codex(&scripts("tool-approval"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, true);
    let session_id = session.to_string();
    let sent = send(&mut app, session, "Run the shell command `touch b.txt`.");
    let open = wait_request(&live, &session_id);
    let Request::Approval { tool, input, .. } = &open.req else {
        panic!("{open:?}");
    };
    assert_eq!(
        (tool.as_str(), input["command"].as_str()),
        ("Bash", Some("touch b.txt"))
    );
    done(app.act(Action::Approve {
        session,
        request: open.id.clone(),
        mode: None,
        from: None,
        chat: None,
    }));
    wait_turn(&live, &session_id, RunSeq(1), 1);

    assert_eq!(
        args(&live, 0),
        [
            "app-server",
            "-c",
            r#"approval_policy="on-request""#,
            "-c",
            r#"sandbox_mode="read-only""#
        ]
    );
    let writes = written(&live, &session_id, "1");
    assert_eq!(
        methods(&writes),
        [
            "initialize",
            "initialized",
            "skills/extraRoots/set",
            "model/list",
            "config/read",
            "thread/start",
            "turn/start",
            "reply"
        ]
    );
    let skills = live
        .env
        .paths
        .data_dir
        .join(rampant_daemon::plugin::CODEX.dir)
        .join("skills");
    assert_eq!(
        writes[2]["params"]["extraRoots"],
        serde_json::json!([skills.to_str().unwrap()])
    );
    assert!(skills.join("rampant/SKILL.md").is_file());
    assert_eq!(writes[6]["params"]["clientUserMessageId"], sent.to_string());
    assert_eq!(
        writes[7],
        serde_json::json!({"id": 0, "result": {"decision": "accept"}})
    );
    let state = live.live_state(&session_id);
    assert_eq!(
        state.handshake.map(|h| h.stage),
        Some(Handshake::Ready {
            session: "01a24def-bd19-7ba1-b239-cfdfe316bbf7".into()
        })
    );
    assert_eq!(state.model.as_deref(), Some("gpt-6-astra"));
    let timeline = live.timeline(&session_id);
    let tools: Vec<_> = timeline
        .iter()
        .filter_map(|(_, i)| match &i.body {
            ItemBody::ToolCall {
                tool,
                result: Some(result),
                ..
            } => Some((*tool, result.outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(tools, [(ToolKind::Bash, ToolOutcome::Success)]);
    assert_eq!(texts(&timeline).last().unwrap().1, "done");
}

#[test]
fn project_close_rechecks_a_projected_reply_to_the_second_approval() {
    project_close_rechecks_second_approval(false);
}

fn new_close_project(live: &Live, app: &mut App) -> (rampant_protocol::ProjectId, SessionId) {
    let cwd = project(live)
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let ActResult::Done {
        created: Some(Created::Project { project, .. }),
        ..
    } = app.act(Action::OpenProject { path: cwd.clone() })
    else {
        panic!("could not open project")
    };
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: Harness::Codex,
        cwd,
        resume: None,
        fork: false,
        ask_approvals: true,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    })
    else {
        panic!("could not create agent")
    };
    done(app.act(Action::KeepSidebarProjects {
        projects: vec![project.clone()],
    }));
    (project, session)
}

fn close_plan(
    app: &App,
    index: rampant_client::TopicHandle,
    workspace: rampant_client::TopicHandle,
    project: &rampant_protocol::ProjectId,
    session: SessionId,
) -> rampant_protocol::ProjectClosePlan {
    use rampant_client::View;
    use rampant_protocol::{
        ProjectCloseActivity, ProjectClosePlan, ProjectCloseTab, SessionStatus,
    };

    let summary = app.summary(index, session).unwrap();
    let View::Workspace(view) = &app.store.get(workspace).unwrap().view else {
        panic!("no workspace");
    };
    assert!(view.sidebar_projects.contains(project));
    ProjectClosePlan {
        agents: vec![session],
        tabs: view
            .layouts
            .values()
            .flat_map(|l| {
                l.windows.iter().map(|w| ProjectCloseTab {
                    worktree: l.worktree.clone(),
                    window: w.id,
                    panes: w
                        .root
                        .leaves()
                        .into_iter()
                        .map(|(p, b)| (p, b.clone()))
                        .collect(),
                })
            })
            .collect(),
        active_agents: ProjectCloseActivity::observed(
            summary.clock,
            summary.status == SessionStatus::Working {},
            summary.open_request.is_some(),
        )
        .into_iter()
        .map(|activity| (session, activity))
        .collect(),
        open_requests: summary
            .open_request_ids
            .into_iter()
            .map(|request| (session, request))
            .collect(),
        ..Default::default()
    }
}

/// Whether a SIGSTOP sent to `pid` has taken effect. `kill` returns before
/// it has: until the thread that takes the signal is scheduled, the others
/// go on running, and each stops only on its way out of the kernel.
fn all_threads_stopped(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    return fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .all(|task| {
            // The state follows the name, which is in parentheses. A thread
            // that ended meanwhile was still running.
            fs::read_to_string(task.unwrap().path().join("stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .is_some_and(|(_, rest)| rest.trim_start().starts_with('T'))
            })
        });
    #[cfg(not(target_os = "linux"))]
    {
        let ps = std::process::Command::new("ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        assert!(ps.status.success(), "no process {pid}");
        ps.stdout.trim_ascii_start().starts_with(b"T")
    }
}

/// A stopped shim, which goes on once this is dropped.
struct Paused(i32);

impl Drop for Paused {
    fn drop(&mut self) {
        unsafe { libc::kill(self.0, libc::SIGCONT) };
    }
}

/// Stops the shim of `session`'s first run.
fn pause_shim(live: &Live, session: &str) -> Paused {
    let child: session_dir::ChildInfo =
        session_dir::read_json(&live.dir(session, "1"), session_dir::CHILD)
            .unwrap()
            .unwrap();
    let pid = rampant_run::sample::proc(child.pid).unwrap().ppid;
    assert!(pid > 1);
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    let paused = Paused(pid);
    wait_until("the shim to stop", || all_threads_stopped(pid));
    paused
}

fn project_close_rechecks_second_approval(queued: bool) {
    use rampant_client::View;
    use rampant_protocol::Topic;

    let script = scripts("tool-approval").remove(0);
    let mut steps = String::new();
    for line in script.lines() {
        let mut step: Value = serde_json::from_str(line).unwrap();
        if step["dir"] == "in" && step["msg"]["id"] == 0 {
            step["msg"]["id"] = 1.into();
            steps += &format!("{step}\n");
            break;
        }
        steps += line;
        steps.push('\n');
        if step["msg"]["method"] == "item/commandExecution/requestApproval" {
            step["msg"]["id"] = 1.into();
            steps += &format!("{step}\n");
        }
    }
    let live = Live::codex(&[steps]);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let workspace = app.subscribe(Topic::Workspace {});
    let (project, session) = new_close_project(&live, &mut app);
    send(&mut app, session, "Ask twice");
    let detail = app.subscribe(Topic::Live { session });
    app.wait("two approvals", |app| {
        app.live(detail)
            .is_some_and(|s| s.state.open_requests.len() == 2)
            && app
                .summary(index, session)
                .is_some_and(|s| s.open_request_ids.len() == 2)
    });
    let requests = app.live(detail).unwrap().state.open_requests;
    let plan = |app: &App| close_plan(app, index, workspace, &project, session);
    let stale = plan(&app);
    let sid = session.to_string();
    // Pausing the disposable shim keeps the real Approve action's reply
    // committed in the outbox without a matching projected input.
    let paused = queued.then(|| pause_shim(&live, &sid));
    done(app.act(Action::Approve {
        session,
        request: requests[1].id.clone(),
        mode: None,
        from: None,
        chat: None,
    }));
    let reply_projected = |app: &App| {
        app.live(detail).is_some_and(|s| {
            s.state.open_requests.len() == 1 && s.state.open_requests[0].id == requests[0].id
        })
    };
    if queued {
        let status: String = live
            .env
            .db()
            .query_row(
                "SELECT status FROM outbox WHERE intent_id = ?1",
                [rampant_daemon::outbox::IntentId::approve(
                    &sid,
                    "1",
                    &requests[1].id.provider,
                )],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "pending");
        assert_eq!(app.live(detail).unwrap().state.open_requests.len(), 2);
    } else {
        app.wait("second reply projected", reply_projected);
    }
    let close = |plan| Action::CloseProject {
        project: project.clone(),
        plan,
    };
    assert_eq!(
        app.act(close(stale.clone())),
        ActResult::Rejected {
            reason: Rejection::ProjectCloseChanged {}
        }
    );
    assert_eq!(plan(&app).tabs, stale.tabs);
    assert!(app.summary(index, session).unwrap().disposition.is_none());
    drop(paused);
    app.wait("second reply projected", reply_projected);
    app.wait("one approval in the sidebar", |app| {
        app.summary(index, session)
            .is_some_and(|s| s.open_request_ids == [requests[0].id.clone()])
    });
    done(app.act(close(plan(&app))));
    assert!(matches!(
        app.summary(index, session).unwrap().disposition,
        Some(rampant_protocol::Disposition::Archived { .. })
    ));
    assert!(matches!(
        &app.store.get(workspace).unwrap().view,
        View::Workspace(view) if !view.sidebar_projects.contains(&project) && view.layouts.is_empty()
    ));
}

fn speed_handshake() -> String {
    let capture = &scripts("choose")[0];
    let (handshake, _) = capture.split_once("\"method\": \"turn/start\"").unwrap();
    handshake.rsplit_once('\n').unwrap().0.to_owned()
}

#[test]
fn an_unrequested_paid_speed_is_cleared_before_a_turn() {
    let mut script = speed_handshake().replace(
        "\"serviceTier\": \"default\"",
        "\"serviceTier\": \"priority\"",
    );
    script.push_str(r#"
{"dir":"in","msg":{"method":"thread/settings/update","id":"clear"},"match":{"params":{"serviceTier":null}}}
{"dir":"out","msg":{"id":"clear","result":{}}}
{"dir":"in","msg":{"method":"turn/start","id":"one"}}
"#);
    let live = Live::codex(&[script]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    send(&mut app, session, "first");
    wait_until("Standard and prompt", || {
        written(&live, &session.to_string(), "1").len() >= 8
    });
    let writes = written(&live, &session.to_string(), "1");
    assert_eq!(writes[6]["params"].get("serviceTier"), Some(&Value::Null));
}

/// A model and an effort chosen while a turn runs, and a steer sent then,
/// wait for the turn's end: Codex can't steer. The choices are written
/// first, each once Codex answered the one before, and the prompt after
/// them; an interrupt then stops the turn mid-stream.
#[test]
fn choices_and_prompts_wait_for_the_turn_and_an_interrupt_stops_it() {
    let live = Live::codex(&scripts("choose"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    send(&mut app, session, "Reply with one word: pong.");
    wait_until("the first turn and the models", || {
        let state = live.live_state(&session_id);
        matches!(state.turn, TurnState::Running { .. }) && !state.models.is_empty()
    });
    let unsupported = ActResult::Rejected {
        reason: Rejection::Unsupported {},
    };
    assert_eq!(
        app.act(Action::SetModel {
            session,
            model: "nope".into(),
            picked: false,
        }),
        unsupported
    );
    done(app.act(Action::SetModel {
        session,
        model: "gpt-6.2-sol".into(),
        picked: false,
    }));
    done(app.act(Action::SetEffort {
        session,
        effort: "low".into(),
        picked: false,
    }));
    send_as(
        &mut app,
        session,
        "Write a 600-word essay about rivers. Do not use any tools.",
        SendMode::Queue,
    );
    wait_until("the second turn to stream", || {
        let state = live.live_state(&session_id);
        matches!(state.turn, TurnState::Running { .. })
            && state.last_turn.is_some()
            && texts(&live.timeline(&session_id))
                .iter()
                .filter(|(who, _)| who == "agent")
                .count()
                > 1
    });
    let TurnState::Running { turn, .. } = live.live_state(&session_id).turn else {
        unreachable!();
    };
    done(app.act(Action::Interrupt { session, turn }));
    wait_turn(&live, &session_id, RunSeq(1), 2);

    let (at, writes): (Vec<u64>, Vec<Value>) =
        accepted(&live, &session_id, "1").into_iter().unzip();
    assert_eq!(
        methods(&writes)[6..],
        [
            "turn/start",
            "thread/settings/update",
            "thread/settings/update",
            "turn/start",
            "turn/interrupt"
        ]
    );
    assert_eq!(writes[7]["params"]["model"], "gpt-6.2-sol");
    assert_eq!(writes[8]["params"]["effort"], "low");
    // The interrupt names the turn Codex started for the essay.
    assert_eq!(
        writes[10]["params"]["turnId"],
        "01a24df5-bc9c-7040-9dc3-75f654bf9182"
    );
    // Nothing went into the first turn.
    let first_ended = out_end(&live, &session_id, "1", |m| m["method"] == "turn/completed");
    assert!(at[7] >= first_ended);
    // Each choice and the prompt wait for the answer to the one before.
    for ix in [7, 8] {
        let id = writes[ix]["id"].clone();
        let answered = out_end(&live, &session_id, "1", |m| {
            m["id"] == id && m.get("method").is_none()
        });
        assert!(at[ix + 1] >= answered, "{id}");
    }
    let state = live.live_state(&session_id);
    assert_eq!(state.model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(state.effort.as_deref(), Some("low"));
    let ended: Vec<_> = live
        .timeline(&session_id)
        .into_iter()
        .filter_map(|(_, i)| match i.body {
            ItemBody::Notice {
                notice: rampant_model::Notice::Interrupted {},
            } => Some(()),
            _ => None,
        })
        .collect();
    assert_eq!(ended.len(), 1);
}

#[test]
fn codex_compact_runs_on_an_idle_thread_and_recovers_from_refusal() {
    use rampant_model::Notice;
    let mut script = scripts("resume").remove(0);
    script.push_str(r#"
{"dir":"in","msg":{"id":"a","method":"thread/compact/start"}}
{"dir":"out","msg":{"id":"a","result":{}}}
{"dir":"out","msg":{"method":"turn/started","params":{"turn":{"id":"manual"}}}}
{"dir":"out","msg":{"method":"item/started","params":{"turnId":"manual","item":{"type":"contextCompaction","id":"c"}}}}
{"do":"wait","file":"finish"}
{"dir":"out","msg":{"method":"item/completed","params":{"turnId":"manual","item":{"type":"contextCompaction","id":"c"}}}}
{"dir":"out","msg":{"method":"turn/completed","params":{"turn":{"id":"manual","status":"completed"}}}}
{"dir":"in","msg":{"id":"b","method":"thread/compact/start"}}
{"dir":"out","msg":{"id":"b","error":{"code":-32601,"message":"unsupported"}}}
{"dir":"in","msg":{"id":"next","method":"turn/start"}}
{"dir":"out","msg":{"id":"next","result":{"turn":{"id":"after"}}}}
{"dir":"out","msg":{"method":"turn/completed","params":{"turn":{"id":"after","status":"completed"}}}}
"#);
    let live = Live::codex(&[script]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let id = session.to_string();
    let compact = || Action::Send {
        session,
        text: " /compact \n".into(),
        attachments: vec![],
        mode: SendMode::Steer,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    };
    send(&mut app, session, "Reply with one word: pong.");
    wait_turn(&live, &id, RunSeq(1), 1);
    done(app.act(compact()));
    let notices = || {
        live.timeline(&id)
            .into_iter()
            .filter_map(|(_, item)| match item.body {
                ItemBody::Notice { notice }
                    if matches!(
                        notice,
                        Notice::Compacting {}
                            | Notice::Compacted { .. }
                            | Notice::CompactFailed { .. }
                    ) =>
                {
                    Some(notice)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    wait_until("manual compaction", || notices() == [Notice::Compacting {}]);
    assert!(matches!(
        app.act(compact()),
        ActResult::Rejected {
            reason: Rejection::Busy { .. }
        }
    ));
    fs::write(live.codex_dir().join("finish"), "").unwrap();
    wait_turn(&live, &id, RunSeq(1), 2);
    done(app.act(compact()));
    wait_turn(&live, &id, RunSeq(1), 3);
    assert_eq!(
        notices(),
        [
            Notice::Compacted {
                pre_tokens: None,
                post_tokens: None
            },
            Notice::CompactFailed {
                message: Some("unsupported".into())
            }
        ]
    );
    send(&mut app, session, "/compact this file");
    wait_turn(&live, &id, RunSeq(1), 4);
    let writes = written(&live, &id, "1");
    let last = &writes[writes.len() - 3..];
    assert_eq!(
        methods(last),
        ["thread/compact/start", "thread/compact/start", "turn/start"]
    );
    for msg in &last[..2] {
        assert_eq!(msg["params"], serde_json::json!({"threadId": THREAD}));
    }
    assert_eq!(last[2]["params"]["input"][0]["text"], "/compact this file");
    assert_eq!(
        live.timeline(&id)
            .iter()
            .filter(|(_, i)| matches!(i.body, ItemBody::UserMessage { .. }))
            .count(),
        2
    );
}

/// The user's goal goes to Codex as theirs: a goal set on the idle thread
/// has Codex start turns of its own until it is complete, a new objective
/// replaces it, stopping its turn pauses it, and clearing it leaves none.
/// Each change shows in the timeline and the goal in the live state.
#[test]
fn a_goal_goes_to_codex_and_each_change_of_it_shows() {
    use rampant_model::{GoalChange, GoalStatus, Notice};
    let live = Live::codex(&scripts("goal"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    let goal = |live: &Live| live.live_state(&session_id).goal;
    let set_goal = |app: &mut App, change| app.act(Action::SetGoal { session, change });
    let set = |objective: &str| GoalChange::Set {
        objective: objective.into(),
    };
    // Nothing to pause.
    assert_eq!(
        set_goal(&mut app, GoalChange::Pause {}),
        ActResult::Rejected {
            reason: Rejection::NotFound {}
        }
    );
    send(&mut app, session, "Reply with one word: pong.");
    wait_turn(&live, &session_id, RunSeq(1), 1);

    done(set_goal(&mut app, set("Make the tests pass")));
    wait_until("Codex to complete the goal in a turn of its own", || {
        goal(&live).is_some_and(|g| g.status == GoalStatus::Complete)
    });
    wait_turn(&live, &session_id, RunSeq(1), 2);
    assert_eq!(goal(&live).unwrap().tokens_used, 1200);

    done(set_goal(&mut app, set("Ship the release")));
    wait_until("the turn Codex starts for the new goal", || {
        let state = live.live_state(&session_id);
        matches!(state.turn, TurnState::Running { .. })
            && state.last_turn.is_some_and(|t| t.n == 3)
            && state.native_turn.as_deref() == Some("goal-turn-2")
    });
    let TurnState::Running { turn, .. } = live.live_state(&session_id).turn else {
        unreachable!();
    };
    done(app.act(Action::Interrupt { session, turn }));
    wait_until("the goal to pause", || {
        goal(&live).is_some_and(|g| g.status == GoalStatus::Paused)
    });
    wait_turn(&live, &session_id, RunSeq(1), 3);
    done(set_goal(&mut app, GoalChange::Clear {}));
    wait_until("the goal to clear", || goal(&live).is_none());

    let writes = written(&live, &session_id, "1");
    let goals: Vec<_> = writes
        .iter()
        .filter(|w| {
            w["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("thread/goal/") || m == "turn/interrupt")
        })
        .collect();
    let methods: Vec<_> = goals.iter().map(|w| w["method"].clone()).collect();
    assert_eq!(
        methods,
        [
            "thread/goal/set",
            "thread/goal/clear",
            "thread/goal/set",
            "thread/goal/set",
            "turn/interrupt",
            "thread/goal/clear",
        ]
    );
    assert!(
        goals
            .iter()
            .filter(|w| w["method"] != "turn/interrupt")
            .all(|w| w["params"]["origin"] == "user")
    );
    assert_eq!(goals[3]["params"]["status"], "paused");
    let noted: Vec<_> = live
        .timeline(&session_id)
        .into_iter()
        .filter_map(|(_, i)| match i.body {
            ItemBody::Notice {
                notice: Notice::Goal { objective, status },
            } => Some((objective, status)),
            _ => None,
        })
        .collect();
    let tests = "Make the tests pass".to_owned();
    let release = "Ship the release".to_owned();
    assert_eq!(
        noted,
        [
            (tests.clone(), Some(GoalStatus::Active)),
            (tests.clone(), Some(GoalStatus::Complete)),
            (tests, None),
            (release.clone(), Some(GoalStatus::Active)),
            (release.clone(), Some(GoalStatus::Paused)),
            (release, None),
        ]
    );
}

/// A prompt sent as a steer while Codex's turn runs joins that turn,
/// once Codex has named it.
#[test]
fn a_steer_joins_the_turn_codex_runs() {
    let live = Live::codex(&scripts("steer"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    send(&mut app, session, "Pick a colour.");
    wait_until("Codex to name its turn", || {
        live.live_state(&session_id).native_turn.is_some()
    });
    done(app.act(Action::SetApprovals {
        session,
        mode: rampant_model::ApprovalMode::Ask,
    }));
    send_as(&mut app, session, "Make it teal.", SendMode::Steer);
    wait_turn(&live, &session_id, RunSeq(1), 2);
    let writes = written(&live, &session_id, "1");
    let steer = writes
        .iter()
        .find(|w| w["method"] == "turn/steer")
        .expect("a steer");
    assert_eq!(
        steer["params"]["expectedTurnId"],
        "01a24e00-0000-7000-8000-000000000001"
    );
    assert_eq!(steer["params"]["input"][0]["text"], "Make it teal.");
    assert!(steer["params"].get("approvalPolicy").is_none());
    assert!(steer["params"].get("sandboxPolicy").is_none());
    assert_eq!(
        live.live_state(&session_id).mode.as_deref(),
        Some("bypassPermissions")
    );
    assert_eq!(
        writes
            .iter()
            .filter(|w| w["method"] == "turn/start")
            .count(),
        1
    );
    let said = texts(&live.timeline(&session_id));
    assert!(
        said.contains(&("user".to_owned(), "Make it teal.".to_owned())),
        "{said:?}"
    );
    assert_eq!(said.last().unwrap().1, "Teal it is.");

    // The configuration Codex answered with held a credential: only the
    // instructions are spooled, and the thread carries them with rampant's.
    let spooled = fs::read_to_string(live.dir(&session_id, "1").join(session_dir::OUT)).unwrap();
    assert!(
        !spooled.contains("sk-test-SECRET") && !spooled.contains("mcp_servers"),
        "{spooled}"
    );
    let start = writes
        .iter()
        .find(|w| w["method"] == "thread/start")
        .unwrap();
    let instructions = start["params"]["developerInstructions"].as_str().unwrap();
    assert!(instructions.starts_with(&format!("Be brief.\n\n{}\n", rampant_daemon::skill::HINT)));
    assert!(instructions.contains("request_user_input_async"));
    assert!(instructions.contains("end your turn"));
}

#[test]
fn async_questions_take_prompts_after_completion_and_during_work() {
    use rampant_protocol::{AttentionReason, SessionStatus, Topic};

    let live = Live::codex(&[include_str!("async-questions.ndjson").into()]);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let session = new_session(&live, &mut app, false);
    let id = session.to_string();
    let question = |app: &App, status: SessionStatus| {
        let row = app.summary(index, session)?;
        let attention = row.effective_attention?;
        (row.status == status && attention.reason == AttentionReason::Question {})
            .then_some(attention.cause_id)
    };
    send(&mut app, session, "Choose an accent colour");
    wait_turn(&live, &id, RunSeq(1), 1);
    app.wait("an idle session with a question", |app| {
        question(app, SessionStatus::Idle {}).is_some()
    });
    let cause = question(&app, SessionStatus::Idle {}).unwrap();
    done(app.act(Action::MarkSeen {
        session,
        turn: live.live_state(&id).last_turn,
    }));
    app.wait("the completed turn marked seen", |app| {
        app.summary(index, session).is_some_and(|s| !s.unseen)
    });
    assert_eq!(
        question(&app, SessionStatus::Idle {}).as_ref(),
        Some(&cause)
    );
    let questions = || {
        live.timeline(&id)
            .into_iter()
            .filter_map(|(_, item)| match item.body {
                ItemBody::AsyncQuestions { context, questions } => {
                    assert!(context.is_empty());
                    Some(questions)
                }
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>()
    };
    let first = questions();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].options, ["Teal", "Blue", "Green", "Red"]);
    assert!(live.live_state(&id).open_requests.is_empty());
    assert_eq!(
        texts(&live.timeline(&id)).last().unwrap().1,
        "Waiting for your choice."
    );
    send(
        &mut app,
        session,
        &rampant_model::async_questions::reply(&first[0], &first[0].options[1]),
    );
    wait_until("a second question while Codex runs", || {
        questions().len() == 2
    });
    let second = questions().pop().unwrap();
    assert!(second.options.is_empty());
    assert!(live.live_state(&id).open_requests.is_empty());
    app.wait("a new question while working", |app| {
        question(app, SessionStatus::Working {}).is_some_and(|next| next != cause)
    });
    send_as(
        &mut app,
        session,
        &rampant_model::async_questions::reply(&second, "Keep it light."),
        SendMode::Steer,
    );
    wait_turn(&live, &id, RunSeq(1), 3);
    app.wait("only the unread completion after answering", |app| {
        app.summary(index, session)
            .and_then(|s| s.effective_attention)
            .is_some_and(|a| a.reason == AttentionReason::TurnCompleted {})
    });
    let writes = written(&live, &id, "1");
    let prompts = writes
        .iter()
        .filter(|w| matches!(w["method"].as_str(), Some("turn/start" | "turn/steer")))
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 3);
    assert_eq!(prompts[1]["method"], "turn/start");
    assert_eq!(prompts[2]["method"], "turn/steer");
    assert_eq!(prompts[2]["params"]["expectedTurnId"], "t2");
    for (prompt, call, title, answer) in [
        (prompts[1], "call_color", "Which accent?", "Blue"),
        (prompts[2], "call_notes", "Any notes?", "Keep it light."),
    ] {
        let text = prompt["params"]["input"][0]["text"].as_str().unwrap();
        let body = text
            .strip_prefix("<send_user_message_question_reply>\n")
            .unwrap()
            .strip_suffix("\n</send_user_message_question_reply>")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            serde_json::json!([{
                "questionItemId": format!("[\"request_user_input_async\",\"{call}\",0]"),
                "question": title, "answer": answer
            }])
        );
    }
    assert_eq!(
        texts(&live.timeline(&id)).last().unwrap().1,
        "Updated the palette."
    );
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// A repository at `base/repo` with a worktree at `base/feature` one commit
/// ahead, whose merge into `main` blocks in a `pre_merge` hook until
/// [`PausedMerge::release`], or until the hook gives up after a few
/// minutes. Dropping it releases the hook, so a failed test leaves no
/// merge waiting.
struct PausedMerge {
    base: PathBuf,
    root: PathBuf,
    feature: PathBuf,
    project: rampant_protocol::ProjectId,
}

impl PausedMerge {
    fn new(live: &Live) -> Self {
        let base = live.env.home.path().join(format!("merge-{}", now_ns()));
        fs::create_dir_all(base.join("repo")).unwrap();
        // The paths git reports, which rampantd knows worktrees by: macOS's
        // temporary directory is behind a symlink.
        let base = fs::canonicalize(&base).unwrap();
        let (root, feature) = (base.join("repo"), base.join("feature"));
        git(&root, &["init", "-q", "-b", "main"]);
        fs::write(
            root.join(".rampant.yaml"),
            r#"worktree:
  hooks:
    pre_merge:
      - |
        echo $$ > "$RAMPANT_PROJECT_ROOT/../merge.pid"
        n=0
        while [ ! -e "$RAMPANT_PROJECT_ROOT/../release" ] && [ $n -lt 6000 ]; do
          sleep 0.05
          n=$((n + 1))
        done
"#,
        )
        .unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                feature.to_str().unwrap(),
            ],
        );
        git(
            &feature,
            &["commit", "-q", "--allow-empty", "-m", "feature"],
        );
        let project = match live.ctl(Ctl::ProjectAdd {
            path: root.clone(),
            name: None,
        }) {
            Response::ProjectAdded { project_id, .. } => rampant_protocol::ProjectId(project_id),
            other => panic!("{other:?}"),
        };
        Self {
            base,
            root,
            feature,
            project,
        }
    }

    /// Starts merging the worktree and returns once its `pre_merge` hook
    /// runs, holding the worktree.
    fn start(&self, app: &App) -> ActionId {
        let merge = rampant_client::new_action_id();
        app.client.act_with_id(
            merge,
            Action::MergeWorktree {
                worktree: rampant_protocol::WorktreeRef {
                    project: self.project.clone(),
                    path: self.feature.to_str().unwrap().to_owned(),
                },
                wait: false,
                into: None,
                rebase: Some(true),
                no_verify: false,
                from: None,
                remove: false,
                rebase_busy: false,
            },
        );
        wait_until("the pre_merge hook to start", || {
            self.base.join("merge.pid").exists()
        });
        merge
    }

    fn release(&self) {
        let _ = fs::write(self.base.join("release"), "");
    }

    /// Lets the hook end and checks the merge went through.
    fn finish(&self, app: &mut App, merge: ActionId) {
        self.release();
        let result = app.ack(merge);
        assert!(
            matches!(
                result,
                ActResult::Done {
                    created: Some(Created::Merged { .. }),
                    ..
                }
            ),
            "{result:?}"
        );
    }
}

impl Drop for PausedMerge {
    fn drop(&mut self) {
        self.release();
    }
}

fn new_codex_session(live: &Live, app: &mut App, cwd: &std::path::Path) -> SessionId {
    match app.act(Action::NewSession {
        parent: None,
        harness: Harness::Codex,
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

fn turn_starts(live: &Live, session: &str) -> usize {
    written(live, session, "1")
        .iter()
        .filter(|w| w["method"] == "turn/start")
        .count()
}

/// A Codex agent in a project's main checkout that ended its turn on an
/// async question takes a plain follow-up at once while another worktree
/// merges into that checkout: the merge's pre_merge hook still runs when
/// `turn/start` goes out.
#[test]
fn a_prompt_starts_a_turn_while_a_worktree_merges_into_its_checkout() {
    let live = Live::codex(&[include_str!("async-questions.ndjson").into()]);
    let mut app = App::new(&live);
    let merge = PausedMerge::new(&live);
    let session = new_codex_session(&live, &mut app, &merge.root);
    let id = session.to_string();
    send(&mut app, session, "Choose an accent colour");
    wait_turn(&live, &id, RunSeq(1), 1);
    wait_until("the async question", || {
        live.timeline(&id)
            .iter()
            .any(|(_, item)| matches!(item.body, ItemBody::AsyncQuestions { .. }))
    });

    let merging = merge.start(&app);
    send(&mut app, session, "What would the second option look like?");
    // The hook waits for `release`, so the merge still runs.
    wait_until("the follow-up's turn/start", || {
        turn_starts(&live, &id) == 2
    });
    merge.finish(&mut app, merging);
}

/// Codex's question for the user opens a question card, and the answer
/// goes back by the question's ID.
#[test]
fn a_question_codex_asks_is_answered() {
    let live = Live::codex(&scripts("question"));
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    send(&mut app, session, "Ask me which colour.");
    let open = wait_request(&live, &session_id);
    let Request::Question { questions } = &open.req else {
        panic!("{open:?}");
    };
    assert_eq!(questions[0].question, "Which colour?");
    done(app.act(Action::Answer {
        session,
        request: open.id.clone(),
        answers: vec![rampant_protocol::QuestionAnswer {
            question: questions[0].question.clone(),
            labels: vec!["Teal".into()],
            text: None,
        }],
        from: None,
    }));
    wait_turn(&live, &session_id, RunSeq(1), 1);
    let writes = written(&live, &session_id, "1");
    let answer = writes.iter().find(|w| w["id"] == 7).expect("an answer");
    assert_eq!(answer["result"]["answers"]["colour"]["answers"][0], "Teal");
    assert_eq!(
        texts(&live.timeline(&session_id)).last().unwrap().1,
        "Teal."
    );
}

#[test]
fn codex_interaction_sends_only_explicit_permission_grants() {
    use rampant_protocol::{FetchReq, interaction::Decision};
    use serde_json::json;
    let profile = json!({"network":{"enabled":true},"fileSystem":{
        "read":["/fixture"],"write":null,
        "entries":[{"path":{"type":"path","path":"/fixture"},"access":"read"}]
    }});
    for (decision, scope, granted) in [
        (Decision::Allow, "turn", profile.clone()),
        (Decision::AllowSession, "session", profile.clone()),
        (Decision::Decline, "turn", json!({})),
        (Decision::Cancel, "turn", json!({})),
    ] {
        let script = scripts("unsupported").remove(0).lines().map(|line| {
            if line.contains("doesn't serve") {
                return json!({"dir":"in","msg":{"id":7},"match":{"result":{"permissions":granted,"scope":scope}}}).to_string();
            }
            if line.contains("mcpServer/futureThing/request") {
                let mut row: serde_json::Value = serde_json::from_str(line).unwrap();
                row["msg"]["method"] = json!("item/permissions/requestApproval");
                row["msg"]["params"]["permissions"] = profile.clone();
                return row.to_string();
            }
            line.to_owned()
        }).collect::<Vec<_>>().join("\n");
        let live = Live::codex(&[script]);
        let mut app = App::new(&live);
        let session = new_session(&live, &mut app, false);
        let id = session.to_string();
        send(&mut app, session, "Read it.");
        let request = wait_request(&live, &id).id;
        app.fetch(FetchReq::Interaction {
            session,
            request,
            decision,
        })
        .unwrap();
        wait_turn(&live, &id, RunSeq(1), 1);
        assert!(live.live_state(&id).open_requests.is_empty());
        assert_eq!(texts(&live.timeline(&id)).last().unwrap().1, "Teal.");
    }
}

/// Codex asking a private form, which takes only `private-response`.
fn form_script() -> String {
    use serde_json::json;
    scripts("unsupported").remove(0).lines().map(|line| {
        if line.contains("doesn't serve") {
            return json!({"dir":"in","msg":{"id":7},"match":{"result":{"action":"accept","content":{"colour":"private-response"}}}}).to_string();
        }
        line.replace("mcpServer/futureThing/request", "mcpServer/elicitation/request")
            .replace("Which colour?", "private-question")
    }).collect::<Vec<_>>().join("\n")
}

#[test]
fn codex_interaction_survives_daemon_restart_and_never_replays_a_form_answer() {
    use rampant_protocol::{
        FetchBody, FetchReq,
        interaction::{Decision, Kind},
    };
    use serde_json::json;
    let mut live = Live::codex(&[form_script()]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let id = session.to_string();
    send(&mut app, session, "Ask me which colour.");
    let open = wait_request(&live, &id);
    assert!(matches!(open.req, Request::Interactive {}));
    let fetch = |decision| FetchReq::Interaction {
        session,
        request: open.id.clone(),
        decision,
    };
    let Ok(FetchBody::Interaction {
        prompt: Some(prompt),
        ..
    }) = app.fetch(fetch(Decision::Inspect))
    else {
        panic!("missing form")
    };
    assert!(matches!(prompt.kind, Kind::Form(_)));
    assert!(app.fetch(fetch(Decision::Allow)).is_err());
    assert!(
        app.fetch(fetch(Decision::Submit(json!({"colour":true}))))
            .is_err()
    );
    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    assert_eq!(wait_request(&live, &id).id, open.id);
    let submit = fetch(Decision::Submit(json!({"colour":"private-response"})));
    assert!(!format!("{submit:?}").contains("private-response"));
    app.fetch(submit.clone()).unwrap();
    wait_turn(&live, &id, RunSeq(1), 1);
    assert!(app.fetch(submit).is_err());
    assert!(live.live_state(&id).open_requests.is_empty());
    assert_eq!(texts(&live.timeline(&id)).last().unwrap().1, "Teal.");
    for file in [IN_LOG, session_dir::OUT, "err.bin"] {
        let bytes = fs::read(live.dir(&id, "1").join(file)).unwrap();
        let data = String::from_utf8_lossy(&bytes);
        assert!(!data.contains("private-question") && !data.contains("private-response"));
    }
}

/// Where the test's Codex keeps thread [`THREAD`].
fn rollout(live: &Live) -> PathBuf {
    live.codex_home()
        .join("sessions/2026/12/07")
        .join(format!("rollout-2026-12-07T02-40-00-{THREAD}.jsonl"))
}

/// A thread Codex kept continues in a new run, which resumes it over the
/// app server; once its rollout is gone, resuming is refused.
#[test]
fn a_send_after_codex_exits_resumes_its_thread() {
    let mut runs = scripts("resume");
    runs[0].push_str("{\"do\": \"exit\", \"code\": 0}\n");
    let live = Live::codex(&runs);
    let file = rollout(&live);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{}\n").unwrap();
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let session_id = session.to_string();
    send(&mut app, session, "Reply with one word: pong.");
    wait_until("the run to end", || {
        matches!(live.live_state(&session_id).run, RunState::Ended { .. })
    });
    let resume = || {
        live.ctl(Ctl::Resume {
            session_id: session_id.clone(),
        })
    };
    fs::remove_file(&file).unwrap();
    match resume() {
        Response::ResumeBlocked {
            check: ctl::Check::Unavailable,
            ..
        } => {}
        other => panic!("{other:?}"),
    }
    fs::write(&file, "{}\n").unwrap();
    send(
        &mut app,
        session,
        "What one word did you reply in your last turn?",
    );
    wait_turn(&live, &session_id, RunSeq(2), 1);
    let writes = written(&live, &session_id, "2");
    assert_eq!(
        methods(&writes),
        [
            "initialize",
            "initialized",
            "skills/extraRoots/set",
            "model/list",
            "config/read",
            "thread/resume",
            "turn/start"
        ]
    );
    assert_eq!(writes[5]["params"]["threadId"], THREAD);
    assert_eq!(writes[5]["params"]["excludeTurns"], true);
    assert_eq!(writes[6]["params"]["threadId"], THREAD);
    let said = texts(&live.timeline(&session_id));
    assert_eq!(said.iter().filter(|(who, _)| who == "agent").count(), 2);
}

/// A thread Codex kept outside rampant resumes in a new session, which shows
/// the thread's earlier conversation above its own turns, once, however
/// the rollout grows.
#[test]
fn a_thread_kept_outside_rampant_resumes_with_its_conversation() {
    let live = Live::codex(&[scripts("resume").remove(1)]);
    let file = rollout(&live);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let line = |kind: &str, payload: Value| {
        let mut payload = payload;
        payload["type"] = kind.into();
        serde_json::json!({"timestamp": "2026-12-07T02:40:00.000Z", "type": "event_msg",
            "payload": payload})
        .to_string()
            + "\n"
    };
    let item = |item: Value| {
        line(
            "item_completed",
            serde_json::json!({"thread_id": THREAD, "turn_id": TURN, "item": item}),
        )
    };
    // What the model saw, which the search reads.
    let seen = |text: &str| {
        serde_json::json!({"timestamp": "2026-12-07T02:40:00.000Z", "type": "response_item",
            "payload": {"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": text}]}})
        .to_string()
            + "\n"
    };
    let rolled_back = [
        seen("untangle the giraffe parser"),
        line(
            "item_completed",
            serde_json::json!({"thread_id": THREAD, "turn_id": "t0", "item":
                {"type": "UserMessage", "id": "u0",
                    "content": [{"type": "text", "text": "untangle the giraffe parser"}]}}),
        ),
        line("thread_rolled_back", serde_json::json!({"num_turns": 1})),
    ]
    .concat();
    let earlier = [
        serde_json::json!({"timestamp": "2026-12-07T02:40:00.000Z", "type": "session_meta",
            "payload": {"id": THREAD, "cwd": "/w"}})
        .to_string()
            + "\n",
        rolled_back,
        seen("untangle the zebra parser"),
        item(serde_json::json!({"type": "UserMessage", "id": "u1",
            "content": [{"type": "text", "text": "untangle the zebra parser"}]})),
        item(
            serde_json::json!({"type": "CommandExecution", "id": "c1", "status": "completed",
            "command": ["/bin/zsh", "-lc", "ls"], "cwd": "/w",
            "aggregated_output": "parser.rs", "exit_code": 0}),
        ),
        item(serde_json::json!({"type": "AgentMessage", "id": "a1",
            "content": [{"type": "Text", "text": "Untangled."}]})),
    ]
    .concat();
    fs::write(&file, &earlier).unwrap();
    let mut app = App::new(&live);
    let cwd = project(&live);
    let ActResult::Done {
        created: Some(Created::Session { session }),
        ..
    } = app.act(Action::NewSession {
        parent: None,
        harness: Harness::Codex,
        cwd: cwd.to_str().unwrap().to_owned(),
        resume: Some(THREAD.to_owned()),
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
    let session_id = session.to_string();
    let shown = |live: &Live| -> Vec<String> {
        live.timeline(&session_id)
            .into_iter()
            .filter_map(|(_, item)| match item.body {
                ItemBody::UserMessage { text, .. } => Some(format!("user: {text}")),
                ItemBody::AssistantText { text, .. } => Some(format!("agent: {text}")),
                ItemBody::ToolCall {
                    tool: ToolKind::Bash,
                    ..
                } => Some("bash".to_owned()),
                ItemBody::Notice {
                    notice: rampant_model::Notice::Imported { harness, .. },
                } => Some(format!("note: {harness:?}")),
                _ => None,
            })
            .collect()
    };
    wait_until("the earlier conversation to show", || {
        shown(&live)
            == [
                "user: untangle the zebra parser",
                "bash",
                "agent: Untangled.",
                "note: Codex",
            ]
    });
    // A search leads to the message in it, and nowhere for one that was
    // rolled back.
    let mut find = |query: &str| {
        let mut hits = Vec::new();
        wait_until("the thread to be found", || {
            let found = app.fetch(rampant_protocol::FetchReq::SearchHistory {
                query: query.into(),
                limit: 10,
                profile: None,
            });
            if let Ok(rampant_protocol::FetchBody::SearchHistory { hits: found, .. }) = found {
                hits = found;
            }
            hits.first().is_some_and(|h| h.snippet.is_some())
        });
        let snippet = hits[0].snippet.clone().unwrap();
        app.fetch(rampant_protocol::FetchReq::FindMessage {
            session,
            harness: hits[0].harness,
            native_id: hits[0].native_id.clone(),
            message: snippet.message.unwrap(),
            find: snippet.find,
        })
    };
    let first = live.timeline(&session_id)[0].1.id.clone();
    let found = find("zebra");
    assert!(
        matches!(&found, Ok(rampant_protocol::FetchBody::FindMessage { item, .. }) if *item == first),
        "{found:?}"
    );
    assert_eq!(
        find("giraffe"),
        Err(rampant_protocol::FetchError::NotFound {})
    );
    send(
        &mut app,
        session,
        "What one word did you reply in your last turn?",
    );
    wait_turn(&live, &session_id, RunSeq(1), 1);
    let writes = written(&live, &session_id, "1");
    assert_eq!(methods(&writes)[5], "thread/resume");
    assert_eq!(writes[5]["params"]["threadId"], THREAD);
    // The rollout the run appends to isn't read again: its turn shows once.
    fs::write(
        &file,
        earlier
            + &item(serde_json::json!({"type": "UserMessage", "id": "u2",
                "content": [{"type": "text", "text": "appended"}]})),
    )
    .unwrap();
    let said = shown(&live);
    assert_eq!(said.len(), 6, "{said:?}");
    assert_eq!(said[3], "note: Codex");
    assert_eq!(
        said[4],
        "user: What one word did you reply in your last turn?"
    );
    assert!(said[5].starts_with("agent: "), "{said:?}");
}

/// The thread a fork of [`THREAD`] opens.
const CHILD: &str = "01a24f00-0000-7000-8000-0000000000c1";

/// The Codex turn `resume`'s first script runs.
const TURN: &str = "01a24df0-75af-79f2-9dac-73839d6d4b54";

/// `resume`'s second script, as Codex forking [`THREAD`] into [`CHILD`].
fn forked_run() -> String {
    scripts("resume")[1]
        .replace(THREAD, CHILD)
        .replace(r#""method": "thread/resume""#, r#""method": "thread/fork""#)
}

/// A rewind goes on in a fork of the thread before the prompt's turn,
/// leaving the thread rewound from as it was.
#[test]
fn a_rewind_forks_codex_s_thread_before_the_prompt_s_turn() {
    let live = Live::codex(&[scripts("resume").remove(0), forked_run()]);
    let file = rollout(&live);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{}\n").unwrap();
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, false);
    let id = session.to_string();
    let first = send(&mut app, session, "Reply with one word: pong.");
    wait_turn(&live, &id, RunSeq(1), 1);
    let rewind_to_first = || Action::Rewind {
        session,
        to: rampant_model::ItemId::for_action(first),
        files: false,
    };
    // Without the thread's rollout there is nothing to fork.
    let kept = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    let refused = app.act(rewind_to_first());
    assert!(
        matches!(&refused, ActResult::Rejected { reason: Rejection::CannotRewind { reason } }
            if reason.contains("no rollout")),
        "{refused:?}"
    );
    fs::write(&file, kept).unwrap();
    // The intent key alone needn't reproduce the IDs recorded by the
    // shim and Codex. Keep the write and its response under a different key.
    let mut db = live.env.db();
    let tx = db.transaction().unwrap();
    for sql in [
        "UPDATE outbox SET intent_id = 'recorded' WHERE intent_id = \
         (SELECT intent_id FROM prompts WHERE action_id = ?1)",
        "UPDATE prompts SET intent_id = 'recorded' WHERE action_id = ?1",
    ] {
        assert_eq!(tx.execute(sql, [first.to_string()]).unwrap(), 1);
    }
    tx.commit().unwrap();
    let rewind = app.act(rewind_to_first());
    assert!(
        matches!(rewind, ActResult::Done { .. }),
        "{rewind:?}\n{}",
        live.log()
    );
    wait_until("the rewound run to end", || {
        matches!(live.live_state(&id).run, RunState::Ended { .. })
    });
    let action = || Action::Send {
        attachments: Vec::new(),
        session,
        text: "What one word did you reply in your last turn?".into(),
        mode: SendMode::Queue,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    };
    let mut sent = app.act(action());
    while sent
        == (ActResult::Rejected {
            reason: Rejection::StopPending {},
        })
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
        sent = app.act(action());
    }
    assert!(matches!(sent, ActResult::Done { .. }), "{sent:?}");
    wait_turn(&live, &id, RunSeq(2), 1);
    let writes = written(&live, &id, "2");
    assert_eq!(methods(&writes)[5], "thread/fork");
    assert_eq!(writes[5]["params"]["threadId"], THREAD);
    assert_eq!(writes[5]["params"]["beforeTurnId"], TURN);
    assert!(writes[5]["params"].get("lastTurnId").is_none());
    assert_eq!(writes[6]["params"]["threadId"], CHILD);
    // Only the prompt sent since shows.
    let users: Vec<String> = texts(&live.timeline(&id))
        .into_iter()
        .filter(|(who, _)| who == "user")
        .map(|(_, t)| t)
        .collect();
    assert_eq!(users, ["What one word did you reply in your last turn?"]);
}

/// Codex's modes are each turn's approvals, sandbox and reviewer:
/// bypassing permissions skips approvals unsandboxed, the default asks in
/// a read-only sandbox, accepting edits writes the workspace and auto has
/// Codex's own reviewer decide what leaves it.
#[test]
fn codex_modes_are_each_turn_s_approvals_and_sandbox() {
    use rampant_model::{AgentMode, ApprovalMode};
    let mut script = scripts("tool-approval").remove(0);
    let start = script
        .lines()
        .find(|line| line.contains("turn/start"))
        .unwrap();
    script.insert_str(script.find(start).unwrap(), r#"{"dir":"in","msg":{"method":"thread/settings/update","id":"fast"},"match":{"params":{"serviceTier":"priority"}}}
{"dir":"out","msg":{"id":"fast","result":{}}}
"#);
    script.push_str(r#"
{"dir":"in","msg":{"method":"turn/start","id":"two"}}
{"dir":"out","msg":{"id":"two","result":{"turn":{"id":"two"}}}}
{"dir":"out","msg":{"method":"turn/completed","params":{"turn":{"id":"two","status":"completed"}}}}
{"dir":"in","msg":{"method":"turn/start","id":"three"}}
{"dir":"out","msg":{"id":"three","result":{"turn":{"id":"three"}}}}
{"dir":"out","msg":{"method":"turn/completed","params":{"turn":{"id":"three","status":"completed"}}}}
{"dir":"in","msg":{"method":"turn/start","id":"four"}}
{"dir":"out","msg":{"id":"four","result":{"turn":{"id":"four"}}}}
{"dir":"out","msg":{"method":"turn/completed","params":{"turn":{"id":"four","status":"completed"}}}}
{"dir":"in","msg":{"method":"turn/start","id":"five"}}
{"dir":"out","msg":{"id":"five","result":{"turn":{"id":"five"}}}}
{"dir":"out","msg":{"method":"turn/completed","params":{"turn":{"id":"five","status":"completed"}}}}
"#);
    let live = Live::codex(&[script]);
    let mut app = App::new(&live);
    let session = new_session(&live, &mut app, true);
    let sid = session.to_string();
    let index = app.subscribe(rampant_protocol::Topic::Index {});
    let handle = app.subscribe(rampant_protocol::Topic::Live { session });
    app.wait("Codex catalog", |app| {
        app.live(handle).is_some_and(|s| !s.models().is_empty())
    });
    done(app.act(Action::SetSpeed {
        session,
        tier: "priority".into(),
        confirmed: true,
    }));
    let select = |app: &mut App, mode, approvals| {
        done(app.act(Action::SetMode { session, mode }));
        app.wait("the approvals published", |app| {
            app.summary(index, session).is_some_and(|s| {
                s.mode == Some(mode) && s.approvals == approvals && s.run_approvals.is_none()
            })
        });
    };
    send(&mut app, session, "Run the shell command `touch b.txt`.");
    let open = wait_request(&live, &sid);
    send(&mut app, session, "queued");
    select(&mut app, AgentMode::Bypass, ApprovalMode::Skip);
    assert_eq!(live.live_state(&sid).mode.as_deref(), Some("default"));
    done(app.act(Action::Approve {
        session,
        request: open.id,
        mode: None,
        from: None,
        chat: None,
    }));
    wait_turn(&live, &sid, RunSeq(1), 2);
    assert_eq!(
        live.live_state(&sid).mode.as_deref(),
        Some("bypassPermissions")
    );

    select(&mut app, AgentMode::Default, ApprovalMode::Ask);
    send(&mut app, session, "ask again");
    wait_turn(&live, &sid, RunSeq(1), 3);
    let state = live.live_state(&sid);
    assert_eq!(state.mode.as_deref(), Some("default"));
    assert_eq!(state.speed.unwrap().tier, "priority");
    select(&mut app, AgentMode::AcceptEdits, ApprovalMode::Ask);
    send(&mut app, session, "edit");
    wait_turn(&live, &sid, RunSeq(1), 4);
    assert_eq!(live.live_state(&sid).mode.as_deref(), Some("acceptEdits"));
    select(&mut app, AgentMode::Auto, ApprovalMode::Ask);
    send(&mut app, session, "review");
    wait_turn(&live, &sid, RunSeq(1), 5);
    assert_eq!(live.live_state(&sid).mode.as_deref(), Some("auto"));
    let writes = written(&live, &sid, "1");
    assert_eq!(
        methods(&writes)[5..],
        [
            "thread/start",
            "thread/settings/update",
            "turn/start",
            "reply",
            "turn/start",
            "turn/start",
            "turn/start",
            "turn/start"
        ]
    );
    assert_eq!(writes[5]["params"]["sandbox"], "read-only");
    assert_eq!(writes[6]["params"]["serviceTier"], "priority");
    assert_eq!(writes[8]["result"]["decision"], "accept");
    assert_eq!(writes[9]["params"]["input"][0]["text"], "queued");
    for (i, policy, sandbox, reviewer) in [
        (7, "on-request", "readOnly", "user"),
        (9, "never", "dangerFullAccess", "user"),
        (10, "on-request", "readOnly", "user"),
        (11, "on-request", "workspaceWrite", "user"),
        (12, "on-request", "workspaceWrite", "auto_review"),
    ] {
        let params = &writes[i]["params"];
        assert_eq!(params["threadId"], writes[7]["params"]["threadId"]);
        assert_eq!(params["approvalPolicy"], policy);
        assert_eq!(params["approvalsReviewer"], reviewer);
        assert_eq!(
            params["sandboxPolicy"],
            serde_json::json!({"type": sandbox})
        );
        for key in ["sandbox", "serviceTier", "collaborationMode"] {
            assert!(params.get(key).is_none());
        }
    }
    let plan = app.act(Action::SetMode {
        session,
        mode: AgentMode::Plan,
    });
    assert_eq!(
        plan,
        ActResult::Rejected {
            reason: Rejection::Unsupported {}
        }
    );
}
