//! The pickers against a real rampantd on a channel of its own: a folder
//! typed and completed in the add-root picker is previewed and added as a
//! project root, and the project picker then lists its repository and
//! opens it, all from the command palette.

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

fn git(repo: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(repo)
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn repo(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "main"]);
    git(
        path,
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
}

fn press(driver: &mut Driver, code: KeyCode, modifiers: KeyModifiers) {
    driver.update(Event::Key(KeyEvent::new(code, modifiers)));
}

fn type_text(driver: &mut Driver, text: &str) {
    for c in text.chars() {
        press(driver, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

/// Runs the command the config file calls `name` from the palette.
fn run(driver: &mut Driver, name: &str) {
    press(driver, KeyCode::Char('f'), KeyModifiers::CONTROL);
    press(driver, KeyCode::Char(':'), KeyModifiers::SHIFT);
    type_text(driver, name);
    press(driver, KeyCode::Enter, KeyModifiers::NONE);
}

fn screen(driver: &Driver) -> String {
    rampant_tui::screen(&driver.app, 160, 40)
}

/// Waits until the screen shows all of `texts`.
fn shows(driver: &mut Driver, texts: &[&str]) {
    let shown = driver.pump(WAIT, |app| {
        let text = rampant_tui::screen(app, 160, 40);
        texts.iter().all(|t| text.contains(t))
    });
    assert!(shown, "waited for {texts:?}:\n{}", screen(driver));
}

#[test]
fn a_root_added_from_the_palette_lists_its_repository_to_open() {
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().canonicalize().unwrap();
    repo(&home_path.join("proj"));
    repo(&home_path.join("code/alpha"));
    let channel = format!("test-tui-pick-{}", std::process::id());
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
            .current_dir(home_path.join("proj"))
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
    };
    ctl(&["ctl", "start"]);
    ctl(&[
        "ctl",
        "project",
        "add",
        home_path.join("proj").to_str().unwrap(),
    ]);

    let mut driver = Driver::connect(paths, false, Setup::default());
    shows(&mut driver, &["proj", "● Connected"]);

    // The add-root picker completes a folder rampantd lists, and previews it.
    run(&mut driver, "add-project-root");
    shows(&mut driver, &["Add project root"]);
    press(&mut driver, KeyCode::Char('u'), KeyModifiers::CONTROL);
    let typed = format!("{}/co", home_path.display());
    type_text(&mut driver, &typed);
    shows(&mut driver, &["› code/"]);
    press(&mut driver, KeyCode::Tab, KeyModifiers::NONE);
    shows(&mut driver, &["1 repository: alpha", "alpha"]);
    press(&mut driver, KeyCode::Enter, KeyModifiers::NONE);
    let added = driver.pump(WAIT, |app| app.overlay.is_none());
    assert!(added, "{}", screen(&driver));
    let message = driver.app.messages.current().map(|m| m.text.clone());
    assert!(
        message.as_deref().is_some_and(|m| m.starts_with("Added")),
        "{message:?}"
    );

    // The project picker now lists the repository under it, to open.
    run(&mut driver, "open-project");
    // Its path is `~/code/alpha` where the temp dir's real path sits under
    // the test's home (Linux) and in full, maybe cut short, where it doesn't
    // (macOS's /private), so only the row's name is matched.
    shows(&mut driver, &["Open project", "  alpha  "]);
    type_text(&mut driver, "alpha");
    shows(&mut driver, &["› alpha"]);
    press(&mut driver, KeyCode::Enter, KeyModifiers::NONE);
    let opened = driver.pump(WAIT, |app| app.overlay.is_none());
    assert!(opened, "{}", screen(&driver));
    // It is listed in the sidebar and selected.
    shows(&mut driver, &["▾ alpha"]);
    drop(driver);
    ctl(&["ctl", "stop"]);
}
