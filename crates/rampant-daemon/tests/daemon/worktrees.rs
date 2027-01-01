//! Worktree operations end to end: a real rampantd creating, removing and
//! restoring worktrees of a disposable repository whose `.rampant.yaml`
//! runs its hooks through a recording `hook_shell`.

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rampant_client::ctl::{Request as Ctl, Response};
use rampant_client::{TopicHandle, View};
use rampant_daemon::worktree::NAMING_BIN_ENV;
use rampant_model::{ActionId, SessionId};
use rampant_protocol::{
    ActResult, Action, ClientKind, Created, FetchBody, FetchReq, Hold, ProjectId, Rejection,
    RemovalPolicy, RemovedBranch, Row, SendMode, SetupStage, TerminalLifecycle, TerminalRow, Topic,
    WorktreeAgentState, WorktreeFailure, WorktreeOpKind, WorktreeOpRow, WorktreeOpState,
    WorktreeRef, WorktreeStage,
};
use support::app::App;
use support::live::{Live, link_script};
use support::wait_until;

/// Logs each call, then runs the command with sh.
const RECORDER: &str = r#"#!/bin/sh
printf '%s|%s|%s|%s|%s\n' "$(printf '%s\n' "$2" | head -n 1)" "$(pwd -P)" "$RAMPANT_HANDLE" "$RAMPANT_WORKTREE" "$RAMPANT_PROJECT_ROOT" >> "$(dirname "$0")/calls"
exec sh -c "$2"
"#;

/// Hooks by the branch's prefix: `fail-` fails unless `ok` is in the
/// project, `gate-` waits for `release` beside it, `slow-` outlasts any
/// timeout; every branch gets the first hook. Removing a `hold-` one
/// waits for `release` in its second `pre_remove` hook.
const HOOKS: &str = r#"post_create:
  - echo "hello from $RAMPANT_HANDLE"
  - |
    case "$RAMPANT_HANDLE" in
      fail-*) test -e "$RAMPANT_PROJECT_ROOT/ok" || { echo installing; exit 3; } ;;
      gate-*)
        echo $$ > "$RAMPANT_PROJECT_ROOT/../hook.pid"
        echo waiting
        while [ ! -e "$RAMPANT_PROJECT_ROOT/../release" ]; do sleep 0.05; done ;;
      slow-*) echo started; sleep 60 ;;
    esac
pre_remove:
  - echo "removing $RAMPANT_HANDLE"
  - |
    case "$RAMPANT_HANDLE" in
      hold-*)
        echo $$ > "$RAMPANT_PROJECT_ROOT/../remove.pid"
        while [ ! -e "$RAMPANT_PROJECT_ROOT/../release" ]; do sleep 0.05; done ;;
    esac
"#;

pub(crate) struct Fixture {
    pub(crate) live: Live,
    /// Holds the repository, its worktrees and the recorder.
    pub(crate) dir: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) project: ProjectId,
    _tmp: tempfile::TempDir,
}

/// Stands in for `claude` naming a branch: logs its last argument, the
/// task, waits while `name-gate` exists and answers what `name` holds.
/// Removing the fixture directory also releases a cancelled namer.
const NAMER: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
for last; do :; done
printf '%s\n' "$last" >> "$dir/named"
while [ -e "$dir/name-gate" ]; do sleep 0.05; done
cat "$dir/name"
"#;

impl Fixture {
    fn new(timeout_ms: u64) -> Self {
        Self::with(timeout_ms, "", &[])
    }

    /// With `extra` added to the project's `.rampant.yaml`.
    fn with_config(timeout_ms: u64, extra: &str) -> Self {
        Self::with(timeout_ms, extra, &[])
    }

    /// Agents play `scripts`, one per run started; shells are `/bin/sh`.
    pub(crate) fn with_scripts(timeout_ms: u64, scripts: &[&str]) -> Self {
        Self::with(timeout_ms, "", scripts)
    }

    fn with(timeout_ms: u64, extra: &str, scripts: &[&str]) -> Self {
        Self::with_hooks(timeout_ms, HOOKS, extra, scripts)
    }

    /// With `hooks` in place of [`HOOKS`].
    fn with_hooks(timeout_ms: u64, hooks: &str, extra: &str, scripts: &[&str]) -> Self {
        Self::build(timeout_ms, hooks, extra, scripts, None)
    }

    /// A repository on GitHub, known to rampantd as such, on a machine with
    /// no `gh`.
    fn on_github(timeout_ms: u64) -> Self {
        let fx = Self::build(timeout_ms, HOOKS, "", &[], Some(GITHUB_REMOTE));
        let mut app = App::new(&fx.live);
        let index = app.subscribe(Topic::Index {});
        app.wait("its repository", |app| {
            index_rows(app, index)
                .iter()
                .any(|r| matches!(r, Row::Project(p) if p.github.is_some()))
        });
        fx
    }

