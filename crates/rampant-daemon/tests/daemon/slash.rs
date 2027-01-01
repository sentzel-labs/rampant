//! The commands rampantd lists for a session before its agent reports them:
//! a real rampantd whose probes run the fake agents.

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};

use rampant_model::{CommandKind, CommandSource, Harness, SessionId};
use rampant_protocol::{ActResult, Action, Created, LiveSnapshot, Topic};
use support::app::App;
use support::live::{Live, now_ns};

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

fn project(live: &Live) -> PathBuf {
    let cwd = live.env.home.path().join(format!("proj-{}", now_ns()));
    fs::create_dir(&cwd).unwrap();
    // As rampantd records it.
    fs::canonicalize(cwd).unwrap()
}

/// The probes started with `dir` as their fake's directory, in order: the
/// `args`, `cwd` and `env` each started with.
fn probes(dir: &Path) -> Vec<serde_json::Value> {
    (0..)
        .map(|k| dir.join(format!("probe-record-{k}")))
        .take_while(|p| p.exists())
        .map(|p| serde_json::from_slice(&fs::read(p).unwrap()).unwrap())
        .collect()
}

/// The live snapshot once its catalog is read.
fn listed(app: &mut App, session: SessionId) -> LiveSnapshot {
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the listed commands", |app| {
        app.live(handle)
            .is_some_and(|l| l.catalog.as_ref().is_some_and(|c| !c.pending))
    });
    app.live(handle).unwrap()
}

fn names(live: &LiveSnapshot) -> Vec<(CommandKind, String)> {
    live.commands()
        .iter()
        .map(|c| (c.kind, c.name.clone()))
        .collect()
}

