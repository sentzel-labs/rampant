//! The tasks page in the app, its ledger answered by hand.

use crossterm::event::KeyCode;
use rampant_protocol::{Action, FetchBody, FetchReq, ProjectId, Task, TaskCall, TaskState};

use crate::history::tests::Harness;

fn tasks(r: &FetchReq) -> bool {
    matches!(r, FetchReq::Tasks { .. })
}

fn task(id: u64, title: &str, state: TaskState) -> Task {
    Task {
        id,
        project: ProjectId("p1".into()),
        title: title.into(),
        body: String::new(),
        accept: String::new(),
        priority: 0,
        after: Vec::new(),
        state,
        note: None,
        worktree: None,
        session: None,
        added_by: None,
        created_ms: 0,
        updated_ms: 0,
        started_ms: None,
        finished_ms: None,
    }
}

fn ledger() -> Vec<Task> {
    let mut running = task(1, "parse the key", TaskState::Running);
    running.worktree = Some("/a__worktrees/task-1-parse-the-key".into());
    let mut blocked = task(2, "use the key", TaskState::Blocked);
    blocked.after = vec![1];
    let mut stuck = task(3, "fix the flake", TaskState::NeedsHuman);
    stuck.note = Some("checks failed 3 rounds in a row, last test".into());
    vec![
        blocked,
        stuck,
        running,
        task(4, "old work", TaskState::Done),
    ]
}

#[test]
fn it_lists_tasks_by_state_and_acts_on_them() {
    let mut h = Harness::new(Vec::new());
    h.run("show-tasks");
    h.reply(tasks, FetchBody::Tasks { tasks: ledger() });
    let text = h.screen();
    for want in [
        "Running",
        "parse the key",
        "⎇ task-1-parse-the-key",
        "Needs you",
        "checks failed 3 rounds",
        "Blocked",
        "after 1",
        "Done",
        "old work",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    let at = |s: &str| text.find(s).unwrap();
    assert!(at("Running") < at("Needs you") && at("Needs you") < at("Blocked"));

    // The cursor starts on the running task; the one below needs a human.
    h.press(KeyCode::Down);
    h.press(KeyCode::Char('r'));
    let (_, action) = h.acts.pop().expect("retried");
    assert_eq!(action, Action::Task(TaskCall::Retry { id: 3, note: None }));

    h.press(KeyCode::Char('a'));
    h.typed("write docs");
    h.press(KeyCode::Enter);
    let (_, action) = h.acts.pop().expect("added");
    match action {
        Action::Task(TaskCall::Add { title, project, .. }) => {
            assert_eq!(title, "write docs");
            assert_eq!(project, ProjectId("p1".into()));
        }
        other => panic!("{other:?}"),
    }
}
