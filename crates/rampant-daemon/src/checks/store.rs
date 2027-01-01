//! The check tables of `0055_checks.sql`: runs, their tests, flakes and
//! quarantine, and each agent's rounds.

use rusqlite::{Connection, OptionalExtension, params};

use super::results::Tests;

/// How a run of a check went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Pass,
    Fail,
    /// Failed, but only by quarantined tests.
    Quarantined,
}

impl Outcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Quarantined => "quarantined",
        }
    }
}

/// A run, as `check_runs` keeps it.
pub(crate) struct Run<'a> {
    pub run_id: &'a str,
    pub round_id: &'a str,
    pub project: &'a str,
    pub worktree: &'a str,
    pub session: Option<&'a str>,
    pub trigger: &'a str,
    pub commit: Option<&'a str>,
    pub tree: &'a str,
    pub check: &'a str,
    pub exit_code: Option<i32>,
    pub outcome: Outcome,
    pub started_ms: i64,
    pub duration_ms: i64,
    pub output_path: Option<&'a str>,
}

pub(crate) fn record(db: &Connection, run: &Run<'_>, tests: &Tests) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO check_runs (run_id, round_id, project_id, worktree, session_id, trigger, \
         commit_id, tree_id, check_name, exit_code, outcome, started_ms, duration_ms, output_path) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            run.run_id,
            run.round_id,
            run.project,
            run.worktree,
            run.session,
            run.trigger,
            run.commit,
            run.tree,
            run.check,
            run.exit_code,
            run.outcome.as_str(),
            run.started_ms,
            run.duration_ms,
            run.output_path,
        ],
    )?;
    let mut insert = db.prepare_cached(
        "INSERT OR REPLACE INTO check_tests (run_id, test, outcome) VALUES (?1, ?2, ?3)",
    )?;
    for (test, outcome) in &tests.0 {
        insert.execute(params![run.run_id, test, outcome.as_str()])?;
    }
    Ok(())
}

pub(crate) fn set_outcome(db: &Connection, run_id: &str, outcome: Outcome) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE check_runs SET outcome = ?2 WHERE run_id = ?1",
        params![run_id, outcome.as_str()],
    )?;
    Ok(())
}

/// Marks what both failed and passed on `tree` for `check`: each such
/// test, and the check itself when neither run had per-test results.
/// Returns the tests newly quarantined.
pub(crate) fn detect_flakes(
    db: &Connection,
    project: &str,
    tree: &str,
    check: &str,
    now: i64,
) -> rusqlite::Result<Vec<String>> {
    let tests: Vec<String> = db
        .prepare_cached(
            "SELECT t.test FROM check_tests t JOIN check_runs r ON r.run_id = t.run_id \
             WHERE r.project_id = ?1 AND r.tree_id = ?2 AND r.check_name = ?3 \
             AND t.outcome IN ('pass', 'fail') \
             GROUP BY t.test HAVING COUNT(DISTINCT t.outcome) = 2 \
             EXCEPT SELECT test FROM check_flakes WHERE project_id = ?1 AND check_name = ?3",
        )?
        .query_map(params![project, tree, check], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut insert = db.prepare_cached(
        "INSERT OR IGNORE INTO check_flakes (project_id, check_name, test, tree_id, since_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for test in &tests {
        insert.execute(params![project, check, test, tree, now])?;
    }
    // Without per-test results, only the check as a whole can be told.
    let bare_flake: bool = db.query_row(
        "SELECT COUNT(DISTINCT CASE WHEN outcome = 'pass' THEN 'pass' ELSE 'fail' END) = 2 \
         FROM check_runs r WHERE project_id = ?1 AND tree_id = ?2 AND check_name = ?3 \
         AND NOT EXISTS (SELECT 1 FROM check_tests t WHERE t.run_id = r.run_id)",
        params![project, tree, check],
        |r| r.get(0),
    )?;
    if bare_flake {
        insert.execute(params![project, check, "", tree, now])?;
    }
    Ok(tests)
}

/// Whether the check `check` as a whole was seen to flake.
pub(crate) fn check_flaky(db: &Connection, project: &str, check: &str) -> rusqlite::Result<bool> {
    db.prepare_cached(
        "SELECT 1 FROM check_flakes WHERE project_id = ?1 AND check_name = ?2 AND test = ''",
    )?
    .exists(params![project, check])
}

pub(crate) fn is_quarantined(
    db: &Connection,
    project: &str,
    check: &str,
    test: &str,
) -> rusqlite::Result<bool> {
    db.prepare_cached(
        "SELECT 1 FROM check_flakes WHERE project_id = ?1 AND check_name = ?2 AND test = ?3 \
         AND test <> ''",
    )?
    .exists(params![project, check, test])
}

/// The project's quarantined tests, the latest first.
pub(crate) fn quarantined(
    db: &Connection,
    project: &str,
) -> rusqlite::Result<Vec<rampant_protocol::QuarantinedTest>> {
    db.prepare_cached(
        "SELECT check_name, test, since_ms FROM check_flakes \
         WHERE project_id = ?1 AND test <> '' ORDER BY since_ms DESC, check_name, test",
    )?
    .query_map([project], |r| {
        Ok(rampant_protocol::QuarantinedTest {
            check: r.get(0)?,
            test: r.get(1)?,
            since_ms: r.get(2)?,
        })
    })?
    .collect()
}

/// Lets a quarantined test fail the checks again: whether it was.
pub(crate) fn release(
    db: &Connection,
    project: &str,
    check: &str,
    test: &str,
) -> rusqlite::Result<bool> {
    Ok(db.execute(
        "DELETE FROM check_flakes WHERE project_id = ?1 AND check_name = ?2 AND test = ?3 \
         AND test <> ''",
        params![project, check, test],
    )? > 0)
}

/// How an agent's rounds stand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rounds {
    pub checked_turn: Option<String>,
    pub failed: u32,
    pub needs_human_ms: Option<i64>,
    pub last_check: Option<String>,
    pub updated_ms: i64,
}

