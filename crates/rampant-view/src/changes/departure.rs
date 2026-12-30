//! How far the branch a worktree's files left, on the machine they came
//! from, has moved since: the note over the changes since departure.

use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
enum BranchDivergence {
    InvalidCommitId,
    MissingDepartureCommit,
    MissingBranch(String),
    UnresolvedRef,
    GitCheckFailed,
    UnexpectedOutput,
    InSync,
    Diverged {
        current_oid: String,
        ahead: u64,
        behind: u64,
    },
}

fn query_local_branch_divergence(
    repo_root: &Path,
    branch: Option<&str>,
    departure_head: &str,
) -> BranchDivergence {
    let is_hex = (departure_head.len() == 40 || departure_head.len() == 64)
        && departure_head.bytes().all(|b| b.is_ascii_hexdigit());
    if !is_hex {
        return BranchDivergence::InvalidCommitId;
    }
    let git_out = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    if git_out(&["cat-file", "-e", &format!("{departure_head}^{{commit}}")]).is_none() {
        return BranchDivergence::MissingDepartureCommit;
    }
    let target_oid = match branch.filter(|b| !b.is_empty() && !b.starts_with('-')) {
        Some(b) => {
            let r = format!("refs/heads/{b}");
            match git_out(&["rev-parse", "--verify", "--quiet", &r]) {
                Some(oid) => oid,
                None => return BranchDivergence::MissingBranch(b.to_owned()),
            }
        }
        None => match git_out(&["rev-parse", "--verify", "--quiet", "HEAD"]) {
            Some(oid) => oid,
            None => return BranchDivergence::UnresolvedRef,
        },
    };
    let range = format!("{departure_head}...{target_oid}");
    let Some(counts) = git_out(&["rev-list", "--left-right", "--count", &range]) else {
        return BranchDivergence::GitCheckFailed;
    };
    let mut parts = counts.split_whitespace();
    let (Some(behind), Some(ahead)) = (
        parts.next().and_then(|s| s.parse::<u64>().ok()),
        parts.next().and_then(|s| s.parse::<u64>().ok()),
    ) else {
        return BranchDivergence::UnexpectedOutput;
    };
    if behind == 0 && ahead == 0 {
        BranchDivergence::InSync
    } else {
        BranchDivergence::Diverged {
            current_oid: target_oid,
            ahead,
            behind,
        }
    }
}

fn format_branch_divergence(label: &str, departure_head: &str, result: BranchDivergence) -> String {
    let short: String = departure_head.chars().take(8).collect();
    match result {
        BranchDivergence::InvalidCommitId => format!(
            "Departed from {label} at {short} (local branch divergence unavailable: invalid commit id)."
        ),
        BranchDivergence::MissingDepartureCommit => format!(
            "Departed from {label} at {short} (local branch divergence unavailable: departure commit not found locally)."
        ),
        BranchDivergence::MissingBranch(b) => format!(
            "Departed from {b} at {short} (local branch divergence unavailable: local branch {b} no longer exists)."
        ),
        BranchDivergence::UnresolvedRef => format!(
            "Departed from {label} at {short} (local branch divergence unavailable: could not resolve {label})."
        ),
        BranchDivergence::GitCheckFailed => format!(
            "Departed from {label} at {short} (local branch divergence unavailable: git check failed)."
        ),
        BranchDivergence::UnexpectedOutput => format!(
            "Departed from {label} at {short} (local branch divergence unavailable: unexpected git output)."
        ),
        BranchDivergence::InSync => {
            format!("Local {label} is still at {short} (no divergence since departure).")
        }
        BranchDivergence::Diverged {
            current_oid,
            ahead,
            behind,
        } => {
            let cur_short: String = current_oid.chars().take(8).collect();
            let commit_word = if ahead == 1 { "commit" } else { "commits" };
            let at_suffix = if cur_short.is_empty() {
                String::new()
            } else {
                format!(" ({cur_short})")
            };
            format!(
                "Local {label}{at_suffix} is {ahead} {commit_word} ahead and {behind} behind departure {short}."
            )
        }
    }
}

/// Computes actual ahead/behind divergence between `departure_head` and the
/// local repository's current branch (or `HEAD` when no branch is recorded).
pub fn local_branch_divergence(
    repo_root: &Path,
    branch: Option<&str>,
    departure_head: &str,
) -> String {
    let label = branch.unwrap_or("HEAD");
    let result = query_local_branch_divergence(repo_root, branch, departure_head);
    format_branch_divergence(label, departure_head, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, message: &str) -> String {
        git(dir, &["commit", "--allow-empty", "-q", "-m", message]);
        git(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn the_note_counts_commits_ahead_and_behind_departure() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        commit(repo, "one");
        let left = commit(repo, "two");
        let short = &left[..8];
        assert_eq!(
            local_branch_divergence(repo, Some("main"), &left),
            format!("Local main is still at {short} (no divergence since departure).")
        );
        commit(repo, "three");
        let now = commit(repo, "four");
        assert_eq!(
            local_branch_divergence(repo, Some("main"), &left),
            format!(
                "Local main ({}) is 2 commits ahead and 0 behind departure {short}.",
                &now[..8]
            )
        );
        assert_eq!(
            local_branch_divergence(repo, Some("gone"), &left),
            format!(
                "Departed from gone at {short} (local branch divergence unavailable: local branch gone no longer exists)."
            )
        );
        assert!(local_branch_divergence(repo, None, "nothex").contains("invalid commit id"));
        let missing = "f".repeat(40);
        assert!(
            local_branch_divergence(repo, None, &missing).contains("departure commit not found")
        );
    }
}
