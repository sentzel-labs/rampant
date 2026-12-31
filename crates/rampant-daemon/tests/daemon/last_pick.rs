//! New chats start with the model and effort the user last picked in the app:
//! a real rampantd whose probes run the fake agents.

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};

use rampant_client::TopicHandle;
use rampant_model::{Harness, SessionId};
use rampant_protocol::{ActResult, Action, Created, Topic};
use support::app::App;
use support::live::{Live, now_ns};

fn dir(live: &Live) -> PathBuf {
    let cwd = live.env.home.path().join(format!("proj-{}", now_ns()));
    fs::create_dir(&cwd).unwrap();
    fs::canonicalize(cwd).unwrap()
}

/// A new session: a chat the user opens with `last_picked`, else one the CLI
/// starts.
fn new(live: &Live, app: &mut App, harness: Harness, cwd: &Path, last_picked: bool) -> SessionId {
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
        last_picked,
    }) {
        ActResult::Done {
            created: Some(Created::Session { session }),
            ..
        } => session,
        other => panic!("{other:?}\n{}", live.log()),
    }
}

/// Waits until the agent's list of models for `session` is in.
fn listed(app: &mut App, session: SessionId) {
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the listed models", |app| {
        app.live(handle)
            .is_some_and(|l| l.catalog.as_ref().is_some_and(|c| !c.pending))
    });
}

fn act(app: &mut App, action: Action) {
    let result = app.act(action);
    assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
}

fn model(app: &mut App, session: SessionId, model: &str, picked: bool) {
    act(
        app,
        Action::SetModel {
            session,
            model: model.into(),
            picked,
        },
    );
}

fn effort(app: &mut App, session: SessionId, effort: &str, picked: bool) {
    act(
        app,
        Action::SetEffort {
            session,
            effort: effort.into(),
            picked,
        },
    );
}

/// The model and effort the composer shows as chosen for `session`.
fn chosen(
    app: &mut App,
    index: TopicHandle,
    session: SessionId,
) -> (Option<String>, Option<String>) {
    app.wait("the row", |app| app.summary(index, session).is_some());
    let row = app.summary(index, session).unwrap();
    (row.model, row.effort)
}

fn some(model: &str, effort: &str) -> (Option<String>, Option<String>) {
    (Some(model.into()), Some(effort.into()))
}

const NONE: (Option<String>, Option<String>) = (None, None);

#[test]
fn a_new_chat_starts_with_the_last_pick_in_any_project_and_after_a_restart() {
    let mut live = Live::new(&[]);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let (here, there) = (dir(&live), dir(&live));
    let first = new(&live, &mut app, Harness::Claude, &here, true);
    listed(&mut app, first);
    // Before any pick, Claude's own settings decide.
    assert_eq!(chosen(&mut app, index, first), NONE);

    model(&mut app, first, "sonnet", true);
    effort(&mut app, first, "high", true);
    for cwd in [&here, &there] {
        let chat = new(&live, &mut app, Harness::Claude, cwd, true);
        assert_eq!(chosen(&mut app, index, chat), some("sonnet", "high"));
        // Not one `rampant agent new` starts without a model.
        let worker = new(&live, &mut app, Harness::Claude, cwd, false);
        assert_eq!(chosen(&mut app, index, worker), NONE);
    }
    // Nor does a model chosen for an agent change what is remembered.
    let worker = new(&live, &mut app, Harness::Claude, &here, false);
    model(&mut app, worker, "fable", false);
    effort(&mut app, worker, "max", false);
    // Nor an effort the user gives that worker, whose model isn't theirs.
    effort(&mut app, worker, "low", true);

    drop(app);
    live.kill9();
    live.start();
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let chat = new(&live, &mut app, Harness::Claude, &here, true);
    listed(&mut app, chat);
    assert_eq!(chosen(&mut app, index, chat), some("sonnet", "high"));

    // Another model of the user's takes the effort along.
    model(&mut app, chat, "fable", true);
    let next = new(&live, &mut app, Harness::Claude, &there, true);
    assert_eq!(chosen(&mut app, index, next), some("fable", "high"));
    // Claude's default again, by the ID its settings might name.
    fs::write(
        live.fake.path().join("settings.json"),
        r#"{"model": "claude-opus-5-5"}"#,
    )
    .unwrap();
    model(&mut app, next, "opus", true);
    let next = new(&live, &mut app, Harness::Claude, &here, true);
    assert_eq!(chosen(&mut app, index, next).0, None);
    // So a later edit of them counts.
    fs::write(
        live.fake.path().join("settings.json"),
        r#"{"model": "haiku"}"#,
    )
    .unwrap();
    let next = new(&live, &mut app, Harness::Claude, &here, true);
    assert_eq!(chosen(&mut app, index, next), NONE);
    let defaults = app.summary(index, next).unwrap().defaults.unwrap();
    assert_eq!(defaults.model.unwrap().value(), "haiku");
}

#[test]
fn each_profile_keeps_its_own_pick() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    for id in ["work", "personal"] {
        fs::create_dir_all(base.join(format!(".claude-{id}"))).unwrap();
        fs::create_dir_all(base.join(id).join("p")).unwrap();
    }
    let b = base.display();
    let config = format!(
        "profiles:\n  \
         work:\n    roots: ['{b}/work']\n    claude_dir: '{b}/.claude-work'\n  \
         personal:\n    default: true\n    roots: ['{b}/personal']\n    \
         claude_dir: '{b}/.claude-personal'\n"
    );
    let live = Live::with_config(&[], &[], &config);
    let mut app = App::new(&live);
    let index = app.subscribe(Topic::Index {});
    let (work, personal) = (base.join("work/p"), base.join("personal/p"));
    for (cwd, pick) in [(&work, "sonnet"), (&personal, "haiku")] {
        let chat = new(&live, &mut app, Harness::Claude, cwd, true);
        listed(&mut app, chat);
        assert_eq!(chosen(&mut app, index, chat), NONE);
        model(&mut app, chat, pick, true);
    }
    for (cwd, pick) in [(&work, "sonnet"), (&personal, "haiku")] {
        let chat = new(&live, &mut app, Harness::Claude, cwd, true);
        assert_eq!(chosen(&mut app, index, chat).0.as_deref(), Some(pick));
    }
}
