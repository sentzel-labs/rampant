use rampant_protocol::TaskState;
use rusqlite::Connection;

use super::dispatch::settle;
use super::store::{self, New, Refused};

fn db() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::open(&dir.path().join(crate::db::DB_FILE)).unwrap();
    (dir, db)
}

fn add(db: &Connection, project: &str, title: &str, after: &[u64]) -> u64 {
    store::add(
        db,
        &New {
            project,
            title,
            body: "",
            accept: "",
            priority: 0,
            after,
            added_by: None,
        },
        1,
    )
    .unwrap()
}

fn state(db: &Connection, id: u64) -> TaskState {
    store::get(db, id).unwrap().unwrap().state
}

#[test]
fn a_task_is_ready_once_the_tasks_before_it_are_done() {
    let (_d, db) = db();
    let a = add(&db, "p", "a", &[]);
    let b = add(&db, "p", "b", &[a]);
    let c = add(&db, "p", "c", &[a, b]);
    assert_eq!(state(&db, a), TaskState::Ready);
    assert_eq!(state(&db, b), TaskState::Blocked);
    assert_eq!(state(&db, c), TaskState::Blocked);
    assert_eq!(store::get(&db, c).unwrap().unwrap().after, vec![a, b]);

    store::done(&db, a, 2).unwrap();
    assert_eq!(state(&db, b), TaskState::Ready);
    assert_eq!(state(&db, c), TaskState::Blocked, "b isn't done yet");
    store::done(&db, b, 3).unwrap();
    assert_eq!(state(&db, c), TaskState::Ready);
    // Added after its task is done, it is ready at once.
    let d = add(&db, "p", "d", &[a]);
    assert_eq!(state(&db, d), TaskState::Ready);
}

#[test]
fn bad_adds_are_refused() {
    let (_d, db) = db();
    let a = add(&db, "p", "a", &[]);
    let bad = |title: &str, after: &[u64], project: &str| {
        store::add(
            &db,
            &New {
                project,
                title,
                body: "",
                accept: "",
                priority: 0,
                after,
                added_by: None,
            },
            1,
        )
    };
    assert!(matches!(bad("  ", &[], "p"), Err(Refused::Bad(_))));
    assert!(matches!(bad("x", &[99], "p"), Err(Refused::Bad(_))));
    assert!(matches!(bad("x", &[a], "q"), Err(Refused::Bad(_))));
}

#[test]
fn ready_tasks_go_by_priority_then_age() {
    let (_d, db) = db();
    let low = add(&db, "p", "low", &[]);
    let high = store::add(
        &db,
        &New {
            project: "p",
            title: "high",
            body: "",
            accept: "",
            priority: 5,
            after: &[],
            added_by: None,
        },
        1,
    )
    .unwrap();
    let next = add(&db, "p", "next", &[]);
    let ids: Vec<u64> = (store::in_state(&db, TaskState::Ready).unwrap())
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, vec![high, low, next]);
}

#[test]
fn transitions_follow_the_worker() {
    let (_d, db) = db();
    let a = add(&db, "p", "a", &[]);
    let b = add(&db, "p", "b", &[a]);
    let wt = "/r__worktrees/task-1-a";
    assert!(store::claim(&db, a, 10).unwrap());
    assert!(!store::claim(&db, a, 10).unwrap(), "claimed once");
    store::started(&db, a, wt, None, 11).unwrap();
    assert_eq!(store::running_in(&db, "p").unwrap(), 1);
    assert_eq!(store::running_at(&db, wt).unwrap(), Some(a));

    // Checks stuck before the worker started don't count.
    db.execute(
        "INSERT INTO check_rounds (session_id, worktree, failed, needs_human_ms, last_check, \
         updated_ms) VALUES ('s', ?1, 3, 5, 'test', 5)",
        [wt],
    )
    .unwrap();
    settle(&db).unwrap();
    assert_eq!(state(&db, a), TaskState::Running);
    db.execute("UPDATE check_rounds SET needs_human_ms = 20", [])
        .unwrap();
    settle(&db).unwrap();
    let t = store::get(&db, a).unwrap().unwrap();
    assert_eq!(t.state, TaskState::NeedsHuman);
    assert!(t.note.unwrap().contains("3 rounds"));

    // A retry reclaims it in the same worktree; the old stuck rounds don't
    // send it back to a human.
    assert!(matches!(
        store::retry(&db, b, None, 30),
        Err(Refused::Bad(_))
    ));
    store::retry(&db, a, Some("try the other fix"), 30).unwrap();
    assert_eq!(state(&db, a), TaskState::Ready);
    assert!(store::claim(&db, a, 31).unwrap());
    assert_eq!(
        store::get(&db, a).unwrap().unwrap().worktree.as_deref(),
        Some(wt)
    );
    assert_eq!(
        store::take_retry_note(&db, a).unwrap().as_deref(),
        Some("try the other fix")
    );
    settle(&db).unwrap();
    assert_eq!(state(&db, a), TaskState::Running);

    // The merge lands: done, and b is ready.
    db.execute(
        "INSERT INTO landings (project_id, worktree, branch, into_branch, head, commits, \
         merged_at) VALUES ('p', ?1, 'task-1-a', 'main', 'abc', 1, 40)",
        [wt],
    )
    .unwrap();
    settle(&db).unwrap();
    assert_eq!(state(&db, a), TaskState::Done);
    assert_eq!(state(&db, b), TaskState::Ready);
    assert!(matches!(store::drop(&db, a, 50), Err(Refused::Bad(_))));
    store::drop(&db, b, 50).unwrap();
    assert_eq!(state(&db, b), TaskState::Dropped);
    store::retry(&db, b, None, 60).unwrap();
    assert_eq!(state(&db, b), TaskState::Ready);
}

#[test]
fn the_prompt_carries_the_task_and_how_to_finish() {
    let (_d, db) = db();
    let id = store::add(
        &db,
        &New {
            project: "p",
            title: "Parse it",
            body: "Read the key.",
            accept: "A test covers it.",
            priority: 0,
            after: &[],
            added_by: None,
        },
        1,
    )
    .unwrap();
    let text = super::prompt(&store::get(&db, id).unwrap().unwrap());
    for want in [
        "Ledger task 1: Parse it",
        "Read the key.",
        "Acceptance criteria:\nA test covers it.",
        "rampant worktree merge",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
}
