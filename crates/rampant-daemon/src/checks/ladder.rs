//! One round of a project's check ladder in a checkout: each check in turn,
//! cheapest first, up to the first that fails, every run recorded.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rampant_catalog::Tools;
use rampant_config::worktree::Check;
use rampant_worktree::{FailKind, StepCtx, StepError};

use super::results::Tests;
use super::store::{self, Outcome};
use crate::Shared;

/// The most of a failed check's output told: its last lines.
const TAIL_LINES: usize = 80;
const TAIL_BYTES: usize = 8 * 1024;

/// Where and what a round runs.
pub(crate) struct Round<'a> {
    pub project: &'a str,
    /// The checkout's root.
    pub worktree: &'a Path,
    /// Where the checks run: the directory of its `.rampant.yaml`.
    pub dir: &'a Path,
    pub shell: &'a [String],
    pub session: Option<&'a str>,
    /// `turn-end` or `merge`.
    pub trigger: &'a str,
    pub checks: Vec<&'a Check>,
}

/// The check a round stopped at.
#[derive(Debug)]
pub(crate) struct Failure {
    pub check: String,
    pub run: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub tests: Vec<String>,
    /// Its output's last lines.
    pub tail: String,
    /// It was seen to pass on the same code before.
    pub flaky: bool,
}

/// How a round went.
#[derive(Debug, Default)]
pub(crate) struct Ran {
    pub failure: Option<Failure>,
    /// Failures of quarantined tests it let through, as `check: test`.
    pub quarantined: Vec<String>,
    /// Tests newly found flaky and quarantined, as `check: test`.
    pub flaky: Vec<String>,
}

/// Runs `round`. Fails only when `ctx.stop` stopped a check, which is
/// recorded as failed all the same.
pub(crate) fn run(
    shared: &Shared,
    round: &Round<'_>,
    ctx: &mut StepCtx<'_>,
) -> Result<Ran, StepError> {
    let round_id = ulid::Ulid::generate().to_string();
    let (commit, tree) = tree(ctx.tools, round.worktree);
    let tree = tree.unwrap_or_else(|| format!("unknown:{round_id}"));
    let logs = shared.paths.state_dir().join("checks");
    let _ = std::fs::create_dir_all(&logs);
    let worktree = round.worktree.to_string_lossy();
    let vars = [
        ("RAMPANT_WORKTREE", round.worktree.as_os_str().to_owned()),
        ("RAMPANT_CHECK_TRIGGER", OsString::from(round.trigger)),
    ];
    let mut ran = Ran::default();
    for check in &round.checks {
        ctx.check_stop()?;
        let run_id = ulid::Ulid::generate().to_string();
        let started_ms = crate::now_ms();
        let clock = Instant::now();
        let mut lines = Vec::new();
        (ctx.on_line)(&format!("check {}: {}", check.name, check.run));
        let result = {
            let on_line = &mut *ctx.on_line;
            let mut inner = StepCtx {
                tools: ctx.tools,
                timeout: check.timeout.unwrap_or(ctx.timeout),
                stop: ctx.stop,
                on_line: &mut |line: &str| {
                    lines.push(line.to_owned());
                    on_line(line)
                },
                on_progress: &mut |_| {},
                on_spawn: &mut |_| {},
            };
            rampant_worktree::hooks::run(round.shell, &check.run, round.dir, &vars, &mut inner)
        };
        let duration_ms = clock.elapsed().as_millis() as i64;
        let output = lines.join("\n");
        let path = logs.join(format!("{run_id}.log"));
        let output_path = std::fs::write(&path, &output).ok().map(|()| path);
        let mut tests = Tests::default();
        tests.read_output(&output);
        if let Some(junit) = &check.junit {
            read_junit(&mut tests, &round.dir.join(junit), started_ms);
        }
        let (exit_code, timed_out, stopped) = match &result {
            Ok(()) => (Some(0), false, false),
            Err(e) => (
                e.exit_code,
                e.kind == FailKind::TimedOut,
                e.kind == FailKind::Stopped,
            ),
        };
        let passed = result.is_ok();
        let db = shared.db();
        let output_path = output_path.as_deref().map(Path::to_string_lossy);
        let record = store::Run {
            run_id: &run_id,
            round_id: &round_id,
            project: round.project,
            worktree: &worktree,
            session: round.session,
            trigger: round.trigger,
            commit: commit.as_deref(),
            tree: &tree,
            check: &check.name,
            exit_code,
            outcome: if passed { Outcome::Pass } else { Outcome::Fail },
            started_ms,
            duration_ms,
            output_path: output_path.as_deref(),
        };
        let sql = |e: rusqlite::Error| StepError::failed(format!("cannot record check: {e}"));
        store::record(&db, &record, &tests).map_err(sql)?;
        let newly = store::detect_flakes(&db, round.project, &tree, &check.name, crate::now_ms())
            .map_err(sql)?;
        ran.flaky
            .extend(newly.iter().map(|t| format!("{}: {t}", check.name)));
        if stopped {
            return Err(result.unwrap_err());
        }
        if passed {
            continue;
        }
        let failed = tests.failed();
        let mut held = Vec::new();
        let mut open = Vec::new();
        for test in failed {
            match store::is_quarantined(&db, round.project, &check.name, &test).map_err(sql)? {
                true => held.push(test),
                false => open.push(test),
            }
        }
        // Only quarantined tests failed it: reported, not held against it.
        if open.is_empty() && !held.is_empty() && !timed_out {
            store::set_outcome(&db, &run_id, Outcome::Quarantined).map_err(sql)?;
            ran.quarantined
                .extend(held.iter().map(|t| format!("{}: {t}", check.name)));
            continue;
        }
        ran.quarantined
            .extend(held.iter().map(|t| format!("{}: {t}", check.name)));
        let flaky = store::check_flaky(&db, round.project, &check.name).map_err(sql)?;
        ran.failure = Some(Failure {
            check: check.name.clone(),
            run: check.run.clone(),
            exit_code,
            timed_out,
            tests: open,
            tail: tail(&lines),
            flaky,
        });
        break;
    }
    Ok(ran)
}

