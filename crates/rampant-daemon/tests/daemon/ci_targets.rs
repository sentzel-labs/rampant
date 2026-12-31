//! CI watches of a named branch, tag or workflow run, against a stand-in
//! `gh` that answers from files.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use rampant_client::ctl::{Request as Ctl, Response};
use rampant_model::{ItemBody, PromptSource, RampantSource, SessionId};
use rampant_protocol::{CiCommand, CiTarget, FetchBody, FetchError, FetchReq, SendMode};
use serde_json::{Value, json};

use crate::commands::send;
use crate::support::app::App;
use crate::support::live::{Live, link_script};
use crate::support::wait_until;

/// Answers a GraphQL read of a ref from the file named after it, and a REST
/// read from the file named after its path.
const GH: &str = r#"#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
 *'pullRequests(headRefName:$branch'*) echo '{"data":{"repository":{"pullRequests":{"pageInfo":{"hasNextPage":false},"nodes":[]}}}}';;
 *graphql*refs/*) name=$(printf %s "$*" | sed 's/.*"refs\/\([^"]*\)".*/\1/' | tr / _)
   test -e "$name" && cat "$name" || echo '{"data":{"repository":{"ref":null}}}';;
 *graphql*) echo '{}';;
 *) for last; do :; done
   name=$(printf %s "${last%%\?*}" | tr / _)
   test -e "$name" && cat "$name" || { echo 'gh: Not Found (HTTP 404)' >&2; exit 1; };;
esac
"#;

struct Fx {
    /// rampantd takes one app at a time.
    app: RefCell<Option<App>>,
    live: Live,
    stub: tempfile::TempDir,
    /// A linked worktree with a detached HEAD.
    release: PathBuf,
    id: String,
    session: SessionId,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn sha(c: &str) -> String {
    c.repeat(40)
}
/// A job of the commit's checks: its ID and conclusion, "" while it runs.
fn check((id, conclusion): &(&str, &str)) -> Value {
    let status = match *conclusion {
        "" => "IN_PROGRESS",
        _ => "COMPLETED",
    };
    let steps = if id.starts_with("unrun") { 0 } else { 4 };
    json!({"id":id,"name":id,"checkSuite":{"id":"s","workflowRun":{"databaseId":5}},
        "status":status,"conclusion":conclusion,"steps":{"totalCount":steps}})
}
fn commit(head: &str, checks: &[(&str, &str)]) -> Value {
    let any = |c: &str| checks.iter().any(|(_, x)| *x == c);
    let state = match () {
        _ if any("FAILURE") || any("CANCELLED") => "FAILURE",
        _ if any("") => "PENDING",
        _ => "SUCCESS",
    };
    let roll = (!checks.is_empty()).then(|| {
        json!({"state":state,"contexts":{"totalCount":checks.len(),
            "pageInfo":{"hasNextPage":false},
            "nodes":checks.iter().map(check).collect::<Vec<_>>()}})
    });
    json!({"oid":head,"statusCheckRollup":roll})
}

impl Fx {
    fn new() -> Self {
        let stub = tempfile::tempdir().unwrap();
        let gh = stub.path().join("gh");
        link_script(&gh, GH);
        let gh: &'static str = Box::leak(gh.to_str().unwrap().to_owned().into_boxed_str());
        let live = Live::with_config(
            &["### respond", "### respond"],
            &[
                (rampant_daemon::publish::pr::GH_BIN_ENV, gh),
                ("RAMPANT_TEST_PR_UNIT_MS", "10"),
            ],
            "",
        );
        let main = live.env.home.path().canonicalize().unwrap().join("widget");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "x"]);
        git(
            &main,
            &["remote", "add", "origin", "git@github.com:acme/widget.git"],
        );
        git(&main, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&main, &["branch", "-q", "-u", "origin/main"]);
        let release = main.with_file_name("release");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                release.to_str().unwrap(),
            ],
        );
        git(
            &release,
            &["commit", "-q", "--allow-empty", "-m", "release"],
        );
        assert!(matches!(
            live.ctl(Ctl::ProjectAdd {
                path: main.clone(),
                name: None,
            }),
            Response::ProjectAdded { .. }
        ));
        let Response::SessionStarted { session_id, .. } = live.ctl(Ctl::SessionNew {
            cwd: main.clone(),
            harness: rampant_model::Harness::Claude,
            ask_approvals: false,
        }) else {
            panic!()
        };
        let session = session_id.parse().unwrap();
        let mut app = App::new(&live);
        app.act(send(session, "done", SendMode::Queue));
        wait_until("first turn", || {
            live.live_state(&session_id).last_turn_end.is_some()
        });
        Self {
            app: RefCell::new(Some(app)),
            live,
            stub,
            release,
            id: session_id,
            session,
        }
    }
    fn write(&self, name: &str, answer: Value) {
        // Whole at once: rampantd may be reading.
        let new = self.stub.path().join("new");
        fs::write(&new, answer.to_string()).unwrap();
        fs::rename(new, self.stub.path().join(name)).unwrap();
    }
    fn git_ref(&self, name: &str, target: Value) {
        self.write(
            name,
            json!({"data":{"repository":{"ref":{"target":target}}}}),
        );
    }
    fn fetch(&self, command: CiCommand) -> Result<String, String> {
        let session = self.session;
        match self
            .app
            .borrow_mut()
            .as_mut()
            .unwrap()
            .fetch(FetchReq::Ci { session, command })
        {
            Ok(FetchBody::Ci { text }) => Ok(text),
            Err(FetchError::Internal { message }) => Err(message),
            other => panic!("{other:?}"),
        }
    }
    fn watch(&self, target: CiTarget, head: Option<&str>) -> Result<String, String> {
        self.fetch(CiCommand::WatchTarget {
            target,
            dir: self.release.to_str().unwrap().into(),
            head: head.map(str::to_owned),
            success: Some(true),
            after_run: None,
            takeover: None,
        })
    }
    fn status(&self) -> String {
        self.fetch(CiCommand::Status).unwrap()
    }
    /// What the session was woken with.
    fn wakes(&self) -> Vec<String> {
        (self.live.timeline(&self.id).into_iter())
            .filter_map(|(_, item)| match item.body {
                ItemBody::UserMessage {
                    text,
                    source:
                        Some(PromptSource::Rampant {
                            reason: RampantSource::Ci {},
                        }),
                    ..
                } => Some(text),
                _ => None,
            })
            .collect()
    }
    fn woken(&self, n: usize) -> String {
        wait_until(&format!("wake {n}"), || self.wakes().len() >= n);
        let wakes = self.wakes();
        assert_eq!(wakes.len(), n, "{wakes:#?}");
        wakes[n - 1].clone()
    }
}

