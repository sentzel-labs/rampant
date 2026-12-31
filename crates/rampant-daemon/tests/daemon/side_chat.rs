//! Side chats: sessions beside their parent that continue its
//! conversation, started, closed, reopened, deleted and archived with it,
//! against a real rampantd whose agents are fake-claude, fake-codex, fake-pi
//! and fake-agy processes.

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};

use rampant_client::{TopicHandle, View};
use rampant_daemon::ctl::{Request as Ctl, Response};
use rampant_model::{Harness, Item, ItemBody, Notice, PaneId, SessionId, TurnState};
use rampant_protocol::layout::{
    Axis, Binding, LayoutAction as L, LayoutTarget, Node, Placed, WorktreeLayout,
};
use rampant_protocol::{ActResult, Action, Created, Disposition, Rejection, SendMode, Topic};
use rampant_run::session_dir::{self, IN_LOG, InRecord};
use serde_json::Value;
use support::app::App;
use support::live::{HISTORY_TICK, Live, now_ns};
use support::wait_until;

/// The parent's Claude session.
const SID: &str = "3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915";
/// The Claude sessions side chats fork into.
const FORKS: [&str; 3] = [
    "5b0e2d1c-0000-4000-8000-0000000000a1",
    "5b0e2d1c-0000-4000-8000-0000000000a2",
    "5b0e2d1c-0000-4000-8000-0000000000a3",
];

fn u(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn user_line(uuid: &str, text: &str) -> String {
    format!(
        r#"{{"type":"user","session_id":"","parent_tool_use_id":null,"uuid":"{uuid}","message":{{"role":"user","content":"{text}"}}}}"#
    )
}

fn replay(sid: &str, uuid: &str, text: &str) -> String {
    format!(
        r#"{{"type":"user","message":{{"role":"user","content":"{text}"}},"session_id":"{sid}","parent_tool_use_id":null,"uuid":"{uuid}","isReplay":true}}"#
    )
}

fn assistant(sid: &str, id: &str, text: &str) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"model":"m","id":"{id}","type":"message","role":"assistant","content":[{{"type":"text","text":"{text}"}}]}},"parent_tool_use_id":null,"session_id":"{sid}","uuid":"{id}-u"}}"#
    )
}

fn result(sid: &str) -> String {
    format!(
        r#"{{"type":"result","subtype":"success","is_error":false,"result":"ok","stop_reason":"end_turn","num_turns":1,"session_id":"{sid}"}}"#
    )
}

fn system_init(sid: &str) -> String {
    format!(
        r#"{{"type":"system","subtype":"init","cwd":"/tmp","session_id":"{sid}","tools":[],"model":"m","permissionMode":"default","uuid":"init-u"}}"#
    )
}

/// Appends a transcript entry of Claude session `sid`, as Claude keeps it.
fn kept(sid: &str, entry: &str) -> String {
    format!("### append $FAKE_CLAUDE_DIR/projects/-p/{sid}.jsonl {entry}\n")
}

/// A transcript user entry, which history indexes.
fn kept_user(sid: &str, uuid: &str, parent: &str, text: &str) -> String {
    kept(
        sid,
        &format!(
            r#"{{"type":"user","sessionId":"{sid}","cwd":"/p","timestamp":"2026-01-01T00:00:00Z","uuid":"{uuid}","parentUuid":{parent},"message":{{"role":"user","content":"{text}"}}}}"#
        ),
    )
}

/// The parent's run: turn "first" answers "one", then turn "second" runs
/// until `go` exists, then answers "two" and waits for more.
fn parent_script(go: &Path) -> String {
    let mut s = format!(">>> {}\n", user_line(&u(1), "first"));
    s += &format!("{}\n{}\n", system_init(SID), replay(SID, &u(1), "first"));
    s += &kept_user(SID, &u(1), "null", "first");
    s += &kept(
        SID,
        &format!(
            r#"{{"type":"assistant","sessionId":"{SID}","timestamp":"2026-01-01T00:00:01Z","uuid":"msg_1-u","parentUuid":"{}"}}"#,
            u(1)
        ),
    );
    s += &format!("{}\n{}\n", assistant(SID, "msg_1", "one"), result(SID));
    s += &format!(">>> {}\n", user_line(&u(2), "second"));
    s += &format!("{}\n", replay(SID, &u(2), "second"));
    s += &format!("### await {}\n", go.display());
    s += &format!("{}\n{}\n", assistant(SID, "msg_2", "two"), result(SID));
    s += "### hang\n";
    s
}

