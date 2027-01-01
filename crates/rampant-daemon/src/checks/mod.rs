//! The check ladder: a project's `checks` (`.rampant.yaml`), run by
//! rampantd in an agent's checkout, not by the agent.
//!
//! Once an agent's turn completes, a pass ([`spawn`]) runs the ladder's
//! `turn-end` checks in its checkout, cheapest (first) first, stopping at
//! the first that fails, and tells the agent of that failure with a prompt
//! of rampant's own ([`RampantSource::Checks`]) carrying the end of its
//! output. The turn that prompt starts ends in another round. Rounds that
//! fail in a row count up to `checks.max_rounds` (else
//! `agents.max_check_rounds`): the round that reaches it isn't told to the
//! agent, and the session needs a human
//! ([`AttentionReason::ChecksNeedYou`](rampant_protocol::AttentionReason::ChecksNeedYou))
//! until the user retries, dismisses, or prompts it. A round that passes,
//! or a prompt of the user's, counts from zero again.
//!
//! The `merge` checks run in the merge gate ([`merge_gate`]), after the
//! `pre_merge` hooks, and a failure refuses the merge.
//!
//! Every run is recorded ([`store`]), with the tree it ran on and the tests
//! its output or JUnit report gave. A test that both failed and passed on
//! one tree is flaky and quarantined: a check only such tests fail is
//! reported as such, and neither fails a round nor refuses a merge. A check
//! without per-test results is only marked flaky as a whole.

mod ladder;
pub(crate) use ladder::tree;
pub(crate) mod results;
pub(crate) mod store;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::Duration;

use rampant_catalog::{Catalog, Tools};
use rampant_config::worktree::Check;
use rampant_model::{
    ActionId, LiveState, PromptSource, RampantSource, SessionId, TurnOutcome, TurnState,
};
use rampant_protocol::{Action, Created, ProjectId, Rejection, SendMode};
use rampant_worktree::{StepCtx, StepError};

use crate::Shared;

/// How often a pass looks for turns that ended.
const EVERY: Duration = Duration::from_secs(2);

/// The sessions whose checks run now.
fn running() -> &'static Mutex<HashSet<String>> {
    static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// Passes every [`EVERY`] while rampantd runs.
pub(crate) fn spawn(shared: Weak<Shared>) {
    let every = crate::test_time::or_env("RAMPANT_TEST_CHECKS_TICK_MS", EVERY);
    let _ = thread::Builder::new()
        .name("rampantd-checks".into())
        .spawn(move || {
            loop {
                thread::sleep(every);
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                if !shared.state().global_blockers().is_empty() {
                    continue;
                }
                if let Err(e) = pass(&shared) {
                    eprintln!("rampantd: cannot look for turns to check: {e}");
                }
            }
        });
}

/// The turn end of `live` to check, as `run:n`: a completed turn with no
/// other started and nothing open.
fn ended_turn(live: &LiveState) -> Option<String> {
    let end = live.last_turn_end.as_ref()?;
    (end.outcome == TurnOutcome::Completed {}
        && matches!(live.turn, TurnState::Idle {})
        && live.last_turn == Some(end.turn)
        && live.open_requests.is_empty())
    .then(|| format!("{}:{}", end.turn.run, end.turn.n))
}

fn pass(shared: &Arc<Shared>) -> Result<(), String> {
    let sql = |e: rusqlite::Error| e.to_string();
    let candidates = crate::idle_stop::candidates(&shared.db()).map_err(sql)?;
    for (session, _) in candidates {
        if running()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&session)
        {
            continue;
        }
        let Ok(live) = shared.engine().live(&session) else {
            continue;
        };
        let Some(turn) = ended_turn(&live) else {
            continue;
        };
        let rounds = store::rounds(&shared.db(), &session).map_err(sql)?;
        if rounds.as_ref().and_then(|r| r.checked_turn.as_ref()) == Some(&turn) {
            continue;
        }
        running()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session.clone());
        let shared = shared.clone();
        let _ = thread::Builder::new()
            .name("rampantd-check-round".into())
            .spawn(move || {
                if let Err(e) = turn_end(&shared, &session, &turn) {
                    eprintln!("rampantd: session {session}: checks: {e}");
                }
                running()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&session);
            });
    }
    Ok(())
}

/// What a checkout's project asks of it.
struct Found {
    project: String,
    worktree: PathBuf,
    dir: PathBuf,
    shell: Vec<String>,
    ladder: Vec<Check>,
    max_rounds: u32,
    tools: Tools,
    review: rampant_config::worktree::Review,
}

