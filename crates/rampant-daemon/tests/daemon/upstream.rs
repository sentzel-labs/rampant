//! How far a project's main checkout is behind its remote, checked by a
//! real rampantd against a bare repository, and bringing it up to date.

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use rampant_client::TopicHandle;
use rampant_protocol::ctl::{Request as Ctl, Response};
use rampant_protocol::{
    ActResult, Action, Created, GitAct, GitDone, GitRefused, ProjectId, Rejection, Row, Topic,
    UpdateRefused, UpstreamRow, WorktreeRef,
};
use support::app::App;
use support::live::Live;

use crate::worktrees::index_rows;

/// A second of rampantd's schedule passes in 5 ms: a project is checked every
/// 1.5 s, and one that failed tried again after 300 ms.
const UNIT: (&str, &str) = ("RAMPANT_TEST_PR_UNIT_MS", "5");

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// Stands in for a remote's end of a fetch: refuses while `refuse` is
/// beside it, asks for a sign-in while `sign-in` is, and logs when each began and ended.
const UPLOAD_PACK: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
[ -e "$dir/refuse" ] && { echo "fatal: no route" >&2; exit 1; }
[ -e "$dir/sign-in" ] && { echo "git@example.com: Permission denied (publickey)." >&2; exit 1; }
echo begin >> "$dir/log"
[ -e "$dir/slow" ] && sleep 0.15
git upload-pack "$@"
status=$?
echo end >> "$dir/log"
exit $status
"#;

struct Fixture {
    app: App,
    index: TopicHandle,
    live: Live,
    dir: PathBuf,
    _tmp: tempfile::TempDir,
}

/// A project whose `main` tracks `origin`'s, and a clone that gives
/// `origin` commits.
struct Project {
    id: ProjectId,
    root: PathBuf,
    other: PathBuf,
}

impl Fixture {
    fn new(scripts: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(tmp.path()).unwrap();
        let pack = dir.join("upload-pack");
        fs::write(&pack, UPLOAD_PACK).unwrap();
        fs::set_permissions(&pack, fs::Permissions::from_mode(0o755)).unwrap();
        let live = Live::with_vars(
            scripts,
            &[
                (rampant_daemon::publish::pr::GH_BIN_ENV, "/nonexistent/gh"),
                UNIT,
            ],
        );
        let mut app = App::new(&live);
        let index = app.subscribe(Topic::Index {});
        Self {
            app,
            index,
            live,
            dir,
            _tmp: tmp,
        }
    }

    /// [`Self::unlisted`], listed in the sidebar.
    fn project(&mut self, name: &str, behind: usize) -> Project {
        let project = self.unlisted(name, behind);
        self.list(&project);
        project
    }

    fn list(&mut self, project: &Project) {
        let project = project.id.clone();
        let done = self.app.act(Action::ListSidebarProject { project });
        assert!(matches!(done, ActResult::Done { .. }), "{done:?}");
    }

    /// A project named `name`, behind by `behind` commits its repository
    /// hasn't heard of.
    fn unlisted(&self, name: &str, behind: usize) -> Project {
        let bare = self.dir.join(format!("{name}.git"));
        let url = bare.to_str().unwrap();
        git(&self.dir, &["init", "-q", "--bare", "-b", "main", url]);
        let root = self.dir.join(name);
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        commit(&root, "README", "hello\n");
        git(&root, &["remote", "add", "origin", url]);
        git(&root, &["push", "-q", "-u", "origin", "main"]);
        let pack = self.dir.join("upload-pack");
        let pack = ["config", "remote.origin.uploadpack", pack.to_str().unwrap()];
        git(&root, &pack);
        let other = self.dir.join(format!("{name}-other"));
        git(&self.dir, &["clone", "-q", url, other.to_str().unwrap()]);
        let mut project = Project {
            id: ProjectId(String::new()),
            root,
            other,
        };
        for n in 0..behind {
            project.push(&format!("newer-{n}"), "newer\n");
        }
        project.id = self.add(&project.root);
        project
    }

