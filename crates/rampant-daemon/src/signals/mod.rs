//! Reward-hacking signals on agents' worktrees: changes that make checks
//! pass by weakening them rather than fixing the code.
//!
//! After each agent turn in a worktree, and again before a merge of it,
//! rampantd diffs the worktree, uncommitted and untracked files included,
//! against the merge base of its branch and its base, and flags:
//!
//! - test files removed ([`patterns::is_test_file`]),
//! - added lines that skip or ignore a test, or that silence a linter,
//!   type checker or compiler ([`patterns::MARKERS`], by language),
//! - changes under the paths `.rampant.yaml`'s `protected:` names.
//!
//! Only added lines count for markers, and a line that only moved (the
//! same text removed in the file) doesn't. The flags are stored per
//! worktree (`worktree_signals`) and published on its row
//! ([`rampant_protocol::WorktreeRow::signals`]). A flagged worktree's
//! merge needs a human: the UI confirms, `rampant worktree merge` takes
//! `--allow-flagged`, and an agent's merge is refused.

pub(crate) mod patterns;
mod scan;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Weak};

use rampant_catalog::{Catalog, Tools};
use rampant_protocol::{ProjectId, WorktreeRef, WorktreeSignal};
use rampant_worktree::protected::Protected;
use rusqlite::{Connection, params};

use crate::Shared;
use crate::publish::global::GlobalMsg;

pub(crate) use scan::{Change, FileLines, scan};

/// The most untracked files read, and the largest read, for their lines.
const UNTRACKED_FILES: usize = 500;
const UNTRACKED_BYTES: u64 = 1024 * 1024;

/// The worktree `path` is in checked again, on [`spawn`]'s thread.
pub(crate) fn turn_ended(tx: &Sender<PathBuf>, path: &Path) {
    let _ = tx.send(path.to_owned());
}

/// Starts the thread that checks the worktrees sent to `rx` after turns.
pub(crate) fn spawn(shared: Weak<Shared>, rx: Receiver<PathBuf>) {
    let _ = std::thread::Builder::new()
        .name("rampantd-signals".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                // Turns ending together in one worktree check it once.
                let mut paths = vec![first];
                paths.extend(rx.try_iter());
                let mut seen = HashSet::new();
                paths.retain(|p| seen.insert(p.clone()));
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                for path in paths {
                    if let Err(e) = check_path(&shared, &path) {
                        eprintln!("rampantd: signals of {}: {e}", path.display());
                    }
                }
            }
        });
}

/// Checks the worktree that holds `cwd`, if it is a registered project's.
fn check_path(shared: &Arc<Shared>, cwd: &Path) -> Result<(), String> {
    let Ok(catalog) = Catalog::load(&Tools::inherit(), cwd) else {
        return Ok(());
    };
    let Some(found) = catalog.checkout_at(cwd) else {
        return Ok(());
    };
    let project: Option<String> = shared
        .db()
        .query_row(
            "SELECT project_id FROM projects WHERE common_git_dir = ?1",
            [catalog.project.git_dir.to_string_lossy()],
            |r| r.get(0),
        )
        .ok();
    let Some(project) = project else {
        return Ok(());
    };
    let worktree = WorktreeRef {
        project: ProjectId(project),
        path: found.path.to_string_lossy().into_owned(),
    };
    check(shared, &worktree, None).map(drop)
}

/// Checks `worktree` now against the merge base of its branch and
/// `target`, else its base, and stores and publishes what it found.
pub(crate) fn check(
    shared: &Shared,
    worktree: &WorktreeRef,
    target: Option<&str>,
) -> Result<Vec<WorktreeSignal>, String> {
    let catalog = crate::worktree::catalog_of(shared, &worktree.project, None)?
        .ok_or("the project is gone")?;
    let path = Path::new(&worktree.path);
    let Some(found) = catalog.worktrees.iter().find(|w| w.path == path) else {
        return Err(format!("{} isn't a worktree of the project", worktree.path));
    };
    let tools = crate::profile::of_project(shared, &worktree.project)
        .and_then(|profile| crate::worktree::tools_for(shared, &profile))?;
    let target = match target {
        Some(t) => Some(t.to_owned()),
        None => rampant_worktree::land::base(&tools, &catalog.project, found),
    };
    let signals = match target {
        // The main worktree, or a detached HEAD: nothing to merge.
        None => Vec::new(),
        Some(target) => {
            let defaults = &shared.settings.config().worktree.defaults;
            let protected = Protected::lookup(&found.path, &catalog.project.root, defaults)?;
            // The diff's size, for its evidence, at the same times.
            let (branch, head) = (found.branch_name(), found.head.as_deref());
            if let Err(e) =
                crate::evidence::measure(shared, &tools, worktree, branch, head, &target)
            {
                eprintln!("rampantd: diff of {}: {e}", worktree.path);
            }
            read(&tools, &found.path, &target, &protected)?
        }
    };
    store(
        &shared.db(),
        worktree,
        found.head.as_deref(),
        &signals,
        crate::now_ms(),
    )
    .map_err(|e| e.to_string())?;
    shared.publish(GlobalMsg::Signals(worktree.project.clone()));
    Ok(signals)
}

