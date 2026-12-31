//! Sessions moved between the worktrees of a disposable repository
//! (`Action::MoveSession`), by a real rampantd running fake agents.

use std::fs;
use std::path::Path;

use rampant_client::{TopicHandle, View};

use rampant_model::{ActionId, Harness, Item, ItemBody, Notice, SessionId, TurnId, TurnState};
use rampant_protocol::layout::{
    Axis, Binding, LayoutAction as L, LayoutTarget, PlaceResource, Placed, Placement, Side,
    WorktreeLayout,
};
use rampant_protocol::{
    ActResult, Action, Created, DraftRev, FetchBody, FetchReq, MoveOptions, MoveTarget, Rejection,
    SendMode, SetupStage, Topic, WorktreeOpKind, WorktreeOpState, WorktreeRef, WorktreeStage,
};

use crate::support::app::App;
use crate::support::wait_until;
use crate::worktrees::{Fixture, alive, created, done, failure, git, op_row, told, wait_for_pid};

const RESPOND: &str = "### respond";

/// A session in the main checkout.
pub(crate) fn session(fx: &Fixture, app: &mut App) -> SessionId {
    match app.act(Action::NewSession {
        parent: None,
        harness: Harness::Claude,
        cwd: fx.root.to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    }) {
        ActResult::Done {
            created: Some(Created::Session { session }),
            ..
        } => session,
        other => panic!("{other:?}"),
    }
}

/// `action`, sent again while a run it needs gone is still going.
fn once_stopped(app: &mut App, action: &Action) -> ActResult {
    let mut result = app.act(action.clone());
    while matches!(
        result,
        ActResult::Rejected {
            reason: Rejection::StopPending {},
        }
    ) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        result = app.act(action.clone());
    }
    result
}

pub(crate) fn send(app: &mut App, session: SessionId, text: &str) {
    let sent = once_stopped(
        app,
        &Action::Send {
            attachments: Vec::new(),
            session,
            text: text.into(),
            mode: SendMode::Queue,
            consumes_draft_rev: None,
            from: None,
            no_report: false,
        },
    );
    done(&sent);
}

/// Has the agent note the directory it is in, and waits for the turn's end.
fn note_dir(fx: &Fixture, app: &mut App, session: SessionId) -> String {
    let (before, last) = (dirs(fx).len(), last_turn(fx, session));
    send(
        app,
        session,
        &format!("run pwd -P >> {}/dirs", fx.dir.display()),
    );
    wait_until("the agent to note its directory", || {
        dirs(fx).len() > before
    });
    idle_after(fx, session, last);
    dirs(fx).pop().unwrap()
}

/// The directories agents noted, in order.
fn dirs(fx: &Fixture) -> Vec<String> {
    (fs::read_to_string(fx.dir.join("dirs"))
        .unwrap_or_default()
        .lines())
    .map(str::to_owned)
    .collect()
}

pub(crate) fn idle(fx: &Fixture, session: SessionId) {
    let id = session.to_string();
    wait_until("the turn to end", || {
        let state = fx.live.live_state(&id);
        state.turn == TurnState::Idle {} && state.last_turn.is_some()
    });
}

fn last_turn(fx: &Fixture, session: SessionId) -> Option<TurnId> {
    fx.live.live_state(&session.to_string()).last_turn
}

/// Waits for the end of the turn after `last`. What the agent does in a turn
/// can show before rampantd has read that the turn began, while the session
/// still looks idle from the turn before.
fn idle_after(fx: &Fixture, session: SessionId, last: Option<TurnId>) {
    wait_until("the turn to begin", || last_turn(fx, session) != last);
    idle(fx, session);
}

fn to_new(session: SessionId, name: &str) -> Action {
    Action::MoveSession {
        session,
        to: MoveTarget::NewBranch {
            name: name.into(),
            base: None,
        },
        with_changes: false,
        go_on: false,
    }
}

pub(crate) fn to_path(session: SessionId, path: &Path) -> Action {
    Action::MoveSession {
        session,
        to: MoveTarget::Worktree {
            path: path.to_str().unwrap().into(),
        },
        with_changes: false,
        go_on: false,
    }
}

fn options(app: &mut App, session: SessionId) -> MoveOptions {
    match app.fetch(FetchReq::MoveOptions { session }) {
        Ok(FetchBody::MoveOptions { options }) => options,
        other => panic!("{other:?}"),
    }
}

fn refused(result: ActResult) -> String {
    match result {
        ActResult::Rejected {
            reason: Rejection::CannotMove { reason },
        } => reason,
        other => panic!("not refused: {other:?}"),
    }
}