fn tag() -> CiTarget {
    CiTarget::Tag { name: "v1".into() }
}

#[test]
fn ci_tag_covers_late_checks_and_tells_of_a_move_and_deletion() {
    let fx = Fx::new();
    let annotated = |c: Value| json!({"oid":sha("e"),"target":c});
    let at = |head: &str, checks: &[(&str, &str)]| {
        fx.git_ref("tags_v1", annotated(commit(&sha(head), checks)))
    };
    at("a", &[("mac", "SUCCESS")]);
    let text = fx.watch(tag(), Some(&sha("a"))).unwrap();
    assert!(text.contains("/acme/widget/releases/tag/v1"), "{text}");
    assert!(text.contains("Passing so far"), "{text}");
    assert!(fx.woken(1).contains("Passing · 1 passed"));
    // Another workflow starts, and its checks are told as well.
    at("a", &[("mac", "SUCCESS"), ("publish", "")]);
    wait_until("the late check", || fx.status().contains("1 running"));
    at("a", &[("mac", "SUCCESS"), ("publish", "FAILURE")]);
    assert!(fx.woken(2).contains("publish · Failing"));
    at("a", &[("mac", "SUCCESS"), ("publish-2", "SUCCESS")]);
    assert!(fx.woken(3).contains("2 passed"));
    at("b", &[("unrun", "CANCELLED"), ("mac-2", "")]);
    let text = fx.woken(4);
    let moved = format!("The tag moved from {} to {}", sha("a"), sha("b"));
    assert!(text.contains(&moved), "{text}");
    assert!(
        text.contains("unrun · cancelled before a runner took it"),
        "{text}"
    );
    fs::remove_file(fx.stub.path().join("tags_v1")).unwrap();
    assert!(fx.woken(5).contains("tag v1 is no longer on GitHub"));
    wait_until("the end", || fx.status() == "Not watching CI");
}
