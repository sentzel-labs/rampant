//! A shell in the TUI against a real rampantd and PTY shim: ⌃F c starts
//! one in the project's worktree, the pane attaches to it, what is typed
//! runs, and the shell sees the pane's size.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_core::channel::{Channel, ChannelPaths};
use rampant_fake::locate::{cargo_bin, channel_command};
use rampant_tui::event::Event;
use rampant_tui::{Driver, Setup};
use rampant_view::workspace::Selection;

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

fn typing(driver: &mut Driver, text: &str) {
    for c in text.chars() {
        key(driver, KeyCode::Char(c), KeyModifiers::NONE);
    }
    key(driver, KeyCode::Enter, KeyModifiers::NONE);
}

#[test]
fn a_new_shell_runs_what_is_typed_at_the_pane_s_size() {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    let channel = format!("test-tui-term-{}", std::process::id());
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
    // List it in the sidebar, as the desktop app does a project it opens.
    let id = project(&tui.app).unwrap();
    tui.act(rampant_protocol::Action::ListSidebarProject { project: id });
    let listed = tui.pump(WAIT, |app| {
        rampant_tui::screen(app, W, H).contains("proj") && app.sidebar.selected().is_some()
    });
    assert!(listed, "{}", rampant_tui::screen(&tui.app, W, H));

    // ⌃F c: a new shell in the project's worktree, opened with the
    // keyboard.
    key(&mut tui, KeyCode::Char('f'), KeyModifiers::CONTROL);
    key(&mut tui, KeyCode::Char('c'), KeyModifiers::NONE);
    let first = shells(&tui.app);
    let opened = tui.pump(WAIT, |app| {
        matches!(app.shown_selection(), Some(Selection::Terminal(id)) if !first.contains(&id))
            && rampant_tui::screen(app, W, H).contains("$")
    });
    assert!(opened, "{}", rampant_tui::screen(&tui.app, W, H));

    typing(&mut tui, "echo $((6*7))tui; stty size");
    let mut text = String::new();
    let ran = tui.pump(WAIT, |app| {
        text = rampant_tui::screen(app, W, H);
        text.contains("42tui")
            && text
                .lines()
                .any(|l| size_line(l).is_some_and(|(r, c)| r < H && c < W && (r, c) != (24, 80)))
    });
    assert!(ran, "{text}");

    // Leaving the pane gives the sidebar the keyboard back.
    key(&mut tui, KeyCode::Char('f'), KeyModifiers::CONTROL);
    key(&mut tui, KeyCode::Char('h'), KeyModifiers::NONE);
    assert_eq!(tui.app.focus, rampant_tui::app::Focus::Sidebar);
    drop(tui);
    ctl(&["ctl", "stop"]);
}

fn project(app: &rampant_tui::App) -> Option<rampant_protocol::ProjectId> {
    (app.sync.index()?.values()).find_map(|row| match row {
        rampant_protocol::Row::Project(p) => Some(p.id.clone()),
        _ => None,
    })
}

fn shells(app: &rampant_tui::App) -> Vec<rampant_model::TerminalId> {
    (app.sidebar.model.projects.iter())
        .flat_map(|p| &p.worktrees)
        .flat_map(|w| &w.shells)
        .map(|s| s.id)
        .collect()
}

/// `rows cols`, as `stty size` prints them, in the pane's part of a line.
fn size_line(line: &str) -> Option<(u16, u16)> {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words[..] {
        [.., r, c] => {
            let r = r
                .trim_start_matches(|ch: char| !ch.is_ascii_digit())
                .parse()
                .ok()?;
            Some((r, c.parse().ok()?))
        }
        _ => None,
    }
}
