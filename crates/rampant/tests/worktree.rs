#![cfg(unix)]
//! `rampant worktree` against a live rampantd and a real repository.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A rampantd on a channel of its own with a registered repository, `proj`,
/// and an `xdg` config home to hold a global workmux config. Dropping it
/// ends rampantd.
struct Rampant {
    /// First, to drop before the home rampantd's files are in.
    _end: rampant_run::procs::ChannelGuard,
    channel: String,
    home: tempfile::TempDir,
    vars: Vec<(&'static str, OsString)>,
    repo: PathBuf,
}

impl Rampant {
    fn start(name: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(home.path()).unwrap().join("proj");
        std::fs::create_dir(&repo).unwrap();
        std::fs::create_dir(home.path().join("xdg")).unwrap();
        // rampantd's git commits a rebase with the user's identity.
        std::fs::write(
            home.path().join(".gitconfig"),
            "[user]\n\tname = t\n\temail = t@t\n",
        )
        .unwrap();
        let channel = format!("test-worktree-{name}-{}", std::process::id());
        let uid = std::os::unix::fs::MetadataExt::uid(&home.path().metadata().unwrap());
        let paths = rampant_core::channel::ChannelPaths::new(
            rampant_core::channel::Channel::parse(&channel).unwrap(),
            home.path(),
            uid,
        );
        let rampant = Self {
            _end: rampant_run::procs::ChannelGuard::new(paths),
            channel,
            vars: vec![
                (
                    "RAMPANTD_BIN",
                    rampant_fake::locate::cargo_bin(
                        "rampant-daemon",
                        "rampantd",
                        "RAMPANT_TEST_RAMPANTD_BIN",
                    )
                    .into(),
                ),
                (
                    "RAMPANT_SHIM_BIN",
                    rampant_fake::locate::cargo_bin(
                        "rampant-shim",
                        "rampant-shim",
                        "RAMPANT_TEST_SHIM_BIN",
                    )
                    .into(),
                ),
            ],
            home,
            repo,
        };
        rampant.git(&rampant.repo, &["init", "-q", "-b", "main"]);
        rampant.commit(&rampant.repo, "README", "init\n");
        rampant.ok(&["ctl", "start"]);
        rampant.ok(&["ctl", "project", "add", rampant.repo.to_str().unwrap()]);
        rampant
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut cmd = rampant_fake::locate::channel_command(rampant_bin());
        cmd.args(args)
            .current_dir(dir)
            .env("RAMPANT_CHANNEL", &self.channel)
            .env("HOME", self.home.path())
            .env("XDG_CONFIG_HOME", self.home.path().join("xdg"))
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env_remove("RAMPANT_SESSION")
            .env_remove("RAMPANT_WORKTREE")
            .envs(self.vars.iter().map(|(k, v)| (k, v)));
        cmd
    }