/// A JUnit report written since the check started.
fn read_junit(tests: &mut Tests, path: &PathBuf, since_ms: i64) {
    let fresh = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|t| t.as_millis() as i64 + 1000 >= since_ms);
    if fresh && let Ok(xml) = std::fs::read_to_string(path) {
        tests.read_junit(&xml);
    }
}

/// The last lines of `lines`, at most [`TAIL_LINES`] and about
/// [`TAIL_BYTES`].
pub(crate) fn tail(lines: &[String]) -> String {
    let mut kept = Vec::new();
    let mut bytes = 0;
    for line in lines.iter().rev().take(TAIL_LINES) {
        bytes += line.len() + 1;
        if bytes > TAIL_BYTES && !kept.is_empty() {
            break;
        }
        kept.push(line.as_str());
    }
    let cut = kept.len() < lines.len();
    kept.reverse();
    let mut out = kept.join("\n");
    if out.len() > TAIL_BYTES {
        let mut at = out.len() - TAIL_BYTES;
        while !out.is_char_boundary(at) {
            at += 1;
        }
        out = out.split_off(at);
    }
    match cut {
        true => format!("[… {} earlier lines]\n{out}", lines.len() - kept.len()),
        false => out,
    }
}

/// HEAD, and the tree of the checkout's files as they are, what isn't
/// committed included, written through a private copy of the index.
pub(crate) fn tree(tools: &Tools, dir: &Path) -> (Option<String>, Option<String>) {
    let git = |args: &[&str], index: Option<&Path>| -> Option<String> {
        let mut cmd = tools.command(&tools.git);
        cmd.current_dir(dir).args(args);
        if let Some(index) = index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        let out = rampant_core::spawn::output(&mut cmd).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let head = git(&["rev-parse", "-q", "--verify", "HEAD"], None);
    let tree = (|| {
        let index = git(
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            None,
        )?;
        let tmp = tempfile::Builder::new()
            .prefix("rampant-check-index")
            .tempfile()
            .ok()?;
        if std::fs::copy(&index, tmp.path()).is_err() {
            let _ = std::fs::remove_file(tmp.path());
        }
        git(&["add", "-A"], Some(tmp.path()))?;
        git(&["write-tree"], Some(tmp.path()))
    })();
    (head, tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_keeps_the_last_lines() {
        let lines: Vec<String> = (0..200).map(|n| format!("line {n}")).collect();
        let t = tail(&lines);
        assert!(t.starts_with("[… 120 earlier lines]\nline 120\n"), "{t}");
        assert!(t.ends_with("line 199"));
        let short = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(tail(&short), "a\nb");
        let long = vec!["é".repeat(10_000)];
        assert!(tail(&long).len() <= TAIL_BYTES + 2);
    }
}
