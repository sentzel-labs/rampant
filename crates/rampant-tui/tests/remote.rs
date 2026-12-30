//! The TUI with a server registered: a second rampantd, on a channel of
//! its own on this machine, stands for the server, connected to without
//! SSH. The TUI lists this machine's project and the server's under
//! their hosts, and holds the server's UI too.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rampant_client::{ChannelConnector, Client, Config};
use rampant_core::channel::{Channel, ChannelPaths};
use rampant_fake::locate::{cargo_bin, channel_command};
use rampant_remote::ServerId;
use rampant_remote::hosts::{ServerRecord, ServersFile};
use rampant_tui::remote::{Connect, Started};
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

fn repo(home: &Path, name: &str) -> std::path::PathBuf {
    let repo = home.join(name);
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
    repo
}

/// Connects to the "server" on this machine, by its channel.
struct Local(ChannelPaths);

impl Connect for Local {
    fn start(&self, _: &ServerRecord, config: Config, paused: bool) -> Result<Started, String> {
        let connector = ChannelConnector::new(self.0.clone(), false);
        let (client, events) = match paused {
            true => Client::start_paused(config, connector),
            false => Client::start(config, connector),
        };
        Ok(Started {
            client,
            events,
            forwards: None,
            shims: Some(self.0.clone()),
        })
    }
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
fn a_server_s_project_is_listed_under_its_host() {
    let home = tempfile::tempdir().unwrap();
    let here = repo(home.path(), "nearproj");
    let there = repo(home.path(), "farproj");
    let uid = std::os::unix::fs::MetadataExt::uid(&home.path().metadata().unwrap());
    let channel = |suffix: &str| format!("test-tui-{suffix}-{}", std::process::id());
    let (ours, theirs) = (channel("here"), channel("there"));
    let paths = |name: &str| {
        let p = ChannelPaths::new(Channel::parse(name).unwrap(), home.path(), uid);
        p.ensure_runtime_dir().unwrap();
        p
    };
    let (local, server) = (paths(&ours), paths(&theirs));
    let _end_local = rampant_run::procs::ChannelGuard::new(local.clone());
    let _end_server = rampant_run::procs::ChannelGuard::new(server.clone());
    let rampant = cargo_bin("rampant", "rampant", "RAMPANT_TEST_RAMPANT_BIN");
    let rampantd = cargo_bin("rampant-daemon", "rampantd", "RAMPANT_TEST_RAMPANTD_BIN");
    let shim = cargo_bin("rampant-shim", "rampant-shim", "RAMPANT_TEST_SHIM_BIN");
    let ctl = |channel: &str, repo: &Path, args: &[&str]| {
        let out = channel_command(&rampant)
            .args(args)
            .current_dir(repo)
            .env("RAMPANT_CHANNEL", channel)
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_DATA_HOME", home.path().join(".local/share"))
            .env("XDG_STATE_HOME", home.path().join(".local/state"))
            .env("XDG_CACHE_HOME", home.path().join(".cache"))
            .env("RAMPANTD_BIN", &rampantd)
            .env("RAMPANT_SHIM_BIN", &shim)
            .env("RAMPANT_TITLE_BIN", "")
            .env("SHELL", "/bin/sh")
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
    for (channel, repo) in [(&ours, &here), (&theirs, &there)] {
        ctl(channel, repo, &["ctl", "start"]);
        let opened = ctl(
            channel,
            repo,
            &["ctl", "act", "open-project", repo.to_str().unwrap()],
        );
        let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
        let project = find_key(&opened, "project").unwrap_or_else(|| panic!("{opened}"));
        ctl(
            channel,
            repo,
            &["ctl", "act", "list-sidebar-project", &project],
        );
    }

    std::fs::create_dir_all(&local.data_dir).unwrap();
    let record = ServerRecord::new(
        ServerId::parse("far").unwrap(),
        "farbox",
        "dev@farbox",
        "store-far",
        theirs.clone(),
    );
    ServersFile::new(&local.data_dir).save(&[record]).unwrap();

    let connector = ChannelConnector::new(local.clone(), false);
    let mut driver = Driver::start(ours.clone(), connector, Setup::default());
    driver.app.env.paths = Some(local.clone());
    driver.serve(&local.data_dir, Box::new(Local(server.clone())));
    let shown = driver.pump(WAIT, |app| {
        let text = rampant_tui::screen(app, 100, 20);
        text.contains("nearproj")
            && text.contains("farproj")
            && text.contains("⌂ farbox")
            && text
                .lines()
                .any(|l| l.contains("⌂ farbox") && l.contains("Connected"))
    });
    let screen = rampant_tui::screen(&driver.app, 100, 20);
    assert!(shown, "{screen}");
    let at = |s: &str| screen.find(s).unwrap_or_else(|| panic!("{s}: {screen}"));
    assert!(at("nearproj") < at("⌂ farbox"), "{screen}");
    assert!(at("⌂ farbox") < at("farproj"), "{screen}");

    // The server's worktree opens in the changes panel, which reads the
    // server's: a file changed there is listed.
    std::fs::write(there.join("farnotes.txt"), "far words\n").unwrap();
    let press = |driver: &mut Driver, code| {
        let key = crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        driver.update(rampant_tui::event::Event::Key(key));
    };
    press(&mut driver, crossterm::event::KeyCode::End);
    press(&mut driver, crossterm::event::KeyCode::Enter);
    let mut text = String::new();
    let shown = driver.pump(WAIT, |app| {
        text = rampant_tui::screen(app, 100, 20);
        text.contains("· farbox") && text.contains("farnotes.txt")
    });
    assert!(shown, "{text}");

    // A shell of the server's opens in the terminal pane, attached to the
    // server's shim, and runs what is typed.
    ctl(
        &theirs,
        &there,
        &["ctl", "act", "create-shell", there.to_str().unwrap()],
    );
    let far = ServerId::parse("far").unwrap();
    let listed = driver.pump(WAIT, |app| {
        (app.hosts.get(&far)).is_some_and(|s| s.model.shells().next().is_some())
    });
    assert!(listed, "{}", rampant_tui::screen(&driver.app, 100, 20));
    let shell = (driver.app.hosts.get(&far).unwrap().model.shells())
        .next()
        .unwrap()
        .id;
    driver.app.focus = rampant_tui::app::Focus::Sidebar;
    let row =
        rampant_tui::sidebar::RowKey::Line(rampant_view::workspace::Selection::Terminal(shell));
    let key = rampant_tui::sidebar::RowKey::Remote(rampant_tui::remote::sidebar::RowId::Item(
        far.clone(),
        Box::new(row),
    ));
    assert!(driver.app.sidebar.select_key(key));
    press(&mut driver, crossterm::event::KeyCode::Enter);
    let attached = driver.pump(WAIT, |app| {
        text = rampant_tui::screen(app, 100, 20);
        text.contains("· farbox") && text.contains("$")
    });
    assert!(attached, "{text}");
    driver.app.focus = rampant_tui::app::Focus::Main;
    for c in "echo $((6*7))far".chars() {
        press(&mut driver, crossterm::event::KeyCode::Char(c));
    }
    press(&mut driver, crossterm::event::KeyCode::Enter);
    let ran = driver.pump(WAIT, |app| {
        text = rampant_tui::screen(app, 100, 20);
        text.contains("42far")
    });
    assert!(ran, "{text}");
    drop(driver);
    ctl(&theirs, &there, &["ctl", "stop"]);
    ctl(&ours, &here, &["ctl", "stop"]);
}
