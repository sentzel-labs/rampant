//! The TUI against a real rampantd on a channel of its own: it connects
//! as the channel's UI, lists the opened project, and a second TUI is
//! refused while the first holds the channel.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rampant_core::channel::{Channel, ChannelPaths};
use rampant_fake::locate::{cargo_bin, channel_command};
use rampant_tui::{Driver, Exit, Setup};

const WAIT: Duration = Duration::from_secs(60);

fn git(repo: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(repo)
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// Whether the sidebar has a row for the project itself: its name at
/// the start of a line, after the fold mark.
fn lists_project(screen: &str) -> bool {
    screen.lines().any(|line| {
        let row = line.trim_start().trim_start_matches(['▾', '▸', ' ']);
        row.split_whitespace().next() == Some("proj")
    })
}

/// The first string under `key` in an act's answer.
fn find_key(answer: &serde_json::Value, key: &str) -> Option<String> {
    let mut queue = std::collections::VecDeque::from([answer]);
    while let Some(value) = queue.pop_front() {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(found)) = map.get(key) {
                    return Some(found.clone());
                }
                queue.extend(map.values());
            }
            serde_json::Value::Array(items) => queue.extend(items),
            _ => {}
        }
    }
    None
}

#[test]
fn it_lists_the_project_and_a_second_window_is_refused() {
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
    let channel = format!("test-tui-{}", std::process::id());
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
        String::from_utf8(out.stdout).unwrap()
    };
    ctl(&["ctl", "start"]);
    let opened = ctl(&["ctl", "act", "open-project", repo.to_str().unwrap()]);
    let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
    let project = find_key(&opened, "project").unwrap_or_else(|| panic!("{opened}"));
    // A project without work is listed only when asked to be.
    ctl(&["ctl", "act", "list-sidebar-project", &project]);

    let mut first = Driver::connect(paths.clone(), false, Setup::default());
    let shown = first.pump(WAIT, |app| {
        let text = rampant_tui::screen(app, 80, 12);
        lists_project(&text) && !text.contains("No projects") && text.contains("● Connected")
    });
    let screen = rampant_tui::screen(&first.app, 80, 12);
    assert!(shown, "{screen}");
    assert!(!screen.contains("No projects"), "{screen}");
    assert_eq!(first.app.exit(), None);

    let mut second = Driver::connect(paths, false, Setup::default());
    let refused = second.pump(WAIT, |app| app.exit().is_some());
    let exit = second.app.exit().cloned();
    assert!(refused, "{}", rampant_tui::screen(&second.app, 80, 12));
    let Some(Exit::Refused(why)) = exit else {
        panic!("{exit:?}");
    };
    assert!(why.contains("Another Rampant window"), "{why}");
    // The first keeps the channel.
    assert_eq!(first.app.exit(), None);
    drop(second);
    drop(first);
    ctl(&["ctl", "stop"]);
}
