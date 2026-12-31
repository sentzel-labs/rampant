//! Starting the TUI again from where it is installed, so a TUI that a
//! newer Rampant replaced on disk runs the new build.
//!
//! The TUI does it by itself when rampantd refuses it as older than itself
//! (`SyncState::newer_daemon`), which leaves a TUI nothing works in: once
//! the binary on disk says it is another build (`--version`), the TUI ends
//! with [`Exit::Relaunch`](crate::Exit::Relaunch) and `main` executes the
//! new binary in its place, on the same terminal with the same arguments
//! ([`exec`]). It tries once for each build of rampantd, which [`FILE`]
//! remembers across processes, so a TUI refused again after its restart
//! says so and waits for the user.
//!
//! A TUI rampantd still serves is never restarted without being asked: see
//! [Restart to update](super::Updates::restart). The exception is a dev
//! install (`scripts/dev`), whose tree holds [`DEV_RELOAD`]: there the TUI
//! watches its own binary and starts each new build as soon as it lands
//! ([`watch_for_dev_builds`]).

use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// The rampantd build last restarted for, in the channel's data folder.
pub const FILE: &str = "tui-relaunch.json";

/// How long the binary on disk may stay this build before the restart
/// gives up.
const INSTALL_WAIT: Duration = Duration::from_secs(15);

/// How often the binary on disk is asked.
const POLL: Duration = Duration::from_millis(500);

/// The file `scripts/install --dev` puts beside the binaries: a TUI run
/// from that tree starts every new build installed over it.
pub const DEV_RELOAD: &str = ".rampant-dev-reload";

/// How often a dev install's TUI asks its binary on disk what it is.
const DEV_POLL: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    /// The rampantd build (`NewerDaemon::key`) last restarted for.
    attempted: Option<String>,
}

impl Record {
    fn read(dir: &Path) -> Self {
        (std::fs::read(dir.join(FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write(&self, dir: &Path) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = std::fs::write(dir.join(FILE), bytes);
        }
    }
}

/// Where the restart for a refusal stands.
#[derive(Debug, Default)]
pub struct State {
    /// The rampantd build being restarted for, once it was looked at.
    key: Option<String>,
    /// The binary on disk is another build: end and start it.
    ready: bool,
    /// Gave up: the binary stayed this build, or was restarted for already.
    given_up: bool,
}

/// What the binary at `exe` says it is, as `--version` prints it.
fn build_of(exe: &Path) -> Option<String> {
    let out = std::process::Command::new(exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    out.status
        .success()
        .then(|| text.split_whitespace().nth(1).map(str::to_owned))
        .flatten()
}

/// Whether `printed`, what the binary on disk calls itself, is another
/// build than this one.
pub fn another_build(printed: Option<&str>) -> bool {
    printed.is_some_and(|id| id != rampant_build::BUILD_ID)
}

/// Looks at rampantd's refusal: once per build of rampantd, waits on a
/// thread for the binary on disk to be another build, then ends the TUI to
/// start it.
pub fn poll(app: &mut App, out: &mut Out) {
    let updates = app.env.updates.clone();
    {
        let mut inner = updates.lock();
        if inner.relaunch.ready {
            inner.relaunch.ready = false;
            drop(inner);
            out.message(Tone::Busy, "Rampant was updated; starting the new build…");
            out.ui(Ui::Relaunch);
            return;
        }
    }
    let Some(newer) = app.sync.state().newer_daemon() else {
        return;
    };
    let Some(dir) = app.env.paths.as_ref().map(|p| p.data_dir.clone()) else {
        return;
    };
    let mut inner = updates.lock();
    let state = &mut inner.relaunch;
    if state.key.as_deref() == Some(newer.key.as_str()) {
        return;
    }
    state.key = Some(newer.key.clone());
    state.given_up = false;
    let record = Record::read(&dir);
    if record.attempted.as_deref() == Some(newer.key.as_str()) {
        state.given_up = true;
        return;
    }
    let Ok(exe) = rampant_core::executable() else {
        state.given_up = true;
        return;
    };
    drop(inner);
    let this = updates.clone();
    let key = newer.key;
    std::thread::spawn(move || {
        let found = wait_for_another_build(&exe, INSTALL_WAIT);
        let mut inner = this.lock();
        if inner.relaunch.key.as_deref() != Some(key.as_str()) {
            return;
        }
        if found {
            Record {
                attempted: Some(key),
            }
            .write(&dir);
            inner.relaunch.ready = true;
        } else {
            inner.relaunch.given_up = true;
        }
        inner.waker.wake();
    });
}

/// In a dev install (its tree holds [`DEV_RELOAD`]), watches the TUI's own
/// binary on a thread and has [`poll`] start each new build that lands
/// there. Does nothing elsewhere.
pub fn watch_for_dev_builds(updates: &super::Updates) {
    let Ok(exe) = rampant_core::executable() else {
        return;
    };
    if !exe
        .parent()
        .is_some_and(|tree| tree.join(DEV_RELOAD).exists())
    {
        return;
    }
    let updates = updates.clone();
    std::thread::Builder::new()
        .name("rampant-tui-dev-reload".into())
        .spawn(move || {
            loop {
                std::thread::sleep(DEV_POLL);
                if another_build(build_of(&exe).as_deref()) {
                    let mut inner = updates.lock();
                    inner.relaunch.ready = true;
                    inner.waker.wake();
                    return;
                }
            }
        })
        .ok();
}

/// Waits up to `wait` for the binary at `exe` to be another build.
fn wait_for_another_build(exe: &Path, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if another_build(build_of(exe).as_deref()) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

/// Runs the binary installed where this one runs from in this process's
/// place, with `args`. Returns only if it couldn't.
pub fn exec(args: &[String]) -> anyhow::Error {
    let exe = match rampant_core::executable() {
        Ok(exe) => exe,
        Err(e) => return anyhow::Error::new(e).context("find this executable"),
    };
    let mut command = std::process::Command::new(&exe);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let e = command.exec();
        anyhow::Error::new(e).context(format!("run {}", exe.display()))
    }
    #[cfg(not(unix))]
    match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(0)),
        Err(e) => anyhow::Error::new(e).context(format!("run {}", exe.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_build_on_disk_is_started() {
        assert!(!another_build(None));
        assert!(!another_build(Some(rampant_build::BUILD_ID)));
        assert!(another_build(Some("999.0.0")));
    }

    #[test]
    fn the_record_remembers_the_build_restarted_for() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Record::read(dir.path()).attempted, None);
        Record {
            attempted: Some("7:abc".into()),
        }
        .write(dir.path());
        assert_eq!(Record::read(dir.path()).attempted.as_deref(), Some("7:abc"));
    }
}
