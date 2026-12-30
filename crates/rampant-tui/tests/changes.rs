//! The changes panel against a real rampantd: the project's worktree has
//! an uncommitted edit, the changes key opens the panel, and it lists the
//! file and shows the lines that changed.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_core::channel::{Channel, ChannelPaths};
use rampant_fake::locate::{cargo_bin, channel_command};
use rampant_tui::event::Event;
use rampant_tui::{Driver, Setup};

const WAIT: Duration = Duration::from_secs(60);
/// The screen the test draws, as a terminal this size would.
const W: u16 = 100;
const H: u16 = 30;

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

#[test]
fn the_panel_shows_a_worktree_s_uncommitted_diff() {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("notes.txt"), "first line\nold words\nlast line\n").unwrap();
    git(&repo, &["add", "notes.txt"]);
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
    std::fs::write(repo.join("notes.txt"), "first line\nnew words\nlast line\n").unwrap();
    let channel = format!("test-tui-changes-{}", std::process::id());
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

    let mut tui = Driver::connect(paths, false, Setup::default());
    let known = tui.pump(WAIT, |app| {
        app.sync.state().connected() && project(app).is_some()
    });
    assert!(known, "{}", rampant_tui::screen(&tui.app, W, H));
    let id = project(&tui.app).unwrap();
    tui.act(rampant_protocol::Action::ListSidebarProject { project: id });
    let listed = tui.pump(WAIT, |app| {
        rampant_tui::screen(app, W, H).contains("proj") && app.sidebar.selected().is_some()
    });
    assert!(listed, "{}", rampant_tui::screen(&tui.app, W, H));

    // The prefix, then d: the changes of the selected project's worktree.
    key(&mut tui, KeyCode::Char('f'), KeyModifiers::CONTROL);
    key(&mut tui, KeyCode::Char('d'), KeyModifiers::NONE);
    let mut text = String::new();
    let listed = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        text.contains("Changes") && text.contains("notes.txt")
    });
    assert!(listed, "{text}");
    // The pane is narrow, so it shows one area at a time: Enter goes from
    // the files to the file's diff.
    key(&mut tui, KeyCode::Enter, KeyModifiers::NONE);
    let shown = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        text.contains("- old words") && text.contains("+ new words")
    });
    assert!(shown, "{text}");
    drop(tui);
    ctl(&["ctl", "stop"]);
}

fn project(app: &rampant_tui::App) -> Option<rampant_protocol::ProjectId> {
    (app.sync.index()?.values()).find_map(|row| match row {
        rampant_protocol::Row::Project(p) => Some(p.id.clone()),
        _ => None,
    })
}