/// A side chat's run in Claude session `native`: `args` checked, its
/// first prompt, whatever it is, answered "sure", and a transcript of its
/// own with `word` in it. With `go`, the turn waits for it to exist.
fn side_script(native: &str, args: Option<&str>, word: &str, go: Option<&Path>) -> String {
    let mut s = String::new();
    if let Some(args) = args {
        s += &format!("### args {args}\n");
    }
    s += &format!("### prompt {}\n", u(9));
    s += &format!("{}\n{}\n", system_init(native), replay(native, &u(9), "q"));
    s += &kept_user(native, &u(9), "null", word);
    if let Some(go) = go {
        s += &format!("### await {}\n", go.display());
    }
    s += &format!(
        "{}\n{}\n",
        assistant(native, "msg_s", "sure"),
        result(native)
    );
    s += "### hang\n";
    s
}

/// A new git repository, registered as a project, so that its sessions
/// have panes.
fn project(live: &Live) -> PathBuf {
    let root = fs::canonicalize(live.env.home.path())
        .unwrap()
        .join(format!("proj-{}", now_ns()));
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "init",
    ]);
    match live.ctl(Ctl::ProjectAdd {
        path: root.clone(),
        name: None,
    }) {
        Response::ProjectAdded { .. } => root,
        other => panic!("{other:?}"),
    }
}

/// A new session of `harness` in `cwd`.
fn new_session(live: &Live, app: &mut App, harness: Harness, cwd: &Path) -> SessionId {
    match app.act(Action::NewSession {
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
    }) {
        ActResult::Done {
            created: Some(Created::Session { session }),
            ..
        } => session,
        other => panic!("{other:?}\n{}", live.log()),
    }
}

fn send(session: SessionId, text: &str) -> Action {
    Action::Send {
        attachments: Vec::new(),
        session,
        text: text.into(),
        mode: SendMode::Queue,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    }
}

fn done(result: ActResult) {
    assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
}

/// Starts a side chat of `parent` asking `question`: the side chat and
/// its pane.
fn start(live: &Live, app: &mut App, parent: SessionId, question: &str) -> (SessionId, PaneId) {
    match app.act(Action::StartSideChat {
        session: parent,
        question: Some(question.into()),
    }) {
        ActResult::Done {
            created:
                Some(Created::Placed {
                    pane,
                    resource: Placed::Agent { session },
                    ..
                }),
            ..
        } => (session, pane),
        other => panic!("{other:?}\n{}", live.log()),
    }
}

/// Opens a side chat of `parent` that waits for its first prompt.
fn open(live: &Live, app: &mut App, parent: SessionId) -> SessionId {
    match app.act(Action::StartSideChat {
        session: parent,
        question: None,
    }) {
        ActResult::Done {
            created:
                Some(Created::Placed {
                    resource: Placed::Agent { session },
                    ..
                }),
            ..
        } => session,
        other => panic!("{other:?}\n{}", live.log()),
    }
}

/// Closes the pane showing `session`.
fn close_pane(app: &mut App, ws: TopicHandle, session: SessionId) {
    app.wait("its pane", |app| layout_of(app, ws, session).is_some());
    let layout = layout_of(app, ws, session).unwrap();
    let (window, pane) = layout.find(&Binding::Agent { session }).unwrap();
    done(app.act(Action::Layout(L::ClosePane {
        target: LayoutTarget {
            worktree: layout.worktree.clone(),
            base_rev: Some(layout.rev),
        },
        window,
        pane,
    })));
    app.wait("the pane to close", |app| {
        layout_of(app, ws, session).is_none()
    });
}

fn draft(session: SessionId, text: &str) -> Action {
    Action::SetDraft {
        session,
        text: text.into(),
        attachments: Vec::new(),
        base_rev: rampant_protocol::DraftRev(0),
    }
}

fn workspace(app: &mut App) -> TopicHandle {
    let handle = app.subscribe(Topic::Workspace {});
    app.wait("the workspace", |app| {
        app.store
            .get(handle)
            .is_some_and(|t| t.is_current() && !matches!(t.view, View::Empty))
    });
    handle
}

