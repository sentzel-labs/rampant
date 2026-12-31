//! A project whose git, or whose disk, doesn't answer: it holds up neither
//! the other projects nor what the app shows of them.

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rampant_client::ctl::{Request as Ctl, Response};
use rampant_protocol::{ActResult, Action, FetchBody, FetchReq, ProjectId, Rejection, WorktreeRef};
use support::app::App;
use support::live::{Live, link_script};
use support::{alive, wait_until};

/// What a project has to answer, and what the rest may take beside it on a
/// busy machine.
/// Short here, so the tests don't sit it out; rampantd's own is longer.
const LIMIT: Duration = Duration::from_millis(1500);
const SLACK: Duration = Duration::from_secs(4);

struct Fixture {
    live: Live,
    /// Two projects, `well` and `stuck`, each with a linked worktree.
    well: PathBuf,
    stuck: PathBuf,
    bin: PathBuf,
    _repos: tempfile::TempDir,
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn linked(root: &Path) -> PathBuf {
    let name = root.file_name().unwrap().to_str().unwrap();
    root.with_file_name(format!("{name}-feat"))
}

impl Fixture {
    fn new() -> Self {
        let repos = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(repos.path()).unwrap();
        let bin = base.join("bin");
        fs::create_dir(&bin).unwrap();
        let real = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        // In a directory `git.hang` names, git ignores SIGTERM and goes on
        // only once that file is gone.
        link_script(
            &bin.join("git"),
            &format!(
                "#!/bin/sh\n\
                 if test -e \"$0.hang\"; then\n\
                 IFS= read -r at < \"$0.hang\"\n\
                 case \"$2\" in \"$at\"*)\n\
                 trap '' TERM\n\
                 case \"$*\" in *'worktree list'*|*--git-common-dir)\n\
                 echo $$ >> \"$0.hung\";; esac\n\
                 while test -e \"$0.hang\"; do sleep 0.05; done;; esac; fi\n\
                 exec '{}' \"$@\"\n",
                String::from_utf8(real.stdout).unwrap().trim()
            ),
        );
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let live = Live::with_vars(
            &["### respond\n"; 8],
            &[
                ("PATH", Box::leak(path.into_boxed_str())),
                ("RAMPANT_TEST_ASK_LIMIT_MS", "1500"),
            ],
        );
        let [well, stuck] = ["well", "stuck"].map(|name| {
            let root = base.join(name);
            fs::create_dir(&root).unwrap();
            git(&root, &["init", "-q", "-b", "main"]);
            git(&root, &["commit", "-q", "--allow-empty", "-m", "init"]);
            let feat = linked(&root);
            let add = ["worktree", "add", "-q", "-b", "feat"];
            git(&root, &[&add[..], &[feat.to_str().unwrap()]].concat());
            fs::create_dir(root.join("sub")).unwrap();
            root
        });
        let fx = Self {
            live,
            well,
            stuck,
            bin,
            _repos: repos,
        };
        fx.add(&fx.well);
        fx.add(&fx.stuck);
        fx
    }

    fn add(&self, root: &Path) -> ProjectId {
        let added = self.live.ctl(Ctl::ProjectAdd {
            path: root.to_owned(),
            name: None,
        });
        match added {
            Response::ProjectAdded { project_id, .. } => ProjectId(project_id),
            other => panic!("{other:?}"),
        }
    }

    fn hang(&self) {
        let at = format!("{}\n", self.stuck.display());
        fs::write(self.bin.join("git.hang"), at).unwrap();
    }

    fn answer(&self) {
        fs::remove_file(self.bin.join("git.hang")).unwrap();
    }

    /// The gits asked for worktrees that hung, by pid.
    fn hung(&self) -> Vec<i32> {
        fs::read_to_string(self.bin.join("git.hung"))
            .unwrap_or_default()
            .lines()
            .map(|pid| pid.parse().unwrap())
            .collect()
    }

