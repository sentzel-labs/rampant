//! The check ladder end to end: a real rampantd running a project's
//! `checks` after fake-claude's turns and in the merge gate.

use crate::support;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use rampant_client::ctl::{Request as Ctl, Response};
use rampant_model::SessionId;
use rampant_protocol::{
    ActResult, Action, AttentionReason, Created, FetchBody, FetchReq, Harness, ProjectId,
    Rejection, SendMode, Topic, WorktreeRef,
};
use support::app::App;
use support::live::Live;
use support::wait_until;

use crate::worktrees::{created, git};

/// Long enough for a round that shouldn't come to have come.
const SETTLED: Duration = Duration::from_millis(800);

pub(crate) struct Fixture {
    pub(crate) live: Live,
    dir: PathBuf,
    root: PathBuf,
    pub(crate) project: ProjectId,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    /// A project whose `.rampant.yaml` is `config`, with a worktree `one`
    /// a commit ahead of main.
    pub(crate) fn new(config: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(tmp.path()).unwrap();
        let root = dir.join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "t"]);
        git(&root, &["config", "user.email", "t@t"]);
        fs::write(root.join(".rampant.yaml"), config).unwrap();
        fs::write(root.join("README"), "hello\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let live = Live::with_config(
            &["### respond"; 4],
            &[
                ("RAMPANT_TEST_CHECKS_TICK_MS", "50"),
                (rampant_pi::launch::BIN_ENV, "/nonexistent/pi"),
                (rampant_daemon::publish::pr::GH_BIN_ENV, "/nonexistent/gh"),
            ],
            "worktree: { hook_timeout: 30s }\n",
        );
        let project = match live.ctl(Ctl::ProjectAdd {
            path: root.clone(),
            name: None,
        }) {
            Response::ProjectAdded { project_id, .. } => ProjectId(project_id),
            other => panic!("{other:?}"),
        };
        let fx = Self {
            live,
            dir,
            root,
            project,
            _tmp: tmp,
        };
        let mut app = App::new(&fx.live);
        created(&app.act(Action::CreateWorktree {
            start: None,
            project: fx.project.clone(),
            name: "one".into(),
            base: None,
            pr: None,
            prompt: None,
            attachments: Vec::new(),
            agent: false,
            harness: Harness::Claude,
            from: None,
            model: None,
            effort: None,
            issue: None,
            issue_title: None,
            mode: None,
            last_picked: false,
        }));
        let wt = fx.path();
        fs::write(wt.join("one"), "x\n").unwrap();
        git(&wt, &["add", "one"]);
        git(&wt, &["commit", "-q", "-m", "one"]);
        fx
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.dir.join("repo__worktrees").join("one")
    }

    pub(crate) fn worktree(&self) -> WorktreeRef {
        WorktreeRef {
            project: self.project.clone(),
            path: self.path().to_string_lossy().into_owned(),
        }
    }

    /// An agent in the worktree, told `text` by the user.
    pub(crate) fn agent(&self, app: &mut App, text: &str) -> SessionId {
        let session = match app.act(Action::NewSession {
            parent: None,
            harness: Harness::Claude,
            cwd: self.path().to_string_lossy().into_owned(),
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
            other => panic!("{other:?}\n{}", self.live.log()),
        };
        self.tell(app, session, text);
        session
    }

    pub(crate) fn tell(&self, app: &mut App, session: SessionId, text: &str) {
        let result = app.act(Action::Send {
            attachments: Vec::new(),
            session,
            text: text.into(),
            mode: SendMode::Queue,
            consumes_draft_rev: None,
            from: None,
            no_report: false,
        });
        assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
    }

    /// The texts of the prompts the checks sent `session`, in order.
    pub(crate) fn told(&self, session: SessionId) -> Vec<String> {
        let db = self.live.env.db();
        let mut stmt = db
            .prepare(
                "SELECT text FROM prompts WHERE session_id = ?1 AND source LIKE '%Checks%' \
                 ORDER BY queued_at",
            )
            .unwrap();
        stmt.query_map([session.to_string()], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// How many runs of checks in the merge gate or after turns were
    /// recorded.
    fn runs(&self, trigger: &str) -> i64 {
        self.live
            .env
            .db()
            .query_row(
                "SELECT count(*) FROM check_runs WHERE trigger = ?1",
                [trigger],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn merge(&self, app: &mut App) -> ActResult {
        app.act(Action::MergeWorktree {
            worktree: self.worktree(),
            wait: false,
            into: None,
            rebase: Some(true),
            no_verify: false,
            from: None,
            remove: false,
            rebase_busy: false,
            allow_flagged: false,
        })
    }
}

fn stuck(app: &App, index: rampant_client::TopicHandle, session: SessionId) -> Option<u32> {
    let row = app.summary(index, session)?;
    match row.effective_attention?.reason {
        AttentionReason::ChecksNeedYou { rounds, .. } => Some(rounds),
        _ => None,
    }
}

const FAILING: &str = "checks:
  max_rounds: 2
  ladder:
    - name: fmt
      run: echo formatted
    - name: lint
      run: |
        echo 'lint says no'
        exit 3
    - name: never
      run: touch \"$RAMPANT_WORKTREE/../never-ran\"
";

/// A failing turn-end check is told to the agent, with its output, until
/// the rounds reach the cap: then the session needs a human and the agent
/// hears no more. A retry counts again from zero.
#[test]
fn a_failing_check_is_told_to_the_agent_until_the_cap() {
    let fx = Fixture::new(FAILING);
    let mut app = App::new(&fx.live);
    let index = app.subscribe(Topic::Index {});
    let session = fx.agent(&mut app, "hi");
    wait_until("the first failure to be told", || {
        !fx.told(session).is_empty()
    });
    let first = &fx.told(session)[0];
    assert!(first.contains("Check `lint`"), "{first}");
    assert!(first.contains("lint says no"), "{first}");
    assert!(first.contains("exit code 3"), "{first}");
    assert!(first.contains("Round 1 of 2"), "{first}");

    app.wait("the session to need a human", |app| {
        stuck(app, index, session) == Some(2)
    });
    std::thread::sleep(SETTLED);
    assert_eq!(fx.told(session).len(), 1, "no more failures are told");
    // fmt and lint ran each round, and nothing after the failure.
    assert_eq!(fx.runs("turn-end"), 4);
    assert!(!fx.dir.join("repo__worktrees/never-ran").exists());

    let result = app.act(Action::RetryChecks {
        session,
        note: None,
    });
    assert!(matches!(result, ActResult::Done { .. }), "{result:?}");
    app.wait("the need to clear", |app| {
        stuck(app, index, session).is_none()
    });
    wait_until("the retried round to be told", || {
        fx.told(session).len() == 2
    });
    assert!(fx.told(session)[1].contains("Round 1 of 2"));
}

/// A failing `merge` check refuses the merge, and main stays.
#[test]
fn a_failing_merge_check_refuses_the_merge() {
    let fx = Fixture::new(
        "checks:
  - name: gate
    run: |
      echo 'not mergeable'
      exit 4
    on: merge
",
    );
    let mut app = App::new(&fx.live);
    let main = git(&fx.root, &["rev-parse", "main"]);
    match fx.merge(&mut app) {
        ActResult::Rejected {
            reason: Rejection::WorktreeFailed(failure),
        } => assert!(failure.message.contains("check gate failed"), "{failure:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(git(&fx.root, &["rev-parse", "main"]), main);
    assert_eq!(fx.runs("merge"), 1);
}

/// `t::flaky` fails, then passes on the same tree, then fails again.
const FLAKY: &str = "checks:
  - name: test
    on: both
    run: |
      n=$(cat \"$RAMPANT_WORKTREE/../../runs\" 2>/dev/null || echo 0)
      n=$((n + 1)); echo $n > \"$RAMPANT_WORKTREE/../../runs\"
      echo 'test t::solid ... ok'
      if [ $n = 2 ]; then echo 'test t::flaky ... ok'; exit 0; fi
      echo 'test t::flaky ... FAILED'
      exit 101
";

/// A test that failed and then passed on the same tree is quarantined: its
/// failure is then reported but neither fails a round nor refuses a merge,
/// until released.
#[test]
fn a_flaky_test_is_quarantined_and_does_not_block() {
    let fx = Fixture::new(FLAKY);
    let mut app = App::new(&fx.live);
    let session = fx.agent(&mut app, "hi");
    wait_until("the failure to be told", || !fx.told(session).is_empty());
    assert!(fx.told(session)[0].contains("Failing tests: t::flaky"));
    let quarantine = |app: &mut App| match app.fetch(FetchReq::Quarantine {
        project: fx.project.clone(),
    }) {
        Ok(FetchBody::Quarantine { tests }) => tests,
        other => panic!("{other:?}"),
    };
    wait_until("the flake to be found", || {
        (fx.live.env.db())
            .query_row("SELECT count(*) FROM check_flakes", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
            > 0
    });
    let tests = quarantine(&mut app);
    assert_eq!(tests.len(), 1, "{tests:?}");
    assert_eq!(
        (tests[0].check.as_str(), tests[0].test.as_str()),
        ("test", "t::flaky")
    );

    let main = git(&fx.root, &["rev-parse", "main"]);
    let merged = fx.merge(&mut app);
    assert!(matches!(merged, ActResult::Done { .. }), "{merged:?}");
    assert_ne!(git(&fx.root, &["rev-parse", "main"]), main);
    let outcome: String = fx
        .live
        .env
        .db()
        .query_row(
            "SELECT outcome FROM check_runs WHERE trigger = 'merge'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(outcome, "quarantined");
    assert_eq!(fx.told(session).len(), 1);

    let released = app.act(Action::ReleaseQuarantine {
        project: fx.project.clone(),
        check: "test".into(),
        test: "t::flaky".into(),
    });
    assert!(matches!(released, ActResult::Done { .. }), "{released:?}");
    assert!(quarantine(&mut app).is_empty());
}

/// `t::a` fails on the first run and passes on every later one.
const FAILS_ONCE: &str = "checks:
  - name: test
    on: both
    run: |
      n=$(cat \"$RAMPANT_WORKTREE/../../runs\" 2>/dev/null || echo 0)
      n=$((n + 1)); echo $n > \"$RAMPANT_WORKTREE/../../runs\"
      if [ $n = 1 ]; then echo 'test t::a ... FAILED'; exit 101; fi
      echo 'test t::a ... ok'
";

/// A worktree's evidence says what its checks did, failing then passing,
/// and what its diff flags; the merge freezes it, and that copy answers
/// once the worktree is gone.
#[test]
fn evidence_records_checks_and_flags_and_survives_the_merge() {
    use rampant_protocol::SignalKind;
    let fx = Fixture::new(FAILS_ONCE);
    let wt = fx.path();
    fs::create_dir(wt.join("tests")).unwrap();
    fs::write(wt.join("tests/a.rs"), "#[test]\n#[ignore]\nfn a() {}\n").unwrap();
    git(&wt, &["add", "-A"]);
    git(&wt, &["commit", "-q", "-m", "skip a"]);
    let mut app = App::new(&fx.live);
    let session = fx.agent(&mut app, "hi");
    wait_until("the failure to be told", || !fx.told(session).is_empty());
    wait_until("the passing round", || fx.runs("turn-end") >= 2);
    let evidence = |app: &mut App| match app.fetch(FetchReq::Evidence {
        worktree: fx.worktree(),
    }) {
        Ok(FetchBody::Evidence { evidence }) => evidence,
        other => panic!("{other:?}"),
    };
    wait_until("the signals and diff to be stored", || {
        let e = evidence(&mut app);
        !e.signals.is_empty() && e.diff.is_some()
    });
    let live = evidence(&mut app);
    assert!(live.landed.is_none());
    assert_eq!(live.branch.as_deref(), Some("one"));
    let outcomes: Vec<&str> = live.checks.iter().map(|c| c.outcome.as_str()).collect();
    assert_eq!(&outcomes[..2], ["fail", "pass"], "{:?}", live.checks);
    let failed = &live.checks[0];
    assert_eq!(
        (failed.exit_code, failed.failing.clone()),
        (Some(101), vec!["t::a".to_owned()])
    );
    let log = failed.log.as_deref().expect("a full log");
    assert!(fs::read_to_string(log).unwrap().contains("t::a ... FAILED"));
    assert!(
        !log.starts_with(&*wt.to_string_lossy()),
        "out of the worktree"
    );
    assert!(
        live.signals
            .iter()
            .any(|s| s.kind == SignalKind::TestSkipped)
    );
    let diff = live.diff.as_ref().unwrap();
    assert_eq!(diff.files.len(), 2, "{diff:?}");
    assert_eq!(diff.added(), 4);
    let md = live.to_markdown();
    assert!(md.contains("FAIL `test`"), "{md}");
    assert!(md.contains("test skipped: tests/a.rs:2"), "{md}");

    let merged = app.act(Action::MergeWorktree {
        worktree: fx.worktree(),
        wait: false,
        into: None,
        rebase: Some(true),
        no_verify: false,
        from: None,
        remove: false,
        rebase_busy: false,
        allow_flagged: true,
    });
    assert!(matches!(merged, ActResult::Done { .. }), "{merged:?}");
    git(
        &fx.root,
        &["worktree", "remove", "--force", &wt.to_string_lossy()],
    );
    assert!(!wt.exists());

    let frozen = evidence(&mut app);
    let landed = frozen.landed.as_ref().expect("the merge's copy");
    assert_eq!(landed.into, "main");
    assert_eq!(landed.head, git(&fx.root, &["rev-parse", "main"]));
    assert_eq!(frozen.checks.last().unwrap().trigger, "merge");
    assert!(frozen.checks.len() >= 3);
    assert!(!frozen.signals.is_empty());
    assert_eq!(frozen.diff.as_ref().map(|d| d.added()), Some(4));
}

/// A correction the user sent agents in three of the project's sessions
/// is suggested as a rule; one said in fewer isn't.
#[test]
fn a_correction_repeated_across_sessions_is_suggested() {
    let fx = Fixture::new("");
    let mut app = App::new(&fx.live);
    for (n, correction) in [
        "Don't use unwrap in library code",
        "never unwrap in library code",
    ]
    .iter()
    .cycle()
    .take(3)
    .enumerate()
    {
        let session = fx.agent(&mut app, &format!("task {n}"));
        fx.tell(&mut app, session, correction);
        if n == 0 {
            fx.tell(&mut app, session, "stop mocking the database");
        }
    }
    let suggestions = match app.fetch(FetchReq::RuleSuggestions {
        project: fx.project.clone(),
        fresh: true,
    }) {
        Ok(FetchBody::RuleSuggestions { suggestions }) => suggestions,
        other => panic!("{other:?}"),
    };
    assert_eq!(suggestions.len(), 1, "{suggestions:?}");
    assert_eq!(suggestions[0].text, "never unwrap in library code");
    assert_eq!(suggestions[0].sessions, 3);
}