/// The layout that shows, or showed, `session`.
fn layout_of(app: &App, handle: TopicHandle, session: SessionId) -> Option<WorktreeLayout> {
    let binding = Binding::Agent { session };
    match &app.store.get(handle).unwrap().view {
        View::Workspace(w) => w
            .layouts
            .values()
            .find(|l| l.find(&binding).is_some())
            .cloned(),
        other => panic!("{other:?}"),
    }
}

/// The window showing `session`, its tree drawn with the names in
/// `names`: `[a | b]` left and right, `[a / b]` top and bottom; and
/// whether its pane is the selected one of the active window.
fn drawn(
    app: &App,
    handle: TopicHandle,
    session: SessionId,
    names: &[(SessionId, &str)],
) -> (String, bool) {
    fn draw(node: &Node, names: &[(SessionId, &str)]) -> String {
        match node {
            Node::Leaf {
                binding: Binding::Agent { session },
                ..
            } => names
                .iter()
                .find(|(s, _)| s == session)
                .map_or("?".to_owned(), |(_, n)| (*n).to_owned()),
            Node::Leaf { .. } => "terminal".to_owned(),
            Node::Split {
                axis,
                first,
                second,
                ..
            } => {
                let sep = match axis {
                    Axis::LeftRight => "|",
                    Axis::TopBottom => "/",
                };
                format!("[{} {sep} {}]", draw(first, names), draw(second, names))
            }
        }
    }
    let layout = layout_of(app, handle, session).expect("a pane showing it");
    let (window, pane) = layout.find(&Binding::Agent { session }).unwrap();
    let w = layout.window(window).unwrap();
    let selected = layout.active == Some(window) && w.selected == pane;
    (draw(&w.root, names), selected)
}

