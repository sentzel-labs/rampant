//! `rampant add` against a live rampantd whose agents are fake-claude.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use support::{Rampant, text};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Gives the project an `origin` whose `topic` has a commit nothing local
/// has.
fn with_origin(rampant: &Rampant) {
    let origin = rampant.home.path().join("origin.git");
    let origin = origin.to_str().unwrap();
    git(rampant.home.path(), &["init", "-q", "--bare", origin]);
    git(&rampant.repo, &["remote", "add", "origin", origin]);
    git(&rampant.repo, &["checkout", "-q", "-b", "topic"]);
    git(
        &rampant.repo,
        &["commit", "-q", "--allow-empty", "-m", "a colleague's"],
    );
    git(&rampant.repo, &["push", "-q", "origin", "main", "topic"]);
    git(&rampant.repo, &["checkout", "-q", "main"]);
    git(&rampant.repo, &["branch", "-q", "-D", "topic"]);
}

/// The path printed, alone on stdout.
fn path(out: &Output) -> PathBuf {
    assert!(out.status.success(), "{}", text(out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
    PathBuf::from(stdout.trim_end())
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The rows of `ctl layout show` of `kind`.
fn rows(rampant: &Rampant, kind: &str) -> Vec<serde_json::Value> {
    let shown: serde_json::Value =
        serde_json::from_str(&rampant.ok(&["ctl", "layout", "show"])).unwrap();
    let rows = shown["rows"].as_array().unwrap();
    rows.iter().filter_map(|r| r.get(kind).cloned()).collect()
}

/// Whether the app is on the worktree at `path`.
fn shows(rampant: &Rampant, path: &Path) -> bool {
    let path = serde_json::to_string(path.to_str().unwrap()).unwrap();
    rows(rampant, "WorkspaceSelection")
        .iter()
        .any(|r| r.to_string().contains(&path))
}

#[test]
fn a_remotes_branch_opens_with_an_agent_waiting() {
    let rampant = Rampant::start("add-remote", 2);
    with_origin(&rampant);
    let out = rampant.run(&["add", "origin/topic"]);
    let path = path(&out);
    assert_eq!(path.file_name().unwrap(), "topic");
    assert_eq!(
        git(&path, &["rev-parse", "--abbrev-ref", "HEAD", "@{u}"]),
        "topic\norigin/topic"
    );
    assert_eq!(git(&path, &["log", "-1", "--format=%s"]), "a colleague's");
    assert!(stderr(&out).contains("agent: claude"), "{}", text(&out));
    assert!(shows(&rampant, &path));
    let agents = rampant.ok(&["agent", "list"]);
    assert!(agents.contains("topic"), "{agents}");
    // Nothing was sent to it.
    let read = rampant.ok(&["agent", "read", "topic"]);
    assert!(!read.contains("prompt:"), "{read}");

    let out = rampant.run(&["worktree", "add", "origin/topic"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("already checked out"),
        "{}",
        text(&out)
    );

    // A remote out of reach warns once and uses the copy fetched before.
    let tip = git(&rampant.repo, &["rev-parse", "origin/topic"]);
    for name in ["second", "third"] {
        let rref = format!("refs/remotes/origin/{name}");
        git(&rampant.repo, &["update-ref", &rref, &tip]);
    }
    git(
        &rampant.repo,
        &["remote", "set-url", "origin", "/nowhere.git"],
    );
    let out = rampant.run(&["add", "origin/second", "--no-agent", "--background"]);
    assert_eq!(git(&self::path(&out), &["rev-parse", "HEAD"]), tip);
    let err = stderr(&out);
    assert!(err.contains("Fetch origin/second\n"), "{err}");
    assert_eq!(
        err.matches("warning: may be out of date: couldn't fetch origin/second\n")
            .count(),
        1,
        "{err}"
    );
    let out = rampant.run(&["agent", "new", "--branch", "origin/third", "done it"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        stderr(&out).contains("may be out of date"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_new_branch_takes_a_prompt_and_can_stay_in_the_background() {
    let rampant = Rampant::start("add-new", 2);
    with_origin(&rampant);
    let out = rampant.run(&["add", "fix-x", "--background", "-p", "done fix it"]);
    let made = path(&out);
    assert!(!stderr(&out).contains("note:"), "{}", text(&out));
    assert!(!shows(&rampant, &made));
    let out = rampant.run(&["agent", "wait", "fix-x", "--timeout", "60s"]);
    assert!(text(&out).contains("done fix it"), "{}", text(&out));

    // A name only a remote has is a new branch, and says so.
    let out = rampant.run(&["add", "topic", "--background"]);
    let made = path(&out);
    assert!(stderr(&out).contains("use origin/topic"), "{}", text(&out));
    assert_eq!(git(&made, &["log", "-1", "--format=%s"]), "init");
}

#[test]
fn without_an_agent_it_opens_a_shell() {
    let rampant = Rampant::start("add-shell", 0);
    let out = rampant.run(&["add", "look", "--no-agent"]);
    let made = path(&out);
    assert!(shows(&rampant, &made));
    let layouts = rows(&rampant, "WorktreeLayout");
    let layout = layouts
        .iter()
        .find(|l| l.to_string().contains("look"))
        .unwrap_or_else(|| panic!("no tab: {layouts:?}"));
    assert_eq!(layout["windows"].as_array().unwrap().len(), 1, "{layout}");
    let agents = rampant.ok(&["agent", "list"]);
    assert!(!agents.contains("look"), "{agents}");

    // In the background, it only makes the worktree.
    let made = path(&rampant.run(&["add", "quiet", "--no-agent", "--background"]));
    assert!(made.is_dir() && !shows(&rampant, &made));
}

#[test]
fn an_agent_running_it_never_moves_the_app() {
    let rampant = Rampant::start("add-agent", 2);
    rampant.ok(&["agent", "new", "done first"]);
    let sessions = rampant.sessions();
    let me = sessions.lines().next().unwrap();
    let out = rampant
        .command(&["add", "side", "-p", "done aside"])
        .env("RAMPANT_SESSION", me)
        .output()
        .unwrap();
    assert!(!shows(&rampant, &path(&out)));
    // It is nobody's worker.
    let children = rampant
        .command(&["agent", "list", "--children"])
        .env("RAMPANT_SESSION", me)
        .output()
        .unwrap();
    assert!(!text(&children).contains("side"), "{}", text(&children));
}

#[test]
fn a_failed_hook_says_how_to_go_on() {
    let rampant = Rampant::start("add-hook", 1);
    std::fs::write(
        rampant.repo.join(".rampant.yaml"),
        "worktree:\n  hooks:\n    post_create:\n      - echo no network; exit 3\n",
    )
    .unwrap();
    let out = rampant.run(&["add", "broken"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(out.stdout.is_empty(), "{}", text(&out));
    assert!(err.contains("Check out files\n"), "{err}");
    assert!(err.contains("no network"), "{err}");
    assert!(err.contains("retry-worktree-op"), "{err}");
    // Its chat, which offers the retry, shows already.
    let home = std::fs::canonicalize(rampant.home.path()).unwrap();
    assert!(shows(&rampant, &home.join("proj__worktrees/broken")));
}

#[test]
fn a_path_points_to_rampant_open() {
    let rampant = Rampant::prepare("add-path", 0);
    let root = rampant.repo.to_str().unwrap();
    for name in [".", root] {
        let out = rampant.run(&["add", name]);
        assert!(!out.status.success());
        assert!(stderr(&out).contains("rampant open"), "{}", text(&out));
    }
}

#[test]
fn a_new_branch_starts_from_the_remotes_newer_base() {
    let rampant = Rampant::start("add-behind", 2);
    with_origin(&rampant);
    git(
        &rampant.repo,
        &["branch", "-q", "-u", "origin/main", "main"],
    );
    let origin = rampant.home.path().join("origin.git");
    git(&origin, &["update-ref", "refs/heads/main", "topic"]);
    let tip = git(&origin, &["rev-parse", "main"]);
    let was = git(&rampant.repo, &["rev-parse", "main"]);
    let out = rampant.run(&["add", "one", "--background"]);
    assert_eq!(git(&path(&out), &["rev-parse", "HEAD"]), tip);
    let err = stderr(&out);
    assert!(err.contains("Fetch origin/main\n"), "{err}");
    assert!(!err.contains("warning:"), "{err}");
    let out = rampant.run(&["agent", "new", "--branch", "two", "done it"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(git(&rampant.repo, &["rev-parse", "two"]), tip);
    assert_eq!(git(&rampant.repo, &["rev-parse", "main"]), was);
}