    fn build(
        timeout_ms: u64,
        hooks: &str,
        extra: &str,
        scripts: &[&str],
        remote: Option<&str>,
    ) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(tmp.path()).unwrap();
        let recorder = dir.join("recorder");
        link_script(&recorder, RECORDER);
        let namer = dir.join("namer");
        link_script(&namer, NAMER);
        fs::write(dir.join("name"), "Fix Login Page\n").unwrap();
        let root = dir.join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        fs::write(
            root.join(".rampant.yaml"),
            rampant_worktree::workmux::convert(&format!("{hooks}{extra}"), None)
                .unwrap()
                .project,
        )
        .unwrap();
        fs::write(root.join("README"), "hello\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        if let Some(url) = remote {
            git(&root, &["remote", "add", "origin", url]);
        }
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let live = Live::with_config(
            scripts,
            &[
                (NAMING_BIN_ENV, leak(namer.to_string_lossy().into_owned())),
                // Pi can't start, whatever the machine has installed.
                (rampant_pi::launch::BIN_ENV, "/nonexistent/pi"),
                (rampant_daemon::publish::pr::GH_BIN_ENV, "/nonexistent/gh"),
                ("RAMPANT_TEST_PR_UNIT_MS", "10"),
                // Refs are read again every 200 ms.
                ("RAMPANT_TEST_PR_PROBE_MS", "200"),
            ],
            &format!(
                "terminal: {{ shell: /bin/sh }}\nworktree: {{ hook_timeout: {timeout_ms}ms, hook_shell: ['{}', -c] }}\n",
                recorder.display()
            ),
        );
        let project = match live.ctl(Ctl::ProjectAdd {
            path: root.clone(),
            name: None,
        }) {
            Response::ProjectAdded { project_id, .. } => ProjectId(project_id),
            other => panic!("{other:?}"),
        };
        Self {
            live,
            dir,
            root,
            project,
            _tmp: tmp,
        }
    }

    pub(crate) fn create(&self, name: &str, agent: bool) -> Action {
        Action::CreateWorktree {
            start: None,
            project: self.project.clone(),
            name: name.into(),
            base: None,
            pr: None,
            prompt: agent.then(|| "go".to_owned()),
            attachments: Vec::new(),
            agent,
            harness: rampant_model::Harness::Claude,
            from: None,
            model: None,
            effort: None,
            issue: None,
            issue_title: None,
            mode: None,
            last_picked: false,
        }
    }

    pub(crate) fn path(&self, handle: &str) -> PathBuf {
        self.dir.join("repo__worktrees").join(handle)
    }

    pub(crate) fn worktree(&self, handle: &str) -> WorktreeRef {
        WorktreeRef {
            project: self.project.clone(),
            path: self.path(handle).to_string_lossy().into_owned(),
        }
    }

    /// Each hook call: command, cwd, handle, worktree path, project root.
    pub(crate) fn calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('|').map(str::to_owned).collect())
            .collect()
    }

    /// The session's current run, if one started.
    pub(crate) fn run_of(&self, session: SessionId) -> Option<String> {
        self.live
            .env
            .db()
            .query_row(
                "SELECT current_run FROM sessions WHERE session_id = ?1",
                [session.to_string()],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// The texts of the session's queued prompts, in order.
    pub(crate) fn queued(&self, session: SessionId) -> Vec<String> {
        let db = self.live.env.db();
        let mut stmt = db
            .prepare(
                "SELECT text FROM prompts WHERE session_id = ?1 AND status = 'queued' \
                 ORDER BY seq",
            )
            .unwrap();
        stmt.query_map([session.to_string()], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The snapshot refs in the repository.
    fn snapshot_refs(&self) -> Vec<String> {
        git(
            &self.root,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/rampant/removed/",
            ],
        )
        .lines()
        .map(str::to_owned)
        .collect()
    }

    /// The prompts the stand-in namer was asked about.
    fn named(&self) -> String {
        fs::read_to_string(self.dir.join("named")).unwrap_or_default()
    }

    fn sessions(&self) -> i64 {
        self.live
            .env
            .db()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    }
}

impl Drop for Fixture {
    /// A gated hook orphaned by a failed test finishes.
    fn drop(&mut self) {
        let _ = fs::write(self.dir.join("release"), "");
    }
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

pub(crate) fn failure(result: ActResult) -> WorktreeFailure {
    match result {
        ActResult::Rejected {
            reason: Rejection::WorktreeFailed(failure),
        } => failure,
        other => panic!("not a worktree failure: {other:?}"),
    }
}

pub(crate) fn created(result: &ActResult) -> (String, Option<SessionId>) {
    match result {
        ActResult::Done {
            created: Some(Created::Worktree { path, session, .. }),
            ..
        } => (path.clone(), *session),
        other => panic!("not a created worktree: {other:?}"),
    }
}

pub(crate) fn done(result: &ActResult) {
    assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
}

/// The index's rows; none before its snapshot.
pub(crate) fn index_rows(app: &App, index: TopicHandle) -> Vec<Row> {
    match app.store.get(index).map(|t| &t.view) {
        Some(View::Index(rows)) => rows.values().cloned().collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn op_row(app: &App, index: TopicHandle, id: ActionId) -> Option<WorktreeOpRow> {
    index_rows(app, index).into_iter().find_map(|r| match r {
        Row::WorktreeOp(o) if o.id == id => Some(*o),
        _ => None,
    })
}

fn indexed(app: &App, index: TopicHandle, path: &str) -> bool {
    index_rows(app, index)
        .iter()
        .any(|r| matches!(r, Row::Worktree(w) if w.path == path))
}

pub(crate) fn inspect(
    app: &mut App,
    worktree: WorktreeRef,
) -> rampant_protocol::WorktreeInspection {
    match app.fetch(FetchReq::InspectWorktree { worktree }) {
        Ok(FetchBody::InspectWorktree { inspection }) => *inspection,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_new_worktree_runs_its_hooks_and_is_indexed_with_its_session() {
    let fx = Fixture::new(30_000);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = rampant_client::new_action_id();
    let result = app.act_as(id, fx.create("feat/One", true));
    let (path, session) = created(&result);
    let wt = fx.path("feat-one");
    assert_eq!(Path::new(&path), wt);
    let session = session.expect("a session was asked for");
    assert!(indexed(&app, index, &path), "the worktree is indexed");
    let summary = app.summary(index, session).expect("the session is indexed");
    assert_eq!(summary.project, Some(fx.project.clone()));
    assert_eq!(
        summary.worktree,
        Some(WorktreeRef {
            project: fx.project.clone(),
            path: path.clone(),
        })
    );
    assert_eq!(op_row(&app, index, id), None, "a finished operation goes");
    // Its first prompt makes its harness the project's last, as a send's
    // would.
    let last: Option<String> = fx
        .live
        .env
        .db()
        .query_row(
            "SELECT last_harness FROM projects WHERE project_id = ?1",
            [&fx.project.0],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last.as_deref(), Some("claude"));

    let calls = fx.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    let wt_s = wt.to_string_lossy();
    assert_eq!(
        calls[0][1..],
        [
            wt_s.to_string(),
            "feat-one".into(),
            wt_s.to_string(),
            fx.root.to_string_lossy().into()
        ]
    );
    assert_eq!(git(&wt, &["branch", "--show-current"]), "feat/One");

    // The same action again returns the stored result without running
    // anything again.
    assert_eq!(app.act_as(id, fx.create("feat/One", true)), result);
    assert_eq!(fx.calls().len(), 2);
    assert_eq!(fx.sessions(), 1);
}

#[test]
fn former_checkout_survives_restart_and_recreates_only_its_own_branch_and_path() {
    let mut fx = Fixture::new(30_000);
    let worktree = fx.worktree("feat-one");
    let branch = "feat/One";
    let session = {
        let mut app = App::new(&fx.live);
        let mut create = fx.create(branch, true);
        if let Action::CreateWorktree { prompt, .. } = &mut create {
            *prompt = None;
        }
        created(&app.act(create)).1.unwrap()
    };
    fx.live.kill9();
    git(&fx.root, &["worktree", "remove", "--force", &worktree.path]);
    fx.live.start();
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let former = |app: &App| {
        index_rows(app, index).into_iter().find_map(|r| match r {
            Row::Project(p) if p.id == fx.project => {
                p.former.into_iter().find(|f| f.path == worktree.path)
            }
            _ => None,
        })
    };
    app.wait("the former checkout", |app| former(app).is_some());
    let f = former(&app).unwrap();
    assert_eq!(f.sessions, [session]);
    assert_eq!(f.branch.as_deref(), Some(branch));
    assert!(!f.removed && !f.available && f.can_recreate);
    let recreate = |branch: &str| Action::RecreateWorktree {
        worktree: worktree.clone(),
        branch: branch.into(),
    };
    failure(app.act(recreate("main")));
    fs::create_dir(&worktree.path).unwrap();
    failure(app.act(recreate(branch)));
    // No explicit project reload.
    app.wait("unlisted folder", |app| {
        former(app).is_some_and(|f| f.available && !f.can_recreate)
    });
    fs::remove_dir(&worktree.path).unwrap();
    git(&fx.root, &["branch", "-D", branch]);
    app.wait("branch deleted", |app| {
        former(app).is_some_and(|f| !f.available && !f.can_recreate)
    });
    git(&fx.root, &["branch", branch]);
    app.wait("branch available", |app| {
        former(app).is_some_and(|f| f.can_recreate)
    });
    let (path, new) = created(&app.act(recreate(branch)));
    assert_eq!(path, worktree.path);
    assert!(new.is_none());
    assert_eq!(git(Path::new(&path), &["branch", "--show-current"]), branch);
    assert_eq!(fx.calls().len(), 2);
    app.wait("original session back", |app| {
        former(app).is_none()
            && app
                .summary(index, session)
                .is_some_and(|s| s.worktree.as_ref() == Some(&worktree))
    });
}

#[test]
fn a_failing_hook_keeps_the_worktree_for_retry_continue_and_dismiss() {
    let fx = Fixture::new(30_000);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = rampant_client::new_action_id();
    let failed = failure(app.act_as(id, fx.create("fail-a", true)));
    assert_eq!(failed.stage, WorktreeStage::Hook);
    assert_eq!(failed.exit_code, Some(3));
    assert!(failed.output.contains("hello from fail-a"), "{failed:?}");
    assert!(failed.output.contains("installing"), "{failed:?}");
    assert!(
        fx.path("fail-a").join("README").exists(),
        "the worktree stays"
    );
    assert_eq!(fx.sessions(), 1, "the session is made with the checkout");
    let row = op_row(&app, index, id).expect("the failed operation stays");
    assert_eq!(row.kind, WorktreeOpKind::Create);
    assert_eq!(row.step, 2);
    assert_eq!(row.steps.len(), 3, "{:?}", row.steps);
    assert!(
        matches!(row.state, WorktreeOpState::Failed { .. }),
        "{row:?}"
    );
    assert!(row.can_continue, "a hook may be skipped");
    let held = row.session.expect("the row names its session");
    assert_eq!(fx.queued(held), ["go"], "the first prompt waits");
    // The session waits on the user, by the run of its setup that failed.
    let stopped = |app: &mut App, what: &str, attempt: Option<ActionId>| {
        let cause = attempt.map(|attempt| format!("setup:{held}:{attempt}"));
        app.wait(what, |app| {
            let row = app.summary(index, held);
            let waits = row.and_then(|s| s.effective_attention).filter(|a| {
                matches!(
                    a.reason,
                    rampant_protocol::AttentionReason::SetupStopped { message: Some(_) }
                )
            });
            waits.map(|a| a.cause_id) == cause
        });
    };
    stopped(&mut app, "the failed setup to need the user", Some(id));
    // A prompt added meanwhile waits behind it.
    done(&app.act(Action::Send {
        session: held,
        text: "and then this".into(),
        attachments: Vec::new(),
        mode: rampant_protocol::SendMode::Queue,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    }));
    assert_eq!(
        app.act(Action::DismissWorktreeOp {
            op: id,
            attempt: id
        }),
        ActResult::Rejected {
            reason: Rejection::Unsupported {}
        },
        "a held session isn't released by forgetting its setup"
    );
    assert_eq!(
        app.act(Action::Archive {
            session: held,
            force: false
        }),
        ActResult::Rejected {
            reason: Rejection::WorktreeBusy {}
        },
        "nor by archiving it"
    );
    // Retry runs the failed hook alone; it fails again, then passes.
    let first_retry = rampant_client::new_action_id();
    let again = failure(app.act_as(
        first_retry,
        Action::RetryWorktreeOp {
            op: id,
            attempt: id,
        },
    ));
    assert_eq!(again.stage, WorktreeStage::Hook);
    assert_eq!(fx.run_of(held), None, "no run starts while setup failed");
    assert_eq!(fx.queued(held), ["go", "and then this"]);
    assert_eq!(op_row(&app, index, id).unwrap().attempt, first_retry);
    stopped(
        &mut app,
        "the failed retry to need the user",
        Some(first_retry),
    );
    // What was sent seeing the first failure doesn't act on the retry's.
    let hooks = fx.calls().len();
    let mut other = App::with_kind(&fx.live, ClientKind::Ctl);
    for stale in [
        Action::RetryWorktreeOp {
            op: id,
            attempt: id,
        },
        Action::ContinueWorktreeOp {
            op: id,
            attempt: id,
        },
        Action::DismissWorktreeOp {
            op: id,
            attempt: id,
        },
        Action::StopWorktreeOp {
            op: id,
            attempt: id,
        },
    ] {
        assert_eq!(
            other.act(stale.clone()),
            ActResult::Rejected {
                reason: Rejection::AlreadyResolved {}
            },
            "{stale:?}"
        );
    }
    assert_eq!(fx.calls().len(), hooks, "nothing ran");
    assert_eq!(op_row(&app, index, id).unwrap().attempt, first_retry);
    assert_eq!(fx.run_of(held), None);
    fs::write(fx.root.join("ok"), "").unwrap();
    let retried = app.act(Action::RetryWorktreeOp {
        op: id,
        attempt: first_retry,
    });
    let (path, session) = created(&retried);
    assert_eq!(Path::new(&path), fx.path("fail-a"));
    assert_eq!(session, Some(held), "the same session, made once");
    assert_eq!(fx.sessions(), 1);
    assert_eq!(op_row(&app, index, id), None);
    stopped(&mut app, "the setup to wait on the user no more", None);
    wait_until("the held prompt to start the agent", || {
        fx.run_of(held).is_some()
    });
    let hellos = fx
        .calls()
        .iter()
        .filter(|c| c[0].starts_with("echo"))
        .count();
    assert_eq!(hellos, 1, "the first hook ran once");
    // The original action's receipt is still its failure.
    assert_eq!(failure(app.act_as(id, fx.create("fail-a", true))), failed);
    fs::remove_file(fx.root.join("ok")).unwrap();

    // Continue skips the failed hook, and lets the prompt go.
    let id = rampant_client::new_action_id();
    failure(app.act_as(id, fx.create("fail-b", true)));
    let held = op_row(&app, index, id).unwrap().session.unwrap();
    assert_eq!(fx.run_of(held), None);
    let continued = app.act(Action::ContinueWorktreeOp {
        op: id,
        attempt: id,
    });
    assert_eq!(
        created(&continued),
        (fx.path("fail-b").to_string_lossy().into(), Some(held))
    );
    wait_until("the prompt to start the agent", || {
        fx.run_of(held).is_some()
    });

    // Dismiss forgets it and keeps the worktree.
    let id = rampant_client::new_action_id();
    failure(app.act_as(id, fx.create("fail-c", false)));
    done(&app.act(Action::DismissWorktreeOp {
        op: id,
        attempt: id,
    }));
    assert_eq!(op_row(&app, index, id), None);
    assert!(fx.path("fail-c").exists());
    assert_eq!(
        app.act(Action::RetryWorktreeOp {
            op: id,
            attempt: id
        }),
        ActResult::Rejected {
            reason: Rejection::NotFound {}
        }
    );
}

#[test]
fn a_repeated_action_id_joins_the_running_operation() {
    let fx = Fixture::new(30_000);
    let action = fx.create("gate-a", true);
    let id = rampant_client::new_action_id();
    let mut first = App::new(&fx.live);
    first.client.act_with_id(id, action.clone());
    wait_until("the hook to start", || fx.dir.join("hook.pid").exists());

    // The connection's later actions don't wait for it.
    let ui = first.act(Action::SetUiState {
        ui_state: "{}".into(),
        profile: None,
    });
    done(&ui);

    let mut second = App::with_kind(&fx.live, ClientKind::Ctl);
    second.client.act_with_id(id, action.clone());
    let mut third = App::with_kind(&fx.live, ClientKind::Ctl);
    assert_eq!(
        third.act_as(id, fx.create("gate-b", true)),
        ActResult::Rejected {
            reason: Rejection::PayloadMismatch {}
        }
    );
    assert_eq!(
        third.act_as(
            id,
            Action::SetUiState {
                ui_state: "{}".into(),
                profile: None,
            }
        ),
        ActResult::Rejected {
            reason: Rejection::PayloadMismatch {}
        }
    );
    assert_eq!(
        third.act(Action::RetryWorktreeOp {
            op: id,
            attempt: id
        }),
        ActResult::Rejected {
            reason: Rejection::WorktreeBusy {}
        }
    );

    fs::write(fx.dir.join("release"), "").unwrap();
    let result = first.ack(id);
    assert_eq!(second.ack(id), result);
    assert!(created(&result).1.is_some());
    assert_eq!(third.act_as(id, action), result);
    assert_eq!(fx.calls().len(), 2);
}

/// Waits for a hook to write its pid to `path`. The shell creates the file
/// before it writes the pid, so the file can exist and still be empty.
pub(crate) fn wait_for_pid(what: &str, path: &Path) -> i32 {
    let mut pid = None;
    wait_until(what, || {
        pid = fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        pid.is_some()
    });
    pid.unwrap()
}

/// Whether `pid` names a live process.
pub(crate) fn alive(pid: i32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .unwrap()
        .success()
}

#[test]
fn a_restart_mid_hook_stops_the_hook_and_interrupts_the_operation() {
    let mut fx = Fixture::new(30_000);
    let action = fx.create("gate-r", true);
    let id = rampant_client::new_action_id();
    let pid = {
        let app = App::new(&fx.live);
        app.client.act_with_id(id, action.clone());
        wait_for_pid("the hook to start", &fx.dir.join("hook.pid"))
    };
    assert!(alive(pid));
    fx.live.kill9();
    fx.live.start();

    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let interrupted = failure(app.act_as(id, action.clone()));
    assert_eq!(interrupted.stage, WorktreeStage::Interrupted);
    assert!(interrupted.message.contains("step 3"), "{interrupted:?}");
    wait_until("the orphaned hook to stop", || !alive(pid));
    app.wait("the interrupted row", |app| {
        op_row(app, index, id).is_some_and(|r| r.state == WorktreeOpState::Interrupted {})
    });
    assert_eq!(fx.sessions(), 1, "made before the hook");
    let held = op_row(&app, index, id).unwrap().session.unwrap();
    // The restart's sweep of queued prompts leaves the held one.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(fx.run_of(held), None);
    assert_eq!(fx.queued(held), ["go"]);

    // Retry runs the interrupted hook again and lets the prompt go.
    fs::write(fx.dir.join("release"), "").unwrap();
    let retried = app.act(Action::RetryWorktreeOp {
        op: id,
        attempt: id,
    });
    assert_eq!(created(&retried).1, Some(held));
    assert_eq!(fx.sessions(), 1);
    wait_until("the prompt to start the agent", || {
        fx.run_of(held).is_some()
    });
    assert_eq!(failure(app.act_as(id, action)), interrupted);
}

/// The snapshots "Recently removed" lists.
fn removed_list(app: &mut App, fx: &Fixture) -> Vec<String> {
    match app.fetch(FetchReq::RemovedWorktrees {
        project: fx.project.clone(),
        landed: false,
    }) {
        Ok(FetchBody::RemovedWorktrees { snapshots, .. }) => {
            snapshots.into_iter().map(|s| s.snapshot).collect()
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_restart_mid_removal_forgets_it_so_it_is_inspected_again() {
    let mut fx = Fixture::new(30_000);
    let worktree = fx.worktree("hold-r");
    let id = rampant_client::new_action_id();
    let (action, pid) = {
        let mut app = App::new(&fx.live);
        created(&app.act(fx.create("hold-r", false)));
        let shown = inspect(&mut app, worktree.clone());
        let action = Action::RemoveWorktree {
            worktree: worktree.clone(),
            token: shown.token.unwrap(),
            delete_branch: false,
            policy: RemovalPolicy::Manual {
                allow_processes: false,
            },
        };
        app.client.act_with_id(id, action.clone());
        let pid = wait_for_pid("the pre_remove hook to start", &fx.dir.join("remove.pid"));
        // The step names the hook by its first line, the row has all of it.
        let index = app.subscribe(Topic::Index {});
        app.wait("the hook's whole command", |app| {
            let hook = op_row(app, index, id).and_then(|row| row.hook);
            hook.is_some_and(|h| h.starts_with("case ") && h.trim_end().ends_with("esac"))
        });
        // Its snapshot is taken, but the worktree isn't removed yet.
        assert_eq!(fx.snapshot_refs().len(), 1);
        assert!(removed_list(&mut app, &fx).is_empty());
        (action, pid)
    };
    fx.live.kill9();
    fx.live.start();

    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let wt = fx.path("hold-r");
    app.wait("the worktree indexed", |app| {
        indexed(app, index, &wt.to_string_lossy())
    });
    let interrupted = failure(app.act_as(id, action));
    assert_eq!(interrupted.stage, WorktreeStage::Interrupted);
    wait_until("the orphaned hook to stop", || !alive(pid));
    assert_eq!(op_row(&app, index, id), None, "nothing to retry");
    assert!(wt.exists());
    // The worktree is as its snapshot holds it, so the snapshot is gone.
    assert!(fx.snapshot_refs().is_empty());
    assert!(removed_list(&mut app, &fx).is_empty());

    // Removing it again starts from a new inspection.
    fs::write(fx.dir.join("release"), "").unwrap();
    let shown = inspect(&mut app, worktree.clone());
    let removed = app.act(Action::RemoveWorktree {
        worktree,
        token: shown.token.unwrap(),
        delete_branch: false,
        policy: RemovalPolicy::Manual {
            allow_processes: false,
        },
    });
    assert!(
        matches!(
            removed,
            ActResult::Done {
                created: Some(Created::Removed { .. }),
                ..
            }
        ),
        "{removed:?}"
    );
    assert!(!wt.exists());
}

#[test]
fn removal_checks_the_inspection_snapshots_and_restores() {
    let fx = Fixture::new(30_000);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    created(&app.act(fx.create("topic", false)));
    let wt = fx.path("topic");
    git(&wt, &["commit", "-q", "--allow-empty", "-m", "unpushed"]);
    fs::write(wt.join("README"), "edited\n").unwrap();
    fs::write(wt.join("notes.md"), "draft\n").unwrap();

    let shown = inspect(&mut app, fx.worktree("topic"));
    assert_eq!(shown.changed, ["README"]);
    assert_eq!(shown.untracked, ["notes.md"]);
    assert_eq!(
        shown.unpushed_count, 1,
        "main keeps the first commit, which no remote has either"
    );
    assert_eq!(shown.branch.as_deref(), Some("topic"));

    // A file written after the inspection stops the removal.
    fs::write(wt.join("late.txt"), "late\n").unwrap();
    let remove = |token: String| Action::RemoveWorktree {
        worktree: fx.worktree("topic"),
        token,
        delete_branch: true,
        policy: RemovalPolicy::Manual {
            allow_processes: false,
        },
    };
    // The stale removal answers with a new inspection to confirm instead.
    let shown = match app.act(remove(shown.token.clone().unwrap())) {
        ActResult::Rejected {
            reason:
                Rejection::WorktreeChanged {
                    changes,
                    inspection: Some(inspection),
                    snapshot,
                },
        } => {
            assert_eq!(changes, ["files changed"]);
            assert_eq!(snapshot, None);
            assert_eq!(inspection.untracked, ["late.txt", "notes.md"]);
            *inspection
        }
        other => panic!("{other:?}"),
    };
    assert!(wt.join("late.txt").exists());

    let id = rampant_client::new_action_id();
    let removed = app.act_as(id, remove(shown.token.unwrap()));
    let ActResult::Done {
        created:
            Some(Created::Removed {
                snapshot,
                branch,
                config_error: None,
            }),
        ..
    } = removed
    else {
        panic!("{removed:?}");
    };
    assert!(
        snapshot.starts_with("refs/rampant/removed/topic-"),
        "{snapshot}"
    );
    assert_eq!(
        branch,
        RemovedBranch::Deleted {
            name: "topic".into()
        }
    );
    assert!(!wt.exists());
    assert!(!indexed(&app, index, &wt.to_string_lossy()));
    assert_eq!(op_row(&app, index, id), None);
    assert!(
        fx.calls()
            .iter()
            .any(|c| c[0] == "echo \"removing $RAMPANT_HANDLE\""),
        "{:?}",
        fx.calls()
    );

    let listed = match app.fetch(FetchReq::RemovedWorktrees {
        project: fx.project.clone(),
        landed: false,
    }) {
        Ok(FetchBody::RemovedWorktrees { snapshots, .. }) => snapshots,
        other => panic!("{other:?}"),
    };
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].snapshot, snapshot);
    assert_eq!(listed[0].branch.as_deref(), Some("topic"));
    assert!(!listed[0].landed, "not asked");

    // Asked, rampantd tells it from one that held nothing of its own.
    created(&app.act(fx.create("plain", false)));
    let shown = inspect(&mut app, fx.worktree("plain"));
    app.act(Action::RemoveWorktree {
        worktree: fx.worktree("plain"),
        token: shown.token.unwrap(),
        delete_branch: true,
        policy: RemovalPolicy::Manual {
            allow_processes: false,
        },
    });
    match app.fetch(FetchReq::RemovedWorktrees {
        project: fx.project.clone(),
        landed: true,
    }) {
        Ok(FetchBody::RemovedWorktrees { snapshots, base }) => {
            let told: Vec<_> = (snapshots.iter())
                .map(|s| (s.branch.as_deref().unwrap(), s.landed))
                .collect();
            assert_eq!(told, [("plain", true), ("topic", false)]);
            assert_eq!(base.as_deref(), Some("main"));
        }
        other => panic!("{other:?}"),
    }

    let restored = app.act(Action::RestoreWorktree {
        project: fx.project.clone(),
        snapshot: snapshot.trim_start_matches("refs/rampant/removed/").into(),
    });
    let (path, _) = created(&restored);
    let back = Path::new(&path);
    assert_eq!(back, wt, "the branch name was free again");
    assert_eq!(fs::read_to_string(back.join("README")).unwrap(), "edited\n");
    assert_eq!(fs::read_to_string(back.join("late.txt")).unwrap(), "late\n");
    assert_eq!(git(back, &["log", "-1", "--format=%s"]), "unpushed");
}

fn create_unnamed(fx: &Fixture, prompt: Option<&str>) -> Action {
    Action::CreateWorktree {
        start: None,
        project: fx.project.clone(),
        name: String::new(),
        base: None,
        pr: None,
        prompt: prompt.map(str::to_owned),
        attachments: Vec::new(),
        agent: true,
        harness: rampant_model::Harness::Claude,
        from: None,
        model: None,
        effort: None,
        issue: None,
        issue_title: None,
        mode: None,
        last_picked: false,
    }
}

#[test]
fn an_unnamed_worktree_is_named_from_its_prompt_before_the_agent_starts() {
    let fx = Fixture::new(30_000);
    fs::write(fx.dir.join("name-gate"), "").unwrap();
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = rampant_client::new_action_id();
    app.client
        .act_with_id(id, create_unnamed(&fx, Some("Fix the login page")));
    // Setup is done but naming isn't: the agent waits on the temporary
    // branch.
    app.wait("the naming step", |app| {
        op_row(app, index, id).is_some_and(|r| {
            r.steps.get(r.step as usize).map(String::as_str) == Some("Name the branch")
        })
    });
    let row = op_row(&app, index, id).unwrap();
    // The generator was slower than the wait: the branch is temporary.
    let temporary = row.branch.clone().unwrap();
    assert!(
        rampant_worktree::create::is_temporary(&temporary),
        "{temporary}"
    );
    let session = row.session.expect("the session exists during setup");
    assert_eq!(fx.run_of(session), None);
    let wt = Path::new(&row.path).to_path_buf();
    assert!(wt.ends_with(&temporary));
    assert_eq!(git(&wt, &["branch", "--show-current"]), temporary);

    // Stop while naming ends setup there and keeps the prompt waiting.
    let mut ctl = App::with_kind(&fx.live, ClientKind::Ctl);
    done(&ctl.act(Action::StopWorktreeOp {
        op: id,
        attempt: id,
    }));
    assert_eq!(failure(app.ack(id)).stage, WorktreeStage::Stopped);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(fx.run_of(session), None);
    assert_eq!(git(&wt, &["branch", "--show-current"]), temporary);

    fs::remove_file(fx.dir.join("name-gate")).unwrap();
    let (path, made) = created(&app.act(Action::RetryWorktreeOp {
        op: id,
        attempt: id,
    }));
    assert_eq!(made, Some(session));
    assert_eq!(Path::new(&path), wt, "the directory keeps its name");
    assert_eq!(git(&wt, &["branch", "--show-current"]), "fix-login-page");
    assert!(fx.named().contains("Fix the login page"), "{}", fx.named());
    wait_until("the agent to start", || fx.run_of(session).is_some());

    // A typed name isn't asked about.
    let before = fx.named();
    created(&app.act(fx.create("typed", true)));
    assert_eq!(fx.named(), before);
    assert_eq!(
        git(&fx.path("typed"), &["branch", "--show-current"]),
        "typed"
    );
}

/// Stands in for `origin`'s end of a fetch: logs each call, waits for
/// `answer` beside it, then fails while `refuse` is there.
const UPLOAD_PACK: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
echo asked >> "$dir/asked"
while [ ! -e "$dir/answer" ]; do sleep 0.02; done
[ -e "$dir/refuse" ] && { echo "fatal: no route" >&2; exit 1; }
exec git upload-pack "$@"
"#;

impl Fixture {
    /// With an `origin` that answers a fetch once told to, and has a
    /// branch `name` this repository never fetched. Its `asked` counts
    /// from here.
    pub(crate) fn with_origin(extra: &str, name: &str) -> Self {
        let fx = Self::with_config(30_000, extra);
        let origin = fx.dir.join("origin.git");
        let pack = fx.dir.join("upload-pack");
        link_script(&pack, UPLOAD_PACK);
        git(&fx.dir, &["init", "-q", "--bare", "origin.git"]);
        let url = origin.to_str().unwrap();
        fx.push_unseen(name);
        git(&fx.root, &["remote", "add", "origin", url]);
        let pack = pack.to_str().unwrap();
        git(&fx.root, &["config", "remote.origin.uploadpack", pack]);
        fx
    }

    /// Gives `origin` a branch `name` without this repository noting it.
    fn push_unseen(&self, name: &str) {
        let head = format!("HEAD:refs/heads/{name}");
        git(&self.root, &["push", "-q", "../origin.git", &head]);
        // Git notes a push to a remote's own address.
        let noted = format!("refs/remotes/origin/{name}");
        git(&self.root, &["update-ref", "-d", &noted]);
    }

    pub(crate) fn touch(&self, name: &str) {
        fs::write(self.dir.join(name), "").unwrap();
    }

    /// Sends the create of `branch` and waits until its worktree, without
    /// its files yet, has what it opens with.
    fn open(&self, app: &mut App, index: TopicHandle, branch: &str, agent: bool) -> ActionId {
        let id = rampant_client::new_action_id();
        app.client.act_with_id(id, self.create(branch, agent));
        app.wait("the worktree to be there", |app| {
            op_row(app, index, id).is_some_and(|r| r.placed && r.session.is_some() == agent)
        });
        id
    }

    fn stop(&self, app: &mut App, op: ActionId) {
        done(&app.act(Action::StopWorktreeOp { op, attempt: op }));
    }

    fn worktrees(&self) -> usize {
        let listed = git(&self.root, &["worktree", "list", "--porcelain"]);
        listed.matches("worktree ").count()
    }
}

const PANES: &str = "panes:\n  - command: <agent>\n    focus: true\n  - command: sleep 97\n    \
                     split: horizontal\n  - split: vertical\n";

#[test]
fn a_branch_opens_at_once_and_its_panes_start_as_its_setup_allows() {
    let fx = Fixture::with_origin(PANES, "gate-topic");
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let workspace = app.subscribe(Topic::Workspace {});
    let id = fx.open(&mut app, index, "origin/gate-topic", true);
    let op = op_row(&app, index, id).unwrap();
    assert_eq!(op.branch.as_deref(), Some("gate-topic"));
    let origin = SetupStage::Fetch {
        remote: "origin".into(),
    };
    assert_eq!(op.stage, Some(origin));
    let session = op.session.unwrap();
    let worktree = fx.worktree("gate-topic");
    app.wait("its tab, laid out", |app| {
        matches!(&app.store.get(workspace).map(|t| &t.view),
            Some(View::Workspace(w)) if w.layouts.get(&worktree)
                .is_some_and(|l| l.windows.iter().any(|w| w.root.leaves().len() == 3)))
    });
    app.wait("the terminals", |app| terminals(app, index).len() == 2);
    let of = |app: &App, command: bool| {
        let mut rows = terminals(app, index).into_iter();
        rows.find(|t| t.command.is_some() == command).unwrap()
    };
    let (command, shell) = (of(&app, true), of(&app, false));
    for t in [&command, &shell] {
        assert_eq!(t.lifecycle, TerminalLifecycle::Waiting {});
        let start = Action::StartTerminal { terminal: t.id };
        let busy = ActResult::Rejected {
            reason: Rejection::WorktreeBusy {},
        };
        assert_eq!(app.act(start), busy, "it has no files to run in");
    }
    assert_eq!(fx.queued(session), ["go"]);
    assert_eq!(fx.run_of(session), None);

    // With its files there the shell starts. The command waits on.
    fx.touch("answer");
    wait_for_pid("the hook to start", &fx.dir.join("hook.pid"));
    let running = TerminalLifecycle::Running {};
    app.wait("the shell", |app| of(app, false).lifecycle == running);
    // The shell can start before the hook's stage reaches the index.
    app.wait("the hook in the index", |app| {
        op_row(app, index, id).is_some_and(|op| op.stage == Some(SetupStage::Hook {}))
    });
    assert_eq!(of(&app, true).lifecycle, TerminalLifecycle::Waiting {});
    let op = op_row(&app, index, id).unwrap();
    assert!(!op.placed);
    assert_eq!(op.stage, Some(SetupStage::Hook {}));
    let path = fx.path("gate-topic");
    assert!(path.join("README").exists());
    assert_eq!(git(&path, &["branch", "--show-current"]), "gate-topic");
    assert_eq!(fx.run_of(session), None, "the prompt waits for the setup");
    let asked = fs::read_to_string(fx.dir.join("asked")).unwrap();
    assert_eq!(asked.lines().count(), 1, "one fetch, and nothing before it");

    // Started by hand, the command is on its own.
    let start = Action::StartTerminal {
        terminal: command.id,
    };
    done(&app.act(start.clone()));
    app.wait("the command", |app| of(app, true).lifecycle == running);
    let again = ActResult::Rejected {
        reason: Rejection::AlreadyResolved {},
    };
    assert_eq!(app.act(start), again);

    fx.touch("release");
    app.wait("the setup to end", |app| op_row(app, index, id).is_none());
    wait_until("the prompt to start the agent", || {
        fx.run_of(session).is_some()
    });
}

#[test]
fn stopping_before_the_files_are_there_undoes_it_and_keeps_the_prompt() {
    let fx = Fixture::with_origin(PANES, "topic");
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = fx.open(&mut app, index, "origin/topic", true);
    let session = op_row(&app, index, id).unwrap().session.unwrap();
    fx.stop(&mut app, id);
    app.wait("the operation to go", |app| {
        op_row(app, index, id).is_none() && terminals(app, index).is_empty()
    });
    assert_eq!(fx.worktrees(), 1);
    assert!(!fx.path("topic").exists());
    assert_eq!(git(&fx.root, &["branch", "--list", "topic"]), "");
    assert_eq!(
        git(&fx.root, &["branch", "--list", "rampant-opening-*"]),
        ""
    );
    // What was asked of its agent isn't lost.
    assert!(archived(&fx, session));
    assert_eq!(fx.run_of(session), None);
    let stashed: i64 = (fx.live.env.db())
        .query_row(
            "SELECT count(*) FROM draft_stash WHERE session_id = ?1",
            [session.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stashed, 1);

    // A shell alone leaves nothing.
    let sessions = fx.sessions();
    let id = fx.open(&mut app, index, "origin/topic", false);
    fx.stop(&mut app, id);
    app.wait("the operation to go", |app| {
        op_row(app, index, id).is_none()
    });
    assert_eq!((fx.worktrees(), fx.sessions()), (1, sessions));

    // The branch opens as if never tried.
    fx.touch("answer");
    created(&app.act(fx.create("origin/topic", false)));
}

fn terminals(app: &App, index: TopicHandle) -> Vec<TerminalRow> {
    let rows = index_rows(app, index).into_iter();
    rows.filter_map(|r| match r {
        Row::Terminal(t) => Some(t),
        _ => None,
    })
    .collect()
}

const SYSTEM: &str = r#"{"type":"system","subtype":"init","cwd":"/tmp/project","session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915","tools":["Bash"],"model":"claude-haiku-5-5","permissionMode":"default","uuid":"0e7d9a51-3b6f-4c22-8f14-6a0b9d2c7e31"}"#;
const USER: &str = r#"{"type":"user","session_id":"","parent_tool_use_id":null,"uuid":"00000000-0000-4000-8000-000000000001","message":{"role":"user","content":"one"}}"#;
const ECHO: &str = r#"{"type":"user","message":{"role":"user","content":"one"},"session_id":"3f6c2a8e-5b1d-4e7a-9c30-8d2f61b4a915","parent_tool_use_id":null,"uuid":"00000000-0000-4000-8000-000000000001","isReplay":true}"#;

/// An agent that takes the prompt "one", starts a `sleep` in its group
/// and works on it until killed.
pub(crate) fn mid_turn() -> String {
    [
        format!(">>> {USER}"),
        SYSTEM.to_owned(),
        ECHO.to_owned(),
        "### spawn-child".to_owned(),
        "### hang".to_owned(),
    ]
    .join("\n")
        + "\n"
}

fn removed(result: &ActResult) {
    assert!(
        matches!(
            result,
            ActResult::Done {
                created: Some(Created::Removed { .. }),
                ..
            }
        ),
        "{result:?}"
    );
}

fn changed(result: ActResult) -> (Vec<String>, rampant_protocol::WorktreeInspection) {
    match result {
        ActResult::Rejected {
            reason:
                Rejection::WorktreeChanged {
                    changes,
                    inspection: Some(inspection),
                    ..
                },
        } => (changes, *inspection),
        other => panic!("not a changed worktree: {other:?}"),
    }
}

pub(crate) fn archived(fx: &Fixture, session: SessionId) -> bool {
    fx.live
        .env
        .db()
        .query_row(
            "SELECT 1 FROM dispositions WHERE session_id = ?1 AND kind = 'archived'",
            [session.to_string()],
            |_| Ok(()),
        )
        .is_ok()
}

#[test]
fn removal_archives_its_agents_closes_its_terminals_and_fences_new_starts() {
    let script = mid_turn();
    let fx = Fixture::with_scripts(30_000, &[&script]);
    let mut app = App::new(&fx.live);
    let made = app.act(Action::CreateWorktree {
        start: None,
        project: fx.project.clone(),
        name: "hold-agent".into(),
        base: None,
        pr: None,
        prompt: Some("one".into()),
        attachments: Vec::new(),
        agent: true,
        harness: rampant_model::Harness::Claude,
        from: None,
        model: None,
        effort: None,
        issue: None,
        issue_title: None,
        mode: None,
        last_picked: false,
    });
    let (path, session) = created(&made);
    let session = session.expect("an agent");
    let wt = PathBuf::from(&path);
    let worktree = fx.worktree("hold-agent");
    fs::write(wt.join("README"), "dirty\n").unwrap();
    let mut shown = inspect(&mut app, worktree.clone());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !matches!(
        shown.agents.first().map(|a| a.state),
        Some(WorktreeAgentState::Working {})
    ) {
        if Instant::now() >= deadline {
            let tail = fx.live.tail(&session.to_string());
            panic!("the agent never worked: {shown:?}\n{tail:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
        shown = inspect(&mut app, worktree.clone());
    }
    assert_eq!(shown.agents.len(), 1);
    assert_eq!(shown.agents[0].session, session);
    assert!(shown.terminals.is_empty());
    // The agent and its sleep are its own, not left running.
    assert_eq!(shown.processes, [], "{shown:?}");
    assert_eq!(shown.changed, ["README"]);

    // A terminal opened after the inspection asks again, before anything
    // is stopped.
    let terminal = match app.act(Action::CreateShell {
        worktree: worktree.clone(),
    }) {
        ActResult::Done {
            created: Some(Created::Terminal { terminal }),
            ..
        } => terminal,
        other => panic!("{other:?}"),
    };
    let remove = |token: String| Action::RemoveWorktree {
        worktree: worktree.clone(),
        token,
        delete_branch: false,
        policy: RemovalPolicy::Manual {
            allow_processes: false,
        },
    };
    let (changes, shown) = changed(app.act(remove(shown.token.unwrap())));
    assert_eq!(changes, ["a terminal opened in it"]);
    assert!(!archived(&fx, session), "nothing was stopped");
    assert_eq!(shown.terminals.len(), 1);
    assert_eq!(shown.terminals[0].terminal, terminal);
    assert_eq!(
        shown.processes,
        [],
        "the shell is the terminal's: {shown:?}"
    );

    let id = rampant_client::new_action_id();
    app.client.act_with_id(id, remove(shown.token.unwrap()));
    let hook = wait_for_pid(
        "the pre_remove hook to hold the removal",
        &fx.dir.join("remove.pid"),
    );
    assert!(archived(&fx, session), "archived before the hooks");
    let closed: Option<i64> = fx
        .live
        .env
        .db()
        .query_row(
            "SELECT closed_at FROM terminals WHERE terminal_id = ?1",
            [terminal.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(closed.is_some(), "the terminal is closed");
    // Only the hook, and what it forks to `sleep` with, work there now.
    let left: Vec<_> = rampant_worktree::procs::working_in(&wt)
        .0
        .into_iter()
        .filter(|p| {
            p.pid != hook
                && p.name != "sleep"
                && rampant_run::sample::proc(p.pid).is_some_and(|i| i.ppid != hook)
        })
        .collect();
    assert_eq!(left, [], "the agent and the shell are gone");
    let agent_sleep: i32 = fs::read_to_string(fx.live.fake.path().join("child-0"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(!alive(agent_sleep), "the agent's sleep is gone");

    // Nothing new starts there while it is removed.
    let busy = |result: ActResult| {
        assert!(
            matches!(
                result,
                ActResult::Rejected {
                    reason: Rejection::WorktreeBusy {}
                }
            ),
            "{result:?}"
        )
    };
    busy(app.act(Action::NewSession {
        parent: None,
        cwd: path.clone(),
        harness: rampant_model::Harness::Claude,
        resume: None,
        fork: false,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    }));
    busy(app.act(Action::CreateShell {
        worktree: worktree.clone(),
    }));
    busy(app.act(Action::Send {
        session,
        text: "two".into(),
        attachments: Vec::new(),
        mode: SendMode::Queue,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    }));
    busy(app.act(Action::Restore { session }));
    // Nor does an answer that would wake its agent.
    let request = rampant_model::RequestId {
        run: rampant_model::RunSeq(1),
        provider: "p".into(),
    };
    busy(app.act(Action::Approve {
        session,
        request: request.clone(),
        mode: None,
        from: None,
        chat: None,
    }));
    busy(app.act(Action::ApproveAlways {
        session,
        request: request.clone(),
        from: None,
    }));
    busy(app.act(Action::Deny {
        session,
        request: request.clone(),
        message: None,
        from: None,
        chat: None,
    }));
    busy(app.act(Action::Answer {
        session,
        request,
        answers: Vec::new(),
        from: None,
    }));

    let checkpoints = || {
        let out = Command::new("git")
            .current_dir(&fx.root)
            .args(["for-each-ref", "--format=%(refname)"])
            .arg(format!("refs/rampant/checkpoints/{session}/"))
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert_ne!(checkpoints(), "", "the prompt was checkpointed");
    fs::write(fx.dir.join("release"), "").unwrap();
    removed(&app.ack(id));
    let confirmed: bool = fx
        .live
        .env
        .db()
        .query_row(
            "SELECT removed FROM checkout_history WHERE project_id=?1 AND path=?2",
            [&fx.project.0, &path],
            |r| r.get(0),
        )
        .unwrap();
    assert!(confirmed);
    assert!(!wt.exists());
    // Its checkpoints went with it.
    assert_eq!(checkpoints(), "");

    // Restored from the list, with the dirty file.
    let listed = match app.fetch(FetchReq::RemovedWorktrees {
        project: fx.project.clone(),
        landed: false,
    }) {
        Ok(FetchBody::RemovedWorktrees { snapshots, .. }) => snapshots,
        other => panic!("{other:?}"),
    };
    assert_eq!(listed.len(), 1);
    let (back, _) = created(&app.act(Action::RestoreWorktree {
        project: fx.project.clone(),
        snapshot: listed[0].snapshot.clone(),
    }));
    // The kept branch takes the name, so it comes back beside it.
    assert_eq!(Path::new(&back), fx.path("hold-agent-restored"));
    assert_eq!(
        fs::read_to_string(Path::new(&back).join("README")).unwrap(),
        "dirty\n"
    );
}

#[test]
fn a_conflicted_worktree_is_shown_but_not_removed() {
    let fx = Fixture::new(30_000);
    let mut app = App::new(&fx.live);
    created(&app.act(fx.create("conflict", false)));
    let wt = fx.path("conflict");
    fs::write(wt.join("README"), "theirs\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "theirs"]);
    fs::write(fx.root.join("README"), "ours\n").unwrap();
    git(&fx.root, &["commit", "-q", "-am", "ours"]);
    let before = inspect(&mut app, fx.worktree("conflict"));
    let merge = Command::new("git")
        .current_dir(&wt)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["merge", "-q", "main"])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let shown = inspect(&mut app, fx.worktree("conflict"));
    assert_eq!(shown.conflicted, ["README"]);
    assert_eq!(shown.token, None);
    // A token from before the conflict asks again, showing it.
    let (changes, now) = changed(app.act(Action::RemoveWorktree {
        worktree: fx.worktree("conflict"),
        token: before.token.unwrap(),
        delete_branch: false,
        policy: RemovalPolicy::Manual {
            allow_processes: false,
        },
    }));
    assert_eq!(changes, ["it has merge conflicts"]);
    assert_eq!(now.conflicted, ["README"]);
    assert!(wt.exists());
}

/// A submodule's own changes, which a snapshot can't keep, are shown and
/// stop the removal before anything in it is stopped.
#[test]
fn a_dirty_submodule_stops_the_removal_before_its_terminals_are_closed() {
    let fx = Fixture::new(30_000);
    let mut app = App::new(&fx.live);
    let lib = fx.dir.join("lib");
    fs::create_dir(&lib).unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    fs::write(lib.join("lib.txt"), "v1\n").unwrap();
    git(&lib, &["add", "-A"]);
    git(&lib, &["commit", "-q", "-m", "lib"]);
    let file = ["-c", "protocol.file.allow=always"];
    let url = lib.to_string_lossy().into_owned();
    git(
        &fx.root,
        &[&file[..], &["submodule", "add", "-q", &url, "lib"]].concat(),
    );
    git(&fx.root, &["commit", "-q", "-m", "add lib"]);
    created(&app.act(fx.create("submod", false)));
    let wt = fx.path("submod");
    git(
        &wt,
        &[&file[..], &["submodule", "update", "-q", "--init"]].concat(),
    );
    let worktree = fx.worktree("submod");
    let terminal = match app.act(Action::CreateShell {
        worktree: worktree.clone(),
    }) {
        ActResult::Done {
            created: Some(Created::Terminal { terminal }),
            ..
        } => terminal,
        other => panic!("{other:?}"),
    };
    let clean = inspect(&mut app, worktree.clone());
    fs::write(wt.join("lib/lib.txt"), "mine\n").unwrap();
    let shown = inspect(&mut app, worktree.clone());
    assert_eq!(shown.submodules, ["lib"]);
    assert_eq!(shown.token, None);
    // A token from before the submodule changed shows it changed.
    let (changes, now) = changed(app.act(Action::RemoveWorktree {
        worktree,
        token: clean.token.unwrap(),
        delete_branch: false,
        policy: RemovalPolicy::Manual {
            allow_processes: true,
        },
    }));
    assert_eq!(
        changes,
        ["submodule lib has changes a snapshot can't keep; commit or discard them first"]
    );
    assert_eq!(now.submodules, ["lib"]);
    let closed: Option<i64> = fx
        .live
        .env
        .db()
        .query_row(
            "SELECT closed_at FROM terminals WHERE terminal_id = ?1",
            [terminal.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(closed, None, "left open");
    assert_eq!(
        fs::read_to_string(wt.join("lib/lib.txt")).unwrap(),
        "mine\n"
    );
}

/// Cleanup refuses a worktree a hard hold appeared in since it was
/// inspected, archiving nothing, and removes a clean one: its own removal
/// doesn't hold it.
#[test]
fn cleanup_removes_only_what_nothing_holds() {
    let fx = Fixture::new(30_000);
    let mut app = App::new(&fx.live);
    created(&app.act(fx.create("held", false)));
    created(&app.act(fx.create("clean", false)));
    let cleanup = |worktree, token| Action::RemoveWorktree {
        worktree,
        token,
        delete_branch: false,
        policy: RemovalPolicy::Cleanup {},
    };

    let shown = inspect(&mut app, fx.worktree("held"));
    assert!(
        !shown.holds.iter().any(|h| h.is_hard()),
        "{:?}",
        shown.holds
    );
    assert!(shown.last_activity_ms.is_some());
    fs::write(fx.path("held").join("notes.txt"), "mine\n").unwrap();
    let (changes, now) = changed(app.act(cleanup(fx.worktree("held"), shown.token.unwrap())));
    assert!(
        changes.contains(&"1 untracked file".to_owned()),
        "{changes:?}"
    );
    assert!(now.holds.contains(&Hold::Changes {
        changed: 0,
        untracked: 1
    }));
    assert!(fx.path("held").exists());

    let shown = inspect(&mut app, fx.worktree("clean"));
    removed(&app.act(cleanup(fx.worktree("clean"), shown.token.unwrap())));
    assert!(!fx.path("clean").exists());
    // Its snapshot says cleanup removed it.
    let project = fx.worktree("clean").project;
    match app.fetch(FetchReq::RemovedWorktrees {
        project,
        landed: false,
    }) {
        Ok(FetchBody::RemovedWorktrees { snapshots, .. }) => {
            let clean = snapshots
                .iter()
                .find(|s| s.path.ends_with("/clean"))
                .unwrap();
            assert_eq!(clean.reason, Some(rampant_protocol::RemovalReason::Cleanup));
        }
        other => panic!("{other:?}"),
    }
}

/// Waits in `pre_merge` for `go-<branch>` beside the project, then exits
/// with what it holds.
const STEERED_MERGE: &str = r#"pre_merge:
  - |
    echo "checking $RAMPANT_BRANCH"
    go="$RAMPANT_PROJECT_ROOT/../go-$RAMPANT_BRANCH"
    while [ ! -s "$go" ]; do sleep 0.05; done
    code=$(cat "$go"); rm "$go"
    echo "done with $RAMPANT_BRANCH"
    exit "$code"
"#;

/// The Index tells each merge's place in the queue, the hook it runs and
/// its latest line, why it failed until the next try, and that it landed,
/// past its worktree's removal.
#[test]
fn a_merge_is_told_from_its_queue_to_its_landing() {
    use rampant_protocol::{MergeFailed, MergeState, WorktreeMergeRow};
    let fx = Fixture::with_config(30_000, STEERED_MERGE);
    // For rampantd's own rebases.
    git(&fx.root, &["config", "user.name", "t"]);
    git(&fx.root, &["config", "user.email", "t@t"]);
    let mut observer = App::new(&fx.live);
    let index = observer.subscribe(Topic::Index {});
    let mut agent = None;
    for name in ["one", "two", "three"] {
        let (_, session) = created(&observer.act(fx.create(name, name == "one")));
        agent = agent.or(session);
        let wt = fx.path(name);
        fs::write(wt.join(name), "x\n").unwrap();
        git(&wt, &["add", name]);
        git(&wt, &["commit", "-q", "-m", name]);
    }
    let go = |name: &str, code: u8| {
        let (at, tmp) = (fx.dir.join(format!("go-{name}")), fx.dir.join("go.tmp"));
        fs::write(&tmp, format!("{code}\n")).unwrap();
        fs::rename(tmp, at).unwrap();
    };
    let merge = |name: &str| {
        let cli = App::with_kind(&fx.live, ClientKind::Ctl);
        let id = rampant_client::new_action_id();
        let action = Action::MergeWorktree {
            worktree: fx.worktree(name),
            wait: true,
            into: None,
            rebase: Some(true),
            no_verify: false,
            from: agent,
            remove: false,
            rebase_busy: false,
            allow_flagged: false,
        };
        cli.client.act_with_id(id, action);
        (cli, id)
    };
    let row = |app: &App, branch: &str| -> Option<WorktreeMergeRow> {
        let mut found = index_rows(app, index).into_iter().filter_map(|r| match r {
            Row::WorktreeMerge(m) if m.branch == branch => Some(m),
            _ => None,
        });
        let row = found.next();
        assert!(found.next().is_none(), "one row for {branch}");
        row
    };
    let at = |app: &App, branch: &str, is: &dyn Fn(&WorktreeMergeRow) -> bool| {
        row(app, branch).is_some_and(|m| is(&m))
    };
    let ahead = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        move |m: &WorktreeMergeRow| {
            m.state
                == MergeState::Queued {
                    ahead: names.clone(),
                }
        }
    };
    let checking = |m: &WorktreeMergeRow| {
        matches!(&m.state, MergeState::Running { hook: Some(h), .. }
            if h.line.as_deref() == Some(&*format!("checking {}", m.branch)))
    };

    let (mut one, one_id) = merge("one");
    observer.wait("one's hook and its line", |app| at(app, "one", &checking));
    let (mut two, two_id) = merge("two");
    observer.wait("two waits", |app| at(app, "two", &ahead(&["one"])));
    let (mut three, three_id) = merge("three");
    observer.wait("three waits", |app| {
        at(app, "three", &ahead(&["one", "two"]))
    });

    go("one", 7);
    assert_eq!(failure(one.ack(one_id)).exit_code, Some(7));
    observer.wait("one failed", |app| {
        at(app, "one", &|m| {
            matches!(&m.state, MergeState::Failed(f) if matches!(&f.why,
                MergeFailed::Hook { exit_code: Some(7), output, timed_out: false, .. }
                    if output == &["checking one", "done with one"]))
        })
    });
    observer.wait("two's turn", |app| at(app, "two", &checking));
    observer.wait("three moved up", |app| at(app, "three", &ahead(&["two"])));

    // Its next try takes the failed one's place and tells why it failed.
    let (one, _) = merge("one");
    observer.wait("one queues again", |app| {
        at(app, "one", &|m| {
            m.attempt == 2 && m.last.is_some() && ahead(&["two", "three"])(m)
        })
    });
    // Given up before its turn, it leaves the try that failed.
    drop(one);
    observer.wait("one's failure is back", |app| {
        at(app, "one", &|m| {
            m.attempt == 1 && matches!(&m.state, MergeState::Failed(f) if f.turn_over)
        })
    });
    let (mut one, one_id) = merge("one");
    observer.wait("one queues once more", |app| {
        at(app, "one", &|m| {
            m.attempt == 2 && ahead(&["two", "three"])(m)
        })
    });
    go("two", 0);
    assert!(matches!(two.ack(two_id), ActResult::Done { .. }));
    observer.wait("two landed, and stays while others merge", |app| {
        at(app, "two", &|m| {
            matches!(
                &m.state,
                MergeState::Landed {
                    head: Some(_),
                    commits: Some(1),
                    removed: false,
                    until_ms: None,
                }
            )
        })
    });
    observer.wait("three was rebased onto it", |app| {
        at(app, "three", &|m| {
            checking(m) && matches!(m.state, MergeState::Running { rebased: true, .. })
        })
    });
    go("three", 0);
    assert!(matches!(three.ack(three_id), ActResult::Done { .. }));
    observer.wait("one runs again", |app| at(app, "one", &checking));
    go("one", 0);
    assert!(matches!(one.ack(one_id), ActResult::Done { .. }));
    observer.wait("all landed, for a while more", |app| {
        ["one", "two", "three"].iter().all(|b| {
            at(app, b, &|m| {
                m.last.is_none()
                    && matches!(
                        m.state,
                        MergeState::Landed {
                            until_ms: Some(_),
                            ..
                        }
                    )
            })
        })
    });
}

/// Runs in `pre_merge` with a child in its own process group, until it is
/// stopped; for the branch `next` it passes at once.
const ENDLESS_MERGE: &str = r#"pre_merge:
  - |
    [ "$RAMPANT_BRANCH" = next ] && exit 0
    bash -c 'set -m; sleep 300 & echo $! > "$RAMPANT_PROJECT_ROOT/../child.pid"; wait' &
    echo $$ > "$RAMPANT_PROJECT_ROOT/../merge.pid"
    wait
"#;

/// Worktrees `one`, with an agent, and `next`, each a commit ahead of main.
fn two_to_merge(fx: &Fixture, app: &mut App) -> SessionId {
    // For rampantd's own rebases.
    git(&fx.root, &["config", "user.name", "t"]);
    git(&fx.root, &["config", "user.email", "t@t"]);
    let (_, agent) = created(&app.act(fx.create("one", true)));
    created(&app.act(fx.create("next", false)));
    for name in ["one", "next"] {
        let wt = fx.path(name);
        fs::write(wt.join(name), "x\n").unwrap();
        git(&wt, &["add", name]);
        git(&wt, &["commit", "-q", "-m", name]);
    }
    agent.expect("an agent")
}

/// A merge of `name` as `rampant worktree merge` asks for one, on a
/// connection of its own.
fn cli_merge(fx: &Fixture, name: &str, from: Option<SessionId>, remove: bool) -> (App, ActionId) {
    let cli = App::with_kind(&fx.live, ClientKind::Ctl);
    let id = rampant_client::new_action_id();
    let action = Action::MergeWorktree {
        worktree: fx.worktree(name),
        wait: true,
        into: None,
        rebase: Some(true),
        no_verify: false,
        from,
        remove,
        rebase_busy: false,
        allow_flagged: false,
    };
    cli.client.act_with_id(id, action);
    (cli, id)
}

fn merge_row(app: &App, index: TopicHandle, branch: &str) -> Option<rampant_protocol::MergeState> {
    (index_rows(app, index).into_iter()).find_map(|r| match r {
        Row::WorktreeMerge(m) if m.branch == branch => Some(m.state),
        _ => None,
    })
}

/// The worktree `name` is on its branch, with nothing uncommitted and no
/// rebase under way, and has the file it committed.
fn assert_untouched(fx: &Fixture, name: &str) {
    let wt = fx.path(name);
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    assert_eq!(git(&wt, &["symbolic-ref", "--short", "HEAD"]), name);
    let rebase = git(&wt, &["rev-parse", "--git-path", "rebase-merge"]);
    assert!(!wt.join(rebase).exists());
    assert!(wt.join(name).exists());
}

/// What `session`'s agent is to be told ahead of its next prompt.
pub(crate) fn told(fx: &Fixture, session: SessionId) -> Vec<String> {
    let db = fx.live.env.db();
    let mut stmt = db
        .prepare("SELECT told FROM stopped_jobs WHERE session_id = ?1 AND told IS NOT NULL")
        .unwrap();
    stmt.query_map([session.to_string()], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A `pre_merge` hook is stopped with its children once it has run for
/// `worktree.hook_timeout`, and main stays.
#[test]
fn a_pre_merge_hook_is_stopped_at_the_hook_timeout() {
    let fx = Fixture::with_hooks(1_000, ENDLESS_MERGE, "", &[]);
    let mut app = App::new(&fx.live);
    created(&app.act(fx.create("one", false)));
    let wt = fx.path("one");
    fs::write(wt.join("one"), "x\n").unwrap();
    git(&wt, &["add", "one"]);
    git(&wt, &["commit", "-q", "-m", "one"]);
    let main = git(&fx.root, &["rev-parse", "main"]);

    let failed = failure(app.act(merge_into_base(fx.worktree("one"))));
    assert_eq!(failed.stage, WorktreeStage::Timeout, "{failed:?}");
    let hook = wait_for_pid("the hook", &fx.dir.join("merge.pid"));
    let child = wait_for_pid("the hook's child", &fx.dir.join("child.pid"));
    wait_until("the hook and its child to stop", || {
        !alive(hook) && !alive(child)
    });
    assert_eq!(git(&fx.root, &["rev-parse", "main"]), main);
    assert_untouched(&fx, "one");
}

/// Writes the git hook `name`, which says it runs in `<name>.pid` beside
/// the project and waits for `<name>.go`.
fn gate_git(fx: &Fixture, name: &str) {
    let dir = fx.dir.display();
    link_script(
        &fx.root.join(".git/hooks").join(name),
        &format!(
            "#!/bin/sh\necho $$ > '{dir}/{name}.pid'\n\
             while [ -d '{dir}' ] && [ ! -e '{dir}/{name}.go' ]; do sleep 0.05; done\n"
        ),
    );
}

/// A command that goes away during the rebase cancels the merge once git
/// is through it: the worktree is on its branch with its work, main stays
/// and no hook starts.
#[test]
fn a_merge_canceled_during_its_rebase_leaves_a_clean_worktree() {
    let fx = Fixture::with_config(60_000, ENDLESS_MERGE);
    let mut observer = App::new(&fx.live);
    let index = observer.subscribe(Topic::Index {});
    let agent = two_to_merge(&fx, &mut observer);
    git(&fx.root, &["commit", "-q", "--allow-empty", "-m", "moved"]);
    let main = git(&fx.root, &["rev-parse", "main"]);
    gate_git(&fx, "post-checkout");

    let (one, _) = cli_merge(&fx, "one", Some(agent), true);
    wait_for_pid("the rebase", &fx.dir.join("post-checkout.pid"));
    observer.wait("its row", |app| merge_row(app, index, "one").is_some());
    drop(one);
    std::thread::sleep(Duration::from_millis(300));
    fs::write(fx.dir.join("post-checkout.go"), "").unwrap();
    observer.wait("its row to clear", |app| {
        merge_row(app, index, "one").is_none()
    });
    assert_untouched(&fx, "one");
    assert_eq!(git(&fx.root, &["rev-parse", "main"]), main);
    assert!(!fx.dir.join("merge.pid").exists(), "a hook started");
    let (mut next, next_id) = cli_merge(&fx, "next", None, false);
    done(&next.ack(next_id));
}

/// A merge into the worktree's base, as the app asks for one.
fn merge_into_base(worktree: WorktreeRef) -> Action {
    Action::MergeWorktree {
        worktree,
        wait: false,
        into: None,
        rebase: Some(true),
        no_verify: false,
        from: None,
        remove: false,
        rebase_busy: false,
        allow_flagged: false,
    }
}

/// A worktree `own` a commit ahead of main, with an agent that plays
/// `script` up to `state`.
fn busy_worktree(fx: &Fixture, app: &mut App, state: WorktreeAgentState) -> SessionId {
    git(&fx.root, &["config", "user.name", "t"]);
    git(&fx.root, &["config", "user.email", "t@t"]);
    let mut create = fx.create("own", true);
    if let Action::CreateWorktree { prompt, .. } = &mut create {
        *prompt = Some("one".into());
    }
    let (_, session) = created(&app.act(create));
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent_state(fx, app) != Some(state) {
        assert!(Instant::now() < deadline, "the agent never got there");
        std::thread::sleep(Duration::from_millis(50));
    }
    commit_file(&fx.path("own"), "own", "x\n");
    session.expect("an agent")
}

fn agent_state(fx: &Fixture, app: &mut App) -> Option<WorktreeAgentState> {
    let inspection = inspect(app, fx.worktree("own"));
    inspection.agents.first().map(|a| a.state)
}

fn commit_file(dir: &Path, file: &str, text: &str) {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
}

/// [`merge_into_base`] of `own`, changed by `with`.
fn merge_own(
    fx: &Fixture,
    with: impl FnOnce(&mut Option<SessionId>, &mut bool, &mut bool),
) -> Action {
    let mut action = merge_into_base(fx.worktree("own"));
    if let Action::MergeWorktree {
        from,
        remove,
        rebase_busy,
        ..
    } = &mut action
    {
        with(from, remove, rebase_busy);
    }
    action
}

/// The branch a merge refused for a busy agent has to be rebased onto, if
/// agreeing to that lets it through.
fn asks(result: ActResult, session: SessionId) -> Option<String> {
    match result {
        ActResult::Rejected {
            reason: Rejection::Busy {
                agent: Some(agent), ..
            },
        } => {
            assert_eq!(agent.session, session);
            agent.rebase_onto
        }
        other => panic!("not busy: {other:?}"),
    }
}

fn was_rebased(result: ActResult) -> bool {
    match result {
        ActResult::Done {
            created:
                Some(Created::Merged {
                    moved: true,
                    rebased,
                    ..
                }),
            ..
        } => rebased,
        other => panic!("not merged: {other:?}"),
    }
}

/// While an agent works, the user's merge goes ahead without a question if
/// it needs no rebase, and asks if it does. One that removes the worktree
/// next, or that another agent asks for, stays refused.
#[test]
fn a_worktree_merges_while_its_agent_works() {
    let script = mid_turn();
    let fx = Fixture::with_scripts(30_000, &[&script]);
    let mut app = App::new(&fx.live);
    let agent = busy_worktree(&fx, &mut app, WorktreeAgentState::Working {});
    let wt = fx.path("own");
    let head = |dir: &Path| git(dir, &["rev-parse", "HEAD"]);
    let (own, main) = (head(&wt), head(&fx.root));

    let removing = app.act(merge_own(&fx, |_, remove, busy| {
        (*remove, *busy) = (true, true)
    }));
    assert_eq!(asks(removing, agent), None);
    let other = SessionId(ulid::Ulid::generate());
    let asked = app.act(merge_own(&fx, |from, _, busy| {
        (*from, *busy) = (Some(other), true)
    }));
    assert_eq!(asks(asked, agent), None);
    assert_eq!(head(&fx.root), main);

    assert!(!was_rebased(app.act(merge_own(&fx, |_, _, _| {}))));
    assert_eq!((head(&wt), head(&fx.root)), (own.clone(), own));

    // Behind its base, it asks, and nothing moves until the user agrees.
    commit_file(&wt, "more", "x\n");
    commit_file(&fx.root, "ours", "x\n");
    let (own, main) = (head(&wt), head(&fx.root));
    let asked = app.act(merge_own(&fx, |_, _, _| {}));
    assert_eq!(asks(asked, agent).as_deref(), Some("main"));
    assert_eq!((head(&wt), head(&fx.root)), (own.clone(), main.clone()));

    // Agreeing doesn't put what isn't committed at risk.
    fs::write(wt.join("README"), "edited\n").unwrap();
    let dirty = failure(app.act(merge_own(&fx, |_, _, busy| *busy = true)));
    assert!(dirty.message.contains("uncommitted changes (README)"));
    assert_eq!(fs::read_to_string(wt.join("README")).unwrap(), "edited\n");
    assert_eq!((head(&wt), head(&fx.root)), (own, main));
    git(&wt, &["checkout", "-q", "README"]);

    assert!(was_rebased(
        app.act(merge_own(&fx, |_, _, busy| *busy = true))
    ));
    assert_eq!(head(&wt), head(&fx.root));
    assert_eq!(
        agent_state(&fx, &mut app),
        Some(WorktreeAgentState::Working {}),
        "its turn goes on"
    );
}

pub(crate) fn begin_manual_removal(app: &mut App, worktree: WorktreeRef) -> ActionId {
    let token = inspect(app, worktree.clone()).token.unwrap();
    let op = rampant_client::new_action_id();
    app.client
        .act_with_id(op, remove_with_branch(worktree, token));
    op
}

fn remove_with_branch(worktree: WorktreeRef, token: String) -> Action {
    Action::RemoveWorktree {
        worktree,
        token,
        delete_branch: true,
        policy: RemovalPolicy::Manual {
            allow_processes: false,
        },
    }
}

/// Removals in one project run at the same time: one waiting in its hook
/// holds up no other, nor does one that fails, and each branch asked to go
/// goes with its commits kept, also those that several of them share.
#[test]
fn removals_in_one_project_run_together() {
    const HOOKS: &str = r#"
pre_remove:
  - |
    case "$RAMPANT_HANDLE" in
      fail-*) exit 3 ;;
      hold-*)
        echo $$ > "$RAMPANT_PROJECT_ROOT/../remove.pid"
        while [ ! -e "$RAMPANT_PROJECT_ROOT/../release" ]; do sleep 0.05; done ;;
    esac
"#;
    let fx = Fixture::with_hooks(30_000, HOOKS, "", &[]);
    let mut app = App::new(&fx.live);
    for name in ["fail-a", "hold-b", "base-c", "on-c"] {
        created(&app.act(fx.create(name, false)));
    }
    let commit = |name: &str, text: &str| {
        let at = fx.path(name);
        git(&at, &["commit", "-q", "--allow-empty", "-m", text]);
        git(&at, &["rev-parse", "HEAD"])
    };
    commit("base-c", "shared");
    git(&fx.path("on-c"), &["reset", "-q", "--hard", "base-c"]);
    let stacked = commit("on-c", "on top");

    // In its hook before the others start.
    let held = begin_manual_removal(&mut app, fx.worktree("hold-b"));
    wait_for_pid("the held removal's hook", &fx.dir.join("remove.pid"));
    let [failing, base, on_top] = ["fail-a", "base-c", "on-c"]
        .map(|name| {
            let worktree = fx.worktree(name);
            (inspect(&mut app, worktree.clone()).token.unwrap(), worktree)
        })
        .map(|(token, worktree)| {
            let op = rampant_client::new_action_id();
            app.client
                .act_with_id(op, remove_with_branch(worktree, token));
            op
        });
    let [base, on_top, failing] = app.acks([base, on_top, failing]);
    for (result, name) in [(base, "base-c"), (on_top, "on-c")] {
        match &result {
            ActResult::Done {
                created: Some(Created::Removed { branch, .. }),
                ..
            } => assert_eq!(*branch, RemovedBranch::Deleted { name: name.into() }),
            other => panic!("{name}: {other:?}"),
        }
        assert!(!fx.path(name).exists());
    }
    let failed = failure(failing);
    assert_eq!(
        (failed.stage, failed.exit_code),
        (WorktreeStage::Hook, Some(3))
    );
    assert!(fx.path("fail-a").exists());
    assert!(fx.path("hold-b").exists(), "still in its hook");
    fs::write(fx.dir.join("release"), "").unwrap();
    removed(&app.ack(held));

    assert_eq!(fx.snapshot_refs().len(), 3, "the failed one's is dropped");
    let restore = |app: &mut App, name: &str| {
        let refs = fx.snapshot_refs();
        let of = format!("refs/rampant/removed/{name}-");
        let snapshot = refs.iter().find(|r| r.starts_with(&of)).unwrap();
        created(&app.act(Action::RestoreWorktree {
            project: fx.project.clone(),
            snapshot: snapshot.clone(),
        }));
        let at = fx.path(name);
        assert_eq!(git(&at, &["branch", "--show-current"]), name);
        git(&at, &["rev-parse", "HEAD"])
    };
    assert_eq!(restore(&mut app, "on-c"), stacked);
}

const GITHUB_REMOTE: &str = "git@github.com:acme/widget.git";

/// `name`'s create, for issue `number`.
fn create_for(fx: &Fixture, name: &str, number: u64) -> Action {
    let mut create = fx.create(name, false);
    if let Action::CreateWorktree { issue, .. } = &mut create {
        *issue = Some(number);
    }
    create
}

/// The issue the index says the worktree `handle` is for.
fn issue_of(fx: &Fixture, app: &App, index: TopicHandle, handle: &str) -> Option<u64> {
    let path = fx.path(handle);
    index_rows(app, index)
        .into_iter()
        .find_map(|r| match r {
            Row::Worktree(w) if Path::new(&w.path) == path => Some(w.issue),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{handle} isn't listed"))
}

/// The worktree and issue of each stored link.
fn issue_links(fx: &Fixture) -> Vec<(PathBuf, i64)> {
    let db = fx.live.env.db();
    let mut stmt = db
        .prepare("SELECT path, number FROM github_issue_worktrees ORDER BY path")
        .unwrap();
    stmt.query_map([], |r| {
        Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(1)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn a_create_links_its_issue_only_once_it_succeeds() {
    let fx = Fixture::on_github(30_000);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let id = rampant_client::new_action_id();
    failure(app.act_as(id, create_for(&fx, "fail-a", 7)));
    assert_eq!(issue_of(&fx, &app, index, "fail-a"), None);
    assert_eq!(issue_links(&fx), []);

    fs::write(fx.root.join("ok"), "").unwrap();
    app.wait("the failed operation", |app| {
        op_row(app, index, id).is_some()
    });
    let attempt = op_row(&app, index, id).unwrap().attempt;
    created(&app.act(Action::RetryWorktreeOp { op: id, attempt }));
    assert_eq!(issue_of(&fx, &app, index, "fail-a"), Some(7));
    assert_eq!(issue_links(&fx), [(fx.path("fail-a"), 7)]);
}

/// A shell's write to a path `.rampant.yaml` protects flags the worktree,
/// though no editor hook saw it: the agent's own merge is refused for a
/// human to approve, the row shows the flag, and the user's merge goes
/// ahead once they allow it.
#[test]
fn a_shell_write_to_a_protected_path_blocks_the_agents_merge() {
    use rampant_protocol::SignalKind;
    let fx = Fixture::new(30_000);
    let config = fx.root.join(".rampant.yaml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("protected: [tests/]\n");
    fs::write(&config, text).unwrap();
    git(&fx.root, &["commit", "-q", "-am", "protect tests"]);
    let mut observer = App::new(&fx.live);
    let index = observer.subscribe(Topic::Index {});
    let (_, agent) = created(&observer.act(fx.create("weak", true)));
    let wt = fx.path("weak");
    let wrote = std::process::Command::new("/bin/sh")
        .current_dir(&wt)
        .args([
            "-c",
            "mkdir -p tests && echo 'assert True' > tests/check.py",
        ])
        .status()
        .unwrap();
    assert!(wrote.success());
    git(&wt, &["add", "-A"]);
    git(&wt, &["commit", "-q", "-m", "loosen the check"]);
    let main = git(&fx.root, &["rev-parse", "main"]);

    let (mut cli, id) = cli_merge(&fx, "weak", agent, false);
    let refused = failure(cli.ack(id));
    assert!(
        refused.message.contains("a human must review the flags"),
        "{}",
        refused.message
    );
    assert!(
        refused.message.contains("tests/check.py"),
        "{}",
        refused.message
    );
    assert_eq!(git(&fx.root, &["rev-parse", "main"]), main);
    observer.wait("the flag on its row", |app| {
        index_rows(app, index).iter().any(|r| {
            matches!(r, Row::Worktree(w) if w.path == wt.to_string_lossy()
                && w.signals.iter().any(|s| s.kind == SignalKind::Protected
                    && s.path == "tests/check.py"))
        })
    });

    // The user's, unconfirmed, is refused too; confirmed, it lands.
    let (mut cli, id) = cli_merge(&fx, "weak", None, false);
    assert!(failure(cli.ack(id)).message.contains("--allow-flagged"));
    let mut confirmed = App::with_kind(&fx.live, ClientKind::Ctl);
    let id = rampant_client::new_action_id();
    let mut action = merge_into_base(fx.worktree("weak"));
    if let Action::MergeWorktree {
        wait,
        allow_flagged,
        ..
    } = &mut action
    {
        *wait = true;
        *allow_flagged = true;
    }
    confirmed.client.act_with_id(id, action);
    done(&confirmed.ack(id));
    assert_ne!(git(&fx.root, &["rev-parse", "main"]), main);
}

/// An agent's turn that weakens a check through the shell flags its
/// worktree when the turn ends, before anyone asks to merge it.
#[test]
fn a_turn_that_skips_a_test_flags_its_worktree() {
    use rampant_protocol::SignalKind;
    let fx = Fixture::with_scripts(30_000, &["### respond"]);
    let mut observer = App::new(&fx.live);
    let index = observer.subscribe(Topic::Index {});
    let (_, agent) = created(&observer.act(fx.create("skips", true)));
    let agent = agent.unwrap();
    let wt = fx.path("skips");
    crate::moves::idle(&fx, agent);
    crate::moves::send(
        &mut observer,
        agent,
        "run mkdir -p tests && printf '#[test]\\n#[ignore]\\nfn a() {}\\n' > tests/a.rs",
    );
    observer.wait("the flag after the turn", |app| {
        index_rows(app, index).iter().any(|r| {
            matches!(r, Row::Worktree(w) if w.path == wt.to_string_lossy()
                && w.signals.iter().any(|s| s.kind == SignalKind::TestSkipped
                    && s.path == "tests/a.rs" && s.line == Some(2)))
        })
    });
}