fn cwd(fx: &Fixture, session: SessionId) -> String {
    (fx.live.env.db())
        .query_row(
            "SELECT cwd FROM sessions WHERE session_id = ?1",
            [session.to_string()],
            |r| r.get(0),
        )
        .unwrap()
}

/// What the timeline shows of its prompts and moves.
pub(crate) fn story(fx: &Fixture, session: SessionId) -> Vec<String> {
    let said = |item: Item| match item.body {
        ItemBody::UserMessage { text, .. } => Some(text),
        ItemBody::Notice {
            notice: Notice::Moved {
                from, to, changes, ..
            },
        } => Some(format!("{from} -> {to} ({changes})")),
        _ => None,
    };
    (fx.live.timeline(&session.to_string()).into_iter())
        .filter_map(|(_, item)| said(item))
        .collect()
}

fn main_of(fx: &Fixture) -> WorktreeRef {
    WorktreeRef {
        project: fx.project.clone(),
        path: fx.root.to_str().unwrap().into(),
    }
}

fn layout(app: &App, workspace: TopicHandle, worktree: &WorktreeRef) -> Option<WorktreeLayout> {
    match &app.store.get(workspace)?.view {
        View::Workspace(w) => w.layouts.get(worktree).cloned(),
        _ => None,
    }
}

fn selected(app: &App, workspace: TopicHandle) -> Option<WorktreeRef> {
    match &app.store.get(workspace)?.view {
        View::Workspace(w) => w.selection.as_ref()?.worktree.clone(),
        _ => None,
    }
}

/// The session of the pane selected in the layout's active tab.
fn in_view(layout: &WorktreeLayout) -> Option<SessionId> {
    let window = (layout.windows.iter()).find(|w| Some(w.id) == layout.active)?;
    let leaves = window.root.leaves();
    let (_, binding) = leaves.iter().find(|(pane, _)| *pane == window.selected)?;
    match binding {
        Binding::Agent { session } => Some(*session),
        _ => None,
    }
}

fn set_draft(app: &mut App, session: SessionId, text: &str) {
    let set = app.act(Action::SetDraft {
        attachments: Vec::new(),
        session,
        text: text.into(),
        base_rev: DraftRev(0),
    });
    done(&set);
}

fn draft(app: &mut App, live: TopicHandle) -> String {
    app.live(live).map(|l| l.draft.text).unwrap_or_default()
}

#[test]
fn an_idle_session_moves_to_a_new_branch_with_what_is_its_own() {
    let mut fx = Fixture::with_scripts(30_000, &[RESPOND; 2]);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = session(&fx, &mut app);
    let live = app.subscribe(Topic::Live { session: id });
    let root = fx.root.to_str().unwrap().to_owned();
    assert_eq!(note_dir(&fx, &mut app, id), root);
    let pid = fx.dir.join("task.pid");
    let task = format!("background echo $$ > {}; exec sleep 300", pid.display());
    let last = last_turn(&fx, id);
    send(&mut app, id, &task);
    let sleeper = wait_for_pid("the background task", &pid);
    idle_after(&fx, id, last);
    done(&app.act(Action::RenameSession {
        session: id,
        title: "Mobile".into(),
    }));
    set_draft(&mut app, id, "half a thought");
    fs::write(fx.root.join("notes"), "stay here\n").unwrap();

    let shown = options(&mut app, id);
    assert_eq!(shown.blocked, None);
    assert_eq!(
        (shown.from.as_str(), shown.from_path),
        ("main", root.clone())
    );
    assert_eq!((shown.changed, shown.files), (1, vec!["notes".to_owned()]));
    assert_eq!(shown.tasks.len(), 1);
    assert!(!shown.waits);

    let op = rampant_client::new_action_id();
    app.client.act_with_id(op, to_new(id, "gate-mobile"));
    wait_for_pid("the hook to start", &fx.dir.join("hook.pid"));
    app.wait("the hook in the index", |app| {
        op_row(app, index, op).is_some_and(|r| r.stage == Some(SetupStage::Hook {}))
    });
    // The session is there before the setup ends.
    let row = op_row(&app, index, op).unwrap();
    assert_eq!((row.kind, row.session), (WorktreeOpKind::Create, Some(id)));
    assert!(row.moves.is_some_and(|m| m.moved && m.from == "main"));
    assert!(!row.placed);
    let path = fx.path("gate-mobile").to_str().unwrap().to_owned();
    assert_eq!(cwd(&fx, id), path);
    app.wait("the row to show it there", |app| {
        app.summary(index, id).is_some_and(|s| s.cwd == path)
    });
    wait_until("the background task to stop", || !alive(sleeper));
    assert_eq!(
        refused(app.act(to_path(id, &fx.root))),
        "its worktree is still being set up"
    );

    send(
        &mut app,
        id,
        &format!("run pwd -P >> {}/dirs", fx.dir.display()),
    );
    assert_eq!(fx.queued(id).len(), 1, "it waits for the setup");
    let last = last_turn(&fx, id);
    fx.touch("release");
    assert_eq!(created(&app.ack(op)), (path.clone(), Some(id)));
    wait_until("the prompt to run there", || {
        dirs(&fx) == [root.as_str(), path.as_str()]
    });
    idle_after(&fx, id, last);

    // Its agent was told once, and the chat doesn't show that.
    note_dir(&fx, &mut app, id);
    let received: String = (0..2)
        .filter_map(|n| fs::read_to_string(fx.live.fake.path().join(format!("received-{n}"))).ok())
        .collect();
    let note = format!("Your working directory is now {path}.");
    assert_eq!(received.matches(&note).count(), 1);
    let prompt = format!("run pwd -P >> {}/dirs", fx.dir.display());
    let story_now = story(&fx, id);
    assert_eq!(
        story_now,
        [
            prompt.as_str(),
            task.as_str(),
            "main -> gate-mobile (0)",
            prompt.as_str(),
            prompt.as_str()
        ]
    );
    assert_eq!(draft(&mut app, live), "half a thought");
    let title = app.summary(index, id).unwrap().title;
    assert_eq!(title.as_deref(), Some("Mobile"));
    // Uncommitted changes stay.
    assert!(fx.root.join("notes").exists());
    assert_eq!(git(&fx.path("gate-mobile"), &["status", "--porcelain"]), "");

    drop(app);
    fx.live.kill9();
    fx.live.start();
    assert_eq!(story(&fx, id), story_now);
}

