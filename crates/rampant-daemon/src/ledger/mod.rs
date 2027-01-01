//! The factory ledger ([`Action::Task`], [`FetchReq::Tasks`], `rampant
//! task`): each project's persistent queue of tasks for agents, with
//! priorities, acceptance criteria and the tasks each comes after.
//!
//! A task is `blocked` until every task it comes after is `done`, then
//! `ready`. With `.rampant.yaml`'s `ledger.max_running` above 0 the
//! dispatcher ([`dispatch`]) starts up to that many of a project's ready
//! tasks at once, each an agent in a new worktree told the task and to
//! finish by merging. The task is then `running` until:
//!
//! - its worktree's branch is merged (a `landings` row): `done`, and the
//!   tasks after it may start;
//! - its checks reach their retry cap (`check_rounds.needs_human_ms`), or
//!   its merge is refused for reward-hacking signals: `needs_human`, until
//!   `retry` sends it back to the same worktree and agent.
//!
//! Everything is in the database: after a restart the dispatcher goes on
//! and running tasks keep their worktrees. A worktree still being made when
//! rampantd stopped is not made again: its task needs a human.
//!
//! [`FetchReq::Tasks`]: rampant_protocol::FetchReq::Tasks

mod dispatch;
pub(crate) mod store;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use rampant_model::ActionId;
use rampant_protocol::{
    Action, Created, FetchBody, FetchError, ProjectId, Rejection, Task, TaskCall, TaskState,
    WorktreeRef,
};

use crate::{Shared, now_ms};

pub(crate) use dispatch::{nudge, spawn};

use store::Refused;

fn rejection(r: Refused) -> Rejection {
    match r {
        Refused::Bad(reason) => Rejection::BadTask { reason },
        Refused::Sql(message) => Rejection::Internal { message },
    }
}

/// Carries out an [`Action::Task`].
pub(crate) fn act(
    shared: &Arc<Shared>,
    _: ActionId,
    action: &Action,
) -> Result<Option<Created>, Rejection> {
    let Action::Task(call) = action else {
        unreachable!("not a task action")
    };
    let now = now_ms();
    let created = shared.with_db(|db| -> Result<Option<Created>, Refused> {
        match call {
            TaskCall::Add {
                project,
                title,
                body,
                accept,
                priority,
                after,
                from,
            } => {
                let known: bool = db.query_row(
                    "SELECT EXISTS (SELECT 1 FROM projects WHERE project_id = ?1)",
                    [&project.0],
                    |r| r.get(0),
                )?;
                if !known {
                    return Err(Refused::Bad(format!("there is no project {}", project.0)));
                }
                let tx = db.unchecked_transaction()?;
                let id = store::add(
                    &tx,
                    &store::New {
                        project: &project.0,
                        title,
                        body,
                        accept,
                        priority: *priority,
                        after,
                        added_by: *from,
                    },
                    now,
                )?;
                tx.commit()?;
                Ok(Some(Created::Task { id }))
            }
            TaskCall::Drop { id } => store::drop(db, *id, now).map(|()| None),
            TaskCall::Done { id } => store::done(db, *id, now).map(|()| None),
            TaskCall::Retry { id, note } => {
                store::retry(db, *id, note.as_deref(), now).map(|()| None)
            }
        }
    });
    let created = created.map_err(rejection)?;
    nudge();
    Ok(created)
}

/// Answers [`FetchReq::Tasks`](rampant_protocol::FetchReq::Tasks).
pub(crate) fn fetch(shared: &Shared, project: Option<&ProjectId>) -> Result<FetchBody, FetchError> {
    let tasks: Vec<Task> = shared
        .with_db(|db| store::list(db, project.map(|p| p.0.as_str())))
        .map_err(|e| FetchError::Internal {
            message: e.to_string(),
        })?;
    Ok(FetchBody::Tasks { tasks })
}

/// A merge of `worktree` landed: the dispatcher looks at once.
pub(crate) fn landed() {
    nudge();
}

/// The merge of `worktree` was refused for `why`, its reward-hacking
/// signals: its running task needs a human.
pub(crate) fn merge_refused(shared: &Shared, worktree: &WorktreeRef, why: &str) {
    let result = shared.with_db(|db| -> rusqlite::Result<()> {
        if let Some(id) = store::running_at(db, &worktree.path)? {
            store::set(
                db,
                id,
                TaskState::NeedsHuman,
                &[TaskState::Running],
                Some(&format!("its merge was refused: {why}")),
                now_ms(),
            )?;
        }
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("rampantd: ledger: cannot note a refused merge: {e}");
    }
}

/// What the worker of `task` is told first.
pub(crate) fn prompt(task: &Task) -> String {
    let mut text = format!("Ledger task {}: {}\n", task.id, task.title);
    if !task.body.is_empty() {
        text.push('\n');
        text.push_str(&task.body);
        text.push('\n');
    }
    if !task.accept.is_empty() {
        text.push_str("\nAcceptance criteria:\n");
        text.push_str(&task.accept);
        text.push('\n');
    }
    text.push_str(
        "\nWork in this worktree only. When the acceptance criteria hold and the checks \
         pass, commit and finish by merging this worktree with `rampant worktree merge` \
         (see `rampant skill merge`); the task is done once the merge lands. If you can't \
         finish it, say why and stop.",
    );
    text
}

/// What the worker of `task` is told when it is sent back to it.
pub(crate) fn retry_prompt(task: &Task, note: Option<&str>) -> String {
    let mut text = format!(
        "Ledger task {} ({}) was sent back to you to try again.",
        task.id, task.title
    );
    if let Some(note) = note {
        text.push_str("\n\n");
        text.push_str(note);
    }
    text.push_str("\n\nFinish by merging this worktree, as before.");
    text
}