    fn add(&self, root: &Path) -> ProjectId {
        match self.live.ctl(Ctl::ProjectAdd {
            path: root.to_owned(),
            name: None,
        }) {
            Response::ProjectAdded { project_id, .. } => ProjectId(project_id),
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn wait(&mut self, what: &str, id: &ProjectId, cond: impl Fn(Option<&UpstreamRow>) -> bool) {
        let index = self.index;
        self.app.wait(what, |app| {
            index_rows(app, index).iter().any(|row| match row {
                Row::Worktree(w) => w.main && w.project == *id && cond(w.upstream.as_ref()),
                _ => false,
            })
        });
    }

    #[track_caller]
    fn behind(&mut self, project: &Project, n: u64) {
        self.wait(&format!("{n} behind"), &project.id, |up| {
            up.is_some_and(|up| up.behind == Some(n) && up.name == "origin/main" && !up.failed)
        });
    }

    fn update(&mut self, project: &Project, busy: bool) -> ActResult {
        self.app.act(Action::Git {
            worktree: project.worktree(),
            act: GitAct::Update {
                branch: "main".into(),
                busy,
            },
        })
    }
}

impl Project {
    fn push(&self, file: &str, text: &str) -> String {
        let tip = commit(&self.other, file, text);
        git(&self.other, &["push", "-q"]);
        tip
    }

    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "main"])
    }

    fn worktree(&self) -> WorktreeRef {
        WorktreeRef {
            project: self.id.clone(),
            path: self.root.to_str().unwrap().to_owned(),
        }
    }
}

fn updated(result: ActResult) -> u64 {
    match result {
        ActResult::Done {
            created:
                Some(Created::Git(GitDone::Updated {
                    branch,
                    from,
                    commits,
                })),
            ..
        } => {
            assert_eq!((&*branch, &*from), ("main", "origin/main"));
            commits
        }
        other => panic!("not updated: {other:?}"),
    }
}

fn refused(result: ActResult) -> UpdateRefused {
    match result {
        ActResult::Rejected {
            reason: Rejection::Git(GitRefused::Update(why)),
        } => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn the_count_follows_the_remote_and_only_a_tracking_branch() {
    let mut fx = Fixture::new(&[]);
    let project = fx.project("repo", 2);
    let was = project.head();
    fx.behind(&project, 2);
    assert_eq!(project.head(), was, "a check moves nothing");
    project.push("third", "3\n");
    fx.behind(&project, 3);
    // The user's own pull counts at once.
    git(&project.root, &["pull", "-q", "--ff-only"]);
    fx.behind(&project, 0);

    // Only a branch that tracks a remote's has a count.
    project.push("fourth", "4\n");
    fx.behind(&project, 1);
    git(&project.root, &["checkout", "-q", "-b", "elsewhere"]);
    fx.wait("no count on another branch", &project.id, |up| up.is_none());
    let update = fx.update(&project, false);
    let what = vec!["HEAD".to_owned()];
    let reason = Rejection::Git(GitRefused::Changed { what });
    assert_eq!(update, ActResult::Rejected { reason });
    git(&project.root, &["checkout", "-q", "main"]);
    fx.behind(&project, 1);
    git(&project.root, &["branch", "--unset-upstream"]);
    fx.wait("no count untracked", &project.id, |up| up.is_none());
    let branch = "main".to_owned();
    let why = refused(fx.update(&project, false));
    assert_eq!(why, UpdateRefused::Untracked { branch });
}

#[test]
fn an_update_moves_main_forward_beside_other_changes() {
    let mut fx = Fixture::new(&[]);
    let project = fx.project("repo", 1);
    fx.behind(&project, 1);
    // One the last check didn't see.
    let tip = project.push("again", "again\n");
    fs::write(project.root.join("README"), "mine\n").unwrap();
    fs::write(project.root.join("loose"), "mine\n").unwrap();
    assert_eq!(updated(fx.update(&project, false)), 2);
    assert_eq!(project.head(), tip);
    assert!(project.root.join("again").exists());
    let status = git(&project.root, &["status", "--porcelain"]);
    assert_eq!(status, "M README\n?? loose");
    fx.behind(&project, 0);
    assert_eq!(updated(fx.update(&project, false)), 0);
}