    /// `rampant args` in the repository.
    fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.repo, args)
    }

    fn run_in(&self, dir: &Path, args: &[&str]) -> Output {
        self.command(dir, args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .env("HOME", self.home.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// Commits `content` to `file` in `dir`.
    fn commit(&self, dir: &Path, file: &str, content: &str) {
        std::fs::write(dir.join(file), content).unwrap();
        self.git(dir, &["add", file]);
        self.git(dir, &["commit", "-q", "-m", file]);
    }

    /// A worktree of a new branch `name` off main, with one commit.
    fn worktree(&self, name: &str) -> PathBuf {
        let path = self.repo.parent().unwrap().join(name);
        self.git(
            &self.repo,
            &["worktree", "add", "-q", "-b", name, path.to_str().unwrap()],
        );
        let path = std::fs::canonicalize(path).unwrap();
        self.commit(&path, &format!("{name}.txt"), "x\n");
        path
    }

    fn branch_hooks(&self, yaml: &str) {
        let config = rampant_worktree::workmux::convert(yaml, None).unwrap();
        for entry in std::fs::read_dir(self.repo.parent().unwrap()).unwrap() {
            let dir = entry.unwrap().path();
            if dir.join(".git").is_file() {
                std::fs::write(dir.join(".rampant.yaml"), &config.project).unwrap();
            }
        }
    }

    fn rev(&self, rev: &str) -> String {
        self.git(&self.repo, &["rev-parse", rev])
    }

    fn branch_exists(&self, name: &str) -> bool {
        !self.git(&self.repo, &["branch", "--list", name]).is_empty()
    }

    /// A commit on main after the worktree branched, so the branch is
    /// diverged.
    fn advance_main(&self) {
        self.commit(&self.repo, "main.txt", "m\n");
    }
}

fn text(out: &Output) -> String {
    format!(
        "exit {:?}\n{}{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn rampant_bin() -> PathBuf {
    rampant_fake::locate::own_bin("RAMPANT_TEST_RAMPANT_BIN", env!("CARGO_BIN_EXE_rampant"))
}

#[test]
fn merge_fast_forwards_and_removes_the_worktree_and_its_branch_by_default() {
    let rampant = Rampant::start("merge");
    let path = rampant.worktree("feat");
    let tip = rampant.rev("feat");
    let out = rampant.run(&["worktree", "merge", "feat"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(rampant.rev("main"), tip);
    assert!(!path.exists());
    assert!(!rampant.branch_exists("feat"));
    let removed = rampant.ok(&["worktree", "removed"]);
    assert!(removed.contains("feat"), "{removed}");

    // `--keep-branch` removes only the worktree.
    let path = rampant.worktree("kept");
    let tip = rampant.rev("kept");
    rampant.ok(&["worktree", "merge", "kept", "--keep-branch"]);
    assert_eq!(rampant.rev("main"), tip);
    assert!(!path.exists());
    assert!(rampant.branch_exists("kept"));

    // A base checked out nowhere moves too.
    let path = rampant.worktree("last");
    let tip = rampant.rev("last");
    rampant.git(&rampant.repo, &["switch", "-q", "-c", "elsewhere"]);
    rampant.ok(&["worktree", "merge", "last", "--keep"]);
    assert_eq!(rampant.rev("main"), tip);
    assert_ne!(rampant.rev("elsewhere"), tip);
    assert!(path.exists());
    assert!(rampant.branch_exists("last"));
}

/// Record each hook's branch and first parent outside the checkouts.
/// Only the first merge stops at the barrier.
const MERGE_BARRIER: &str = r#"pre_merge:
  - |
    dir="$RAMPANT_PROJECT_ROOT/.."
    branch=$(git branch --show-current)
    echo "$branch $(git rev-parse HEAD^)" >> "$dir/hooks"
    if [ "$branch" = first ]; then
      while [ ! -f "$dir/release" ]; do sleep 0.05; done
      if [ -f "$dir/fail" ]; then echo "gate failed"; exit 7; fi
    fi
"#;

fn start_merge(rampant: &Rampant, name: &str, ahead: usize) -> Child {
    let log = rampant.home.path().join(format!("{name}.stderr"));
    let mut child = rampant
        .command(&rampant.repo, &["worktree", "merge", name, "--keep"])
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let (path, expected) = if ahead == 0 {
        (rampant.home.path().join("hooks"), "first ".to_owned())
    } else {
        (
            log.clone(),
            format!("waiting to merge into main ({ahead} ahead)"),
        )
    };
    let end = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&path)
        .unwrap_or_default()
        .contains(&expected)
    {
        assert!(
            child.try_wait().unwrap().is_none() && Instant::now() < end,
            "waiting for {expected}: {}",
            std::fs::read_to_string(&log).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    child
}

#[test]
fn merges_gate_in_order_on_the_previous_merges_tip() {
    let rampant = Rampant::start("queue");
    for name in ["first", "second", "third", "other"] {
        rampant.worktree(name);
    }
    rampant.git(&rampant.repo, &["branch", "release"]);
    rampant.branch_hooks(MERGE_BARRIER);
    let initial = rampant.rev("main");
    let hooks = || std::fs::read_to_string(rampant.home.path().join("hooks")).unwrap();
    let first = start_merge(&rampant, "first", 0);
    let second = start_merge(&rampant, "second", 1);
    let third = start_merge(&rampant, "third", 2);
    // A waiter leaves its checkout available until its turn.
    rampant.ok(&["worktree", "rebase", "second"]);
    let duplicate = rampant.run(&["worktree", "merge", "first", "--keep"]);
    assert!(
        !duplicate.status.success() && stderr(&duplicate).contains("another worktree operation"),
        "{}",
        text(&duplicate)
    );
    rampant.ok(&["worktree", "merge", "other", "--into", "release", "--keep"]);
    assert_eq!(hooks(), format!("first {initial}\nother {initial}\n"));
    std::fs::write(rampant.home.path().join("release"), "").unwrap();
    for child in [first, second, third] {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }
    assert_eq!(
        hooks(),
        format!(
            "first {initial}\nother {initial}\nsecond {}\nthird {}\n",
            rampant.rev("first"),
            rampant.rev("second")
        )
    );
    assert_eq!(rampant.rev("main"), rampant.rev("third"));
}

#[test]
fn a_failed_merge_releases_the_next_live_waiter() {
    let rampant = Rampant::start("cancel");
    for name in ["first", "canceled", "next"] {
        rampant.worktree(name);
    }
    rampant.branch_hooks(MERGE_BARRIER);
    let initial = rampant.rev("main");
    let mut first = start_merge(&rampant, "first", 0);
    let mut canceled = start_merge(&rampant, "canceled", 1);
    let mut next = start_merge(&rampant, "next", 2);
    canceled.kill().unwrap();
    canceled.wait().unwrap();
    std::fs::write(rampant.home.path().join("fail"), "").unwrap();
    std::fs::write(rampant.home.path().join("release"), "").unwrap();
    assert!(!first.wait().unwrap().success());
    assert!(
        std::fs::read_to_string(rampant.home.path().join("first.stderr"))
            .unwrap()
            .contains("gate failed")
    );
    assert!(next.wait().unwrap().success());
    assert_eq!(rampant.rev("main"), rampant.rev("next"));
    assert_eq!(
        std::fs::read_to_string(rampant.home.path().join("hooks")).unwrap(),
        format!("first {initial}\nnext {initial}\n")
    );
}

/// Forcing is for a worktree that stays: removing one takes its agents'
/// directory.
#[test]
fn merge_takes_force_only_with_keep() {
    let rampant = Rampant::start("force");
    rampant.worktree("feat");
    let main = rampant.rev("main");
    let out = rampant.run(&["worktree", "merge", "feat", "-f"]);
    assert!(
        !out.status.success() && stderr(&out).contains("--keep"),
        "{}",
        text(&out)
    );
    assert_eq!(rampant.rev("main"), main);
    rampant.ok(&["worktree", "merge", "feat", "--keep", "-f"]);
    assert_eq!(rampant.rev("main"), rampant.rev("feat"));
}

#[test]
fn a_diverged_branch_is_rebased_unless_no_rebase() {
    let rampant = Rampant::start("diverged");
    let path = rampant.worktree("feat");
    rampant.advance_main();
    let main = rampant.rev("main");
    let out = rampant.run(&["worktree", "merge", "feat", "--no-rebase"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(stderr(&out).contains("--no-rebase"), "{}", text(&out));
    assert_eq!(rampant.rev("main"), main);
    assert!(path.exists());

    rampant.ok(&["worktree", "merge", "feat"]);
    assert_ne!(rampant.rev("main"), main);
    assert_eq!(
        rampant.git(&rampant.repo, &["rev-list", "--merges", "--count", "main"]),
        "0"
    );
    assert!(!path.exists());
    // Both commits are on main.
    assert!(rampant.repo.join("feat.txt").exists());
    assert!(rampant.repo.join("main.txt").exists());
}

#[test]
fn explicit_rebase_overrides_project_fast_forward_only() {
    let rampant = Rampant::start("fast");
    let path = rampant.worktree("feat");
    rampant.commit(&rampant.repo, "other", "diverged");
    std::fs::write(path.join(".rampant.yaml"), "worktree: {rebase: false}").unwrap();
    let main = rampant.rev("main");
    let out = rampant.run(&["worktree", "merge", "feat"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(rampant.rev("main"), main);
    assert!(stderr(&out).contains("--rebase"), "{}", text(&out));
    rampant.ok(&["worktree", "merge", "feat", "--rebase", "--keep"]);
    assert_eq!(rampant.rev("main"), rampant.rev("feat"));
}

#[test]
fn rebase_follows_the_recorded_base_and_set_base_changes_it() {
    let rampant = Rampant::start("rebase");
    let path = rampant.worktree("feat");
    rampant.advance_main();
    let out = rampant.ok(&["worktree", "rebase", "feat"]);
    assert!(out.contains("rebased feat onto main"), "{out}");
    assert!(path.join("main.txt").exists());
    let out = rampant.ok(&["worktree", "rebase", "feat"]);
    assert!(out.contains("already on main"), "{out}");

    // Run from inside the worktree, onto a revision given.
    rampant.git(&rampant.repo, &["branch", "other", "main"]);
    rampant.commit(&rampant.repo, "main2.txt", "m\n");
    rampant.git(&rampant.repo, &["checkout", "-q", "other"]);
    rampant.commit(&rampant.repo, "other.txt", "o\n");
    rampant.git(&rampant.repo, &["checkout", "-q", "main"]);
    let out = rampant.run_in(&path, &["worktree", "set-base", "other"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        rampant.git(&rampant.repo, &["config", "branch.feat.rampant-base"]),
        "other"
    );
    let out = rampant.run_in(&path, &["worktree", "rebase"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(path.join("other.txt").exists());
    assert!(!path.join("main2.txt").exists());

    let out = rampant.run_in(&path, &["worktree", "rebase", "--onto", "main"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(path.join("main2.txt").exists());

    let out = rampant.run(&["worktree", "set-base", "nonesuch", "feat"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("isn't a local branch"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_conflicting_rebase_stops_and_is_left_for_the_user() {
    let rampant = Rampant::start("conflict");
    let path = rampant.worktree("feat");
    rampant.commit(&path, "README", "feature\n");
    rampant.commit(&rampant.repo, "README", "main\n");
    let out = rampant.run_in(&path, &["worktree", "rebase"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        stderr(&out).contains("git rebase --continue"),
        "{}",
        text(&out)
    );
    let marker = rampant.git(&path, &["rev-parse", "--git-path", "rebase-merge"]);
    assert!(path.join(marker).exists());
    let out = rampant.run_in(&path, &["worktree", "rebase"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("operation in progress"),
        "{}",
        text(&out)
    );
}

#[test]
fn list_and_path_describe_the_worktrees() {
    let rampant = Rampant::start("list");
    let path = rampant.worktree("feat");
    rampant.advance_main();
    std::fs::write(path.join("feat.txt"), "dirty\n").unwrap();

    let out = rampant.ok(&["worktree", "list"]);
    let line = out.lines().find(|l| l.starts_with("feat\t")).unwrap();
    assert!(line.contains("\tmain\t"), "{out}");
    assert!(line.contains("1 changed"), "{out}");
    assert!(line.contains("1 ahead, 1 behind"), "{out}");
    assert!(line.ends_with(path.to_str().unwrap()), "{out}");

    let json = rampant.ok(&["worktree", "list", "--json"]);
    let rows: Vec<serde_json::Value> = json
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["main"], true);
    assert_eq!(rows[1]["branch"], "feat");
    assert_eq!(rows[1]["base"], "main");
    assert_eq!(rows[1]["changed"], 1);
    assert_eq!(rows[1]["ahead"], 1);
    assert_eq!(rows[1]["behind"], 1);

    assert_eq!(
        rampant.ok(&["worktree", "path", "feat"]).trim(),
        path.to_str().unwrap()
    );
    assert_eq!(
        rampant.ok(&["worktree", "path", "main"]).trim(),
        rampant.repo.to_str().unwrap()
    );
    assert!(
        !rampant
            .run(&["worktree", "path", "nonesuch"])
            .status
            .success()
    );

    // A file stands for the project it is in.
    let out = rampant.ok(&[
        "ctl",
        "act",
        "new-worktree",
        "--project",
        rampant.repo.join("README").to_str().unwrap(),
        "from-file",
    ]);
    assert!(out.contains("from-file"), "{out}");
}

#[test]
fn remove_stops_for_what_would_be_lost_unless_forced() {
    let rampant = Rampant::start("remove");
    let path = rampant.worktree("feat");
    let out = rampant.run(&["worktree", "remove", "feat"]);
    assert!(!out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("1 unpushed commit"), "{}", text(&out));
    assert!(stdout.contains("not removed: -f to"), "{}", text(&out));
    assert!(path.exists());

    // Kept branch: its commit isn't lost, so nothing stops it.
    let out = rampant.run(&["worktree", "remove", "feat", "--keep-branch"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!path.exists());
    assert!(rampant.branch_exists("feat"));

    let path = rampant.worktree("two");
    std::fs::write(path.join("scratch"), "u\n").unwrap();
    let out = rampant.run(&["worktree", "remove", "two"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(path.exists());
    let out = rampant.run(&["worktree", "remove", "two", "-f"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!path.exists());
    assert!(!rampant.branch_exists("two"));

    // Merged and clean, so it goes without -f.
    let path = rampant.worktree("three");
    rampant.ok(&["worktree", "merge", "three", "--keep"]);
    rampant.ok(&["worktree", "remove", "three"]);
    assert!(!path.exists());
}

/// A name in `worktree.cleanup.disposable` needs no `-f`, nor does a
/// build directory the list leaves out; any other ignored file does.
#[test]
fn remove_stops_for_ignored_files_the_config_does_not_name() {
    let rampant = Rampant::start("disposable");
    let config = rampant.home.path().join("xdg/rampant");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        "worktree: { cleanup: { disposable: [.check-logs] } }\n",
    )
    .unwrap();
    rampant.ok(&["ctl", "restart"]);
    rampant.commit(&rampant.repo, ".gitignore", ".check-logs/\ntarget/\n.env\n");

    let path = rampant.worktree("feat");
    rampant.ok(&["worktree", "merge", "feat", "--keep"]);
    for dir in [".check-logs", "target"] {
        std::fs::create_dir(path.join(dir)).unwrap();
        std::fs::write(path.join(dir).join("out"), "x\n").unwrap();
    }
    std::fs::write(path.join(".env"), "KEY=1\n").unwrap();
    let out = rampant.run(&["worktree", "remove", "feat"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("! .env  (ignored"), "{}", text(&out));
    assert!(!text(&out).contains("more)"), "{}", text(&out));
    assert!(!text(&out).contains(".check-logs"), "{}", text(&out));
    assert!(path.join(".env").exists());

    std::fs::remove_file(path.join(".env")).unwrap();
    let said = rampant.ok(&["worktree", "remove", "feat"]);
    assert!(said.contains("nothing to lose"), "{said}");
    assert!(!path.exists());
    assert!(!rampant.branch_exists("feat"));
}

/// From a terminal of the worktree itself: the command asking and the
/// prompt's gitstatusd need no `-f`, a background job does.
#[test]
fn remove_from_its_own_terminal_stops_only_for_other_commands() {
    let rampant = Rampant::start("own-terminal");
    let path = rampant.worktree("own");
    let out = rampant.home.path().join("out");
    let script = rampant.home.path().join("script");
    let (bin, log) = (rampant_bin(), out.display());
    // `sh script` is an ancestor of the command too. The job's group and
    // parent end, as gitstatusd's do.
    std::fs::write(
        &script,
        format!(
            "(bash -c 'exec -a gitstatusd sleep 300' &)\n\
             sleep 300 & job=$!\n\
             sleep 1\n\
             '{bin}' worktree remove own --keep-branch >'{log}.busy' 2>&1\n\
             echo \"exit $?\" >>'{log}.busy'\n\
             kill $job; wait $job 2>/dev/null\n\
             '{bin}' worktree remove own --keep-branch >'{log}.idle' 2>&1\n\
             echo \"exit $?\" >>'{log}.idle'\n",
            bin = Path::new(&bin).display(),
        ),
    )
    .unwrap();
    rampant.ok(&[
        "terminal",
        "create",
        "--worktree",
        path.to_str().unwrap(),
        "--command",
        &format!("sh '{}'; true", script.display()),
    ]);
    let read = |name: &str| {
        std::fs::read_to_string(format!("{log}.{name}")).unwrap_or_else(|e| e.to_string())
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while path.exists() {
        assert!(
            Instant::now() < deadline,
            "not removed: {}\n{}",
            read("busy"),
            read("idle")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let busy = read("busy");
    assert!(busy.contains("stops: sleep (in a shell)\n"), "{busy}");
    assert!(busy.contains("not removed: -f to stop 1"), "{busy}");
    assert!(busy.contains("exit 1"), "{busy}");
    let idle = read("idle");
    assert!(!idle.contains("stops:"), "{idle}");
    assert!(!idle.contains("not removed"), "{idle}");
}

#[test]
fn remove_refuses_a_dirty_submodule_even_when_forced() {
    let rampant = Rampant::start("submodule");
    let lib = rampant.repo.parent().unwrap().join("lib");
    std::fs::create_dir(&lib).unwrap();
    rampant.git(&lib, &["init", "-q", "-b", "main"]);
    rampant.commit(&lib, "lib.txt", "v1\n");
    let file = ["-c", "protocol.file.allow=always"];
    let url = lib.to_str().unwrap();
    rampant.git(
        &rampant.repo,
        &[&file[..], &["submodule", "add", "-q", url, "lib"]].concat(),
    );
    rampant.git(&rampant.repo, &["commit", "-q", "-m", "add lib"]);
    let path = rampant.worktree("feat");
    rampant.git(
        &path,
        &[&file[..], &["submodule", "update", "-q", "--init"]].concat(),
    );
    std::fs::write(path.join("lib/lib.txt"), "mine\n").unwrap();

    let out = rampant.run(&["worktree", "remove", "feat", "--force", "--keep-branch"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("submodule lib has changes a snapshot can't keep"),
        "{}",
        text(&out)
    );
    assert_eq!(
        std::fs::read_to_string(path.join("lib/lib.txt")).unwrap(),
        "mine\n"
    );
}

#[test]
fn a_failing_pre_merge_hook_shows_its_output_and_merges_nothing() {
    let rampant = Rampant::start("hook");
    let path = rampant.worktree("feat");
    rampant.branch_hooks("pre_merge:\n  - echo lint says no; exit 3\n");
    let main = rampant.rev("main");
    let out = rampant.run(&["worktree", "merge", "feat"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(stderr(&out).contains("lint says no"), "{}", text(&out));
    assert_eq!(rampant.rev("main"), main);
    assert!(path.exists());
}