#[test]
fn a_move_to_an_existing_worktree_takes_only_its_own_pane() {
    let fx = Fixture::with_scripts(30_000, &[RESPOND; 4]);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let workspace = app.subscribe(Topic::Workspace {});
    created(&app.act(fx.create("other", false)));
    let (main, other) = (main_of(&fx), fx.worktree("other"));
    let a = session(&fx, &mut app);
    note_dir(&fx, &mut app, a);
    app.wait("its pane", |app| {
        layout(app, workspace, &main)
            .is_some_and(|l| l.find(&Binding::Agent { session: a }).is_some())
    });
    let l = layout(&app, workspace, &main).unwrap();
    let (window, pane) = l.find(&Binding::Agent { session: a }).unwrap();
    let b = match app.act(Action::Layout(L::Place {
        target: LayoutTarget {
            worktree: main.clone(),
            base_rev: Some(l.rev),
        },
        resource: PlaceResource::Agent {
            cwd: None,
            harness: Harness::Claude,
            ask_approvals: false,
            last_picked: false,
        },
        at: Placement::Split {
            window,
            pane,
            axis: Axis::LeftRight,
            side: Side::After,
        },
    })) {
        ActResult::Done {
            created:
                Some(Created::Placed {
                    resource: Placed::Agent { session },
                    ..
                }),
            ..
        } => session,
        other => panic!("{other:?}"),
    };
    let rev = match &app.store.get(workspace).unwrap().view {
        View::Workspace(w) => w.selection.as_ref().map(|s| s.rev),
        _ => None,
    };
    done(&app.act(Action::Layout(L::SelectWorktree {
        worktree: main.clone(),
        base_rev: rev,
    })));

    // `b` is in view, so moving `a` changes nothing of what is selected.
    let moved = app.act(to_path(a, &fx.path("other")));
    let ActResult::Done {
        created: Some(Created::Worktree { existing, .. }),
        ..
    } = moved
    else {
        panic!("{moved:?}");
    };
    assert!(existing);
    app.wait("the tab of its own", |app| {
        layout(app, workspace, &other).is_some_and(|l| {
            l.find(&Binding::Agent { session: a })
                .is_some_and(|(w, _)| {
                    (l.windows.iter()).any(|x| x.id == w && x.root.leaves().len() == 1)
                })
        })
    });
    assert_eq!(selected(&app, workspace), Some(main.clone()));
    let left = layout(&app, workspace, &main).unwrap();
    assert_eq!(in_view(&left), Some(b));
    assert!(left.find(&Binding::Agent { session: a }).is_none());
    let path = fx.path("other").to_str().unwrap().to_owned();
    assert_eq!(note_dir(&fx, &mut app, a), path);

    // Never sent anything, `b` has no run to stop, and is selected there.
    created(&app.act(to_path(b, &fx.path("other"))));
    app.wait("the selection to follow it", |app| {
        selected(app, workspace) == Some(other.clone())
            && layout(app, workspace, &other).is_some_and(|l| in_view(&l) == Some(b))
    });
    assert_eq!(cwd(&fx, b), path);

    // Back to the main checkout.
    created(&app.act(to_path(a, &fx.root)));
    assert_eq!(note_dir(&fx, &mut app, a), fx.root.to_str().unwrap());
    let moves: Vec<String> = (story(&fx, a).into_iter())
        .filter(|s| s.contains("->"))
        .collect();
    assert_eq!(moves, ["main -> other (0)", "other -> main (0)"]);
    assert_eq!(selected(&app, workspace), Some(other));
    app.wait("no operation", |app| {
        !(crate::worktrees::index_rows(app, index).iter())
            .any(|r| matches!(r, rampant_protocol::Row::WorktreeOp(_)))
    });
}

