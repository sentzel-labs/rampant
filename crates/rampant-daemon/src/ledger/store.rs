//! The ledger's tables, `ledger_tasks` and `ledger_deps`, and the state
//! changes they allow. Each change is one statement guarded by the states
//! it may leave, so a change that lost a race changes nothing.

use rampant_model::SessionId;
use rampant_protocol::{ProjectId, Task, TaskState};
use rusqlite::{Connection, OptionalExtension, params};

/// A task to add.
pub(crate) struct New<'a> {
    pub project: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub accept: &'a str,
    pub priority: i32,
    pub after: &'a [u64],
    pub added_by: Option<SessionId>,
}

/// Why an add, drop, done or retry was refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Bad(String),
    Sql(String),
}

impl From<rusqlite::Error> for Refused {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e.to_string())
    }
}

const COLUMNS: &str = "task_id, project_id, title, body, accept, priority, state, note, \
     worktree, session_id, added_by, created_ms, updated_ms, started_ms, finished_ms";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    let state: String = r.get(6)?;
    let session: Option<String> = r.get(9)?;
    let added_by: Option<String> = r.get(10)?;
    Ok(Task {
        id: r.get::<_, i64>(0)? as u64,
        project: ProjectId(r.get(1)?),
        title: r.get(2)?,
        body: r.get(3)?,
        accept: r.get(4)?,
        priority: r.get(5)?,
        after: Vec::new(),
        state: TaskState::parse(&state).unwrap_or(TaskState::Blocked),
        note: r.get(7)?,
        worktree: r.get(8)?,
        session: session.and_then(|s| s.parse().ok()),
        added_by: added_by.and_then(|s| s.parse().ok()),
        created_ms: r.get(11)?,
        updated_ms: r.get(12)?,
        started_ms: r.get(13)?,
        finished_ms: r.get(14)?,
    })
}

fn with_deps(db: &Connection, mut tasks: Vec<Task>) -> rusqlite::Result<Vec<Task>> {
    let mut q =
        db.prepare_cached("SELECT after_id FROM ledger_deps WHERE task_id = ?1 ORDER BY after_id")?;
    for t in &mut tasks {
        t.after = q
            .query_map([t.id as i64], |r| r.get::<_, i64>(0).map(|v| v as u64))?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(tasks)
}

/// The tasks of `project`, else of every project, newest first.
pub(crate) fn list(db: &Connection, project: Option<&str>) -> rusqlite::Result<Vec<Task>> {
    let mut q = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM ledger_tasks WHERE (?1 IS NULL OR project_id = ?1) \
         ORDER BY task_id DESC"
    ))?;
    let tasks = q
        .query_map([project], row)?
        .collect::<rusqlite::Result<_>>()?;
    with_deps(db, tasks)
}

pub(crate) fn get(db: &Connection, id: u64) -> rusqlite::Result<Option<Task>> {
    let task = db
        .query_row(
            &format!("SELECT {COLUMNS} FROM ledger_tasks WHERE task_id = ?1"),
            [id as i64],
            row,
        )
        .optional()?;
    Ok(with_deps(db, task.into_iter().collect())?.pop())
}

/// The tasks in `state`, by priority, highest first, then oldest first.
pub(crate) fn in_state(db: &Connection, state: TaskState) -> rusqlite::Result<Vec<Task>> {
    let mut q = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM ledger_tasks WHERE state = ?1 ORDER BY priority DESC, task_id"
    ))?;
    let tasks = q
        .query_map([state.as_str()], row)?
        .collect::<rusqlite::Result<_>>()?;
    with_deps(db, tasks)
}

/// Whether every task `id` comes after is done.
fn deps_done(db: &Connection, id: u64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM ledger_deps d JOIN ledger_tasks t \
         ON t.task_id = d.after_id WHERE d.task_id = ?1 AND t.state != 'done')",
        [id as i64],
        |r| r.get(0),
    )
}

/// Adds a task: ready if every task it comes after is done, else blocked.
pub(crate) fn add(db: &Connection, new: &New<'_>, now: i64) -> Result<u64, Refused> {
    let title = new.title.trim();
    if title.is_empty() {
        return Err(Refused::Bad("a task needs a title".into()));
    }
    for &after in new.after {
        let project: Option<String> = db
            .query_row(
                "SELECT project_id FROM ledger_tasks WHERE task_id = ?1",
                [after as i64],
                |r| r.get(0),
            )
            .optional()?;
        match project {
            None => return Err(Refused::Bad(format!("there is no task {after}"))),
            Some(p) if p != new.project => {
                return Err(Refused::Bad(format!("task {after} is of another project")));
            }
            Some(_) => {}
        }
    }
    db.execute(
        "INSERT INTO ledger_tasks (project_id, title, body, accept, priority, state, added_by, \
         created_ms, updated_ms) VALUES (?1, ?2, ?3, ?4, ?5, 'blocked', ?6, ?7, ?7)",
        params![
            new.project,
            title,
            new.body.trim(),
            new.accept.trim(),
            new.priority,
            new.added_by.map(|s| s.to_string()),
            now
        ],
    )?;
    let id = db.last_insert_rowid() as u64;
    for &after in new.after {
        db.execute(
            "INSERT OR IGNORE INTO ledger_deps (task_id, after_id) VALUES (?1, ?2)",
            [id as i64, after as i64],
        )?;
    }
    if deps_done(db, id)? {
        set(db, id, TaskState::Ready, &[TaskState::Blocked], None, now)?;
    }
    Ok(id)
}

