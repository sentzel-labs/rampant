//! The ledger's dispatcher: a pass every [`EVERY`], or at once when
//! [`nudge`]d, that settles running tasks from what rampantd recorded of
//! their worktrees, then starts ready tasks in projects that allow more.

use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::Duration;

use rampant_model::{ActionId, Harness, PromptSource, RampantSource, SessionId};
use rampant_protocol::{ActResult, Action, Created, SendMode, Task, TaskState};
use rusqlite::{Connection, OptionalExtension, params};

use super::store;
use crate::{Shared, now_ms};

/// How often a pass runs without a nudge.
const EVERY: Duration = Duration::from_secs(5);

fn nudges() -> &'static Mutex<Option<mpsc::Sender<()>>> {
    static TX: OnceLock<Mutex<Option<mpsc::Sender<()>>>> = OnceLock::new();
    TX.get_or_init(Default::default)
}

/// Has the dispatcher pass now.
pub(crate) fn nudge() {
    if let Some(tx) = nudges().lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(());
    }
}

/// Runs the dispatcher while rampantd does.
pub(crate) fn spawn(shared: Weak<Shared>) {
    let every = crate::test_time::or_env("RAMPANT_TEST_LEDGER_TICK_MS", EVERY);
    let (tx, rx) = mpsc::channel();
    *nudges().lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let _ = thread::Builder::new()
        .name("rampantd-ledger".into())
        .spawn(move || {
            // Tasks left starting by the rampantd before.
            if let Some(shared) = shared.upgrade()
                && let Err(e) = orphans(&shared)
            {
                eprintln!("rampantd: ledger: {e}");
            }
            loop {
                match rx.recv_timeout(every) {
                    Ok(()) => while rx.try_recv().is_ok() {},
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                if !shared.state().global_blockers().is_empty() {
                    continue;
                }
                if let Err(e) = pass(&shared) {
                    eprintln!("rampantd: ledger: {e}");
                }
            }
        });
}

/// Running tasks with no worktree yet, from before this rampantd: their
/// worktree may or may not have been made, so none is made again.
fn orphans(shared: &Shared) -> Result<(), String> {
    let now = now_ms();
    shared
        .with_db(|db| -> rusqlite::Result<()> {
            for t in store::in_state(db, TaskState::Running)? {
                if t.worktree.is_none() {
                    store::set(
                        db,
                        t.id,
                        TaskState::NeedsHuman,
                        &[TaskState::Running],
                        Some("rampantd stopped while its worktree was being made"),
                        now,
                    )?;
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())
}

pub(super) fn pass(shared: &Arc<Shared>) -> Result<(), String> {
    let sql = |e: rusqlite::Error| e.to_string();
    shared.with_db(settle).map_err(sql)?;
    let ready = shared
        .with_db(|db| store::in_state(db, TaskState::Ready))
        .map_err(sql)?;
    let mut seen = HashSet::new();
    for project in ready.iter().map(|t| &t.project) {
        if !seen.insert(&project.0) {
            continue;
        }
        let Some((root, harness)) = shared
            .with_db(|db| project_row(db, &project.0))
            .map_err(sql)?
        else {
            continue;
        };
        let max = max_running(shared, Path::new(&root));
        let running = shared
            .with_db(|db| store::running_in(db, &project.0))
            .map_err(sql)?;
        let free = max.saturating_sub(running) as usize;
        for task in (ready.iter().filter(|t| t.project == *project)).take(free) {
            start(shared, task, harness);
        }
    }
    Ok(())
}

/// Settles running tasks: done once their worktree landed, needing a human
/// once their checks reached the cap, since their worker last started.
pub(super) fn settle(db: &Connection) -> rusqlite::Result<()> {
    let now = now_ms();
    let mut finished = false;
    for t in store::in_state(db, TaskState::Running)? {
        let (Some(worktree), Some(since)) = (&t.worktree, t.started_ms) else {
            continue;
        };
        let landed: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM landings WHERE worktree = ?1 AND merged_at >= ?2)",
            params![worktree, since],
            |r| r.get(0),
        )?;
        if landed {
            finished |= store::set(db, t.id, TaskState::Done, &[TaskState::Running], None, now)?;
            continue;
        }
        let stuck: Option<(Option<String>, u32)> = db
            .query_row(
                "SELECT last_check, failed FROM check_rounds WHERE worktree = ?1 \
                 AND needs_human_ms >= ?2 ORDER BY needs_human_ms DESC LIMIT 1",
                params![worktree, since],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((check, rounds)) = stuck {
            let why = format!(
                "checks failed {rounds} rounds in a row, last {}",
                check.as_deref().unwrap_or("?")
            );
            store::set(
                db,
                t.id,
                TaskState::NeedsHuman,
                &[TaskState::Running],
                Some(&why),
                now,
            )?;
        }
    }
    if finished {
        store::unblock(db, now)?;
    }
    Ok(())
}

/// The project's main checkout and the harness it was last prompted with.
fn project_row(db: &Connection, project: &str) -> rusqlite::Result<Option<(String, Harness)>> {
    db.query_row(
        "SELECT root, last_harness FROM projects WHERE project_id = ?1",
        [project],
        |r| {
            let harness: Option<String> = r.get(1)?;
            Ok((
                r.get(0)?,
                harness
                    .and_then(|h| h.parse().ok())
                    .unwrap_or(Harness::Claude),
            ))
        },
    )
    .optional()
}

/// `ledger.max_running` of the project's main checkout, 0 when it can't be
/// read.
fn max_running(shared: &Shared, root: &Path) -> u32 {
    let defaults = shared.settings.config().worktree.defaults.clone();
    match rampant_worktree::config::current(root, root, root, &defaults) {
        Ok(selected) => selected.project.ledger_max_running,
        Err(e) => {
            eprintln!("rampantd: ledger: {}: {e}", root.display());
            0
        }
    }
}

/// The name of `task`'s worktree and branch.
fn name(task: &Task) -> String {
    let mut slug = String::new();
    for c in task.title.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    match slug.is_empty() {
        true => format!("task-{}", task.id),
        false => format!("task-{}-{slug}", task.id),
    }
}

/// Starts a worker on ready `task`: back in its worktree if a retry left
/// it one, else in a new one.
fn start(shared: &Arc<Shared>, task: &Task, harness: Harness) {
    let now = now_ms();
    match shared.with_db(|db| store::claim(db, task.id, now)) {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => return eprintln!("rampantd: ledger: task {}: {e}", task.id),
    }
    if let (Some(worktree), Some(session)) = (&task.worktree, task.session)
        && Path::new(worktree).is_dir()
    {
        if let Err(why) = send_back(shared, task, session) {
            needs_human(shared, task.id, &format!("cannot send it back: {why}"));
        }
        return;
    }
    let action = Action::CreateWorktree {
        project: task.project.clone(),
        start: None,
        name: name(task),
        base: None,
        pr: None,
        prompt: Some(super::prompt(task)),
        attachments: Vec::new(),
        agent: true,
        harness,
        from: None,
        model: None,
        effort: None,
        mode: None,
        issue: None,
        issue_title: None,
        last_picked: false,
    };
    let (worker, id) = (shared.clone(), task.id);
    let spawned = thread::Builder::new()
        .name("rampantd-ledger-start".into())
        .spawn(move || {
            let done =
                crate::worktree::act_internal(&worker, ActionId(ulid::Ulid::generate()), &action)
                    .recv();
            match done {
                Ok(ActResult::Done {
                    created: Some(Created::Worktree { path, session, .. }),
                    ..
                }) => {
                    let saved =
                        worker.with_db(|db| store::started(db, id, &path, session, now_ms()));
                    if let Err(e) = saved {
                        eprintln!("rampantd: ledger: task {id}: {e}");
                    }
                    eprintln!("rampantd: ledger: task {id} started in {path}");
                }
                Ok(ActResult::Rejected { reason }) => needs_human(
                    &worker,
                    id,
                    &format!("its worktree couldn't be made: {}", rejection_text(&reason)),
                ),
                Ok(other) => needs_human(&worker, id, &format!("unexpected result {other:?}")),
                Err(_) => needs_human(&worker, id, "its worktree operation ended unanswered"),
            }
        });
    if let Err(e) = spawned {
        needs_human(shared, task.id, &format!("cannot start: {e}"));
    }
}

fn rejection_text(reason: &rampant_protocol::Rejection) -> String {
    format!("{reason:?}")
}

fn needs_human(shared: &Shared, id: u64, why: &str) {
    eprintln!("rampantd: ledger: task {id} needs a human: {why}");
    let set = shared.with_db(|db| {
        store::set(
            db,
            id,
            TaskState::NeedsHuman,
            &[TaskState::Running],
            Some(why),
            now_ms(),
        )
    });
    if let Err(e) = set {
        eprintln!("rampantd: ledger: task {id}: {e}");
    }
}

/// Tells `task`'s worker, in the worktree it had, to try again.
fn send_back(shared: &Shared, task: &Task, session: SessionId) -> Result<(), String> {
    let sql = |e: rusqlite::Error| e.to_string();
    let id = session.to_string();
    let live = shared.engine().live(&id)?;
    let mut db = shared.db();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    let note = store::take_retry_note(&tx, task.id).map_err(sql)?;
    let text = super::retry_prompt(task, note.as_deref());
    let source = PromptSource::Rampant {
        reason: RampantSource::Task {},
    };
    crate::command::queue_system_prompt(
        &tx,
        &shared.settings.config(),
        &shared.paths,
        &live,
        now_ms(),
        crate::command::SystemPrompt {
            session,
            action_id: ActionId(ulid::Ulid::generate()),
            text: &text,
            source: &source,
            mode: SendMode::Queue,
        },
    )
    .map_err(sql)?
    .map_err(|r| rejection_text(&r))?;
    tx.commit().map_err(sql)?;
    drop(db);
    shared.engine().control_changed(&id);
    shared.poke(&id);
    Ok(())
}