#[test]
fn a_create_that_fails_moves_nothing_and_is_tried_again_or_given_up() {
    let fx = Fixture::with_origin("", "topic");
    fs::write(fx.live.fake.path().join("script-0"), RESPOND).unwrap();
    fs::write(fx.live.fake.path().join("script-1"), RESPOND).unwrap();
    fx.touch("answer");
    fx.touch("refuse");
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = session(&fx, &mut app);
    let live = app.subscribe(Topic::Live { session: id });
    let root = note_dir(&fx, &mut app, id);
    set_draft(&mut app, id, "a draft");
    let fail = |app: &mut App| -> (ActionId, ActionId) {
        let op = rampant_client::new_action_id();
        failure(app.act_as(op, to_new(id, "origin/topic")));
        let row = op_row(app, index, op).expect("it waits for the user");
        assert!(matches!(row.state, WorktreeOpState::Failed { .. }));
        assert!(!row.moves.unwrap().moved);
        (op, row.attempt)
    };
    let (op, attempt) = fail(&mut app);
    assert_eq!(cwd(&fx, id), root);
    send(&mut app, id, "for the worktree");
    assert_eq!(fx.queued(id), ["for the worktree"]);
    done(&app.act(Action::DismissWorktreeOp { op, attempt }));
    app.wait("the operation to go", |app| {
        op_row(app, index, op).is_none()
    });
    app.wait("the prompt back in the message box", |app| {
        app.live(live)
            .is_some_and(|l| l.draft.text == "for the worktree\n\na draft")
    });
    assert_eq!(fx.queued(id), [] as [&str; 0]);
    assert!(!fx.path("topic").exists());
    // It goes on where it was, told nothing.
    assert_eq!(note_dir(&fx, &mut app, id), root);
    assert_eq!(told(&fx, id), [] as [&str; 0]);

    let (op, attempt) = fail(&mut app);
    fs::remove_file(fx.dir.join("refuse")).unwrap();
    let retried = app.act(Action::RetryWorktreeOp { op, attempt });
    let path = fx.path("topic").to_str().unwrap().to_owned();
    assert_eq!(created(&retried), (path.clone(), Some(id)));
    assert_eq!(note_dir(&fx, &mut app, id), path);
}

/// Starts a turn that lasts until the test touches `name`, or is stopped.
fn turn_until(fx: &Fixture, app: &mut App, index: TopicHandle, session: SessionId, name: &str) {
    let file = fx.dir.join(name);
    let wait = format!("run until [ -e {} ]; do sleep 0.02; done", file.display());
    send(app, session, &wait);
    app.wait_turn(&fx.live, index, session);
}

/// Asks for a move that has to wait, and returns its operation.
fn waits(app: &mut App, action: Action) -> ActionId {
    match app.act(action) {
        ActResult::Done {
            created: Some(Created::MoveWaits { op }),
            ..
        } => op,
        other => panic!("{other:?}"),
    }
}

fn going_on(mut action: Action) -> Action {
    let Action::MoveSession { go_on, .. } = &mut action else {
        panic!("{action:?}")
    };
    *go_on = true;
    action
}

fn gone(app: &mut App, index: TopicHandle, op: ActionId) {
    app.wait("the operation to go", |app| {
        op_row(app, index, op).is_none()
    });
}

