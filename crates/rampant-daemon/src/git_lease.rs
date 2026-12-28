//! The git a rampantd runs on a worktree's files keeps running if rampantd is
//! killed, and the next rampantd's recovery must not run git there under
//! it. Each such git holds `git-lease.lock` of the channel open
//! (as its `Tools` lease it to them), on which rampantd holds a shared lock:
//! the lock outlives a killed rampantd until its last git exits, and a rampantd
//! starting takes it exclusively first.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FILE: &str = "git-lease.lock";

/// How long a rampantd starting waits for the git a previous one left.
const WAIT: Duration = Duration::from_secs(30);

/// Waits until no git a previous rampantd of the channel, at `data_dir`,
/// started is left, at most [`WAIT`], then returns the lease for the git
/// this one starts to hold open ([`rampant_catalog::Tools::lease`]). The
/// lock is held for as long as the lease is.
pub(crate) fn take(data_dir: &Path) -> Option<Arc<File>> {
    match acquire(data_dir, WAIT) {
        Ok(file) => Some(Arc::new(file)),
        Err(e) => {
            eprintln!("rampantd: git runs without a lease: {e}");
            None
        }
    }
}

/// The lease file, locked shared once its exclusive lock was taken, or
/// `wait` ran out.
fn acquire(data_dir: &Path, wait: Duration) -> Result<File, String> {
    let path = data_dir.join(FILE);
    let file = rampant_core::os::private_file()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let deadline = Instant::now() + wait;
    let mut said = false;
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                if !said {
                    eprintln!("rampantd: waiting for git a previous rampantd started to exit");
                    said = true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(TryLockError::WouldBlock) => {
                eprintln!(
                    "rampantd: git a previous rampantd started still runs after {}s; going on",
                    wait.as_secs()
                );
                break;
            }
            Err(TryLockError::Error(e)) => {
                return Err(format!("cannot lock {}: {e}", path.display()));
            }
        }
    }
    file.unlock().ok();
    file.lock_shared()
        .map_err(|e| format!("cannot lock {}: {e}", path.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rampantd starting waits for the git a killed one left to exit.
    #[test]
    fn a_rampantd_starting_waits_for_the_git_a_previous_one_left() {
        let tmp = tempfile::tempdir().unwrap();
        // The previous rampantd's lease, held on by its git.
        let left = acquire(tmp.path(), Duration::ZERO).unwrap();
        let held = Duration::from_millis(300);
        let started = Instant::now();
        let git = std::thread::spawn(move || {
            std::thread::sleep(held);
            drop(left);
        });
        acquire(tmp.path(), Duration::from_secs(10)).unwrap();
        assert!(started.elapsed() >= held);
        git.join().unwrap();
    }
}
