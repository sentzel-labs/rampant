//! What an installed app makes of the environment it was started with.
//!
//! macOS's `open` and Linux launchers pass on the environment of the
//! terminal they run in. From a rampant terminal or agent that names the
//! rampant, run and session it belongs to, which aren't this app's: it would
//! take itself for that rampant, or be ended with that terminal. So an
//! installed app drops these variables before anything reads them, and goes
//! by the channel it was installed for. An app outside an installation, or
//! under dev control as the tests of installed builds are, keeps them.

use std::ffi::OsString;

use rampant_core::channel::{CHANNEL_ENV, Channel, ChannelError};
use rampant_core::daemon::{RAMPANTD_BIN_ENV, RUN_TOKEN_ENV};
use rampant_core::{SESSION_ENV, WORKTREE_ENV};

/// The variables that name another rampant's channel, what runs in it, or
/// another build's binaries.
const DROPPED: [&str; 10] = [
    CHANNEL_ENV,
    RUN_TOKEN_ENV,
    SESSION_ENV,
    WORKTREE_ENV,
    "RAMPANT_PANE",
    "RAMPANT_CHAT",
    "RAMPANT_PROFILE",
    RAMPANTD_BIN_ENV,
    "RAMPANT_SHIM_BIN",
    "RAMPANT_CLI_BIN",
];