/// Moves `id` to `to` if it is in one of `from`, with `note`. Whether it
/// moved.
pub(crate) fn set(
    db: &Connection,
    id: u64,
    to: TaskState,
    from: &[TaskState],
    note: Option<&str>,
    now: i64,
) -> rusqlite::Result<bool> {
    // The states are fixed words, not input.
    let from: Vec<String> = from.iter().map(|s| format!("'{}'", s.as_str())).collect();
    let finished = to.is_final().then_some(now);
    let n = db.execute(
        &format!(
            "UPDATE ledger_tasks SET state = ?2, note = ?3, updated_ms = ?4, \
             finished_ms = COALESCE(?5, finished_ms) WHERE task_id = ?1 AND state IN ({})",
            from.join(", ")
        ),
        params![id as i64, to.as_str(), note, now, finished],
    )?;
    Ok(n == 1)
}

/// The blocked tasks whose tasks before are all done become ready. The
/// ones that did.
pub(crate) fn unblock(db: &Connection, now: i64) -> rusqlite::Result<Vec<u64>> {
    let mut freed = Vec::new();
    for t in in_state(db, TaskState::Blocked)? {
        if deps_done(db, t.id)?
            && set(db, t.id, TaskState::Ready, &[TaskState::Blocked], None, now)?
        {
            freed.push(t.id);
        }
    }
    Ok(freed)
}

/// Marks `id` done, from any state but dropped, and frees what waited on it.
pub(crate) fn done(db: &Connection, id: u64, now: i64) -> Result<(), Refused> {
    let task = get(db, id)?.ok_or_else(|| Refused::Bad(format!("there is no task {id}")))?;
    match task.state {
        TaskState::Done => return Ok(()),
        TaskState::Dropped => {
            return Err(Refused::Bad(format!(
                "task {id} was dropped; retry it first"
            )));
        }
        _ => {}
    }
    set(
        db,
        id,
        TaskState::Done,
        &[
            TaskState::Ready,
            TaskState::Running,
            TaskState::NeedsHuman,
            TaskState::Blocked,
        ],
        None,
        now,
    )?;
    unblock(db, now)?;
    Ok(())
}

/// Drops `id` unless it is done.
pub(crate) fn drop(db: &Connection, id: u64, now: i64) -> Result<(), Refused> {
    let task = get(db, id)?.ok_or_else(|| Refused::Bad(format!("there is no task {id}")))?;
    match task.state {
        TaskState::Dropped => Ok(()),
        TaskState::Done => Err(Refused::Bad(format!("task {id} is done"))),
        _ => {
            set(
                db,
                id,
                TaskState::Dropped,
                &[
                    TaskState::Ready,
                    TaskState::Running,
                    TaskState::NeedsHuman,
                    TaskState::Blocked,
                ],
                None,
                now,
            )?;
            Ok(())
        }
    }
}

/// Sends `id`, needing a human or dropped, back: ready, or blocked while a
/// task before it isn't done. It keeps its worktree and session, which the
/// dispatcher goes back to, telling the worker `note`.
pub(crate) fn retry(db: &Connection, id: u64, note: Option<&str>, now: i64) -> Result<(), Refused> {
    let task = get(db, id)?.ok_or_else(|| Refused::Bad(format!("there is no task {id}")))?;
    if !matches!(task.state, TaskState::NeedsHuman | TaskState::Dropped) {
        return Err(Refused::Bad(format!(
            "task {id} is {}; only one that needs a human or was dropped is retried",
            task.state.as_str()
        )));
    }
    let to = match deps_done(db, id)? {
        true => TaskState::Ready,
        false => TaskState::Blocked,
    };
    set(db, id, to, &[task.state], None, now)?;
    db.execute(
        "UPDATE ledger_tasks SET retry_note = ?2, finished_ms = NULL WHERE task_id = ?1",
        params![id as i64, note.map(str::trim).filter(|n| !n.is_empty())],
    )?;
    Ok(())
}

/// Claims ready `id` for a worker starting now. Whether it was still ready.
pub(crate) fn claim(db: &Connection, id: u64, now: i64) -> rusqlite::Result<bool> {
    let n = db.execute(
        "UPDATE ledger_tasks SET state = 'running', note = NULL, started_ms = ?2, \
         updated_ms = ?2 WHERE task_id = ?1 AND state = 'ready'",
        params![id as i64, now],
    )?;
    Ok(n == 1)
}

/// The worktree and session a started worker got.
pub(crate) fn started(
    db: &Connection,
    id: u64,
    worktree: &str,
    session: Option<SessionId>,
    now: i64,
) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE ledger_tasks SET worktree = ?2, session_id = COALESCE(?3, session_id), \
         updated_ms = ?4 WHERE task_id = ?1",
        params![id as i64, worktree, session.map(|s| s.to_string()), now],
    )?;
    Ok(())
}

/// Takes the note a retry left for the worker.
pub(crate) fn take_retry_note(db: &Connection, id: u64) -> rusqlite::Result<Option<String>> {
    let note: Option<String> = db
        .query_row(
            "SELECT retry_note FROM ledger_tasks WHERE task_id = ?1",
            [id as i64],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    db.execute(
        "UPDATE ledger_tasks SET retry_note = NULL WHERE task_id = ?1",
        [id as i64],
    )?;
    Ok(note)
}

/// How many of `project`'s tasks run now.
pub(crate) fn running_in(db: &Connection, project: &str) -> rusqlite::Result<u32> {
    db.query_row(
        "SELECT COUNT(*) FROM ledger_tasks WHERE project_id = ?1 AND state = 'running'",
        [project],
        |r| r.get(0),
    )
}

/// The running task whose worker works in `worktree`.
pub(crate) fn running_at(db: &Connection, worktree: &str) -> rusqlite::Result<Option<u64>> {
    db.query_row(
        "SELECT task_id FROM ledger_tasks WHERE worktree = ?1 AND state = 'running'",
        [worktree],
        |r| r.get::<_, i64>(0).map(|v| v as u64),
    )
    .optional()
}
