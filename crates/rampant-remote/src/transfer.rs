//! The blocking parts of moving a worktree to and from a server: sending
//! and fetching its Git bundles over SSH, sizing a local repository for a
//! first copy, and the commits a return may start from. A frontend runs
//! these off its UI thread.
//!
//! - [`machine`]: pure, sans-IO state machines for `Copy from This Mac…`,
//!   `Use current files`, and `Bring changes back…`, tagged with an `op_gen`
//!   epoch counter to drop stale async replies unconditionally.
//! - [`origin`]: durable `(HostId, ProjectId, worktree_path)` provenance
//!   store (`<data_dir>/transfer-origins.json`).
//! - [`failure`]: what a failed transfer tells the user.
//! - [`runner`]: what a refusal says and which reply a failed fetch makes.

pub mod failure;
pub mod machine;
pub mod origin;
pub mod runner;

#[cfg(test)]
mod machine_tests;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rampant_client::ssh::{
    SshConfig, download_transfer_bundle_with_cancel, upload_transfer_bundle_with_cancel,
};

/// Estimates a local Git repository's transfer size by summing
/// `.git/objects` (accurate for committed-only initial seed copies, where
/// `TransferFetch::Preview` reports only working-tree diff bytes).
pub fn git_objects_size(repo_root: &Path) -> u64 {
    let dot_git = repo_root.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        return 0;
    };
    dir_size(&git_dir.join("objects"))
}

fn dir_size(path: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size(&entry.path()));
        }
    }
    total
}

#[allow(clippy::too_many_arguments)]
pub fn run_upload_bundle(
    ssh: &SshConfig,
    transfer_id: &str,
    bundle_path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
    max_bytes: u64,
    cancel: Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(u64),
) -> Result<(), String> {
    upload_transfer_bundle_with_cancel(
        ssh,
        transfer_id,
        bundle_path,
        expected_bytes,
        expected_sha256,
        max_bytes,
        Some(cancel),
        on_progress,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn run_download_bundle(
    ssh: &SshConfig,
    transfer_id: &str,
    transfer_kind: &str,
    dest_path: &Path,
    max_bytes: u64,
    cancel: Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(u64),
) -> Result<(), String> {
    if let Some(parent) = dest_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    download_transfer_bundle_with_cancel(
        ssh,
        transfer_id,
        transfer_kind,
        dest_path,
        max_bytes,
        Some(cancel),
        on_progress,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn list_local_candidate_commits(repo_root: &Path, fallback_head: &str) -> Vec<String> {
    const MAX_CANDIDATES: usize = 64;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["log", "--format=%H", "-n"])
        .arg(MAX_CANDIDATES.to_string())
        .arg("HEAD")
        .output();
    if let Ok(output) = out
        && output.status.success()
    {
        let oids: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| {
                (l.len() == 40 || l.len() == 64) && l.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .map(str::to_owned)
            .collect();
        if !oids.is_empty() {
            return oids;
        }
    }
    let fb = fallback_head.trim();
    if (fb.len() == 40 || fb.len() == 64) && fb.bytes().all(|b| b.is_ascii_hexdigit()) {
        vec![fb.to_owned()]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rampant_client::ssh::SshTransport;

    use super::*;

    #[test]
    fn cancel_flag_propagates_to_upload_and_download() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("tx.bundle");
        std::fs::write(&bundle, b"bundle-bytes").unwrap();
        let cfg = SshConfig::new(
            SshTransport::Command {
                program: PathBuf::from("nonexistent-ssh-should-not-run"),
                args: Vec::new(),
                env: Vec::new(),
            },
            "test-ch",
        )
        .with_pinned_store_id("store-1");
        let cancel = Arc::new(AtomicBool::new(true));

        let up = run_upload_bundle(
            &cfg,
            "tx-cancel",
            &bundle,
            12,
            &"a".repeat(64),
            1024,
            cancel.clone(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(up.to_ascii_lowercase().contains("cancel"), "got: {up}");

        let dl_dest = tmp.path().join("sub").join("out.bundle");
        let dl = run_download_bundle(
            &cfg,
            "tx-cancel",
            "returns",
            &dl_dest,
            1024,
            cancel,
            &mut |_| {},
        )
        .unwrap_err();
        assert!(dl.to_ascii_lowercase().contains("cancel"), "got: {dl}");
    }
}