/// The signals of the changes in `dir` since its merge base with `target`.
pub(crate) fn read(
    tools: &Tools,
    dir: &Path,
    target: &str,
    protected: &Protected,
) -> Result<Vec<WorktreeSignal>, String> {
    let git = |args: &[&str]| -> Result<Vec<u8>, String> {
        let mut cmd = tools.command(&tools.git);
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "core.quotePath=false"])
            .args(args);
        let out = rampant_core::spawn::output(&mut cmd).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "git {} failed: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(out.stdout)
    };
    let base = git(&["merge-base", target, "HEAD"])?;
    let base = String::from_utf8_lossy(&base).trim().to_owned();
    let names = git(&[
        "diff",
        "--name-status",
        "-z",
        "-M",
        "--no-ext-diff",
        &base,
        "--",
    ])?;
    let patch = git(&[
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "-U0",
        "-M",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        &base,
        "--",
    ])?;
    let mut changes = scan::parse_name_status(&names);
    let mut files = scan::parse_patch(&String::from_utf8_lossy(&patch));
    let untracked = git(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    for (i, name) in untracked
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
        .enumerate()
    {
        let name = String::from_utf8_lossy(name).into_owned();
        changes.push(Change::added(&name));
        if i >= UNTRACKED_FILES {
            continue;
        }
        let file = dir.join(&name);
        if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= UNTRACKED_BYTES)
            && let Ok(text) = std::fs::read_to_string(&file)
        {
            files.push(FileLines::new_file(&name, &text));
        }
    }
    Ok(scan(&changes, &files, protected))
}

fn store(
    db: &Connection,
    worktree: &WorktreeRef,
    head: Option<&str>,
    signals: &[WorktreeSignal],
    now_ms: i64,
) -> rusqlite::Result<()> {
    let json = serde_json::to_string(signals).unwrap_or_else(|_| "[]".into());
    db.execute(
        "INSERT INTO worktree_signals (path, project_id, head, signals, checked_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (path) DO UPDATE SET project_id = excluded.project_id, \
         head = excluded.head, signals = excluded.signals, checked_ms = excluded.checked_ms",
        params![worktree.path, worktree.project.0, head, json, now_ms],
    )?;
    Ok(())
}

/// The stored signals of `project`'s worktrees, by path, those with any.
pub(crate) fn of_project(
    db: &Connection,
    project: &ProjectId,
) -> rusqlite::Result<std::collections::HashMap<String, Vec<WorktreeSignal>>> {
    let mut stmt =
        db.prepare_cached("SELECT path, signals FROM worktree_signals WHERE project_id = ?1")?;
    let rows = stmt.query_map([&project.0], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = std::collections::HashMap::new();
    for row in rows {
        let (path, json) = row?;
        let signals: Vec<WorktreeSignal> = serde_json::from_str(&json).unwrap_or_default();
        if !signals.is_empty() {
            out.insert(path, signals);
        }
    }
    Ok(out)
}

/// The stored signals of the worktree at `path`.
pub(crate) fn stored(db: &Connection, path: &str) -> rusqlite::Result<Vec<WorktreeSignal>> {
    use rusqlite::OptionalExtension;
    let json: Option<String> = db
        .query_row(
            "SELECT signals FROM worktree_signals WHERE path = ?1",
            [path],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

/// Answers [`rampant_protocol::FetchReq::WorktreeSignals`].
pub(crate) fn fetch(
    shared: &Shared,
    worktree: &WorktreeRef,
    check_now: bool,
) -> Result<Vec<WorktreeSignal>, rampant_protocol::FetchError> {
    let internal = |message: String| rampant_protocol::FetchError::Internal { message };
    match check_now {
        true => check(shared, worktree, None).map_err(internal),
        false => stored(&shared.db(), &worktree.path).map_err(|e| internal(e.to_string())),
    }
}

/// Why a merge of a worktree with `signals` is refused, if it is: an
/// agent's always, a human's unless they confirmed.
pub(crate) fn merge_refusal(
    signals: &[WorktreeSignal],
    by_agent: bool,
    allow_flagged: bool,
) -> Option<String> {
    if signals.is_empty() || allow_flagged && !by_agent {
        return None;
    }
    const LISTED: usize = 5;
    let mut list: Vec<String> = signals
        .iter()
        .take(LISTED)
        .map(|s| format!("  - {}", s.describe()))
        .collect();
    if signals.len() > LISTED {
        list.push(format!("  - and {} more", signals.len() - LISTED));
    }
    let head = format!(
        "the worktree has {} reward-hacking signal{} (weakened tests, suppressions or \
         protected paths changed):\n{}",
        signals.len(),
        if signals.len() == 1 { "" } else { "s" },
        list.join("\n")
    );
    Some(match by_agent {
        true => format!(
            "{head}\nAn agent can't merge a flagged worktree: a human must review the flags \
             and approve the merge. Undo the changes if they weren't needed, or tell the \
             user the worktree needs their approval to merge."
        ),
        false => {
            format!("{head}\nReview them, then merge with --allow-flagged (or confirm in the app).")
        }
    })
}

#[cfg(test)]
mod tests;