/// How many prompts rampant sent for the agent to go on.
fn sent_on(fx: &Fixture, session: SessionId) -> usize {
    use rampant_model::{PromptSource, RampantSource};
    (fx.live.timeline(&session.to_string()).into_iter())
        .filter(|(_, item)| {
            let moved = |reason: &RampantSource| matches!(reason, RampantSource::Moved { .. });
            matches!(&item.body, ItemBody::UserMessage {
                source: Some(PromptSource::Rampant { reason }), ..
            } if moved(reason))
        })
        .count()
}

#[test]
fn a_move_waits_for_the_turn_and_its_agent_goes_on_there() {
    let fx = Fixture::with_scripts(30_000, &[RESPOND; 3]);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = session(&fx, &mut app);
    let root = note_dir(&fx, &mut app, id);
    turn_until(&fx, &mut app, index, id, "end-turn");
    let op = waits(&mut app, going_on(to_new(id, "gate-later")));
    let row = op_row(&app, index, op).unwrap();
    assert_eq!(row.state, WorktreeOpState::Waiting {});
    assert_eq!((row.session, row.attempt), (Some(id), op));
    assert!(!row.moves.unwrap().moved);
    assert_eq!(refused(app.act(to_new(id, "more"))), "it is moving already");
    let note = format!("run pwd -P >> {}/dirs", fx.dir.display());
    send(&mut app, id, &note);
    assert_eq!(fx.queued(id).len(), 1);
    assert_eq!(cwd(&fx, id), root);
    assert!(!fx.path("gate-later").exists(), "nothing is made yet");

    fx.touch("end-turn");
    wait_for_pid("the hook to start", &fx.dir.join("hook.pid"));
    let path = fx.path("gate-later").to_str().unwrap().to_owned();
    assert_eq!(cwd(&fx, id), path);
    assert_eq!(sent_on(&fx, id), 0, "it goes on once the setup ended");
    assert_eq!(fx.queued(id).len(), 2);
    assert_eq!(fx.queued(id)[1], note, "it goes on before anything else");
    fx.touch("release");
    gone(&mut app, index, op);
    wait_until("the prompt to run there", || {
        dirs(&fx) == [root.as_str(), path.as_str()]
    });
    assert_eq!(sent_on(&fx, id), 1);
}

/// A move waiting for its turn outlives rampantd, and its agent, sent by
/// another, goes on there and reports once.
#[test]
fn a_waiting_move_outlives_rampantd_and_its_agent_reports_once() {
    let mut fx = Fixture::with_scripts(30_000, &[RESPOND; 4]);
    let (boss, id, op) = {
        let mut app = App::new(&fx.live);
        let index = app.subscribe(Topic::Index {});
        created(&app.act(fx.create("other", false)));
        let boss = session(&fx, &mut app);
        let id = session(&fx, &mut app);
        let file = fx.dir.join("end-turn");
        let sent = app.act(Action::Send {
            attachments: Vec::new(),
            session: id,
            text: format!("run until [ -e {} ]; do sleep 0.02; done", file.display()),
            mode: SendMode::Queue,
            consumes_draft_rev: None,
            from: Some(boss),
            no_report: false,
        });
        done(&sent);
        app.wait_turn(&fx.live, index, id);
        let op = waits(&mut app, going_on(to_path(id, &fx.path("other"))));
        (boss, id, op)
    };
    fx.live.kill9();
    fx.touch("end-turn");
    fx.live.start();
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let path = fx.path("other").to_str().unwrap().to_owned();
    wait_until("the session to move", || cwd(&fx, id) == path);
    gone(&mut app, index, op);
    wait_until("its agent to go on", || sent_on(&fx, id) == 1);
    idle(&fx, id);
    assert_eq!(note_dir(&fx, &mut app, id), path);
    let reports = || story(&fx, boss).len();
    wait_until("the report", || reports() > 0);
    idle(&fx, boss);
    assert_eq!(reports(), 1);
    let ends: u32 = (fx.live.env.db())
        .query_row("SELECT COUNT(*) FROM reports", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ends, 1);
}

fn with_changes(mut action: Action) -> Action {
    let Action::MoveSession { with_changes, .. } = &mut action else {
        panic!("{action:?}")
    };
    *with_changes = true;
    action
}

/// Everything uncommitted in `dir`: git's view of it, both diffs, and each
/// untracked file with its bytes, link target and mode.
fn uncommitted(dir: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mut all = String::new();
    for args in [
        &["status", "--porcelain", "--untracked-files=all"][..],
        &["diff", "--binary", "HEAD"],
        &["diff", "--binary", "--cached"],
    ] {
        all += &git(dir, args);
        all.push('\n');
    }
    let others = git(dir, &["ls-files", "-z", "--others", "--exclude-standard"]);
    for path in others.split('\0').filter(|p| !p.trim().is_empty()) {
        let at = dir.join(path);
        let meta = at.symlink_metadata().unwrap();
        let what = match meta.is_symlink() {
            true => format!("-> {}", fs::read_link(&at).unwrap().display()),
            false => format!("{:?}", fs::read(&at).unwrap()),
        };
        all += &format!("{path} {:o} {what}\n", meta.permissions().mode() & 0o777);
    }
    all
}