/// A variable to set, or to remove.
type Change = (&'static str, Option<OsString>);

/// Makes the environment this app's own, first thing in `main`. On Linux
/// that may start the executable again in this process.
///
/// # Safety
///
/// Sets this process's environment: no other thread may be running.
pub unsafe fn settle() {
    if crate::dev_control::enabled() {
        return;
    }
    let Ok(exe) = rampant_core::executable() else {
        return;
    };
    let changes = changes(Channel::installed_at(&exe), |key| std::env::var_os(key));
    if changes.is_empty() {
        return;
    }
    #[cfg(target_os = "linux")]
    restart(&exe, &changes);
    for (key, value) in changes {
        // SAFETY: the caller guarantees no other thread runs.
        unsafe {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// What to change in the environment `var` of an app installed for
/// `installed`. An installation whose channel can't be read drops the
/// variables too: the app then fails saying so rather than run as another.
fn changes(
    installed: Result<Option<Channel>, ChannelError>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Vec<Change> {
    if matches!(installed, Ok(None)) {
        return Vec::new();
    }
    let dropped = DROPPED.map(|key| (key, None));
    #[cfg(target_os = "linux")]
    let pins = installed.ok().flatten().map(|own| own.pins_beside(&var));
    #[cfg(not(target_os = "linux"))]
    let pins: Option<[Change; 2]> = None;
    (dropped.into_iter())
        .chain(pins.into_iter().flatten())
        .filter(|(key, value)| var(key) != *value)
        .collect()
}

/// Runs `exe` in this process's place with `changes` made. The environment
/// a process started with stays readable in `/proc`, where the end of a run
/// finds what the run left behind by its token, so removing the variable
/// isn't enough. What the run started is also found by its session, which
/// this leaves unless the app is a shell's own job. Returns if it can't.
#[cfg(target_os = "linux")]
fn restart(exe: &std::path::Path, changes: &[Change]) {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(exe);
    command.args(std::env::args_os().skip(1));
    for (key, value) in changes {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    if std::env::var_os(RUN_TOKEN_ENV).is_some() {
        // SAFETY: no preconditions.
        unsafe { libc::setsid() };
    }
    let err = command.exec();
    eprintln!("rampant-app: can't restart {}: {err}", exe.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_app_drops_what_a_terminal_passes_on() {
        let own = || Channel::parse("own").unwrap();
        let var = |key: &str| {
            matches!(key, "RAMPANT_CHANNEL" | "RAMPANT_SESSION" | "RAMPANTD_BIN")
                .then(|| "x".into())
        };
        let dropped = [CHANNEL_ENV, SESSION_ENV, RAMPANTD_BIN_ENV].map(|key| (key, None));
        assert_eq!(changes(Ok(Some(own())), var), dropped);
        assert_eq!(changes(Err(ChannelError::NoHome), var), dropped);
        assert_eq!(changes(Ok(None), var), []);
        assert_eq!(changes(Ok(Some(own())), |_| None), []);
    }

    /// Runs a copy of this test binary, installed or not, with the
    /// environment of another rampant's terminal, and has it tell which
    /// channel it is on.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_installed_app_started_from_a_terminal_is_its_own() {
        use rampant_core::channel::ChannelPaths;
        use std::fs;
        use std::path::Path;

        const PROBE: &str = "RAMPANT_TEST_LAUNCH_ENV";
        const NAME: &str = "an_installed_app_started_from_a_terminal_is_its_own";
        if std::env::var_os(PROBE).is_some() {
            // SAFETY: the test's thread is the only one that uses the
            // environment.
            unsafe { settle() };
            let paths = ChannelPaths::current().unwrap();
            println!("\nchannel={}", paths.channel);
            println!("data={}", paths.data_dir.display());
            println!("runtime={}", paths.runtime_dir.display());
            // SAFETY: no preconditions.
            let leads = unsafe { libc::getsid(0) == libc::getpid() };
            println!("leads={leads}");
            let env = fs::read("/proc/self/environ").unwrap();
            for entry in env.split(|b| *b == 0) {
                println!("env {}", String::from_utf8_lossy(entry));
            }
            return;
        }

        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let home = tmp.path();
        let run = |exe: &Path, control: bool| {
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::copy(std::env::current_exe().unwrap(), exe).unwrap();
            let mut command = std::process::Command::new(exe);
            command
                .env_clear()
                .env("HOME", home)
                // The terminal's profile keeps its data elsewhere.
                .env("XDG_DATA_HOME", home.join("profile"))
                .env("RAMPANT_CHANNEL_DATA_DIR", home.join("share/rampant/other"))
                .env(
                    "RAMPANT_CHANNEL_RUNTIME_DIR",
                    // SAFETY: no preconditions.
                    format!("/tmp/rampant-{}/other", unsafe { libc::geteuid() }),
                )
                .env("RAMPANT_CHANNEL", "other")
                .env("RAMPANT_RUN_ID", "token")
                .env("RAMPANT_SESSION", "session")
                .env("RAMPANT_WORKTREE", "/worktree")
                .env("RAMPANTD_BIN", "/other/rampantd")
                .env(PROBE, "1")
                .args([NAME, "--nocapture", "--test-threads=1"]);
            if control {
                command.env(crate::dev_control::ENV, "1");
            }
            let out = command.output().unwrap();
            fs::remove_file(exe).unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.success(), "{out:?}");
            text
        };
        let line = |text: &str, line: &str| {
            assert!(text.lines().any(|l| l == line), "no {line:?} in {text}");
        };

        let tree = home.join("tree/rampant-app");
        fs::create_dir(home.join("tree")).unwrap();
        fs::write(home.join("tree/.rampant-channel"), "own\n").unwrap();
        let bundle = home.join("g.app/Contents");
        fs::create_dir_all(&bundle).unwrap();
        fs::write(
            bundle.join("Info.plist"),
            "<dict><key>RampantChannel</key><string>own</string></dict>",
        )
        .unwrap();
        for exe in [&tree, &bundle.join("MacOS/rampant-app")] {
            let text = run(exe, false);
            line(&text, "channel=own");
            line(
                &text,
                &format!("data={}", home.join("share/rampant/own").display()),
            );
            assert!(
                text.lines()
                    .any(|l| l.starts_with("runtime=/tmp/rampant-") && l.ends_with("/own")),
                "{text}"
            );
            line(&text, "leads=true");
            for key in DROPPED {
                assert!(!text.contains(&format!("env {key}=")), "{key} in {text}");
            }
        }
        // Under dev control, and outside an installation, the variable
        // names the channel.
        for (exe, control) in [(&tree, true), (&home.join("bare/rampant-app"), false)] {
            let text = run(exe, control);
            line(&text, "channel=other");
            line(&text, "env RAMPANT_RUN_ID=token");
        }
    }
}