fn project_tools(shared: &Shared, project: &ProjectId) -> Result<Tools, String> {
    let p = crate::profile::of_project(shared, project)?;
    let tools = match p.is_configured() {
        true => crate::worktree::profile_tools(&p)?,
        false => Tools::inherit(),
    };
    Ok(Tools {
        worktree: shared.settings.config().worktree.defaults.clone(),
        ..tools
    })
}

fn max_rounds(shared: &Shared, own: Option<u8>) -> u32 {
    u32::from(own.unwrap_or(shared.settings.config().agents.max_check_rounds)).max(1)
}

/// The project and checks of the checkout `cwd` is in.
fn find(shared: &Shared, cwd: &Path) -> Result<Option<Found>, String> {
    let catalog = Catalog::load(&Tools::inherit(), cwd).map_err(|e| e.to_string())?;
    let Some(checkout) = catalog.checkout_at(cwd) else {
        return Ok(None);
    };
    let worktree = checkout.path.clone();
    let project: Option<String> = shared
        .db()
        .query_row(
            "SELECT project_id FROM projects WHERE common_git_dir = ?1",
            [catalog.project.git_dir.to_string_lossy()],
            |r| r.get(0),
        )
        .ok();
    let Some(project) = project else {
        return Ok(None);
    };
    let selected = rampant_worktree::config::current(
        cwd,
        &worktree,
        &catalog.project.root,
        &shared.settings.config().worktree.defaults,
    )?;
    let checks = selected.project.checks.clone();
    let review = selected.project.review.clone();
    let max_rounds = max_rounds(shared, checks.max_rounds);
    let config = selected.config();
    let dir = match config.rel_dir.as_os_str().is_empty() {
        true => worktree.clone(),
        false => worktree.join(&config.rel_dir),
    };
    Ok(Some(Found {
        tools: project_tools(shared, &ProjectId(project.clone()))?,
        project,
        worktree,
        dir,
        shell: config.hook_shell,
        ladder: checks.ladder,
        max_rounds,
        review,
    }))
}