#[test]
fn a_new_claude_session_lists_commands_before_its_agent_runs() {
    let live = Live::new(&[]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    let session = new_session(&live, &mut app, Harness::Claude, &cwd);
    let snapshot = listed(&mut app, session);
    let commands = snapshot.commands();
    assert!(
        commands
            .iter()
            .any(|c| c.name == "release" && c.source == Some(CommandSource::Project)),
        "{commands:?}"
    );
    assert!(
        commands
            .iter()
            .any(|c| c.name == "Explore" && c.kind == CommandKind::Agent)
    );
    assert!(snapshot.state.commands.is_empty());
    assert_eq!(snapshot.model_option("opus").unwrap().speeds[0].id, "fast");
    assert!(snapshot.model_option("haiku").unwrap().speeds.is_empty());
    assert!(snapshot.state.speed.is_none());
    // Its models are those Claude lists, named and described its way;
    // `default` is the model it resolves to.
    let models: Vec<_> = (snapshot.models().iter())
        .map(|m| (m.id.as_str(), m.name.as_str(), m.default))
        .collect();
    assert_eq!(
        models,
        [
            ("opus", "Opus 5.5", true),
            ("fable", "Fable 5.2", false),
            ("sonnet", "Sonnet 5.5", false),
            ("haiku", "Haiku 5.5", false),
        ]
    );
    let haiku = snapshot.model_option("claude-haiku-5-5").unwrap();
    assert_eq!(haiku.id, "haiku");
    assert_eq!(
        haiku.description.as_deref(),
        Some("Fastest for quick answers")
    );

    // Claude was started in the session's directory only to list them: no
    // session kept, no hooks or MCP servers, and no run of rampant's.
    let probes = probes(live.fake.path());
    assert_eq!(probes.len(), 1, "{probes:?}");
    let probe = &probes[0];
    assert_eq!(probe["cwd"], cwd.to_str().unwrap());
    let args: Vec<&str> = (probe["args"].as_array().unwrap().iter())
        .map(|a| a.as_str().unwrap())
        .collect();
    for arg in [
        "--no-session-persistence",
        "--strict-mcp-config",
        "--input-format",
    ] {
        assert!(args.contains(&arg), "{args:?}");
    }
    assert_eq!(probe["env"]["RAMPANT_COMMAND_PROBE"], "1");
    assert_eq!(
        probe["env"][support::live::API_KEY.0],
        support::live::API_KEY.1
    );
    assert!(probe["env"].get(support::live::SENTINEL).is_none());
    assert!(probe["env"].get("RAMPANT_SESSION").is_none());
    assert!(!live.fake.path().join("claimed-0").exists());
    assert!(!live.fake.path().join("record-0").exists());

    // Another session in the directory takes the same list, unasked.
    let other = new_session(&live, &mut app, Harness::Claude, &cwd);
    assert_eq!(names(&listed(&mut app, other)), names(&snapshot));
    assert_eq!(probes_len(&live), 1);
}

/// Claude asked while it lists its commands tells the effort a session
/// starts on, which the session's row shows before it runs: here one its
/// settings keep for the model it starts on, which rampant can't name, and
/// for a model chosen there, the one Claude takes for that model.
#[test]
fn a_new_claude_session_shows_the_effort_claude_says_it_starts_on() {
    use rampant_protocol::Preset;
    let live = Live::new(&[]);
    fs::write(
        live.fake.path().join("settings.json"),
        r#"{"modelSettings": {"claude-haiku-5-5": {"effortLevel": "high"}}}"#,
    )
    .unwrap();
    let mut app = App::new(&live);
    let cwd = project(&live);
    let session = new_session(&live, &mut app, Harness::Claude, &cwd);
    let index = app.subscribe(Topic::Index {});
    listed(&mut app, session);
    let effort = |app: &App| {
        let defaults = app.summary(index, session)?.defaults?;
        defaults.effort
    };
    app.wait("the effort Claude starts on", |app| effort(app).is_some());
    assert_eq!(
        effort(&app),
        Some(Preset::Fallback {
            value: "high".into()
        }),
        "{}",
        live.log()
    );
    // Another model of its picker runs at the effort Claude says it takes.
    assert!(matches!(
        app.act(Action::SetModel {
            session,
            model: "fable".into(),
            picked: false,
        }),
        ActResult::Done { .. }
    ));
    app.wait("the chosen model's effort", |app| {
        effort(app)
            == Some(Preset::Fallback {
                value: "medium".into(),
            })
    });
    assert_eq!(probes_len(&live), 1);
}

fn probes_len(live: &Live) -> usize {
    probes(live.fake.path()).len()
}

#[test]
fn a_failed_probe_lists_the_commands_and_skills_on_disk() {
    let live = Live::new(&[]);
    fs::write(live.fake.path().join("probe-script"), "exit 1\n").unwrap();
    let mut app = App::new(&live);
    let cwd = project(&live);
    let write = |path: PathBuf, text: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(
        cwd.join(".claude/commands/deploy.md"),
        "---\ndescription: Ship it\nargument-hint: <env>\n---\nDeploy.\n",
    );
    write(
        cwd.join(".claude/skills/lint/SKILL.md"),
        "---\nname: lint\ndescription: Lint\n---\n",
    );
    write(
        cwd.join(".claude/skills/hidden/SKILL.md"),
        "---\nuser-invocable: false\n---\n",
    );
    // fake-claude's configuration directory is the user's.
    write(
        live.fake.path().join("skills/mine/SKILL.md"),
        "---\ndescription: Mine\n---\n",
    );
    let session = new_session(&live, &mut app, Harness::Claude, &cwd);
    let snapshot = listed(&mut app, session);
    assert_eq!(
        names(&snapshot),
        [
            (CommandKind::Command, "deploy".into()),
            (CommandKind::Skill, "lint".into()),
            (CommandKind::Skill, "mine".into()),
        ]
    );
    let deploy = &snapshot.commands()[0];
    assert_eq!(deploy.argument_hint.as_deref(), Some("<env>"));
    assert_eq!(deploy.source, Some(CommandSource::Project));
}

#[test]
fn a_pi_session_lists_its_commands_and_skills() {
    let live = Live::pi(&[]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    let session = new_session(&live, &mut app, Harness::Pi, &cwd);
    let snapshot = listed(&mut app, session);
    assert_eq!(
        names(&snapshot),
        [
            (CommandKind::Command, "review".into()),
            (CommandKind::Skill, "skill:lint".into()),
        ]
    );
    // And the models a session can start on, `<provider>/<ID>`.
    let models: Vec<_> = snapshot.models().iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["openai/gpt-6.2-sol", "local/tiny"]);
    let probes = probes(&live.pi_dir());
    assert_eq!(probes.len(), 1);
    assert!(
        (probes[0]["args"].as_array().unwrap().iter()).any(|a| a == "--no-session"),
        "{probes:?}"
    );
}

/// A list read before rampantd restarts is shown at once after it, in
/// another folder of the project too, while that folder's probe runs.
#[test]
fn a_list_read_before_a_restart_is_shown_at_once_in_another_folder() {
    let mut live = Live::new(&[]);
    let mut app = App::new(&live);
    let cwd = project(&live);
    fs::create_dir(cwd.join(".git")).unwrap();
    let first = new_session(&live, &mut app, Harness::Claude, &cwd);
    let read = listed(&mut app, first);
    assert!(!read.commands().is_empty());
    drop(app);
    live.kill9();
    live.start();

    fs::write(
        live.fake.path().join("probe-script"),
        "await $FAKE_CLAUDE_DIR/go\n",
    )
    .unwrap();
    let mut app = App::new(&live);
    let folder = cwd.join("sub");
    fs::create_dir(&folder).unwrap();
    let session = new_session(&live, &mut app, Harness::Claude, &folder);
    let handle = app.subscribe(Topic::Live { session });
    app.wait("the catalog", |app| {
        app.live(handle).is_some_and(|l| l.catalog.is_some())
    });
    let shown = app.live(handle).unwrap();
    assert!(shown.commands_pending());
    assert_eq!(shown.commands(), read.commands());
    // Claude's models, as it named them, before its probe here answers.
    assert_eq!(shown.models(), read.models());
    assert_eq!(shown.model_option("fable").unwrap().name, "Fable 5.2");
    fs::write(live.fake.path().join("go"), "").unwrap();
    let after = listed(&mut app, session);
    assert_eq!(after.commands(), read.commands());
}