/// The refs that keep changes on their way.
fn copies(fx: &Fixture) -> String {
    git(&fx.root, &["for-each-ref", "refs/rampant/changes/"])
}

/// Leaves one change of every kind in the main checkout: 13 files.
fn make_a_mess(fx: &Fixture) -> String {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = &fx.root;
    let write = |name: &str, text: &str| fs::write(root.join(name), text).unwrap();
    let lines: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    for name in [
        "edited",
        "staged",
        "both",
        "gone",
        "gone-staged",
        "old",
        "tool",
        "text",
    ] {
        write(name, &format!("{name}\n{lines}"));
    }
    write(".gitignore", "*.log\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "files"]);
    write("edited", &format!("edited here\n{lines}"));
    write("staged", &format!("staged here\n{lines}"));
    write("both", &format!("both, staged\n{lines}"));
    write("added", "a new file\n");
    git(root, &["add", "staged", "both", "added"]);
    write("both", &format!("both, and then edited\n{lines}"));
    fs::remove_file(root.join("gone")).unwrap();
    git(root, &["rm", "-q", "gone-staged"]);
    git(root, &["mv", "old", "new-name"]);
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(root.join("tool"), mode.clone()).unwrap();
    fs::remove_file(root.join("text")).unwrap();
    symlink("edited", root.join("text")).unwrap();
    fs::create_dir_all(root.join("deep/er")).unwrap();
    write(
        "deep/er/näme with space",
        "untracked\r\nno newline at the end",
    );
    fs::write(root.join("bytes"), [0u8, 159, 146, 150, 10, 13]).unwrap();
    write("run.sh", "#!/bin/sh\n");
    fs::set_permissions(root.join("run.sh"), mode).unwrap();
    write("debug.log", "ignored\n");
    uncommitted(root)
}

#[test]
fn uncommitted_changes_of_every_kind_come_along() {
    let mut fx = Fixture::with_scripts(30_000, &[RESPOND; 2]);
    let mut app = App::new(&fx.live);
    let id = session(&fx, &mut app);
    note_dir(&fx, &mut app, id);
    let mess = make_a_mess(&fx);
    let shown = options(&mut app, id);
    assert_eq!(shown.changes_blocked, None);
    let changed = shown.changed;
    assert_eq!(changed as usize, shown.files.len());
    assert!(changed > 10);
    created(&app.act(with_changes(to_new(id, "mobile"))));
    let new = fx.path("mobile");
    assert_eq!(uncommitted(&new), mess);
    assert_eq!(git(&fx.root, &["status", "--porcelain"]), "");
    assert!(!fx.root.join("deep").exists());
    // Ignored files stay.
    assert!(fx.root.join("debug.log").exists() && !new.join("debug.log").exists());
    assert_eq!(copies(&fx), "");
    let divider = format!("main -> mobile ({changed})");
    assert!(story(&fx, id).contains(&divider), "{:?}", story(&fx, id));
    assert_eq!(note_dir(&fx, &mut app, id), new.to_str().unwrap());

    drop(app);
    fx.live.kill9();
    fx.live.start();
    assert!(story(&fx, id).contains(&divider));
    assert_eq!(uncommitted(&new), mess);
}

#[test]
fn changes_are_merged_onto_another_base_and_a_conflict_leaves_everything() {
    let fx = Fixture::with_scripts(30_000, &[RESPOND; 2]);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = session(&fx, &mut app);
    let root = note_dir(&fx, &mut app, id);
    let lines: Vec<String> = (1..=20).map(|n| format!("line {n}\n")).collect();
    let text = |first: &str, last: &str| format!("{first}{}{last}", lines.concat());
    fs::write(fx.root.join("shared"), text("top\n", "end\n")).unwrap();
    git(&fx.root, &["add", "-A"]);
    git(&fx.root, &["commit", "-q", "-m", "shared"]);
    git(&fx.root, &["checkout", "-q", "-b", "base"]);
    fs::write(fx.root.join("shared"), text("top of base\n", "end\n")).unwrap();
    fs::write(fx.root.join("theirs"), "of base\n").unwrap();
    git(&fx.root, &["add", "-A"]);
    git(&fx.root, &["commit", "-q", "-m", "base"]);
    git(&fx.root, &["checkout", "-q", "main"]);
    fs::write(fx.root.join("shared"), text("top\n", "end of mine\n")).unwrap();
    fs::write(fx.root.join("theirs"), "mine\n").unwrap();
    let before = uncommitted(&fx.root);
    let on_base = |name: &str| Action::MoveSession {
        session: id,
        to: MoveTarget::NewBranch {
            name: name.into(),
            base: Some("base".into()),
        },
        with_changes: true,
        go_on: false,
    };
    let op = rampant_client::new_action_id();
    let failed = failure(app.act_as(op, on_base("mobile")));
    assert_eq!(failed.stage, WorktreeStage::Move);
    assert!(
        failed.message.ends_with("starts from in theirs"),
        "{failed:?}"
    );
    assert_eq!(
        (uncommitted(&fx.root), cwd(&fx, id)),
        (before.clone(), root)
    );
    assert_eq!(git(&fx.path("mobile"), &["status", "--porcelain"]), "");
    assert_eq!(copies(&fx), "");
    // Given up, the new worktree goes, and nothing else.
    let attempt = op_row(&app, index, op).unwrap().attempt;
    done(&app.act(Action::DismissWorktreeOp { op, attempt }));
    gone(&mut app, index, op);
    assert!(!fx.path("mobile").exists());
    assert_eq!(uncommitted(&fx.root), before);

    let op = rampant_client::new_action_id();
    failure(app.act_as(op, on_base("mobile")));
    let attempt = op_row(&app, index, op).unwrap().attempt;
    fs::remove_file(fx.root.join("theirs")).unwrap();
    created(&app.act(Action::RetryWorktreeOp { op, attempt }));
    let shared = fs::read_to_string(fx.path("mobile").join("shared")).unwrap();
    assert_eq!(shared, text("top of base\n", "end of mine\n"));
    assert_eq!(
        git(&fx.path("mobile"), &["status", "--porcelain"]).trim(),
        "M shared"
    );
    assert_eq!(git(&fx.root, &["status", "--porcelain"]), "");
}

#[test]
fn a_restart_at_any_step_loses_no_uncommitted_change() {
    // Each on a rampantd of its own, all at once.
    let steps = [("changes-kept", false), ("changes-cleaned", true)];
    std::thread::scope(|scope| {
        for (step, moved) in steps {
            scope.spawn(move || cut_short_at(step, moved));
        }
    });
}

fn cut_short_at(step: &'static str, moved: bool) {
    let mut fx = Fixture::with_scripts(30_000, &[RESPOND; 3]);
    fx.live.kill9();
    fx.live.vars.push(("RAMPANT_TEST_KILL_AT", step));
    fx.live.start();
    let mess = make_a_mess(&fx);
    let new = fx.path("mobile");
    let (id, op) = {
        let mut app = App::new(&fx.live);
        let id = session(&fx, &mut app);
        note_dir(&fx, &mut app, id);
        let op = rampant_client::new_action_id();
        app.client
            .act_with_id(op, with_changes(to_new(id, "mobile")));
        fx.live.wait_exit();
        (id, op)
    };
    assert_ne!(copies(&fx), "", "{step}: a copy is kept");
    if !moved {
        assert_eq!(uncommitted(&fx.root), mess, "{step}");
    }
    fx.live.vars.retain(|(k, _)| *k != "RAMPANT_TEST_KILL_AT");
    fx.live.start();
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    app.wait("the interrupted row", |app| {
        op_row(app, index, op).is_some_and(|r| r.state == WorktreeOpState::Interrupted {})
    });
    let row = op_row(&app, index, op).unwrap();
    assert_eq!(row.moves.unwrap().moved, moved, "{step}");
    assert_eq!(copies(&fx), "", "{step}: settled when rampantd starts");
    let (has, clean) = match moved {
        true => (&new, &fx.root),
        false => (&fx.root, &new),
    };
    assert_eq!(uncommitted(has), mess, "{step}");
    assert_eq!(git(clean, &["status", "--porcelain"]), "", "{step}");
    created(&app.act(Action::RetryWorktreeOp {
        op,
        attempt: row.attempt,
    }));
    assert_eq!(uncommitted(&new), mess, "{step}");
    assert_eq!(git(&fx.root, &["status", "--porcelain"]), "", "{step}");
    assert_eq!(copies(&fx), "", "{step}");
    assert_eq!(note_dir(&fx, &mut app, id), new.to_str().unwrap());
}

#[test]
fn changes_that_cannot_be_written_or_cleared_are_never_lost() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let fx = Fixture::with_scripts(30_000, &[RESPOND; 2]);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = session(&fx, &mut app);
    let root = note_dir(&fx, &mut app, id);
    fs::create_dir(fx.root.join("locked")).unwrap();
    fs::write(fx.root.join("locked/file"), "as it was\n").unwrap();
    git(&fx.root, &["add", "-A"]);
    git(&fx.root, &["commit", "-q", "-m", "locked"]);
    fs::write(fx.root.join("a-first"), "goes back\n").unwrap();
    fs::write(fx.root.join("locked/file"), "changed\n").unwrap();
    let before = uncommitted(&fx.root);
    // The new checkout's directory takes no file.
    let hook = fx.root.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\n[ -d locked ] && chmod 555 locked\nexit 0\n",
    )
    .unwrap();
    mode(&hook, 0o755);
    let op = rampant_client::new_action_id();
    let failed = failure(app.act_as(op, with_changes(to_new(id, "mobile"))));
    assert!(failed.message.contains("locked/file"), "{failed:?}");
    let new = fx.path("mobile");
    assert_eq!(
        (uncommitted(&fx.root), cwd(&fx, id)),
        (before.clone(), root)
    );
    assert_eq!(git(&new, &["status", "--porcelain"]), "");
    assert_eq!(copies(&fx), "");

    // The new one takes them now, and the old one doesn't let them go.
    mode(&new.join("locked"), 0o755);
    mode(&fx.root.join("locked"), 0o555);
    let attempt = op_row(&app, index, op).unwrap().attempt;
    created(&app.act(Action::RetryWorktreeOp { op, attempt }));
    assert_eq!(uncommitted(&new), before);
    let kept = fs::read_to_string(fx.root.join("locked/file")).unwrap();
    mode(&fx.root.join("locked"), 0o755);
    assert_eq!(kept, "changed\n");
    assert_eq!(cwd(&fx, id), new.to_str().unwrap());
    assert_eq!(copies(&fx), "");
}