/// Checks the turn `turn` of `session` ended.
fn turn_end(shared: &Arc<Shared>, session: &str, turn: &str) -> Result<(), String> {
    let sql = |e: rusqlite::Error| e.to_string();
    let cwd: String = shared
        .db()
        .query_row(
            "SELECT cwd FROM sessions WHERE session_id = ?1",
            [session],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let now = crate::now_ms();
    let mut rounds = store::rounds(&shared.db(), session)
        .map_err(sql)?
        .unwrap_or_default();
    let mark = |rounds: &store::Rounds, worktree: &str| {
        store::save_rounds(&shared.db(), session, worktree, rounds).map_err(sql)
    };
    // The user spoke since: the count starts again.
    if rounds.updated_ms > 0
        && store::user_prompted_since(&shared.db(), session, rounds.updated_ms).map_err(sql)?
    {
        let was_stuck = rounds.needs_human_ms.is_some();
        rounds.failed = 0;
        rounds.needs_human_ms = None;
        if was_stuck {
            shared.engine().control_changed(session);
        }
    }
    let found = match find(shared, Path::new(&cwd)) {
        Ok(found) => found,
        Err(e) => {
            rounds.checked_turn = Some(turn.to_owned());
            rounds.updated_ms = now;
            mark(&rounds, &cwd)?;
            return Err(e);
        }
    };
    let worktree =
        (found.as_ref()).map_or(cwd.clone(), |f| f.worktree.to_string_lossy().into_owned());
    rounds.checked_turn = Some(turn.to_owned());
    // An evaluator's turn is judged, not checked.
    if crate::evaluator::is_evaluator(&shared.db(), session).map_err(sql)? {
        rounds.updated_ms = now;
        mark(&rounds, &worktree)?;
        crate::evaluator::turn_ended(shared, session, found.as_ref().map(|f| &f.review));
        return Ok(());
    }
    // Passed, or none to run: an evaluator may judge the change.
    let evaluate = |found: &Found| {
        crate::evaluator::after_turn(
            shared,
            session,
            &found.project,
            &found.worktree,
            &found.review,
        )
    };
    let Some(found) = found.and_then(|f| match f.ladder.iter().any(|c| c.on.turn_end()) {
        true => Some(f),
        false => {
            evaluate(&f);
            None
        }
    }) else {
        rounds.updated_ms = now;
        return mark(&rounds, &worktree);
    };
    // Stuck: the agent hears no more until the user says.
    if rounds.needs_human_ms.is_some() {
        rounds.updated_ms = now;
        return mark(&rounds, &worktree);
    }
    let round = ladder::Round {
        project: &found.project,
        worktree: &found.worktree,
        dir: &found.dir,
        shell: &found.shell,
        session: Some(session),
        trigger: "turn-end",
        checks: found.ladder.iter().filter(|c| c.on.turn_end()).collect(),
    };
    let never = AtomicBool::new(false);
    let mut ctx = StepCtx {
        tools: &found.tools,
        timeout: shared.settings.config().worktree.hook_timeout,
        stop: &never,
        on_line: &mut |_| {},
        on_progress: &mut |_| {},
        on_spawn: &mut |_| {},
    };
    let ran = ladder::run(shared, &round, &mut ctx).map_err(|e| e.message)?;
    let now = crate::now_ms();
    rounds.updated_ms = now;
    // Another turn started meanwhile: its own end is checked.
    let live = shared.engine().live(session)?;
    if ended_turn(&live).as_deref() != Some(turn) {
        return mark(&rounds, &worktree);
    }
    let Some(failure) = ran.failure else {
        rounds.failed = 0;
        rounds.last_check = None;
        mark(&rounds, &worktree)?;
        evaluate(&found);
        return Ok(());
    };
    rounds.failed += 1;
    rounds.last_check = Some(failure.check.clone());
    if rounds.failed >= found.max_rounds {
        rounds.needs_human_ms = Some(now);
        mark(&rounds, &worktree)?;
        eprintln!(
            "rampantd: session {session}: checks failed {} rounds in a row, it needs a human",
            rounds.failed
        );
        shared.engine().control_changed(session);
        return Ok(());
    }
    let text = feedback(
        &failure,
        &ran.quarantined,
        &ran.flaky,
        rounds.failed,
        found.max_rounds,
    );
    let id: SessionId = session.parse().map_err(|_| "bad session id".to_owned())?;
    let delivered = {
        let mut db = shared.db();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sql)?;
        let source = PromptSource::Rampant {
            reason: RampantSource::Checks {},
        };
        let queued = crate::command::queue_system_prompt(
            &tx,
            &shared.settings.config(),
            &shared.paths,
            &live,
            now,
            crate::command::SystemPrompt {
                session: id,
                action_id: ActionId(ulid::Ulid::generate()),
                text: &text,
                source: &source,
                mode: SendMode::Queue,
            },
        )
        .map_err(sql)?;
        store::save_rounds(&tx, session, &worktree, &rounds).map_err(sql)?;
        tx.commit().map_err(sql)?;
        queued.is_ok()
    };
    if delivered {
        shared.engine().control_changed(session);
        shared.poke(session);
    }
    Ok(())
}

/// What the agent is told of a failed round.
fn feedback(
    f: &ladder::Failure,
    quarantined: &[String],
    flaky: &[String],
    round: u32,
    max: u32,
) -> String {
    let how = match (f.timed_out, f.exit_code) {
        (true, _) => "timed out".to_owned(),
        (false, Some(code)) => format!("failed with exit code {code}"),
        (false, None) => "failed".to_owned(),
    };
    let mut text = format!(
        "Check `{}` of this project failed after your turn: `{}` {how}. \
         Round {round} of {max} before a human takes over.\n",
        f.check, f.run
    );
    if !f.tests.is_empty() {
        text.push_str(&format!("Failing tests: {}\n", f.tests.join(", ")));
    }
    if f.flaky {
        text.push_str(
            "This check has been seen to pass on the same code before; it may be flaky.\n",
        );
    }
    if !quarantined.is_empty() {
        text.push_str(&format!(
            "Quarantined as flaky, ignore these failures: {}\n",
            quarantined.join(", ")
        ));
    }
    if !flaky.is_empty() {
        text.push_str(&format!(
            "Newly quarantined as flaky: {}\n",
            flaky.join(", ")
        ));
    }
    text.push_str(&format!(
        "\nIts output ends:\n```\n{}\n```\n\nFix the cause and end your turn; rampant runs the checks again.",
        f.tail
    ));
    text
}

