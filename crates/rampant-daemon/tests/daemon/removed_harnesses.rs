//! What rampantd stored for Codex, agy and OpenCode, which it no longer
//! runs: its database keeps those rows untouched, and loading them leaves
//! them out instead of failing, so a user who upgrades keeps their Claude
//! and Pi sessions.

use crate::support;

use std::fs;

use rampant_model::{Harness, SessionId};
use rampant_protocol::{ActResult, Action, Created, Topic};
use support::app::App;
use support::live::{Live, now_ns};

const REMOVED: [&str; 3] = ["codex", "agy", "opencode"];

#[test]
fn stored_rows_of_removed_harnesses_are_left_out_not_fatal() {
    let mut live = Live::new(&[]);
    let cwd = live.env.home.path().join(format!("proj-{}", now_ns()));
    fs::create_dir(&cwd).unwrap();
    let cwd = fs::canonicalize(cwd).unwrap();
    let mut app = App::new(&live);
    let kept = match app.act(Action::NewSession {
        parent: None,
        harness: Harness::Claude,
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
    };
    drop(app);
    live.kill9();

    // What an older rampantd left: a session of each removed agent, with an
    // unfinished run, a queued prompt, a side chat of the kept session and
    // the agent's thread; the project's last agent; a last pick; a plan
    // usage reading.
    let removed: Vec<SessionId> = {
        let db = live.env.db();
        let mut ids = Vec::new();
        for name in REMOVED {
            let id = SessionId(ulid::Ulid::generate());
            ids.push(id);
            db.execute(
                "INSERT INTO sessions (session_id, profile_id, cwd, current_run, created_at, \
                 harness) VALUES (?1, 'default', ?2, '1', 1, ?3)",
                rusqlite::params![id.to_string(), cwd.to_str().unwrap(), name],
            )
            .unwrap();
            db.execute(
                "INSERT INTO prompts (action_id, session_id, text, mode, status, queued_at) \
                 VALUES (?1, ?2, 'hi', 'queue', 'queued', 1)",
                rusqlite::params![format!("a-{name}"), id.to_string()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO provider_sessions (provider_session_id, session_id) VALUES (?1, ?2)",
                rusqlite::params![format!("native-{name}"), id.to_string()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO last_picks (profile_id, harness, model) VALUES ('default', ?1, 'm')",
                [name],
            )
            .unwrap();
            db.execute(
                "INSERT INTO plan_usage (profile_id, harness, account, usage) \
                 VALUES ('default', ?1, 'a@example.com', '{}')",
                [name],
            )
            .unwrap();
        }
        db.execute(
            "UPDATE sessions SET side_chat_of = ?1 WHERE session_id = ?2",
            rusqlite::params![kept.to_string(), ids[0].to_string()],
        )
        .unwrap();
        db.execute("UPDATE projects SET last_harness = 'codex'", [])
            .unwrap();
        ids
    };

    live.start();
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    app.wait("the kept session", |app| app.summary(index, kept).is_some());
    for id in &removed {
        assert!(app.summary(index, *id).is_none(), "{id}");
    }
    // Still serving: a new session of a harness it runs starts.
    assert!(matches!(
        app.act(Action::NewSession {
            parent: None,
            harness: Harness::Claude,
            cwd: cwd.to_str().unwrap().to_owned(),
            resume: None,
            fork: false,
            ask_approvals: false,
            model: None,
            effort: None,
            mode: None,
            last_picked: false,
        }),
        ActResult::Done { .. }
    ));
    // Left in the database, untouched.
    let db = live.env.db();
    let mut names: Vec<String> = db
        .prepare("SELECT harness FROM sessions WHERE harness NOT IN ('claude', 'pi')")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    names.sort();
    assert_eq!(names, ["agy", "codex", "opencode"]);
    let log = live.log();
    assert!(!log.contains("unknown harness"), "{log}");
}