    fn target(&self, caller: &Path) -> Result<PathBuf, String> {
        let request = Ctl::ResolveTarget {
            worktree: None,
            caller: caller.to_owned(),
            launch: None,
        };
        match self.live.ctl(request) {
            Response::TargetResolved { worktree, .. } => Ok(worktree.path.into()),
            Response::Error(e) => Err(e),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_git_that_hangs_hinders_only_its_own_project() {
    let fx = Fixture::new();
    let mut app = App::new(&fx.live);
    let well = fx.add(&fx.well);
    let stuck = fx.add(&fx.stuck);
    fx.hang();

    let start = Instant::now();
    assert_eq!(fx.target(&fx.well), Ok(fx.well.clone()));
    let first = start.elapsed();
    assert!(first < LIMIT + SLACK, "{first:?}");
    // Known not to answer, it isn't given as long again.
    let start = Instant::now();
    assert_eq!(fx.target(&linked(&fx.well)), Ok(linked(&fx.well)));
    let second = start.elapsed();
    assert!(second < SLACK, "{second:?}");

    let start = Instant::now();
    let session = fx.live.ctl(Ctl::SessionNew {
        cwd: linked(&fx.well),
        harness: rampant_model::Harness::Claude,
        ask_approvals: false,
    });
    assert!(
        matches!(session, Response::SessionStarted { .. }),
        "{session:?}"
    );
    let shell = app.act(Action::CreateShell {
        worktree: WorktreeRef {
            project: well,
            path: fx.well.to_str().unwrap().into(),
        },
    });
    assert!(matches!(shell, ActResult::Done { .. }), "{shell:?}");
    assert!(start.elapsed() < LIMIT + SLACK, "{:?}", start.elapsed());

    let why = format!("cannot list the worktrees of {}: ", fx.stuck.display());
    for dir in [fx.stuck.clone(), fx.stuck.join("sub"), linked(&fx.stuck)] {
        let e = fx.target(&dir).unwrap_err();
        assert!(e.starts_with(&why), "{}: {e}", dir.display());
    }
    let session = fx.live.ctl(Ctl::SessionNew {
        cwd: linked(&fx.stuck),
        harness: rampant_model::Harness::Claude,
        ask_approvals: false,
    });
    assert!(
        matches!(&session, Response::Error(e) if e.starts_with(&why)),
        "{session:?}"
    );
    let shell = app.act(Action::CreateShell {
        worktree: WorktreeRef {
            project: stuck.clone(),
            path: linked(&fx.stuck).join("elsewhere").to_str().unwrap().into(),
        },
    });
    assert!(
        matches!(&shell, ActResult::Rejected { reason: Rejection::Internal { message } }
            if message.starts_with(&why)),
        "{shell:?}"
    );
    match app.fetch(FetchReq::CleanupCandidates { project: None }) {
        Ok(FetchBody::CleanupCandidates { rows, failed }) => {
            assert_eq!(rows.len(), 1);
            let [(of, why)] = &failed[..] else {
                panic!("{failed:?}")
            };
            assert_eq!(*of, stuck);
            assert!(why.contains("too long"), "{why}");
        }
        other => panic!("{other:?}"),
    }

    // However often it is asked for its worktrees, a project has a git or
    // two running at a time, and those that hang are killed and reaped.
    let running = |pids: &[i32]| {
        // A zombie counts: it wasn't reaped.
        let there = |pid: &&i32| unsafe { libc::kill(**pid, 0) } == 0;
        pids.iter().filter(there).count()
    };
    let before = fx.hung();
    wait_until("the earlier gits to be reaped", || running(&before) == 0);
    let until = Instant::now() + 2 * LIMIT;
    while Instant::now() < until {
        assert_eq!(fx.target(&fx.well), Ok(fx.well.clone()));
        fx.live.ctl(Ctl::ProjectRefresh);
        let hung = fx.hung();
        // One for the command, one for the sidebar.
        assert!(running(&hung) <= 2, "{hung:?}");
    }
    let hung = fx.hung();
    assert!(!hung.is_empty());
    // Killed, not let go: the fake git still hangs.
    wait_until("the gits to be reaped", || running(&hung) == 0);
    assert!(hung.iter().all(|pid| !alive(*pid)));

    fx.answer();
    wait_until("the project to answer again", || {
        fx.target(&fx.stuck) == Ok(fx.stuck.clone())
    });
    assert_eq!(fx.target(&linked(&fx.stuck)), Ok(linked(&fx.stuck)));
}