#[test]
fn what_cannot_move_or_come_along_is_refused_with_the_reason() {
    let fx = Fixture::with_scripts(30_000, &[RESPOND; 3]);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    created(&app.act(fx.create("other", false)));
    let id = session(&fx, &mut app);
    note_dir(&fx, &mut app, id);
    git(&fx.root, &["branch", "taken"]);
    assert_eq!(
        refused(app.act(to_new(id, "taken"))),
        "there is a branch taken already"
    );
    assert_eq!(
        refused(app.act(to_path(id, &fx.root))),
        "it is in that worktree already"
    );
    assert!(refused(app.act(to_path(id, &fx.dir))).starts_with("the project has no worktree at"));
    assert_eq!(
        refused(app.act(going_on(to_new(id, "new")))),
        "it has no running turn to go on from"
    );
    assert_eq!(
        refused(app.act(with_changes(to_path(id, &fx.path("other"))))),
        "uncommitted changes only come along to a new worktree"
    );
    let blocked = |app: &mut App, why: &str| {
        assert_eq!(options(app, id).changes_blocked.as_deref(), Some(why));
        assert_eq!(
            refused(app.act(with_changes(to_new(id, "new")))),
            format!("the uncommitted changes can't come along: {why}")
        );
    };
    fs::write(fx.root.join("README"), "mine\n").unwrap();
    let neighbour = session(&fx, &mut app);
    turn_until(&fx, &mut app, index, neighbour, "end-turn");
    blocked(&mut app, "another agent is at work there");
    fx.touch("end-turn");
    idle(&fx, neighbour);
    fs::create_dir(fx.root.join("nested")).unwrap();
    git(&fx.root.join("nested"), &["init", "-q"]);
    let nested = options(&mut app, id).changes_blocked.unwrap();
    assert!(nested.contains("nested"), "{nested}");
    fs::remove_dir_all(fx.root.join("nested")).unwrap();
    git(&fx.root, &["commit", "-q", "-am", "mine"]);
    git(&fx.root, &["checkout", "-q", "-b", "side", "HEAD~1"]);
    fs::write(fx.root.join("README"), "other\n").unwrap();
    git(&fx.root, &["commit", "-q", "-am", "other"]);
    // It ends in a conflict. Git starts no merge without an identity.
    let merge = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["merge", "-q", "main"])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    assert_eq!(merge.status.code(), Some(1), "{merge:?}");
    blocked(&mut app, "a merge is under way there");
    assert!(!fx.path("new").exists());
}