pub(crate) fn rounds(db: &Connection, session: &str) -> rusqlite::Result<Option<Rounds>> {
    db.prepare_cached(
        "SELECT checked_turn, failed, needs_human_ms, last_check, updated_ms \
         FROM check_rounds WHERE session_id = ?1",
    )?
    .query_row([session], |r| {
        Ok(Rounds {
            checked_turn: r.get(0)?,
            failed: r.get(1)?,
            needs_human_ms: r.get(2)?,
            last_check: r.get(3)?,
            updated_ms: r.get(4)?,
        })
    })
    .optional()
}

pub(crate) fn save_rounds(
    db: &Connection,
    session: &str,
    worktree: &str,
    r: &Rounds,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO check_rounds \
         (session_id, worktree, checked_turn, failed, needs_human_ms, last_check, updated_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT (session_id) DO UPDATE SET worktree = ?2, checked_turn = ?3, failed = ?4, \
         needs_human_ms = ?5, last_check = ?6, updated_ms = ?7",
        params![
            session,
            worktree,
            r.checked_turn,
            r.failed,
            r.needs_human_ms,
            r.last_check,
            r.updated_ms,
        ],
    )?;
    Ok(())
}

/// The check that stopped `session`'s rounds, the rounds and since when,
/// while it needs a human.
pub(crate) fn needs_human(
    db: &Connection,
    session: &str,
) -> rusqlite::Result<Option<(String, u32, i64)>> {
    db.prepare_cached(
        "SELECT COALESCE(last_check, ''), failed, needs_human_ms FROM check_rounds \
         WHERE session_id = ?1 AND needs_human_ms IS NOT NULL",
    )?
    .query_row([session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
    .optional()
}

/// Whether the user sent `session` a prompt after `since`.
pub(crate) fn user_prompted_since(
    db: &Connection,
    session: &str,
    since: i64,
) -> rusqlite::Result<bool> {
    db.prepare_cached(
        "SELECT 1 FROM prompts WHERE session_id = ?1 AND source IS NULL AND queued_at > ?2",
    )?
    .exists(params![session, since])
}

#[cfg(test)]
mod tests {
    use super::super::results::TestOutcome;
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../migrations/0055_checks.sql"))
            .unwrap();
        db
    }

    fn run(db: &Connection, id: &str, tree: &str, exit: i32, tests: &[(&str, TestOutcome)]) {
        let tests = Tests(tests.iter().map(|(t, o)| (t.to_string(), *o)).collect());
        record(
            db,
            &Run {
                run_id: id,
                round_id: id,
                project: "p",
                worktree: "/w",
                session: None,
                trigger: "turn-end",
                commit: None,
                tree,
                check: "test",
                exit_code: Some(exit),
                outcome: if exit == 0 {
                    Outcome::Pass
                } else {
                    Outcome::Fail
                },
                started_ms: 0,
                duration_ms: 1,
                output_path: None,
            },
            &tests,
        )
        .unwrap();
    }

    use TestOutcome::{Fail, Pass};

    #[test]
    fn a_test_that_failed_and_passed_on_one_tree_is_quarantined() {
        let db = db();
        run(&db, "1", "t1", 1, &[("a", Fail), ("b", Pass)]);
        assert!(detect_flakes(&db, "p", "t1", "test", 5).unwrap().is_empty());
        run(&db, "2", "t1", 0, &[("a", Pass), ("b", Pass)]);
        assert_eq!(detect_flakes(&db, "p", "t1", "test", 6).unwrap(), ["a"]);
        assert!(is_quarantined(&db, "p", "test", "a").unwrap());
        assert!(!is_quarantined(&db, "p", "test", "b").unwrap());
        // Told once.
        assert!(detect_flakes(&db, "p", "t1", "test", 7).unwrap().is_empty());
        let listed = quarantined(&db, "p").unwrap();
        assert_eq!((listed.len(), listed[0].since_ms), (1, 6));
        assert!(release(&db, "p", "test", "a").unwrap());
        assert!(!is_quarantined(&db, "p", "test", "a").unwrap());
    }

    #[test]
    fn a_failure_on_another_tree_is_no_flake() {
        let db = db();
        run(&db, "1", "t1", 1, &[("a", Fail)]);
        run(&db, "2", "t2", 0, &[("a", Pass)]);
        assert!(detect_flakes(&db, "p", "t2", "test", 5).unwrap().is_empty());
        assert!(!check_flaky(&db, "p", "test").unwrap());
    }

    #[test]
    fn a_check_without_tests_flakes_as_a_whole_but_quarantines_nothing() {
        let db = db();
        run(&db, "1", "t1", 1, &[]);
        run(&db, "2", "t1", 0, &[]);
        assert!(detect_flakes(&db, "p", "t1", "test", 5).unwrap().is_empty());
        assert!(check_flaky(&db, "p", "test").unwrap());
        assert!(quarantined(&db, "p").unwrap().is_empty());
        assert!(!is_quarantined(&db, "p", "test", "").unwrap());
    }
}
