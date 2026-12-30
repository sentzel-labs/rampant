//! The chat against a real rampantd and a fake Claude Code: the TUI opens
//! a session, sends a prompt from the composer and shows the reply, then
//! an approval the agent asks for appears in the dock and the prefix's
//! approve key answers it.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_core::channel::{Channel, ChannelPaths};
use rampant_fake::locate::{cargo_bin, channel_command};
use rampant_tui::event::Event;
use rampant_tui::sidebar::RowKey;
use rampant_tui::{Driver, Setup};
use rampant_view::workspace::Selection;

const WAIT: Duration = Duration::from_secs(60);
const W: u16 = 110;
const H: u16 = 36;

fn git(repo: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(repo)
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn key(driver: &mut Driver, code: KeyCode, modifiers: KeyModifiers) {
    driver.update(Event::Key(KeyEvent::new(code, modifiers)));
}

fn typed(driver: &mut Driver, text: &str) {
    for c in text.chars() {
        key(driver, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

#[test]
fn a_prompt_gets_its_reply_and_an_approval_is_answered_from_the_dock() {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "# proj\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
    // The fake answers prompts by their first word (fake-claude's
    // `### respond`); rampantd hands agents a filtered environment, so it
    // learns its directory from the wrapper.
    let fake = home.path().join("fake");
    std::fs::create_dir(&fake).unwrap();
    std::fs::write(fake.join("script-default"), "### respond\n").unwrap();
    let fake_claude = cargo_bin(
        "rampant-fake",
        "fake-claude",
        "RAMPANT_TEST_FAKE_CLAUDE_BIN",
    );
    let claude = home.path().join("claude");
    std::fs::write(
        &claude,
        format!(
            "#!/bin/sh\nFAKE_CLAUDE_DIR='{}' exec '{}' \"$@\"\n",
            fake.display(),
            fake_claude.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let channel = format!("test-tui-chat-{}", std::process::id());
    let uid = std::os::unix::fs::MetadataExt::uid(&home.path().metadata().unwrap());
    let paths = ChannelPaths::new(Channel::parse(&channel).unwrap(), home.path(), uid);
    paths.ensure_runtime_dir().unwrap();
    let _end = rampant_run::procs::ChannelGuard::new(paths.clone());
    let rampant = cargo_bin("rampant", "rampant", "RAMPANT_TEST_RAMPANT_BIN");
    let rampantd = cargo_bin("rampant-daemon", "rampantd", "RAMPANT_TEST_RAMPANTD_BIN");
    let shim = cargo_bin("rampant-shim", "rampant-shim", "RAMPANT_TEST_SHIM_BIN");
    let ctl = |args: &[&str]| {
        let out = channel_command(&rampant)
            .args(args)
            .current_dir(&repo)
            .env("RAMPANT_CHANNEL", &channel)
            .env("HOME", home.path())
            // CI sets these to the runner's own; rampantd must read and
            // write the test's home instead.
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_DATA_HOME", home.path().join(".local/share"))
            .env("XDG_STATE_HOME", home.path().join(".local/state"))
            .env("XDG_CACHE_HOME", home.path().join(".cache"))
            .env("SHELL", "/bin/sh")
            .env("RAMPANTD_BIN", &rampantd)
            .env("RAMPANT_SHIM_BIN", &shim)
            .env("RAMPANT_CLAUDE_BIN", &claude)
            .env("CLAUDE_CONFIG_DIR", &fake)
            .env("RAMPANT_TITLE_BIN", "")
            .env_remove("RAMPANT_SESSION")
            .env_remove("RAMPANT_WORKTREE")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "rampant {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    ctl(&["ctl", "start"]);
    ctl(&["ctl", "project", "add", repo.to_str().unwrap()]);
    let cwd = repo.to_str().unwrap();
    ctl(&[
        "ctl",
        "act",
        "new-session",
        "--cwd",
        cwd,
        "--harness",
        "claude",
    ]);

    let mut tui = Driver::connect(paths, false, Setup::default());
    let known = tui.pump(WAIT, |app| {
        app.sync.state().connected() && project(app).is_some() && session(app).is_some()
    });
    assert!(known, "{}", rampant_tui::screen(&tui.app, W, H));
    let id = project(&tui.app).unwrap();
    tui.act(rampant_protocol::Action::ListSidebarProject { project: id });
    let session = session(&tui.app).unwrap();
    let listed = tui.pump(WAIT, |app| (app.sidebar.session_order()).contains(&session));
    assert!(listed, "{}", rampant_tui::screen(&tui.app, W, H));

    // Down the sidebar to the agent, and Enter opens its chat.
    let agent = RowKey::Line(Selection::Agent(session));
    for _ in 0..10 {
        if tui.app.sidebar.cursor() == Some(&agent) {
            break;
        }
        key(&mut tui, KeyCode::Down, KeyModifiers::NONE);
    }
    key(&mut tui, KeyCode::Enter, KeyModifiers::NONE);
    let mut text = String::new();
    let open = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        // `Live` in, and rampantd taking actions.
        app.sync.state().can_act()
            && text.contains("Claude Code · idle")
            && !text.contains("loading")
    });
    assert!(open, "{text}");

    // A prompt from the composer, and the agent's reply.
    typed(&mut tui, "done");
    key(&mut tui, KeyCode::Enter, KeyModifiers::NONE);
    let replied = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        text.contains("› done") && text.contains("Done.") && text.contains("idle")
    });
    assert!(replied, "{text}");

    // An approval, in the dock.
    typed(&mut tui, "approval");
    key(&mut tui, KeyCode::Enter, KeyModifiers::NONE);
    let asked = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        text.contains("Allow Bash to run this command?")
            && text.contains("$ cargo test --workspace")
    });
    assert!(asked, "{text}");
    // Read it first: keys answer a card that has shown for a moment.
    tui.pump(Duration::from_millis(800), |_| false);
    key(&mut tui, KeyCode::Char('f'), KeyModifiers::CONTROL);
    key(&mut tui, KeyCode::Char('y'), KeyModifiers::NONE);
    let answered = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        !text.contains("Allow Bash to run this command?") && text.contains("idle")
    });
    assert!(answered, "{text}");
    drop(tui);
    ctl(&["ctl", "stop"]);
}

fn project(app: &rampant_tui::App) -> Option<rampant_protocol::ProjectId> {
    (app.sync.index()?.values()).find_map(|row| match row {
        rampant_protocol::Row::Project(p) => Some(p.id.clone()),
        _ => None,
    })
}

fn session(app: &rampant_tui::App) -> Option<rampant_model::SessionId> {
    (app.sync.index()?.values()).find_map(|row| match row {
        rampant_protocol::Row::Session(s) => Some(s.id),
        _ => None,
    })
}