/// The JSON rampant wrote to `session`'s run `run`, in order.
fn written(live: &Live, session: &str, run: &str) -> Vec<Value> {
    let log = live.dir(session, run).join(IN_LOG);
    session_dir::scan_log::<InRecord>(&log)
        .unwrap()
        .records
        .into_iter()
        .filter_map(|r| match r {
            InRecord::Accepted { payload, .. } => Some(payload),
            _ => None,
        })
        .flat_map(|payload| {
            payload
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .map(|l| serde_json::from_slice::<Value>(l).unwrap())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The text blocks of the first prompt rampant wrote to `session`'s first
/// Claude run.
fn claude_prompt(live: &Live, session: &str) -> Vec<String> {
    claude_prompt_of(live, session, "1")
}

/// The user texts of `items`.
fn user_texts(items: &[(u64, Item)]) -> Vec<String> {
    items
        .iter()
        .filter_map(|(_, i)| match &i.body {
            ItemBody::UserMessage { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The arguments of the `n`-th fake-claude started, from 0.
fn claude_args(live: &Live, n: usize) -> String {
    let record: Value =
        serde_json::from_slice(&fs::read(live.fake.path().join(format!("record-{n}"))).unwrap())
            .unwrap();
    record["args"].to_string()
}

fn wait_turn(live: &Live, session: &str, n: u32) {
    wait_until(&format!("turn {n} of {session} to end"), || {
        let state = live.live_state(session);
        state.turn == TurnState::Idle {} && state.last_turn.is_some_and(|t| t.n >= n)
    });
}

fn running(live: &Live, session: &str) -> bool {
    matches!(live.live_state(session).turn, TurnState::Running { .. })
}

fn count(live: &Live, table: &str, session: SessionId) -> i64 {
    live.env
        .db()
        .query_row(
            &format!("SELECT count(*) FROM {table} WHERE session_id = ?1"),
            [session.to_string()],
            |r| r.get(0),
        )
        .unwrap()
}

fn exists(live: &Live, session: SessionId) -> bool {
    count(live, "sessions", session) == 1
}

fn disposition(app: &App, index: TopicHandle, session: SessionId) -> Option<Disposition> {
    app.summary(index, session).and_then(|s| s.disposition)
}

/// A side chat started while its parent runs a turn leaves that turn
/// alone: it is placed right of the parent's pane and selected, labelled
/// a side chat, and its question, queued as its first prompt, runs in a
/// fork of the parent's Claude session at the parent's last finished
/// reply. What the parent did since reaches the agent only, ahead of the
/// question; its timeline shows the question under the side chat's
/// notice. It takes no checkpoint.
#[test]
fn a_side_chat_starts_beside_its_running_parent_and_forks_its_last_reply() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let args = format!("--resume {SID} --fork-session --resume-session-at msg_1-u");
    let side = side_script(FORKS[0], Some(&args), "zebra", None);
    let live = Live::new(&[&parent_script(&go), &side]);
    let mut app = App::new(&live);
    let ws = workspace(&mut app);
    let cwd = project(&live);
    let index = app.subscribe(Topic::Index {});
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    let parent_id = parent.to_string();
    done(app.act(send(parent, "first")));
    wait_turn(&live, &parent_id, 1);
    done(app.act(send(parent, "second")));
    wait_until("the parent's second turn to run", || {
        running(&live, &parent_id)
    });
    let parent_run = live.live_state(&parent_id).run.clone();

    let (side, pane) = start(&live, &mut app, parent, "why?");
    let side_id = side.to_string();
    let names = [(parent, "P"), (side, "S")];
    app.wait("the side chat's pane", |app| {
        layout_of(app, ws, side).is_some()
    });
    assert_eq!(drawn(&app, ws, side, &names), ("[P | S]".to_owned(), true));
    assert_eq!(
        layout_of(&app, ws, side)
            .unwrap()
            .find(&Binding::Agent { session: side })
            .unwrap()
            .1,
        pane
    );
    // Its turn runs, the parent's still does, in the same run.
    wait_turn(&live, &side_id, 1);
    assert!(running(&live, &parent_id));
    assert_eq!(live.live_state(&parent_id).run, parent_run);
    app.wait("its row", |app| app.summary(index, side).is_some());
    let row = app.summary(index, side).unwrap();
    assert_eq!(row.side_chat_of, Some(parent));
    // Its title is claimed: none is generated for it.
    let claimed: bool = live
        .env
        .db()
        .query_row(
            "SELECT title_claimed FROM sessions WHERE session_id = ?1",
            [&side_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(claimed);

    // The agent got the framing and the parent's turn since, then the
    // question; the timeline shows the question.
    let blocks = claude_prompt(&live, &side_id);
    let [carried, question] = &blocks[..] else {
        panic!("{blocks:?}");
    };
    assert!(carried.starts_with("You are in a side chat"), "{carried}");
    assert!(carried.ends_with("- User: second"), "{carried}");
    assert!(!carried.contains("- User: first"), "{carried}");
    assert_eq!(question, "why?");
    let shown = live.timeline(&side_id);
    assert_eq!(user_texts(&shown), ["why?"]);
    assert!(matches!(
        shown.first().map(|(_, i)| &i.body),
        Some(ItemBody::Notice {
            notice: Notice::SideChat { from, mid_turn: true, no_reply: false, .. }
        }) if *from == parent
    ));
    assert_eq!(count(&live, "turn_checkpoints", side), 0);
    assert!(count(&live, "turn_checkpoints", parent) > 0);

    // A busy parent still can't be archived, its side chat left as it is.
    assert!(matches!(
        app.act(Action::Archive {
            session: parent,
            force: false
        }),
        ActResult::Rejected {
            reason: Rejection::Busy { .. }
        }
    ));
    assert_eq!(app.summary(index, side).unwrap().disposition, None);

    // Nor does a side chat of a side chat start, leaving nothing behind.
    let sessions = || -> i64 {
        live.env
            .db()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    let dirs = || {
        fs::read_dir(live.env.paths.data_dir.join("sessions"))
            .unwrap()
            .count()
    };
    let before = (sessions(), dirs());
    assert_eq!(
        app.act(Action::StartSideChat {
            session: side,
            question: Some("and?".into()),
        }),
        ActResult::Rejected {
            reason: Rejection::Unsupported {}
        }
    );
    assert_eq!((sessions(), dirs()), before);
    fs::write(&go, "").unwrap();
    wait_turn(&live, &parent_id, 2);
}

/// A side chat opened without a question runs nothing. Its first prompt,
/// sent once the parent has finished the turn that ran as it opened, forks
/// the parent at the reply of that turn, and carries nothing of it again.
#[test]
fn a_waiting_side_chat_starts_from_its_parent_as_its_first_prompt_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let args = format!("--resume {SID} --fork-session --resume-session-at msg_2-u");
    let parent_run = parent_script(&go).replace(
        "### hang\n",
        &(kept(
            SID,
            &format!(
                r#"{{"type":"assistant","sessionId":"{SID}","timestamp":"2026-01-01T00:00:02Z","uuid":"msg_2-u","parentUuid":"{}"}}"#,
                u(1)
            ),
        ) + "### hang\n"),
    );
    let side = side_script(FORKS[0], Some(&args), "zebra", None);
    let live = Live::new(&[&parent_run, &side]);
    let mut app = App::new(&live);
    let ws = workspace(&mut app);
    let cwd = project(&live);
    let index = app.subscribe(Topic::Index {});
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    let parent_id = parent.to_string();
    done(app.act(send(parent, "first")));
    wait_turn(&live, &parent_id, 1);
    done(app.act(send(parent, "second")));
    wait_until("the parent's second turn to run", || {
        running(&live, &parent_id)
    });

    let side = open(&live, &mut app, parent);
    let side_id = side.to_string();
    let names = [(parent, "P"), (side, "S")];
    app.wait("the side chat's pane", |app| {
        layout_of(app, ws, side).is_some()
    });
    assert_eq!(drawn(&app, ws, side, &names), ("[P | S]".to_owned(), true));
    app.wait("its row", |app| app.summary(index, side).is_some());
    assert_eq!(app.summary(index, side).unwrap().side_chat_of, Some(parent));
    let mid_turn = |live: &Live| match live.timeline(&side_id).first().map(|(_, i)| &i.body) {
        Some(ItemBody::Notice {
            notice: Notice::SideChat { mid_turn, .. },
        }) => *mid_turn,
        other => panic!("{other:?}"),
    };
    assert!(mid_turn(&live));

    // Asked for again, the one waiting is shown, and no other is made.
    assert_eq!(open(&live, &mut app, parent), side);
    let dirs = fs::read_dir(live.env.paths.data_dir.join("sessions"))
        .unwrap()
        .count();
    assert_eq!(dirs, 2);

    fs::write(&go, "").unwrap();
    wait_turn(&live, &parent_id, 2);
    assert_eq!(count(&live, "prompts", side), 0);
    assert!(
        !live.fake.path().join("record-1").exists(),
        "no agent before the first prompt"
    );

    done(app.act(send(side, "why?")));
    wait_turn(&live, &side_id, 1);
    let blocks = claude_prompt(&live, &side_id);
    let [carried, question] = &blocks[..] else {
        panic!("{blocks:?}");
    };
    assert!(carried.starts_with("You are in a side chat"), "{carried}");
    assert!(!carried.contains("second"), "{carried}");
    assert_eq!(question, "why?");
    assert!(!mid_turn(&live), "its notice says how the parent was then");
    assert_eq!(user_texts(&live.timeline(&side_id)), ["why?"]);

    // Used, it no longer stands in for a new one.
    assert_ne!(open(&live, &mut app, parent), side);
}

/// A side chat that waits for its first prompt goes with its pane, unless
/// it has a draft: then it is kept to reopen, until its parent is archived.
#[test]
fn a_waiting_side_chat_leaves_nothing_but_a_draft() {
    let live = Live::new(&[]);
    let mut app = App::new(&live);
    let ws = workspace(&mut app);
    let index = app.subscribe(Topic::Index {});
    let cwd = project(&live);
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    let blank = open(&live, &mut app, parent);
    app.wait("its row", |app| app.summary(index, blank).is_some());
    close_pane(&mut app, ws, blank);
    assert!(!exists(&live, blank));
    assert_eq!(count(&live, "session_forks", blank), 0);
    app.wait("its row to go", |app| app.summary(index, blank).is_none());
    let dir = live.env.paths.data_dir.join("sessions");
    assert!(!dir.join(blank.to_string()).exists());

    let drafted = open(&live, &mut app, parent);
    done(app.act(draft(drafted, "half a thought")));
    // Shown, it is still the one to ask in.
    assert_eq!(open(&live, &mut app, parent), drafted);
    close_pane(&mut app, ws, drafted);
    assert!(exists(&live, drafted));
    // Closed, it isn't: another opens, and it can be shown again.
    let second = open(&live, &mut app, parent);
    assert_ne!(second, drafted);
    done(app.act(Action::ReopenSideChat { session: drafted }));

    // Archived with the parent, the draft's is kept and the blank one goes.
    done(app.act(Action::Archive {
        session: parent,
        force: false,
    }));
    assert!(exists(&live, drafted));
    assert!(!exists(&live, second));
}

/// A blank agent whose side chat was never used either goes with it when
/// it is archived.
#[test]
fn a_blank_agent_with_a_waiting_side_chat_is_discarded_with_it() {
    let live = Live::new(&[]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    crate::support::wait_until("the parent", || exists(&live, parent));
    live.env
        .db()
        .execute("UPDATE sessions SET discardable = 1", [])
        .unwrap();
    let side = open(&live, &mut app, parent);
    done(app.act(Action::Archive {
        session: parent,
        force: false,
    }));
    assert!(!exists(&live, side));
    assert!(!exists(&live, parent));
}

/// The text blocks of the first prompt rampant wrote to run `run` of
/// Claude session `session`.
fn claude_prompt_of(live: &Live, session: &str, run: &str) -> Vec<String> {
    let prompt = written(live, session, run)
        .into_iter()
        .find(|w| w["type"] == "user")
        .expect("a prompt");
    match &prompt["message"]["content"] {
        Value::String(text) => vec![text.clone()],
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str().map(str::to_owned))
            .collect(),
        other => panic!("{other}"),
    }
}

/// A side chat of a parent whose Claude session was compacted since its
/// last finished reply doesn't fork there, as Claude can't resume at an
/// entry before its newest compaction: it starts afresh, carried the
/// conversation through that reply and what the parent did since.
#[test]
fn a_side_chat_of_a_compacted_parent_starts_afresh_with_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let boundary = format!(
        r#"{{"type":"system","subtype":"compact_boundary","sessionId":"{SID}","uuid":"b-u","parentUuid":null,"logicalParentUuid":"msg_1-u"}}"#
    );
    let parent = parent_script(&go).replacen(
        "### await",
        &format!("{}### await", kept(SID, &boundary)),
        1,
    );
    let side = side_script(FORKS[0], None, "zebra", None);
    let live = Live::new(&[&parent, &side]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    let parent_id = parent.to_string();
    done(app.act(send(parent, "first")));
    wait_turn(&live, &parent_id, 1);
    done(app.act(send(parent, "second")));
    let transcript = live.fake.path().join(format!("projects/-p/{SID}.jsonl"));
    wait_until("the parent's transcript to be compacted", || {
        running(&live, &parent_id)
            && fs::read_to_string(&transcript).is_ok_and(|t| t.contains("compact_boundary"))
    });

    let (side, _) = start(&live, &mut app, parent, "why?");
    let side_id = side.to_string();
    wait_turn(&live, &side_id, 1);
    let args = claude_args(&live, 1);
    assert!(!args.contains("--resume"), "{args}");
    let blocks = claude_prompt(&live, &side_id);
    let [carried, question] = &blocks[..] else {
        panic!("{blocks:?}");
    };
    assert!(carried.contains("first"), "{carried}");
    assert!(carried.contains("one"), "{carried}");
    assert!(carried.contains("You are in a side chat"), "{carried}");
    assert!(carried.ends_with("- User: second"), "{carried}");
    assert_eq!(question, "why?");
    assert!(running(&live, &parent_id));
    fs::write(&go, "").unwrap();
    wait_turn(&live, &parent_id, 2);
}

/// The hits of a history search, once the index has read everything
/// written before `marker`, a word only a transcript written last has.
fn search_after(app: &mut App, query: &str, marker: &str) -> Vec<rampant_protocol::HistoryHit> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let search =
        |app: &mut App, query: &str| match app.fetch(rampant_protocol::FetchReq::SearchHistory {
            query: query.into(),
            limit: 10,
            profile: None,
        }) {
            Ok(rampant_protocol::FetchBody::SearchHistory { hits, .. }) => hits,
            Err(rampant_protocol::FetchError::Internal { message })
                if message == "disconnected" =>
            {
                Vec::new()
            }
            other => panic!("{other:?}"),
        };
    while search(app, marker).is_empty() {
        assert!(std::time::Instant::now() < deadline, "{marker} indexed");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    search(app, query)
}

/// Deleting a side chat, idle or running, stops it, removes its pane,
/// rows and directory, and moves its own Claude transcript to the Trash,
/// never its parent's: history doesn't find it once its rows are gone.
#[test]
fn a_deleted_side_chat_is_gone_with_its_own_transcript_only() {
    let trash = tempfile::tempdir().unwrap();
    let dir: &'static str = Box::leak(trash.path().to_str().unwrap().to_owned().into_boxed_str());
    let go = trash.path().join("never");
    let parent_go = trash.path().join("parent-never");
    let live = Live::with_vars(
        &[
            &parent_script(&parent_go),
            &side_script(FORKS[0], None, "zebra", None),
            &side_script(FORKS[1], None, "zebra", Some(&go)),
        ],
        &[("RAMPANT_TEST_TRASH", dir), HISTORY_TICK],
    );
    let mut app = App::new(&live);
    let ws = workspace(&mut app);
    let cwd = project(&live);
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    let parent_id = parent.to_string();
    done(app.act(send(parent, "first")));
    wait_turn(&live, &parent_id, 1);
    let (idle, _) = start(&live, &mut app, parent, "why?");
    wait_turn(&live, &idle.to_string(), 1);
    let (busy, _) = start(&live, &mut app, parent, "and?");
    let busy_id = busy.to_string();
    wait_until("the busy side chat's turn to run", || {
        running(&live, &busy_id)
    });
    let projects = live.fake.path().join("projects/-p");
    for native in [SID, FORKS[0], FORKS[1]] {
        assert!(
            projects.join(format!("{native}.jsonl")).exists(),
            "{native}"
        );
    }

    for (side, native) in [(idle, FORKS[0]), (busy, FORKS[1])] {
        let result = app.act(Action::DeleteSideChat { session: side });
        assert!(
            matches!(result, ActResult::Done { .. }),
            "{result:?}\n{}",
            live.log()
        );
        assert!(!exists(&live, side));
        for table in ["prompts", "runs", "session_forks", "dispositions", "drafts"] {
            assert_eq!(count(&live, table, side), 0, "{table}");
        }
        assert!(
            !live
                .env
                .paths
                .data_dir
                .join("sessions")
                .join(side.to_string())
                .exists()
        );
        assert!(!projects.join(format!("{native}.jsonl")).exists());
        assert!(trash.path().join(format!("{native}.jsonl")).exists());
        app.wait("its pane to go", |app| layout_of(app, ws, side).is_none());
    }
    assert!(projects.join(format!("{SID}.jsonl")).exists());
    assert!(exists(&live, parent));
    // Not a session, nor one that isn't a side chat.
    assert_eq!(
        app.act(Action::DeleteSideChat { session: idle }),
        ActResult::Rejected {
            reason: Rejection::NotFound {}
        }
    );
    assert_eq!(
        app.act(Action::DeleteSideChat { session: parent }),
        ActResult::Rejected {
            reason: Rejection::Unsupported {}
        }
    );

    // History, synced since, doesn't bring them back.
    fs::write(
        projects.join("00000000-0000-4000-8000-0000000000ff.jsonl"),
        r#"{"type":"user","sessionId":"00000000-0000-4000-8000-0000000000ff","cwd":"/p","timestamp":"2026-01-01T00:00:00Z","message":{"role":"user","content":"marmot"}}"#
            .to_owned()
            + "\n",
    )
    .unwrap();
    assert_eq!(search_after(&mut app, "zebra", "marmot"), []);
}

/// A start that can't go ahead is turned away before it allocates
/// anything: a blank question, and a parent in no worktree to place a
/// pane in.
#[test]
fn a_blank_question_or_a_loose_parent_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let live = Live::new(&[&parent_script(&dir.path().join("never"))]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    let placed = new_session(&live, &mut app, Harness::Claude, &cwd);
    let loose_dir = tempfile::tempdir().unwrap();
    let loose = new_session(&live, &mut app, Harness::Claude, loose_dir.path());
    let sessions = || -> i64 {
        live.env
            .db()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    let dirs = || {
        fs::read_dir(live.env.paths.data_dir.join("sessions"))
            .unwrap()
            .count()
    };
    let before = (sessions(), dirs());
    for question in ["", "  \n\t "] {
        let result = app.act(Action::StartSideChat {
            session: placed,
            question: Some(question.into()),
        });
        assert!(
            matches!(
                result,
                ActResult::Rejected {
                    reason: Rejection::CannotFork { .. }
                }
            ),
            "{result:?}"
        );
    }
    assert_eq!(
        app.act(Action::StartSideChat {
            session: loose,
            question: Some("why?".into()),
        }),
        ActResult::Rejected {
            reason: Rejection::NotPlaceable {}
        }
    );
    assert_eq!((sessions(), dirs()), before);
}

/// Archiving a parent archives its side chats with it, a busy one stopped,
/// their panes gone; undoing that archive, or restoring the parent, brings
/// them back. None takes an archive, snooze or rename of its own.
#[test]
fn archiving_a_parent_archives_its_side_chats_and_undo_brings_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let never = dir.path().join("never");
    let live = Live::new(&[
        &parent_script(&dir.path().join("parent-never")),
        &side_script(FORKS[0], None, "zebra", None),
        &side_script(FORKS[1], None, "zebra", Some(&never)),
        &side_script(FORKS[2], None, "zebra", None),
    ]);
    let mut app = App::new(&live);
    let ws = workspace(&mut app);
    let index = app.subscribe(Topic::Index {});
    let cwd = project(&live);
    let parent = new_session(&live, &mut app, Harness::Claude, &cwd);
    let parent_id = parent.to_string();
    done(app.act(send(parent, "first")));
    wait_turn(&live, &parent_id, 1);
    let (idle, _) = start(&live, &mut app, parent, "why?");
    wait_turn(&live, &idle.to_string(), 1);
    let (busy, _) = start(&live, &mut app, parent, "and?");
    let busy_id = busy.to_string();
    wait_until("the busy side chat's turn to run", || {
        running(&live, &busy_id)
    });
    // Archived, set aside or renamed only with its parent, never on its own.
    for action in [
        Action::Archive {
            session: idle,
            force: false,
        },
        Action::Snooze {
            session: idle,
            until: rampant_protocol::SnoozeUntil::UntilNeeded {},
        },
        Action::RenameSession {
            session: idle,
            title: "named".into(),
        },
    ] {
        assert_eq!(
            app.act(action),
            ActResult::Rejected {
                reason: Rejection::Unsupported {}
            }
        );
    }
    app.wait("the side chats' rows", |app| {
        [parent, idle, busy]
            .iter()
            .all(|s| app.summary(index, *s).is_some())
    });
    let archived = |app: &App, s: SessionId| {
        matches!(
            disposition(app, index, s),
            Some(Disposition::Archived { .. })
        )
    };

    let archive = rampant_client::new_action_id();
    done(app.act_as(
        archive,
        Action::Archive {
            session: parent,
            force: false,
        },
    ));
    app.wait("the parent and its side chats archived", |app| {
        [parent, idle, busy].iter().all(|s| archived(app, *s))
    });
    for s in [parent, idle, busy] {
        assert!(layout_of(&app, ws, s).is_none(), "{s}");
    }
    wait_until("the busy side chat to stop", || {
        matches!(
            live.live_state(&busy_id).run,
            rampant_model::RunState::Ended { .. }
        )
    });

    let undo = || Action::UndoArchive {
        session: parent,
        archive,
    };
    let mut undone = app.act(undo());
    while undone
        == (ActResult::Rejected {
            reason: Rejection::StopPending {},
        })
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
        undone = app.act(undo());
    }
    done(undone);
    app.wait("the set archived with it back", |app| {
        [parent, idle, busy].iter().all(|s| !archived(app, *s))
    });

    // Restoring the parent does the same.
    done(app.act(Action::Archive {
        session: parent,
        force: false,
    }));
    app.wait("archived again", |app| {
        [parent, idle, busy].iter().all(|s| archived(app, *s))
    });
    done(app.act(Action::Restore { session: parent }));
    app.wait("restored with it", |app| {
        [parent, idle, busy].iter().all(|s| !archived(app, *s))
    });
}
