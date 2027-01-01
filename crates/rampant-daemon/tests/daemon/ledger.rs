//! The factory ledger end to end: a real rampantd's dispatcher starting
//! fake-claude workers on a project's tasks in new worktrees, one at a
//! time, the next once the last one's worktree is merged.

use crate::support;

use std::fs;
use std::path::PathBuf;

use rampant_client::ctl::{Request as Ctl, Response};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchReq, ProjectId, Task, TaskCall, TaskState,
    WorktreeRef,
};
use support::app::App;
use support::live::Live;

use crate::worktrees::git;

struct Fixture {
    live: Live,
    project: ProjectId,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    fn new(config: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(tmp.path()).unwrap();
        let root: PathBuf = dir.join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        fs::write(root.join(".rampant.yaml"), config).unwrap();
        fs::write(root.join("README"), "hello\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let live = Live::with_config(
            &["### respond"; 4],
            &[
                ("RAMPANT_TEST_LEDGER_TICK_MS", "50"),
                (rampant_pi::launch::BIN_ENV, "/nonexistent/pi"),
                (rampant_daemon::publish::pr::GH_BIN_ENV, "/nonexistent/gh"),
            ],
            "worktree: { hook_timeout: 30s }\n",
        );
        let project = match live.ctl(Ctl::ProjectAdd {
            path: root,
            name: None,
        }) {
            Response::ProjectAdded { project_id, .. } => ProjectId(project_id),
            other => panic!("{other:?}"),
        };
        Self {
            live,
            project,
            _tmp: tmp,
        }
    }

    fn add(&self, app: &mut App, title: &str, after: &[u64]) -> u64 {
        match app.act(Action::Task(TaskCall::Add {
            project: self.project.clone(),
            title: title.into(),
            body: format!("Do {title}."),
            accept: "It is done.".into(),
            priority: 0,
            after: after.to_vec(),
            from: None,
        })) {
            ActResult::Done {
                created: Some(Created::Task { id }),
                ..
            } => id,
            other => panic!("{other:?}"),
        }
    }
}

fn tasks(app: &mut App) -> Vec<Task> {
    match app.fetch(FetchReq::Tasks { project: None }) {
        Ok(FetchBody::Tasks { tasks }) => tasks,
        other => panic!("{other:?}"),
    }
}

fn task(app: &mut App, id: u64) -> Task {
    tasks(app).into_iter().find(|t| t.id == id).unwrap()
}

fn wait_for(app: &mut App, what: &str, mut cond: impl FnMut(&[Task]) -> bool) -> Vec<Task> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let now = tasks(app);
        if cond(&now) {
            return now;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}: {now:#?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn state_of(tasks: &[Task], id: u64) -> TaskState {
    tasks.iter().find(|t| t.id == id).unwrap().state
}

/// With `max_running: 1`, A starts in a worktree of its own while B, after
/// it, waits; a restart of rampantd keeps both; A's merge makes it done
/// and starts B.
#[test]
fn tasks_run_one_at_a_time_in_order_and_survive_a_restart() {
    let mut fx = Fixture::new("ledger:\n  max_running: 1\n");
    let mut app = App::new(&fx.live);
    let a = fx.add(&mut app, "first thing", &[]);
    let b = fx.add(&mut app, "second thing", &[a]);
    assert_eq!(task(&mut app, b).state, TaskState::Blocked);

    let now = wait_for(&mut app, "A to start", |t| {
        t.iter()
            .any(|t| t.id == a && t.state == TaskState::Running && t.session.is_some())
    });
    assert_eq!(state_of(&now, b), TaskState::Blocked);
    let started = task(&mut app, a);
    let worktree = started.worktree.clone().unwrap();
    assert!(worktree.ends_with("task-1-first-thing"), "{worktree}");
    // The worker was told the task.
    let session = started.session.unwrap().to_string();
    support::wait_until("the worker's first prompt", || {
        fx.live
            .timeline(&session)
            .iter()
            .any(|(_, item)| format!("{item:?}").contains("Ledger task 1: first thing"))
    });

    drop(app);
    fx.live.kill9();
    fx.live.start();
    let mut app = App::new(&fx.live);
    let kept = task(&mut app, a);
    assert_eq!(kept.state, TaskState::Running);
    assert_eq!(kept.worktree.as_deref(), Some(worktree.as_str()));
    assert_eq!(task(&mut app, b).state, TaskState::Blocked);

    let wt = PathBuf::from(&worktree);
    fs::write(wt.join("first"), "x\n").unwrap();
    git(&wt, &["add", "first"]);
    git(&wt, &["commit", "-q", "-m", "first"]);
    let merged = app.act(Action::MergeWorktree {
        worktree: WorktreeRef {
            project: fx.project.clone(),
            path: worktree.clone(),
        },
        wait: true,
        into: None,
        rebase: Some(true),
        no_verify: false,
        from: None,
        remove: false,
        rebase_busy: false,
        allow_flagged: false,
    });
    assert!(matches!(merged, ActResult::Done { .. }), "{merged:?}");

    let now = wait_for(&mut app, "B to start after A's merge", |t| {
        state_of(t, b) == TaskState::Running && t.iter().any(|t| t.id == b && t.worktree.is_some())
    });
    assert_eq!(state_of(&now, a), TaskState::Done);
    assert_ne!(
        now.iter().find(|t| t.id == b).unwrap().worktree.as_deref(),
        Some(worktree.as_str())
    );
}

/// With the dispatcher off, the default, nothing starts.
#[test]
fn nothing_starts_unless_the_project_allows_it() {
    let fx = Fixture::new("");
    let mut app = App::new(&fx.live);
    let a = fx.add(&mut app, "idle", &[]);
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(task(&mut app, a).state, TaskState::Ready);
    let dropped = app.act(Action::Task(TaskCall::Drop { id: a }));
    assert!(matches!(dropped, ActResult::Done { .. }), "{dropped:?}");
    assert_eq!(task(&mut app, a).state, TaskState::Dropped);
}