/// The merge gate's checks: the `merge` checks of the project of the
/// checkout at `dir`, a failure refusing the merge.
pub(crate) fn merge_gate(
    shared: &Shared,
    project: &ProjectId,
    dir: &Path,
    ctx: &mut StepCtx<'_>,
) -> Result<(), StepError> {
    let scope = rampant_worktree::config::scope(dir).map_err(StepError::failed)?;
    let selected =
        rampant_worktree::config::scoped(dir, &scope.unwrap_or_default(), &ctx.tools.worktree)
            .map_err(StepError::failed)?;
    let checks = selected.project.checks.clone();
    if !checks.ladder.iter().any(|c| c.on.merge()) {
        return Ok(());
    }
    let config = selected.config();
    let cwd = match config.rel_dir.as_os_str().is_empty() {
        true => dir.to_owned(),
        false => dir.join(&config.rel_dir),
    };
    let round = ladder::Round {
        project: &project.0,
        worktree: dir,
        dir: &cwd,
        shell: &config.hook_shell,
        session: None,
        trigger: "merge",
        checks: checks.ladder.iter().filter(|c| c.on.merge()).collect(),
    };
    let ran = ladder::run(shared, &round, ctx)?;
    for test in &ran.quarantined {
        (ctx.on_line)(&format!(
            "quarantined as flaky, not held against the merge: {test}"
        ));
    }
    match ran.failure {
        None => Ok(()),
        Some(f) => Err(StepError {
            kind: rampant_worktree::FailKind::Failed,
            message: match f.tests.is_empty() {
                true => format!("check {} failed", f.check),
                false => format!("check {} failed: {}", f.check, f.tests.join(", ")),
            },
            exit_code: f.exit_code,
        }),
    }
}

/// [`Action::RetryChecks`], [`Action::DismissChecks`] and
/// [`Action::ReleaseQuarantine`].
pub(crate) fn act(
    shared: &Arc<Shared>,
    _: ActionId,
    action: &Action,
) -> Result<Option<Created>, Rejection> {
    let internal = |e: rusqlite::Error| Rejection::Internal {
        message: e.to_string(),
    };
    match action {
        Action::ReleaseQuarantine {
            project,
            check,
            test,
        } => match store::release(&shared.db(), &project.0, check, test).map_err(internal)? {
            true => Ok(None),
            false => Err(Rejection::NotFound {}),
        },
        Action::RetryChecks { session, .. } | Action::DismissChecks { session } => {
            let id = session.to_string();
            let Some(mut rounds) = store::rounds(&shared.db(), &id).map_err(internal)? else {
                return Err(Rejection::NotFound {});
            };
            let worktree: String = shared
                .db()
                .query_row(
                    "SELECT worktree FROM check_rounds WHERE session_id = ?1",
                    [&id],
                    |r| r.get(0),
                )
                .map_err(internal)?;
            rounds.failed = 0;
            rounds.needs_human_ms = None;
            rounds.updated_ms = crate::now_ms();
            let note = match action {
                Action::RetryChecks { note, .. } => {
                    // Without a note, the turn that ended is checked again.
                    if note.is_none() {
                        rounds.checked_turn = None;
                    }
                    note.as_deref().filter(|n| !n.trim().is_empty())
                }
                _ => None,
            };
            // The actor answers before the database is held.
            let live = match note {
                Some(_) => Some(
                    (shared.engine().live(&id))
                        .map_err(|message| Rejection::Internal { message })?,
                ),
                None => None,
            };
            {
                let mut db = shared.db();
                let tx = db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .map_err(internal)?;
                store::save_rounds(&tx, &id, &worktree, &rounds).map_err(internal)?;
                if let (Some(note), Some(live)) = (note, &live) {
                    let source = PromptSource::Rampant {
                        reason: RampantSource::Checks {},
                    };
                    crate::command::queue_system_prompt(
                        &tx,
                        &shared.settings.config(),
                        &shared.paths,
                        live,
                        crate::now_ms(),
                        crate::command::SystemPrompt {
                            session: *session,
                            action_id: ActionId(ulid::Ulid::generate()),
                            text: note,
                            source: &source,
                            mode: SendMode::Queue,
                        },
                    )
                    .map_err(internal)??;
                }
                tx.commit().map_err(internal)?;
            }
            if live.is_some() {
                shared.poke(&id);
            }
            shared.engine().control_changed(&id);
            Ok(None)
        }
        _ => unreachable!("only check actions come here"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_tells_the_check_tests_and_round() {
        let f = ladder::Failure {
            check: "test".into(),
            run: "cargo test".into(),
            exit_code: Some(101),
            timed_out: false,
            tests: vec!["a::b".into()],
            tail: "boom".into(),
            flaky: false,
        };
        let text = feedback(&f, &["test: c".into()], &[], 1, 3);
        assert!(text.contains("Check `test`"), "{text}");
        assert!(text.contains("exit code 101"));
        assert!(text.contains("Round 1 of 3"));
        assert!(text.contains("Failing tests: a::b"));
        assert!(text.contains("ignore these failures: test: c"));
        assert!(text.contains("```\nboom\n```"));
    }
}
