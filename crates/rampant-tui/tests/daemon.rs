//! The TUI against a real rampantd on a channel of its own: it connects
//! as the channel's UI, lists the registered project, and a second TUI is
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

    let mut first = Driver::connect(paths.clone(), false, Setup::default());
    let shown = first.pump(WAIT, |app| {
        let text = rampant_tui::screen(app, 80, 12);
        text.contains("proj") && text.contains("● Connected")
    });
    let screen = rampant_tui::screen(&first.app, 80, 12);
    assert!(shown, "{screen}");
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
