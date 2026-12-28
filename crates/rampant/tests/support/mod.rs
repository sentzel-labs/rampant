//! A throwaway rampantd for the CLI's tests, whose agents are fake-claude.
// Each test crate uses its own part of it.
#![allow(dead_code)]

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use rampant_fake::claude;

/// A rampantd on a channel of its own, with a registered project whose
/// agents answer prompts by their first word (`done`, `approval`, …).
/// Dropping it ends rampantd and every shim and agent it started.
pub struct Rampant {
    /// First, to drop before the home its runs' records are in.
    _end: rampant_run::procs::ChannelGuard,
    pub channel: String,
    pub home: tempfile::TempDir,
    pub fake: tempfile::TempDir,
    pub vars: Vec<(&'static str, OsString)>,
    pub repo: PathBuf,
    pub socket: PathBuf,
}

impl Rampant {
    pub fn start(name: &str, agents: usize) -> Self {
        let rampant = Self::prepare(name, agents);
        rampant.up();
        rampant
    }

    /// The channel, before its rampantd starts.
    pub fn prepare(name: &str, agents: usize) -> Self {
        let home = tempfile::tempdir().unwrap();
        let fake = tempfile::tempdir().unwrap();
        for n in 0..agents {
            std::fs::write(fake.path().join(format!("script-{n}")), "### respond\n").unwrap();
        }
        // Records each run's RAMPANT_SESSION before playing its script; a
        // probe listing the commands and models and rampantd's `claude auth`
        // sign-in check are no runs.
        let claude = home.path().join("claude");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\n\
                 [ -n \"$RAMPANT_COMMAND_PROBE\" ] || [ \"$1\" = auth ] ||\n\
                   echo \"$RAMPANT_SESSION\" >> '{fake}/sessions'\n\
                 FAKE_CLAUDE_DIR='{fake}' exec '{bin}' \"$@\"\n",
                fake = fake.path().display(),
                bin = claude::fake_claude().display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let repo = home.path().join("proj");
        std::fs::create_dir(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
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
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let channel = format!("test-agent-{name}-{}", std::process::id());
        let uid = std::os::unix::fs::MetadataExt::uid(&home.path().metadata().unwrap());
        let paths = rampant_core::channel::ChannelPaths::new(
            rampant_core::channel::Channel::parse(&channel).unwrap(),
            home.path(),
            uid,
        );
        paths.ensure_runtime_dir().unwrap();
        Self {
            socket: paths.socket_path(rampant_core::daemon::SOCKET).unwrap(),
            _end: rampant_run::procs::ChannelGuard::new(paths),
            channel,
            home,
            fake,
            vars: vec![
                (
                    "RAMPANTD_BIN",
                    rampant_fake::locate::cargo_bin(
                        "rampant-daemon",
                        "rampantd",
                        "RAMPANT_TEST_RAMPANTD_BIN",
                    )
                    .into(),
                ),
                (
                    "RAMPANT_SHIM_BIN",
                    rampant_fake::locate::cargo_bin(
                        "rampant-shim",
                        "rampant-shim",
                        "RAMPANT_TEST_SHIM_BIN",
                    )
                    .into(),
                ),
                // Watches look for their checking model's program without
                // the harness's override.
                ("RAMPANT_WATCH_BIN", claude.clone().into()),
                // Titles too, and would ask the user's own agent. That call
                // outlives rampantd, writing to `home`.
                ("RAMPANT_TITLE_BIN", "".into()),
                ("RAMPANT_CLAUDE_BIN", claude.into()),
            ],
            repo,
        }
    }

    /// Makes rampantd run fake-codex, fake-pi and fake-agy as those
    /// harnesses, each keeping its records in a directory of its own under
    /// `fake`, which is returned by harness name. Before [`Self::up`].
    pub fn fake_harnesses(&mut self) -> Vec<(&'static str, PathBuf)> {
        let fakes = [
            (
                "codex",
                "FAKE_CODEX_DIR",
                "RAMPANT_CODEX_BIN",
                rampant_fake::codex::fake_codex(),
            ),
            (
                "pi",
                "FAKE_PI_DIR",
                "RAMPANT_PI_BIN",
                rampant_fake::pi::fake_pi(),
            ),
            (
                "agy",
                "FAKE_AGY_DIR",
                "RAMPANT_AGY_BIN",
                rampant_fake::agy::fake_agy(),
            ),
        ];
        let mut dirs = Vec::new();
        for (name, dir_var, bin_var, fake) in fakes {
            let dir = self.fake.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let wrapper = self.home.path().join(name);
            std::fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\n{dir_var}='{}' exec '{}' \"$@\"\n",
                    dir.display(),
                    fake.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
            self.vars.push((bin_var, wrapper.into()));
            dirs.push((name, dir));
        }
        dirs
    }

    /// Starts rampantd and registers the project.
    pub fn up(&self) {
        self.ok(&["ctl", "start"]);
        self.ok(&["ctl", "project", "add", self.repo.to_str().unwrap()]);
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = rampant_fake::locate::channel_command(rampant_bin());
        cmd.args(args)
            .current_dir(&self.repo)
            .env("RAMPANT_CHANNEL", &self.channel)
            .env("HOME", self.home.path())
            .env_remove("RAMPANT_SESSION")
            .env_remove("RAMPANT_WORKTREE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .envs(self.vars.iter().map(|(k, v)| (k, v)));
        cmd
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Runs `args`, which must succeed, and returns its stdout.
    pub fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    pub fn sessions(&self) -> String {
        std::fs::read_to_string(self.fake.path().join("sessions")).unwrap_or_default()
    }
}

pub fn text(out: &Output) -> String {
    format!(
        "exit {:?}\n{}{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The `rampant` under test; see [`rampant_fake::locate::own_bin`].
pub fn rampant_bin() -> std::path::PathBuf {
    rampant_fake::locate::own_bin("RAMPANT_TEST_RAMPANT_BIN", env!("CARGO_BIN_EXE_rampant"))
}
