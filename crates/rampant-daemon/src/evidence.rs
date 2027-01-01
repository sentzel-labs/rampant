//! Evidence bundles ([`rampant_protocol::Evidence`], `FetchReq::Evidence`,
//! `rampant ctl worktree evidence`): what rampantd saw run and captured
//! for a worktree's change.
//!
//! Most of it is read when asked from what rampantd keeps anyway: the check
//! ladder's runs and tests (`check_runs`, `check_tests`, `check_flakes`,
//! full outputs under `checks/`), the reward-hacking signals
//! (`worktree_signals`), CI notices and token usage of the worktree's
//! sessions. `0058_evidence.sql` adds only what nothing kept: the diff's
//! size against the base, measured with the signals ([`measure`]), and the
//! screenshots rampantd's browser and devices took for the worktree's
//! sessions, copied under `evidence/` in the data directory ([`capture`]).
//!
//! A merge freezes the whole record as JSON with its landing
//! ([`freeze`]), which is answered once the worktree is gone. All of it is
//! in rampantd's database and data directory, out of the agents' reach.

use std::path::Path;

use rampant_catalog::Tools;
use rampant_model::SessionId;
use rampant_protocol::{
    DiffStats, Evidence, EvidenceArtifact, EvidenceCheck, EvidenceCi, EvidenceLanding,
    EvidenceUsage, FetchBody, FetchError, FileStat, ProjectId, WorktreeRef,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{Shared, now_ms};

/// The sessions whose directory is `?1` or below it.
const IN_WORKTREE: &str = "(cwd = ?1 OR substr(cwd, 1, length(?1) + 1) = ?1 || '/')";
/// Untracked files counted in the diff at most, and the largest read.
const UNTRACKED_FILES: usize = 500;
const UNTRACKED_BYTES: u64 = 1024 * 1024;

/// Measures the diff of `dir`, what isn't committed included, against its
/// merge base with `target`, and stores it for `worktree`.
pub(crate) fn measure(
    shared: &Shared,
    tools: &Tools,
    worktree: &WorktreeRef,
    branch: Option<&str>,
    head: Option<&str>,
    target: &str,
) -> Result<(), String> {
    let files = diff(tools, Path::new(&worktree.path), target)?;
    let json = serde_json::to_string(&files).map_err(|e| e.to_string())?;
    shared
        .db()
        .execute(
            "INSERT INTO evidence_diffs (path, project_id, branch, base, head, files, at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (path) DO UPDATE SET \
             project_id = ?2, branch = ?3, base = ?4, head = ?5, files = ?6, at_ms = ?7",
            params![
                worktree.path,
                worktree.project.0,
                branch,
                target,
                head,
                json,
                now_ms()
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Each file's lines added and removed in `dir` since its merge base with
/// `target`.
fn diff(tools: &Tools, dir: &Path, target: &str) -> Result<Vec<FileStat>, String> {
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
    let numstat = git(&[
        "diff",
        "--numstat",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        &base,
    ])?;
    let mut files = parse_numstat(&numstat);
    let untracked = git(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    for (i, name) in (untracked.split(|b| *b == 0))
        .filter(|n| !n.is_empty())
        .enumerate()
    {
        let path = String::from_utf8_lossy(name).into_owned();
        let file = dir.join(&path);
        let added = match i < UNTRACKED_FILES
            && std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= UNTRACKED_BYTES)
        {
            true => std::fs::read_to_string(&file).map_or(0, |t| t.lines().count() as u64),
            false => 0,
        };
        files.push(FileStat {
            path,
            added,
            removed: 0,
        });
    }
    Ok(files)
}

/// `git diff --numstat -z --no-renames`: `added\tremoved\tpath\0`, `-` for
/// a binary file's counts.
fn parse_numstat(out: &[u8]) -> Vec<FileStat> {
    let text = String::from_utf8_lossy(out);
    text.split('\0')
        .filter_map(|entry| {
            let mut parts = entry.splitn(3, '\t');
            let added = parts.next()?;
            let removed = parts.next()?;
            let path = parts.next()?;
            Some(FileStat {
                path: path.to_owned(),
                added: added.parse().unwrap_or(0),
                removed: removed.parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Keeps a copy of the screenshot `file` that rampantd took for `session`,
/// else for the worktree at `dir`, as an artifact of the worktree it is
/// in. Errors are logged: a screenshot not kept fails nothing.
pub(crate) fn capture(
    shared: &Shared,
    session: Option<SessionId>,
    dir: Option<&str>,
    kind: &str,
    file: &Path,
) {
    if let Err(e) = try_capture(shared, session, dir, kind, file) {
        eprintln!("rampantd: cannot keep a screenshot as evidence: {e}");
    }
}

fn try_capture(
    shared: &Shared,
    session: Option<SessionId>,
    dir: Option<&str>,
    kind: &str,
    file: &Path,
) -> Result<(), String> {
    let session = session.map(|s| s.to_string());
    let cwd: Option<String> = match (&session, dir) {
        (_, Some(dir)) => Some(dir.to_owned()),
        (Some(id), None) => shared
            .db()
            .query_row(
                "SELECT cwd FROM sessions WHERE session_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?,
        (None, None) => None,
    };
    let Some(cwd) = cwd else {
        return Ok(());
    };
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let store = shared.paths.state_dir().join("evidence");
    std::fs::create_dir_all(&store).map_err(|e| e.to_string())?;
    let kept = store.join(format!("{}.png", rampant_core::attachments::id_of(&bytes)));
    if !kept.exists() {
        std::fs::write(&kept, &bytes).map_err(|e| e.to_string())?;
    }
    shared
        .db()
        .execute(
            "INSERT INTO evidence_artifacts (cwd, session_id, kind, path, at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![cwd, session, kind, kept.to_string_lossy(), now_ms()],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The evidence of the worktree at `path`, from the tables that keep it.
pub(crate) fn assemble(
    db: &Connection,
    project: &ProjectId,
    path: &str,
) -> rusqlite::Result<Evidence> {
    let mut evidence = Evidence {
        project: project.clone(),
        worktree: path.to_owned(),
        ..Evidence::default()
    };
    evidence.checks = db
        .prepare_cached(
            "SELECT run_id, round_id, check_name, trigger, commit_id, exit_code, outcome, \
             started_ms, duration_ms, output_path FROM check_runs WHERE worktree = ?1 \
             ORDER BY started_ms, rowid",
        )?
        .query_map([path], |r| {
            Ok(EvidenceCheck {
                run_id: r.get(0)?,
                round_id: r.get(1)?,
                check: r.get(2)?,
                trigger: r.get(3)?,
                commit: r.get(4)?,
                exit_code: r.get(5)?,
                outcome: r.get(6)?,
                started_ms: r.get(7)?,
                duration_ms: r.get(8)?,
                log: r.get(9)?,
                ..EvidenceCheck::default()
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    // A test counts as quarantined in the runs after it was.
    let mut tests = db.prepare_cached(
        "SELECT t.test, t.outcome, EXISTS (SELECT 1 FROM check_flakes f \
         WHERE f.project_id = ?2 AND f.check_name = ?3 AND f.test = t.test AND f.test <> '' \
         AND f.since_ms <= ?4) \
         FROM check_tests t WHERE t.run_id = ?1 ORDER BY t.test",
    )?;
    for run in &mut evidence.checks {
        let rows = tests.query_map(
            params![run.run_id, project.0, run.check, run.started_ms],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )?;
        for row in rows {
            match row? {
                (_, o, _) if o == "pass" => run.passed += 1,
                (_, o, _) if o == "skip" => run.skipped += 1,
                (test, _, true) => run.quarantined.push(test),
                (test, _, false) => run.failing.push(test),
            }
        }
    }
    let signals: Option<(String, i64)> = db
        .query_row(
            "SELECT signals, checked_ms FROM worktree_signals WHERE path = ?1",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((json, at)) = signals {
        evidence.signals = serde_json::from_str(&json).unwrap_or_default();
        evidence.signals_checked_ms = Some(at);
    }
    let diff = db
        .query_row(
            "SELECT branch, base, head, files, at_ms FROM evidence_diffs WHERE path = ?1",
            [path],
            |r| {
                let files: String = r.get(3)?;
                let stats = DiffStats {
                    base: r.get(1)?,
                    head: r.get(2)?,
                    at_ms: r.get(4)?,
                    files: serde_json::from_str(&files).unwrap_or_default(),
                };
                Ok((r.get::<_, Option<String>>(0)?, stats))
            },
        )
        .optional()?;
    if let Some((branch, stats)) = diff {
        evidence.branch = branch;
        evidence.diff = Some(stats);
    }
    evidence.ci = db
        .prepare_cached(&format!(
            "SELECT at_ms, text FROM ci_notices WHERE session IN \
             (SELECT session_id FROM sessions WHERE {IN_WORKTREE}) ORDER BY at_ms"
        ))?
        .query_map([path], |r| {
            Ok(EvidenceCi {
                at_ms: r.get(0)?,
                text: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let (tokens, cost): (Option<i64>, Option<f64>) = db.query_row(
        &format!(
            "SELECT sum(input + cache_read + cache_write + output), sum(cost_usd) \
             FROM chat_usage WHERE session_id IN \
             (SELECT session_id FROM sessions WHERE {IN_WORKTREE})"
        ),
        [path],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    evidence.usage = tokens.map(|t| EvidenceUsage {
        tokens: t as u64,
        cost_usd: cost,
    });
    evidence.artifacts = db
        .prepare_cached(&format!(
            "SELECT kind, path, session_id, at_ms FROM evidence_artifacts WHERE {IN_WORKTREE} \
             ORDER BY at_ms, id"
        ))?
        .query_map([path], |r| {
            Ok(EvidenceArtifact {
                kind: r.get(0)?,
                path: r.get(1)?,
                session: r.get(2)?,
                at_ms: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    evidence.evaluation = crate::evaluator::latest(db, path)?;
    Ok(evidence)
}

/// Keeps the evidence of `worktree` as it stands with the merge that
/// landed it.
pub(crate) fn freeze(
    shared: &Shared,
    worktree: &WorktreeRef,
    merged: &rampant_worktree::land::Merged,
) {
    if !merged.moved {
        return;
    }
    let result = shared.with_db(|db| -> rusqlite::Result<()> {
        let mut evidence = assemble(db, &worktree.project, &worktree.path)?;
        let merged_at = now_ms();
        evidence.branch = Some(merged.branch.clone());
        evidence.landed = Some(EvidenceLanding {
            into: merged.into.clone(),
            head: merged.head.clone(),
            commits: merged.commits.unwrap_or(0),
            merged_at,
        });
        let json = serde_json::to_string(&evidence).unwrap_or_default();
        db.execute(
            "INSERT INTO evidence_snapshots (project_id, worktree, head, merged_at, evidence) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                worktree.project.0,
                worktree.path,
                merged.head,
                merged_at,
                json
            ],
        )?;
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("rampantd: cannot keep the evidence of a merge: {e}");
    }
}

/// The evidence the last merge of the worktree at `path` froze.
fn frozen(db: &Connection, path: &str) -> rusqlite::Result<Option<Evidence>> {
    let json: Option<String> = db
        .query_row(
            "SELECT evidence FROM evidence_snapshots WHERE worktree = ?1 \
             ORDER BY merged_at DESC, id DESC LIMIT 1",
            [path],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
}

/// Answers [`rampant_protocol::FetchReq::Evidence`]: the live record while
/// the worktree is there, else what its last merge froze, else what the
/// tables still have.
pub(crate) fn fetch(shared: &Shared, worktree: &WorktreeRef) -> Result<FetchBody, FetchError> {
    let internal = |e: rusqlite::Error| FetchError::Internal {
        message: e.to_string(),
    };
    let db = shared.db();
    if !Path::new(&worktree.path).exists()
        && let Some(evidence) = frozen(&db, &worktree.path).map_err(internal)?
    {
        return Ok(FetchBody::Evidence {
            evidence: Box::new(evidence),
        });
    }
    let mut evidence = assemble(&db, &worktree.project, &worktree.path).map_err(internal)?;
    drop(db);
    if evidence.branch.is_none()
        && let Ok(Some(catalog)) = crate::worktree::catalog_of(shared, &worktree.project, None)
        && let Some(found) =
            (catalog.worktrees.iter()).find(|w| w.path == Path::new(&worktree.path))
    {
        evidence.branch = found.branch_name().map(str::to_owned);
    }
    Ok(FetchBody::Evidence {
        evidence: Box::new(evidence),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join(crate::db::DB_FILE)).unwrap();
        (dir, db)
    }

    fn run(db: &Connection, id: &str, started: i64, exit: i32, tests: &[(&str, &str)]) {
        db.execute(
            "INSERT INTO check_runs (run_id, round_id, project_id, worktree, trigger, commit_id, \
             tree_id, check_name, exit_code, outcome, started_ms, duration_ms, output_path) \
             VALUES (?1, ?1, 'p', '/w', 'turn-end', 'c1', 't', 'test', ?2, ?3, ?4, 20, ?5)",
            params![
                id,
                exit,
                if exit == 0 { "pass" } else { "fail" },
                started,
                format!("/data/checks/{id}.log")
            ],
        )
        .unwrap();
        for (test, outcome) in tests {
            db.execute(
                "INSERT INTO check_tests (run_id, test, outcome) VALUES (?1, ?2, ?3)",
                params![id, test, outcome],
            )
            .unwrap();
        }
    }

    #[test]
    fn assembles_checks_tests_signals_diff_and_artifacts() {
        let (_dir, db) = db();
        run(
            &db,
            "r1",
            1,
            1,
            &[("a", "fail"), ("b", "pass"), ("q", "fail")],
        );
        run(
            &db,
            "r2",
            2,
            0,
            &[("a", "pass"), ("b", "pass"), ("s", "skip")],
        );
        // Another worktree's run isn't this one's.
        db.execute(
            "INSERT INTO check_runs (run_id, round_id, project_id, worktree, trigger, tree_id, \
             check_name, outcome, started_ms, duration_ms) \
             VALUES ('x', 'x', 'p', '/w2', 'merge', 't', 'test', 'pass', 0, 1)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO check_flakes (project_id, check_name, test, tree_id, since_ms) \
             VALUES ('p', 'test', 'q', 't', 0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO worktree_signals (path, project_id, head, signals, checked_ms) \
             VALUES ('/w', 'p', 'c1', '[{\"kind\":\"test_removed\",\"path\":\"t.rs\"}]', 9)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO evidence_diffs (path, project_id, branch, base, files, at_ms) \
             VALUES ('/w', 'p', 'feat', 'main', '[{\"path\":\"a.rs\",\"added\":3,\"removed\":1}]', 9)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO evidence_artifacts (cwd, kind, path, at_ms) \
             VALUES ('/w/sub', 'browser-screenshot', '/data/evidence/x.png', 5), \
             ('/w2', 'browser-screenshot', '/data/evidence/y.png', 5)",
            [],
        )
        .unwrap();

        let e = assemble(&db, &ProjectId("p".into()), "/w").unwrap();
        assert_eq!(e.checks.len(), 2);
        let (first, second) = (&e.checks[0], &e.checks[1]);
        assert_eq!((first.outcome.as_str(), first.exit_code), ("fail", Some(1)));
        assert_eq!(first.failing, ["a"]);
        assert_eq!(first.quarantined, ["q"]);
        assert_eq!(first.passed, 1);
        assert_eq!(first.log.as_deref(), Some("/data/checks/r1.log"));
        assert_eq!((second.passed, second.skipped), (2, 1));
        assert!(second.failing.is_empty());
        assert_eq!(e.signals.len(), 1);
        assert_eq!(e.signals_checked_ms, Some(9));
        assert_eq!(e.branch.as_deref(), Some("feat"));
        let diff = e.diff.as_ref().unwrap();
        assert_eq!((diff.added(), diff.removed()), (3, 1));
        assert_eq!(e.artifacts.len(), 1);
        assert_eq!(e.artifacts[0].path, "/data/evidence/x.png");
        assert!(e.usage.is_none());
        assert_eq!(e.latest_checks()[0].run_id, "r2");
    }

    #[test]
    fn numstat_reads_text_and_binary_files() {
        let files = parse_numstat(b"3\t1\tsrc/a.rs\0-\t-\timg.png\0");
        assert_eq!(
            files,
            [
                FileStat {
                    path: "src/a.rs".into(),
                    added: 3,
                    removed: 1
                },
                FileStat {
                    path: "img.png".into(),
                    added: 0,
                    removed: 0
                },
            ]
        );
    }
}
