#![cfg(unix)]
//! `rampant agent` against a live rampantd whose agents are fake-claude.

#[path = "agent/secret.rs"]
mod secret;
mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use rampant_protocol::{ClientMsg, ServerMsg, Topic};
use support::{Rampant, text};

/// The address `new` printed.
fn started(stdout: &str) -> String {
    stdout
        .lines()
        .find_map(|l| l.strip_prefix("started "))
        .unwrap_or_else(|| panic!("no address in {stdout:?}"))
        .to_owned()
}

#[test]
fn new_then_send_wait_prints_the_reply_and_exits_done() {
    let rampant = Rampant::start("new", 1);
    let out = rampant.ok(&["agent", "new", "done first"]);
    let agent = started(&out);
    assert_eq!(agent, "proj");
    assert!(
        out.contains("\nsent: proj started a turn for it\n"),
        "{out}"
    );

    let out = rampant.run(&[
        "agent",
        "send",
        &agent,
        "--wait",
        "--timeout",
        "60s",
        "done again",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("done again"), "{stdout}");
    assert!(stdout.contains("reply:"), "{stdout}");

    let list = rampant.ok(&["agent", "list"]);
    assert!(list.contains("proj"), "{list}");
    assert!(list.contains("idle"), "{list}");

    // A prompt the agent stops on for the user.
    let out = rampant.run(&[
        "agent",
        "send",
        &agent,
        "--wait",
        "--timeout",
        "60s",
        "approval please",
    ]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("[1] approval: Bash"),
        "{}",
        text(&out)
    );
    rampant.ok(&["agent", "approve", &agent]);
    let out = rampant.run(&["agent", "wait", &agent, "--timeout", "60s"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

/// `read <agent>#<n>`, or a prompt's mention `@session:<id>#<n>`, prints
/// turn n alone, counting from 1; a turn the agent hasn't had fails.
#[test]
fn read_with_a_turn_prints_that_turn_alone() {
    let rampant = Rampant::start("read-turn", 1);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done first"]);
    for prompt in ["done second", "done third"] {
        let args = [
            "agent",
            "send",
            "proj",
            "--wait",
            "--timeout",
            "60s",
            prompt,
        ];
        rampant.ok(&args);
    }
    let second = rampant.ok(&["agent", "read", "proj#2"]);
    assert!(second.starts_with("proj: turn 2 of 3, "), "{second}");
    assert!(second.contains("prompt:\n  done second\n"), "{second}");
    assert!(second.contains("reply:"), "{second}");
    assert_eq!(second.matches("prompt:").count(), 1, "{second}");
    assert!(!second.contains("done third"), "{second}");

    let id = &ids(&rampant)[0];
    let first = rampant.ok(&["agent", "read", &format!("@session:{id}#1")]);
    assert!(first.contains("prompt:\n  done first\n"), "{first}");
    assert_eq!(first.matches("prompt:").count(), 1, "{first}");
    let json = rampant.ok(&["agent", "read", &format!("{id}#3"), "--json"]);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["total_turns"], 3);
    assert_eq!(json["turn"]["n"], 3);
    assert_eq!(json["turn"]["prompt"]["text"], "done third");

    let out = rampant.run(&["agent", "read", "proj#4"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("proj has no turn 4: it has 3"),
        "{}",
        text(&out)
    );
}

#[test]
fn archive_and_undo_by_action_id_survive_a_restart() {
    let rampant = Rampant::start("archive", 0);
    let json =
        |args: &[&str]| serde_json::from_str::<serde_json::Value>(&rampant.ok(args)).unwrap();
    let new = json(&["ctl", "act", "new-session", "--cwd", "."]);
    let id = new["result"]["Done"]["created"]["Session"]["session"]
        .as_str()
        .unwrap();
    let archive = json(&["ctl", "act", "archive", id]);
    rampant.ok(&["ctl", "restart"]);
    assert!(rampant.ok(&["agent", "list", "--json"]).is_empty());
    let listed = json(&["agent", "list", "--archived", "--json"]);
    assert_eq!(listed["session"], id);
    assert_eq!(listed["state"], "archived");
    rampant.ok(&[
        "ctl",
        "act",
        "undo-archive",
        id,
        archive["action_id"].as_str().unwrap(),
    ]);
    assert_eq!(json(&["agent", "list", "--json"])["session"], id);

    rampant.ok(&["agent", "archive", id]);
    rampant.ok(&["agent", "restore", id]);
    assert_eq!(json(&["agent", "list", "--json"])["session"], id);
}

#[test]
fn new_reads_the_prompt_from_stdin() {
    use std::io::Write as _;
    use std::process::Stdio;

    let rampant = Rampant::start("new-stdin", 1);
    let run = |input: &str| {
        let mut child = rampant
            .command(&["agent", "new", "--wait", "--timeout", "60s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };

    let out = run("");
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("the prompt is empty"), "{}", text(&out));

    let out = run("done `from` $stdin\n");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(started(&stdout), "proj");
    assert!(stdout.contains("done `from` $stdin"), "{stdout}");
}

#[test]
fn an_agent_s_prompt_names_its_sender() {
    let rampant = Rampant::start("from", 2);
    assert_eq!(
        started(&rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done first"])),
        "proj"
    );
    let receiver =
        started(&rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done second"]));
    // Numbered in creation order once the worktree has two.
    assert_eq!(receiver, "proj/2");
    let sender = "proj/1";
    let ids = rampant.sessions();
    let ids: Vec<&str> = ids.lines().collect();
    assert_eq!(ids.len(), 2, "each run knows its session: {ids:?}");
    let sender_id = ids[0];
    assert_eq!(
        rampant
            .ok(&["agent", "list", "--json"])
            .lines()
            .filter(|l| l.contains(sender_id))
            .count(),
        1
    );

    let out = rampant
        .command(&[
            "agent",
            "send",
            &receiver,
            "--wait",
            "--timeout",
            "60s",
            "done hello",
        ])
        .env("RAMPANT_SESSION", sender_id)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let read = rampant.ok(&["agent", "read", &receiver]);
    assert!(
        read.contains(&format!("prompt (from agent {sender}):")),
        "{read}"
    );
    // The header names the sender, and no way to answer it: the turn's
    // end is reported back.
    assert!(
        read.contains(&format!(
            "[Message from agent {sender}, sent through rampant.]"
        )),
        "{read}"
    );
    let timeline = rampant.ok(&["ctl", "timeline", ids[1]]);
    assert!(
        timeline.contains(&format!("from {sender_id}")),
        "{timeline}"
    );

    // Sending to yourself is refused.
    let out = rampant
        .command(&["agent", "send", sender, "done hi"])
        .env("RAMPANT_SESSION", sender_id)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
}

/// The session IDs of the agents started so far, in order.
fn ids(rampant: &Rampant) -> Vec<String> {
    rampant.sessions().lines().map(str::to_owned).collect()
}

/// `send` says whether the prompt started a turn, was steered into the
/// running one, or waits behind it: an agent's message steers, the user's
/// queues.
#[test]
fn send_says_how_the_prompt_was_delivered() {
    let rampant = Rampant::start("delivery", 2);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done first"]);
    let out = rampant.ok(&["agent", "new", "work"]);
    assert_eq!(started(&out), "proj/2");
    assert!(
        out.contains("\nsent: proj/2 started a turn for it\n"),
        "{out}"
    );
    let me = ids(&rampant)[0].clone();

    let out = rampant.ok(&["agent", "send", "proj/2", "done later"]);
    assert_eq!(
        out.trim(),
        "queued until proj/2's turn ends (0 ahead): it hasn't seen it yet"
    );
    let out = rampant
        .command(&["agent", "send", "proj/2", "done now"])
        .env("RAMPANT_SESSION", &me)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "steered into proj/2's running turn: it sees it once its current step ends"
    );
    let out = rampant
        .command(&["agent", "send", "proj/2", "--queue", "--json", "done after"])
        .env("RAMPANT_SESSION", &me)
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["result"], "queued", "{}", text(&out));

    let out = rampant
        .command(&["agent", "send", "proj/1", "done again"])
        .env("RAMPANT_SESSION", ids(&rampant)[1].as_str())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "sent: proj/1 started a turn for it",
        "{}",
        text(&out)
    );
}

/// The end of a turn an agent's prompt sent with `--report` started is
/// reported to that agent, and an agent waiting on another stops waiting once the report reaches
/// it, exiting 6.
#[test]
fn a_report_reaches_the_agent_that_prompted_and_ends_its_wait() {
    let rampant = Rampant::start("report", 3);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    rampant.ok(&["agent", "new", "work"]);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done worker"]);
    let boss = ids(&rampant)[0].clone();

    // The boss waits on proj/2, whose turn doesn't end.
    let waiting = rampant
        .command(&["agent", "wait", "proj/2", "--timeout", "60s"])
        .env("RAMPANT_SESSION", &boss)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let out = rampant
        .command(&["agent", "send", "--report", "proj/3", "done the task"])
        .env("RAMPANT_SESSION", &boss)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));

    let out = waiting.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(6), "{}", text(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "stopped waiting: rampant's report on agent proj/3 reached you; it follows this output"
    );
    let read = rampant.ok(&["agent", "read", "proj/1"]);
    assert!(read.contains("prompt (from rampant):"), "{read}");
    assert!(
        read.contains("[Agent proj finished its turn, sent through rampant.]"),
        "{read}"
    );
}

/// A turn that ends with a background subagent still at work is no
/// stopping point: the agent that prompted it hears once, of the turn the
/// subagent's end starts.
#[test]
fn a_turn_a_background_subagent_will_wake_is_reported_once_the_agent_is_done() {
    let rampant = Rampant::start("report-held", 2);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done worker"]);
    let boss = ids(&rampant)[0].clone();
    let out = rampant
        .command(&["agent", "send", "--report", "proj/2", "agents 500"])
        .env("RAMPANT_SESSION", &boss)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));

    let read = || rampant.ok(&["agent", "read", "proj/1", "--turns", "20"]);
    let reported = |read: &str| {
        read.matches("finished its turn, sent through rampant.]")
            .count()
    };
    let began = std::time::Instant::now();
    while reported(&read()) == 0 && began.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    let read = read();
    assert_eq!(reported(&read), 1, "{read}");
    assert!(read.contains("The background agent finished."), "{read}");
    assert!(!read.contains("Started."), "{read}");
}

/// A background command that outlasts the wait for it is reported once it
/// does, also by a rampantd that restarted meanwhile, and its outcome once
/// it ends.
#[test]
fn a_background_command_that_outlasts_its_wait_is_reported_across_a_restart() {
    let mut rampant = Rampant::prepare("report-outlasts", 2);
    rampant
        .vars
        .push(("RAMPANT_TEST_WORK_WAIT_MS", "15000".into()));
    rampant.up();
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done worker"]);
    let boss = ids(&rampant)[0].clone();
    let over = rampant.fake.path().join("over");
    let task = format!(
        "background while [ ! -e '{}' ]; do sleep 0.1; done",
        over.display()
    );
    let began = std::time::Instant::now();
    let out = rampant
        .command(&["agent", "send", "--report", "proj/2", &task])
        .env("RAMPANT_SESSION", &boss)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let read = read_until(&rampant, "proj/2", "Started.");
    assert!(read.contains("Started."), "{read}");

    rampant.ok(&["ctl", "restart"]);
    let finished = "[Agent proj finished its turn, sent through rampant.]";
    let read = read_all_until(&rampant, "proj/1", &[finished, "Started."]);
    assert!(began.elapsed().as_secs() >= 15, "{read}");
    std::fs::write(over, "").unwrap();
    let read = read_all_until(&rampant, "proj/1", &["The background command ended."]);
    assert_eq!(read.matches(finished).count(), 2, "{read}");
}

/// Without `--report`, an agent's message is reported back only from an
/// agent it started.
#[test]
fn a_message_is_reported_back_only_from_the_sender_s_own_worker() {
    let rampant = Rampant::start("report-default", 3);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done other"]);
    let boss = ids(&rampant)[0].clone();
    let as_boss = |args: &[&str]| {
        let out = rampant
            .command(args)
            .env("RAMPANT_SESSION", &boss)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    let reports = || {
        rampant
            .ok(&["agent", "read", "proj/1", "--turns", "20"])
            .matches("finished its turn, sent through rampant.]")
            .count()
    };
    let await_reports = |n: usize| {
        let began = std::time::Instant::now();
        while reports() < n && began.elapsed().as_secs() < 30 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert_eq!(reports(), n);
    };
    // The worker's first turn is reported.
    as_boss(&["agent", "new", "--wait", "--timeout", "60s", "done worker"]);
    await_reports(1);
    // A message to an agent the boss didn't start isn't; one to its own
    // worker is.
    let wait = ["--wait", "--timeout", "60s"];
    as_boss(&[&["agent", "send"][..], &wait, &["proj/2", "done other"]].concat());
    as_boss(&[&["agent", "send"][..], &wait, &["proj/3", "done again"]].concat());
    await_reports(2);
}

/// Each agent's worktree, by address, from `agent list --json`.
fn worktrees(rampant: &Rampant, args: &[&str]) -> Vec<(String, String)> {
    let mut all = vec!["agent", "list", "--json"];
    all.extend(args);
    rampant
        .ok(&all)
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (
                v["address"].as_str().unwrap().to_owned(),
                v["worktree"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[test]
fn remove_rejects_an_id_that_is_another_worktrees_handle() {
    let rampant = Rampant::start("remove-id-collision", 2);
    rampant.ok(&[
        "agent",
        "new",
        "--branch",
        "owner",
        "--wait",
        "--timeout",
        "60s",
        "done owner",
    ]);
    let sessions = rampant.sessions();
    let id = sessions.lines().next().unwrap().to_ascii_lowercase();
    rampant.ok(&[
        "agent",
        "new",
        "--branch",
        &id,
        "--wait",
        "--timeout",
        "60s",
        "done handle",
    ]);
    let listed = worktrees(&rampant, &[]);
    let (_, owner) = listed
        .iter()
        .find(|(address, _)| address == "owner")
        .unwrap();
    let (_, other) = listed
        .iter()
        .find(|(_, path)| Path::new(path).ends_with(&id))
        .unwrap();
    assert!(rampant.ok(&["agent", "read", &id]).contains("done owner"));

    let out = rampant.run(&["agent", "remove", &id, "-f"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains(
            "names both an agent and a different worktree. Use `rampant worktree remove` with the worktree path."
        ),
        "{}",
        text(&out)
    );
    assert!(Path::new(owner).is_dir());
    assert!(Path::new(other).is_dir());
    assert!(rampant.ok(&["agent", "read", &id]).contains("done owner"));

    rampant.ok(&["worktree", "remove", other, "--force"]);
    assert!(Path::new(owner).is_dir());
    assert!(!Path::new(other).exists());
}

#[test]
fn list_here_and_remove_follow_the_worktree() {
    let rampant = Rampant::start("remove", 2);
    let wait = ["--wait", "--timeout", "60s"];
    let main = started(&rampant.ok(&[&["agent", "new"][..], &wait, &["done main"]].concat()));
    let other = started(
        &rampant.ok(&[
            &["agent", "new", "--branch", "other"][..],
            &wait,
            &["done other"],
        ]
        .concat()),
    );
    assert_eq!((main.as_str(), other.as_str()), ("proj", "other"));
    let all = worktrees(&rampant, &[]);
    assert_eq!(all.len(), 2, "{all:?}");
    let other_path = all.iter().find(|(a, _)| *a == "other").unwrap().1.clone();

    // --here is the worktree holding the current directory, or
    // RAMPANT_WORKTREE's.
    let here: Vec<String> = worktrees(&rampant, &["--here"])
        .into_iter()
        .map(|(a, _)| a)
        .collect();
    assert_eq!(here, ["proj"]);
    let out = rampant
        .command(&["agent", "list", "--here"])
        .env("RAMPANT_WORKTREE", &other_path)
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{}", text(&out));
    let rows: Vec<&str> = listed.lines().filter(|l| l.starts_with("  ")).collect();
    assert!(
        rows.len() == 1 && rows[0].ends_with(" ago  other"),
        "{listed}"
    );

    // The main worktree isn't removed.
    let out = rampant.run(&["agent", "remove", "proj", "-f"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("main worktree"), "{}", text(&out));

    // Work only there stops it until -f.
    std::fs::write(Path::new(&other_path).join("notes.txt"), "only here").unwrap();
    let out = rampant.run(&["agent", "remove", "other"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let shown = text(&out);
    assert!(shown.contains("only here: 1 untracked"), "{shown}");
    assert!(shown.contains("? notes.txt"), "{shown}");
    assert!(shown.contains("branch other is deleted too"), "{shown}");
    assert!(shown.contains("archives: other"), "{shown}");
    assert!(shown.contains("not removed: -f"), "{shown}");
    assert!(Path::new(&other_path).exists());

    let removed = rampant.ok(&["agent", "remove", "other", "-f"]);
    assert!(
        removed.contains("removed other; restore it with: rampant worktree restore "),
        "{removed}"
    );
    assert!(!Path::new(&other_path).exists());
    // The branch is deleted, as `rampant worktree remove` deletes it, and the
    // agent is archived.
    let branches = Command::new("git")
        .current_dir(&rampant.repo)
        .args(["branch", "--list", "other"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&branches.stdout).contains("other"));
    let live: Vec<String> = worktrees(&rampant, &[])
        .into_iter()
        .map(|(a, _)| a)
        .collect();
    assert_eq!(live, ["proj"]);
    assert_eq!(worktrees(&rampant, &["--archived"]).len(), 2);
}

/// A worktree's first prompt waits through a failed setup hook, and goes,
/// once, with its sender, when the setup is retried.
#[test]
fn a_new_worktree_s_prompt_waits_out_a_failed_setup() {
    let rampant = Rampant::prepare("held", 2);
    std::fs::write(
        rampant.repo.join(".rampant.yaml"),
        "worktree:\n  hooks:\n    post_create:\n      - test -e \"$RAMPANT_PROJECT_ROOT/../ok\" || { echo installing; exit 3; }\n",
    )
    .unwrap();
    for args in [
        &["add", "-A"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "hooks",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&rampant.repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    rampant.up();
    let wait = ["--wait", "--timeout", "60s"];
    let sender = started(&rampant.ok(&[&["agent", "new"][..], &wait, &["done main"]].concat()));
    let sender_id = rampant.sessions().trim().to_owned();

    let out = rampant
        .command(
            &[
                &["agent", "new", "--branch", "held"][..],
                &wait,
                &["done first"],
            ]
            .concat(),
        )
        .env("RAMPANT_SESSION", &sender_id)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let shown = text(&out);
    assert!(shown.contains("installing"), "{shown}");
    let retry = shown
        .lines()
        .find_map(|l| {
            l.split('`')
                .nth(1)
                .filter(|c| c.starts_with("rampant ctl act retry"))
        })
        .unwrap_or_else(|| panic!("no retry in {shown}"))
        .to_owned();
    assert_eq!(rampant.sessions().lines().count(), 1, "no run starts");

    std::fs::write(rampant.repo.parent().unwrap().join("ok"), "").unwrap();
    let args: Vec<&str> = retry.split(' ').skip(1).collect();
    rampant.ok(&args);
    // Retry schedules setup. Until it launches the agent, an unfenced
    // wait can see a new session with no turn to wait for.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while rampant.sessions().lines().count() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "retry never launched the held agent"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let out = rampant.run(&["agent", "wait", "held", "--timeout", "60s"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let read = rampant.ok(&["agent", "read", "held"]);
    assert!(
        read.contains(&format!("prompt (from agent {sender}):")),
        "{read}"
    );
    // Sent once, and titled by the message rather than its header.
    assert_eq!(read.matches("\n  done first").count(), 1, "{read}");
    assert!(read.contains("title: done first\n"), "{read}");
    assert_eq!(rampant.sessions().lines().count(), 2);
}

#[test]
fn a_claude_session_from_history_resumes_as_an_agent() {
    let rampant = Rampant::prepare("resume", 1);
    let id = "3f2a9c1e-0000-4000-8000-000000000001";
    let cwd = rampant.repo.display().to_string();
    let line = |kind: &str, ts: &str, text: &str| {
        let content = match kind {
            "assistant" => serde_json::json!([{ "type": "text", "text": text }]),
            _ => serde_json::json!(text),
        };
        serde_json::json!({
            "type": kind,
            "sessionId": id,
            "cwd": cwd,
            "timestamp": ts,
            "message": { "id": text, "content": content },
        })
        .to_string()
            + "\n"
    };
    let dir = rampant.home.path().join(".claude/projects/-proj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{id}.jsonl")),
        line("user", "2026-01-01T00:00:00Z", "refactor the zebra parser")
            + &line(
                "assistant",
                "2026-01-01T00:00:01Z",
                "The zebra parser is tidy now",
            ),
    )
    .unwrap();
    rampant.up();

    let reference = format!("claude:{id}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let found = rampant.ok(&["history", "search", "zebra"]);
        if found.contains(&reference) {
            assert!(found.contains("refactor the zebra parser"), "{found}");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "never indexed: {found:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let shown = rampant.ok(&["history", "show", &reference]);
    assert!(shown.contains("--- turn 1"), "{shown}");
    assert!(shown.contains("The zebra parser is tidy now"), "{shown}");
    let index = rampant.ok(&["history", "show", &reference, "--index"]);
    assert!(
        index.contains("    1  ")
            && index.contains(
                "\"refactor the zebra parser\" → \"The zebra parser is tidy now\" (28 chars)"
            ),
        "{index}"
    );

    let resumed = rampant.ok(&["agent", "resume", &reference]);
    assert!(resumed.contains("resumed as proj"), "{resumed}");
    let out = rampant.run(&[
        "agent",
        "send",
        "proj",
        "--wait",
        "--timeout",
        "60s",
        "done more",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

/// `rampant worktree clean` lists the included candidates with their size
/// and holds, and with -f removes the ones nothing holds.
#[test]
fn clean_lists_then_removes_what_nothing_holds() {
    let rampant = Rampant::start("clean", 0);
    let old = "2020-01-01T00:00:00Z";
    let git = |dir: &Path, args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .env("GIT_COMMITTER_DATE", old)
                .env("GIT_AUTHOR_DATE", old)
                .status()
                .unwrap()
                .success()
        )
    };
    // Everything here was last touched years ago: both are idle. `kept`
    // has a commit only it has.
    git(
        &rampant.repo,
        &["commit", "-q", "--amend", "--allow-empty", "-m", "init"],
    );
    let (spare, kept) = (
        rampant.home.path().join("spare"),
        rampant.home.path().join("kept"),
    );
    for (name, path) in [("spare", &spare), ("kept", &kept)] {
        git(
            &rampant.repo,
            &["worktree", "add", "-q", "-b", name, path.to_str().unwrap()],
        );
    }
    git(&kept, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    for name in ["spare", "kept"] {
        let git_dir = rampant.repo.join(".git/worktrees").join(name);
        let aged = [
            git_dir.join("index"),
            git_dir.join("HEAD"),
            git_dir.join("logs/HEAD"),
            rampant.home.path().join(name),
        ];
        assert!(
            Command::new("touch")
                .args(["-t", "202001010000"])
                .args(&aged)
                .status()
                .unwrap()
                .success()
        );
    }
    rampant.ok(&["ctl", "project", "refresh"]);

    // Merged is the default reason: idle isn't included.
    assert_eq!(rampant.ok(&["worktree", "clean"]), "");
    let listed = rampant.ok(&["worktree", "clean", "--include", "idle"]);
    assert!(listed.contains("idle\tspare\t"), "{listed}");
    assert!(
        listed.contains("idle\tkept\t") && listed.contains("  held: 1 unpushed commit"),
        "{listed}"
    );

    // Not the worktree whose terminal it runs in, which would end it.
    let out = rampant
        .command(&["worktree", "clean", "--include", "idle", "-f"])
        .env("RAMPANT_WORKTREE", std::fs::canonicalize(&spare).unwrap())
        .output()
        .unwrap();
    assert!(
        text(&out).contains("  held: this command runs in it"),
        "{}",
        text(&out)
    );
    assert!(spare.exists());

    let json = rampant.ok(&["worktree", "clean", "--include", "idle", "--json", "-f"]);
    let rows: Vec<serde_json::Value> = json
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let row = |b: &str| rows.iter().find(|r| r["branch"] == b).unwrap();
    assert_eq!(row("spare")["removed"]["Ok"], "removed", "{json}");
    assert!(row("kept")["removed"].is_null(), "{json}");
    assert!(!spare.exists());
    assert!(kept.exists());
    // Not merged, its branch stays.
    git(
        &rampant.repo,
        &["rev-parse", "--verify", "-q", "refs/heads/spare"],
    );
    let removed = rampant.ok(&["worktree", "removed"]);
    assert!(removed.contains("spare"), "{removed}");
}

#[test]
fn new_takes_a_model_and_effort_and_refuses_unknown_ones() {
    let rampant = Rampant::start("choices", 3);
    for (args, wants) in [
        (&["--model", "gpt"][..], "unknown model \"gpt\""),
        (&["--effort", "huge"][..], "unknown effort \"huge\""),
        (
            &["--harness", "pi", "--effort", "ultra"][..],
            "unknown effort \"ultra\" for pi; one of off, minimal",
        ),
        (
            &["--harness", "pi", "--model", "gpt"][..],
            "use <provider>/<model>",
        ),
    ] {
        let out = rampant.run(&[&["agent", "new"][..], args, &["done x"]].concat());
        assert!(!out.status.success(), "{}", text(&out));
        assert!(text(&out).contains(wants), "{}", text(&out));
    }
    // Nothing was created for them.
    assert_eq!(rampant.sessions(), "");

    let info = |nth: usize| -> serde_json::Value {
        let id = rampant.sessions().lines().nth(nth).unwrap().to_owned();
        serde_json::from_str(&rampant.ok(&["ctl", "session", "info", &id, "--json"])).unwrap()
    };
    rampant.ok(&[
        "agent",
        "new",
        "--model",
        "opus",
        "--effort",
        "low",
        "--wait",
        "--timeout",
        "60s",
        "done x",
    ]);
    let first = info(0);
    assert_eq!(first["model"], "claude-opus-5-5", "{first}");
    assert_eq!(first["effort"], "low", "{first}");

    // A new worktree's first turn takes them too, and its branch starts
    // from --base.
    let other = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(&rampant.repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    };
    other(&["branch", "other"]);
    other(&["worktree", "add", "-q", "--detach", "../elsewhere", "other"]);
    std::fs::write(rampant.repo.join("../elsewhere/marker"), "").unwrap();
    other(&["-C", "../elsewhere", "add", "marker"]);
    other(&["-C", "../elsewhere", "commit", "-q", "-m", "marker"]);
    other(&["-C", "../elsewhere", "branch", "-f", "other", "HEAD"]);
    rampant.ok(&[
        "agent",
        "new",
        "--branch",
        "w",
        "--base",
        "other",
        "--model",
        "opus",
        "--effort",
        "low",
        "--wait",
        "--timeout",
        "60s",
        "done y",
    ]);
    let second = info(1);
    assert_eq!(second["model"], "claude-opus-5-5", "{second}");
    assert_eq!(second["effort"], "low", "{second}");
    let branch = second["worktree"].as_str().unwrap();
    assert!(Path::new(branch).join("marker").exists(), "{second}");

    let out = rampant.run(&["agent", "new", "--branch", "v", "--model", "gpt", "done z"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("unknown model"), "{}", text(&out));
    assert!(worktrees(&rampant, &[]).iter().all(|(a, _)| a != "v"));
}

/// A harness whose agent lists its models has a model or effort checked
/// against that list, the composer's picker's, before anything starts.
#[test]
fn new_refuses_a_model_or_effort_the_harness_does_not_list() {
    let mut rampant = Rampant::prepare("listed", 0);
    let dirs = rampant.fake_harnesses();
    rampant.up();
    let config = rampant.home.path().join("config.yaml");
    std::fs::write(
        &config,
        "agents:\n  presets:\n    bad: { harness: codex, model: nope }\n",
    )
    .unwrap();
    let codex_efforts = "for codex on gpt-6.2-sol; one of low, medium, high";
    for (args, wants) in [
        (
            &["--harness", "codex", "--model", "nope"][..],
            "unknown model \"nope\" for codex; one of gpt-6.2-sol, gpt-6-astra".to_owned(),
        ),
        // Without a model, the effort is the default model's.
        (
            &["--harness", "codex", "--effort", "xhigh"][..],
            format!("unknown effort \"xhigh\" {codex_efforts}"),
        ),
        (
            &[
                "--harness",
                "codex",
                "--model",
                "gpt-6.2-sol",
                "--effort",
                "xhigh",
            ][..],
            format!("unknown effort \"xhigh\" {codex_efforts}"),
        ),
        (
            &["--harness", "codex", "--branch", "w", "--model", "nope"][..],
            "unknown model \"nope\" for codex".to_owned(),
        ),
        (
            &["--agent", "bad"][..],
            "unknown model \"nope\" for codex".to_owned(),
        ),
        (
            &["--harness", "pi", "--model", "openai/nope"][..],
            "unknown model \"openai/nope\" for pi; one of openai/gpt-6.2-sol, local/tiny"
                .to_owned(),
        ),
        (
            &["--harness", "agy", "--model", "gemini-9"][..],
            "unknown model \"gemini-9\" for agy; one of gemini-4-neon, gemini-pro-orchestrator"
                .to_owned(),
        ),
        (
            &[
                "--harness",
                "agy",
                "--model",
                "gemini-4-neon",
                "--effort",
                "medium",
            ][..],
            "unknown effort \"medium\" for agy on gemini-4-neon; one of low, high".to_owned(),
        ),
    ] {
        let out = rampant
            .command(&[&["agent", "new"][..], args, &["done x"]].concat())
            .env("RAMPANT_CONFIG", &config)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}: {}", text(&out));
        assert!(text(&out).contains(&wants), "{args:?}: {}", text(&out));
    }
    // No agent started: each harness ran only to list its models.
    for (name, dir) in &dirs {
        let ran: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|f| f.starts_with("record-"))
            .collect();
        assert!(ran.is_empty(), "{name} ran: {ran:?}");
    }
    assert_eq!(worktrees(&rampant, &[]), []);
    let listed = Command::new("git")
        .current_dir(&rampant.repo)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
}

/// Where the harness's agent can't list its models, the choice goes to
/// it unchecked, and rampant says so.
#[test]
fn new_passes_a_model_on_unchecked_when_the_harness_lists_none() {
    let mut rampant = Rampant::prepare("unlisted", 0);
    rampant.fake_harnesses();
    // agy, asked for its models, lists none.
    let agy = rampant.home.path().join("agy");
    let fake = std::fs::read_to_string(&agy).unwrap();
    let fake = fake.replacen(
        "#!/bin/sh\n",
        "#!/bin/sh\n[ -n \"$RAMPANT_COMMAND_PROBE\" ] && exit 0\n",
        1,
    );
    std::fs::write(&agy, fake).unwrap();
    rampant.up();
    let began = std::time::Instant::now();
    let out = rampant.run(&[
        "agent",
        "new",
        "--harness",
        "agy",
        "--model",
        "gemini-9",
        "done x",
    ]);
    assert!(
        text(&out)
            .contains("note: agy listed no models here, so \"gemini-9\" goes to agy unchecked"),
        "{}",
        text(&out)
    );
    assert!(text(&out).contains("started "), "{}", text(&out));
    assert!(began.elapsed().as_secs() < 30, "{}", text(&out));
}

/// An agent that refuses rampant's handshake, as agy does signed out or too
/// old, fails its start at once, saying why, and shows that it needs the
/// user: rampant stops its run, but nobody asked for that.
#[test]
fn new_fails_at_once_when_the_agent_refuses_the_handshake() {
    for (scenario, why, state) in [
        ("signed-out", "it is signed out", "needs-you"),
        ("old-version", "its run was lost", "failed"),
    ] {
        let mut rampant = Rampant::prepare(scenario, 0);
        let dirs = rampant.fake_harnesses();
        let (_, agy) = dirs.iter().find(|(name, _)| *name == "agy").unwrap();
        rampant_fake::agy::install(scenario, agy).unwrap();
        rampant.up();
        let began = std::time::Instant::now();
        let out = rampant.run(&["agent", "new", "--harness", "agy", "done x"]);
        assert!(!out.status.success(), "{scenario}: {}", text(&out));
        assert!(
            text(&out).contains(&format!("did not start its turn: {why}")),
            "{scenario}: {}",
            text(&out)
        );
        assert!(began.elapsed().as_secs() < 30, "{scenario}: {}", text(&out));
        let read = rampant.ok(&["agent", "list", "--json"]);
        assert!(
            read.contains(&format!("\"state\":\"{state}\"")),
            "{scenario}: {read}"
        );
    }
}

#[test]
fn new_fails_at_once_with_the_reason_when_the_agent_cannot_launch() {
    let rampant = Rampant::start("nolaunch", 1);
    let claude = rampant.home.path().join("claude");
    let mode = |m| std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(m)).unwrap();
    // Without claude installed no agent is made.
    mode(0o644);
    let out = rampant.run(&["agent", "new", "done first"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("claude is not installed"),
        "{}",
        text(&out)
    );
    assert!(text(&out).contains("not an executable"), "{}", text(&out));

    // One installed but unable to run fails its agent's start at once.
    std::fs::write(&claude, "#!/nonexistent/interpreter\n").unwrap();
    mode(0o755);
    let began = std::time::Instant::now();
    let out = rampant.run(&["agent", "new", "done first"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("never started"), "{}", text(&out));
    assert!(began.elapsed().as_secs() < 30, "{}", text(&out));
}

#[test]
fn an_agent_started_inside_an_agent_names_it_as_its_parent() {
    let rampant = Rampant::start("parent", 3);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done first"]);
    let parent = rampant.sessions().lines().next().unwrap().to_owned();
    for (args, address) in [
        (&["agent", "new", "done a"][..], "proj/2"),
        (
            &[
                "agent", "new", "--branch", "kid", "--model", "opus", "--effort", "low", "done b",
            ][..],
            "kid",
        ),
    ] {
        let out = rampant
            .command(args)
            .env("RAMPANT_SESSION", &parent)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
        // Wait outside the parent session: the previous agent's automatic
        // report to the parent would otherwise cut the wait short.
        rampant.ok(&["agent", "wait", address, "--timeout", "60s"]);
        let read = rampant.ok(&["agent", "read", address]);
        assert!(read.contains("\nparent: proj/1\n"), "{read}");
        let json = rampant.ok(&["agent", "read", address, "--json"]);
        assert!(json.contains(&format!("\"parent\":\"{parent}\"")), "{json}");
    }
    // Started from outside an agent, it has none.
    assert!(!rampant.ok(&["agent", "read", "proj/1"]).contains("parent:"));

    // --children lists the caller's own agents, in any worktree, with the
    // model and effort they run.
    let out = rampant
        .command(&["agent", "list", "--children", "--json"])
        .env("RAMPANT_SESSION", &parent)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let children: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut addresses: Vec<&str> = children
        .iter()
        .map(|c| c["address"].as_str().unwrap())
        .collect();
    addresses.sort();
    assert_eq!(addresses, ["kid", "proj/2"], "{children:?}");
    let kid = children.iter().find(|c| c["address"] == "kid").unwrap();
    assert_eq!(kid["model"], "claude-opus-5-5", "{kid}");
    assert_eq!(kid["effort"], "low", "{kid}");
    // Outside an agent there is no caller to have children.
    let out = rampant.run(&["agent", "list", "--children"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("run it in an agent"), "{}", text(&out));
}

/// An agent started with --detach, here or in a new worktree, is no child
/// of the agent that started it and owes it no report; its first prompt
/// still says who sent it. A plain `new` from the same agent reports.
#[test]
fn a_detached_agent_has_no_parent_and_reports_nothing() {
    let rampant = Rampant::start("detach", 4);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    let boss = ids(&rampant)[0].clone();
    let from_boss = |args: &[&str]| {
        let out = rampant
            .command(args)
            .env("RAMPANT_SESSION", &boss)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    };
    let wait = ["--wait", "--timeout", "60s"];
    from_boss(&[&["agent", "new", "--detach"], &wait[..], &["done alone"]].concat());
    from_boss(
        &[
            &["agent", "new", "--detach", "--branch", "solo"],
            &wait[..],
            &["done solo"],
        ]
        .concat(),
    );
    for address in ["proj/2", "solo"] {
        let read = rampant.ok(&["agent", "read", address]);
        assert!(!read.contains("parent:"), "{read}");
        assert!(
            read.contains(
                "[Message from agent proj/1, sent through rampant. It started this session"
            ),
            "{read}"
        );
        let json = rampant.ok(&["agent", "read", address, "--json"]);
        assert!(json.contains("\"parent\":null"), "{json}");
    }

    // The worker's report is the only one the boss gets.
    from_boss(&[&["agent", "new"], &wait[..], &["done worker"]].concat());
    let reports = || {
        rampant
            .ok(&["agent", "read", "proj/1", "--turns", "10"])
            .matches("finished its turn, sent through rampant.]")
            .count()
    };
    let began = std::time::Instant::now();
    while reports() == 0 && began.elapsed().as_secs() < 30 {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(reports(), 1);

    let out = rampant
        .command(&["agent", "list", "--children", "--json"])
        .env("RAMPANT_SESSION", &boss)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let children: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["address"].to_string())
        .collect();
    assert_eq!(children, ["\"proj/3\""]);
}

#[test]
fn a_worker_merges_while_agents_in_the_base_work_or_wait_on_requests() {
    let rampant = Rampant::start("merge-nested", 4);
    rampant.ok(&["agent", "new", "work"]);
    let boss = ids(&rampant)[0].clone();
    let start = |parent: &str, flag: &str| {
        let out = rampant
            .command(&[
                "agent",
                "new",
                flag,
                "kid",
                "--wait",
                "--timeout",
                "60s",
                "done",
            ])
            .env("RAMPANT_SESSION", parent)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        ids(&rampant).pop().unwrap()
    };
    let middle = start(&boss, "--branch");
    let worker = start(&middle, "--worktree");
    rampant.ok(&["agent", "send", &worker, "work"]);
    let path = rampant.ok(&["worktree", "path", "kid"]);
    let path = Path::new(path.trim());
    std::fs::write(path.join("result"), "merged").unwrap();
    for args in [&["add", "result"][..], &["commit", "-q", "-m", "kid"]] {
        let status = Command::new("git")
            .current_dir(path)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    let merge = || {
        rampant
            .command(&["worktree", "merge", "kid", "--keep"])
            .current_dir(path)
            .env("RAMPANT_SESSION", &worker)
            .output()
            .unwrap()
    };
    let busy = || {
        let out = merge();
        assert!(!out.status.success(), "{}", text(&out));
        // It names the agent at work and its checkout.
        let said = format!("kid/1 in {} is working", path.display());
        assert!(text(&out).contains(&said), "{}", text(&out));
    };
    // Even the worker's parent blocks a rewrite of the source.
    rampant.ok(&["agent", "send", &middle, "work"]);
    busy();
    rampant.ok(&["agent", "send", &middle, "--interrupt", "--wait", "done"]);
    // Leave an unrelated agent working in the base through the fast-forward.
    rampant.ok(&["agent", "new", "work"]);

    // An open request in the source blocks rewriting its branch.
    let out = rampant.run(&["agent", "send", &middle, "--wait", "approval"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    let out = merge();
    assert!(!out.status.success(), "{}", text(&out));
    let said = format!("kid/1 in {} waits on a request", path.display());
    assert!(text(&out).contains(&said), "{}", text(&out));
    rampant.ok(&["agent", "send", &middle, "--interrupt", "--wait", "done"]);

    // A coordinator's open question in the base doesn't block the merge.
    let out = rampant.run(&["agent", "send", &boss, "--interrupt", "--wait", "question"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));

    let out = merge();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        std::fs::read_to_string(rampant.repo.join("result")).unwrap(),
        "merged"
    );
}

/// What `agent read` prints for `address` once it contains `wanted`,
/// within 30 seconds.
fn read_until(rampant: &Rampant, address: &str, wanted: &str) -> String {
    let began = std::time::Instant::now();
    loop {
        let read = rampant.ok(&["agent", "read", address]);
        if read.contains(wanted) || began.elapsed().as_secs() > 30 {
            return read;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A merge asked for on behalf of an agent that is done removes its
/// worktree at once. A refused one leaves it.
#[test]
fn a_merge_for_an_agent_that_is_done_removes_its_worktree_at_once() {
    let rampant = Rampant::start("merge-report", 2);
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    let boss = ids(&rampant)[0].clone();
    let out = rampant
        .command(&[
            "agent",
            "new",
            "--branch",
            "kid",
            "--wait",
            "--timeout",
            "60s",
            "done b",
        ])
        .env("RAMPANT_SESSION", &boss)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let kid = ids(&rampant)[1].clone();
    let path = rampant.ok(&["worktree", "path", "kid"]);
    let path = Path::new(path.trim());
    let merge = || {
        rampant
            .command(&["worktree", "merge", "kid"])
            .env("RAMPANT_SESSION", &kid)
            .output()
            .unwrap()
    };

    // Uncommitted work refuses the merge.
    std::fs::write(path.join("wip.txt"), "wip").unwrap();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .current_dir(path)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap();
        assert!(ok.success(), "git {args:?}");
    };
    git(&["add", "wip.txt"]);
    let out = merge();
    assert!(!out.status.success(), "{}", text(&out));

    git(&["commit", "-q", "-m", "kid"]);
    let out = merge();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("merged kid into main: 1 commit"),
        "{}",
        text(&out)
    );
    assert!(
        text(&out).contains("removed the worktree"),
        "{}",
        text(&out)
    );
    assert!(!path.exists());
}

/// A rampantd whose agent `proj` started the worker `kid` in a worktree,
/// which merges it in the foreground, then runs `after` in the same turn.
fn merging(name: &str, after: &str) -> Rampant {
    merging_in(Rampant::start(name, 2), after)
}

/// [`merging`], with the rampantd of `rampant`, just started.
fn merging_in(rampant: Rampant, after: &str) -> Rampant {
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done boss"]);
    let fake = rampant.fake.path().display().to_string();
    let merge = format!(
        "run touch fix; git add fix; git -c user.name=t -c user.email=t@t commit -q -m fix; \
         '{}' worktree merge || exit 1; {}",
        support::rampant_bin().display(),
        after.replace("FAKE", &fake),
    );
    let out = rampant
        .command(&["agent", "new", "--branch", "kid", &merge])
        .env("RAMPANT_SESSION", &ids(&rampant)[0])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    rampant
}

/// Whether the worktree of `kid` is there.
fn kid_stays(rampant: &Rampant) -> bool {
    rampant.ok(&["worktree", "list"]).contains("kid")
}

fn wait_until_gone(rampant: &Rampant) {
    let began = std::time::Instant::now();
    while kid_stays(rampant) {
        assert!(began.elapsed().as_secs() < 30, "the worktree stays");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A worker's merge in the foreground ends like any command: its turn goes
/// on and is reported, and then the worktree goes.
#[test]
fn a_worker_that_merged_reports_before_its_worktree_goes() {
    let rampant = merging("merge-fg", "sleep 1");
    let read = read_until(&rampant, "proj", FINISHED);
    assert!(read.contains("Done."), "{read}");
    assert!(!read.contains(MERGED), "{read}");
    wait_until_gone(&rampant);
    let kid = rampant.ok(&["agent", "read", &ids(&rampant)[1]]);
    assert!(kid.contains("Done."), "{kid}");
}

/// The removal outlives a restart of rampantd before the turn's end.
#[test]
fn a_merged_worktree_goes_after_a_restart() {
    let rampant = merging(
        "merge-restart",
        "touch FAKE/merged; while [ ! -e FAKE/go ]; do sleep 0.05; done",
    );
    let began = std::time::Instant::now();
    while !rampant.fake.path().join("merged").exists() {
        assert!(began.elapsed().as_secs() < 30, "it didn't merge");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    rampant.ok(&["ctl", "restart"]);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(kid_stays(&rampant), "removed under the turn");
    std::fs::write(rampant.fake.path().join("go"), "").unwrap();
    let read = read_until(&rampant, "proj", FINISHED);
    assert!(read.contains("Done."), "{read}");
    wait_until_gone(&rampant);
}

/// What the worker changes after the merge keeps the worktree.
#[test]
fn a_merged_worktree_changed_since_stays() {
    let commit = "git -c user.name=t -c user.email=t@t commit -q --allow-empty -m more";
    for (name, change) in [("merge-file", "echo > late"), ("merge-commit", commit)] {
        let rampant = merging(name, change);
        let read = read_until(&rampant, "proj", FINISHED);
        assert!(read.contains("Done."), "{read}");
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert!(kid_stays(&rampant), "{change}");
    }
}

/// Starts `sleep` working in the worktree at `path`, as a shell or an
/// editor of the user's would be.
fn work_in(path: &str) -> std::process::Child {
    Command::new("sleep")
        .arg("60")
        .current_dir(path)
        .spawn()
        .unwrap()
}

/// A process working in the worktree as its agent gets done, though only
/// for that moment, puts the removal off instead of calling it off. So does
/// one that is still there when rampantd restarts.
#[test]
fn a_merged_worktree_goes_once_no_process_works_in_it() {
    let after = "touch FAKE/merged; while [ ! -e FAKE/go ]; do sleep 0.05; done";
    for (name, restart) in [("merge-busy", false), ("merge-busy-restart", true)] {
        let rampant = merging(name, after);
        let began = std::time::Instant::now();
        while !rampant.fake.path().join("merged").exists() {
            assert!(began.elapsed().as_secs() < 30, "it didn't merge");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let mut working = work_in(rampant.ok(&["worktree", "path", "kid"]).trim());
        std::fs::write(rampant.fake.path().join("go"), "").unwrap();
        let read = read_until(&rampant, "proj", FINISHED);
        assert!(read.contains("Done."), "{read}");
        std::thread::sleep(std::time::Duration::from_secs(2));
        if restart {
            rampant.ok(&["ctl", "restart"]);
        }
        let stayed = kid_stays(&rampant);
        working.kill().unwrap();
        working.wait().unwrap();
        assert!(stayed, "removed under a process");
        wait_until_gone(&rampant);
    }
}

/// So does a process found only by the check after the worktree's hooks,
/// when its agent is archived already.
#[test]
fn a_merged_worktree_goes_once_what_its_hook_started_ended() {
    let rampant = Rampant::prepare("merge-hook", 2);
    let ran = rampant.fake.path().join("ran");
    // Its first run leaves a process behind, in a session of its own.
    let hooks = format!(
        "pre_remove:\n  - |\n    echo run >> '{ran}'\n    \
         [ $(wc -l < '{ran}') -gt 1 ] || \
         perl -MPOSIX -e 'exit if fork; setsid; exec qw(sleep 2)' >/dev/null 2>&1\n",
        ran = ran.display()
    );
    let config = rampant_worktree::workmux::convert(&hooks, None).unwrap();
    std::fs::write(rampant.repo.join(".rampant.yaml"), config.project).unwrap();
    let committed = Command::new("sh")
        .args([
            "-c",
            "git add -A && git -c user.name=t -c user.email=t@t commit -q -m hooks",
        ])
        .current_dir(&rampant.repo)
        .status()
        .unwrap();
    assert!(committed.success());
    rampant.up();
    let rampant = merging_in(rampant, "true");
    // Listing the worktrees runs git in each, and a process there at the
    // removal's last check puts it off, so that its hooks run once more.
    let kid = rampant.repo.with_file_name("proj__worktrees").join("kid");
    let began = std::time::Instant::now();
    while !ran.exists() || kid.exists() {
        assert!(began.elapsed().as_secs() < 60, "the worktree stays");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    wait_until_gone(&rampant);
    assert_eq!(std::fs::read_to_string(ran).unwrap(), "run\nrun\n");
}

/// Waits in `pre_merge` for the test's `verdict`, having told the fake
/// agent's `land` turn that the merge is under way.
const JUDGED_MERGE: &str = r#"pre_merge:
  - |
    touch "FAKE/went"
    while [ ! -e "FAKE/verdict" ]; do sleep 0.05; done
    verdict=$(cat "FAKE/verdict"); rm "FAKE/verdict"
    [ "$verdict" = pass ]
"#;

/// Past the grace [`landing`] shortens, with room for a report to arrive.
const PAST_GRACE: std::time::Duration = std::time::Duration::from_secs(4);

/// A rampantd whose first agent, `proj`, started the agent `kid` in a
/// worktree, prompted by `from` (`proj/1` or `proj/2`) to write a report
/// and merge the worktree in the background, with `flags`. Returns once
/// that turn ended, the merge still waiting for its verdict.
fn landing(name: &str, from: usize, flags: &str) -> Rampant {
    let mut rampant = Rampant::prepare(name, 3);
    rampant
        .vars
        .push(("RAMPANT_TEST_WAKE_GRACE_MS", "1500".into()));
    let fake = rampant.fake.path().display().to_string();
    let hooks = JUDGED_MERGE.replace("FAKE", &fake);
    let config = rampant_worktree::workmux::convert(&hooks, None).unwrap();
    std::fs::write(rampant.repo.join(".rampant.yaml"), config.project).unwrap();
    let git = "git -c user.name=t -c user.email=t@t";
    let committed = Command::new("sh")
        .args(["-c", &format!("git add -A && {git} commit -q -m hooks")])
        .current_dir(&rampant.repo)
        .status()
        .unwrap();
    assert!(committed.success());
    rampant.up();
    for boss in ["done one", "done two"] {
        rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", boss]);
    }
    let bosses = ids(&rampant);
    let as_boss = |n: usize, args: &[&str]| {
        let out = (rampant
            .command(args)
            .env("RAMPANT_SESSION", &bosses[n])
            .output())
        .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    let wait = ["--wait", "--timeout", "60s"];
    let merge = format!(
        "land [ -e fix ] || {{ touch fix; git add fix; {git} commit -q -m fix; }}; \
         '{}' worktree merge {flags}",
        support::rampant_bin().display()
    );
    let new = ["agent", "new", "--branch", "kid"];
    if from == 1 {
        as_boss(0, &[&new[..], &[&merge]].concat());
    } else {
        as_boss(0, &[&new[..], &wait, &["done"]].concat());
        as_boss(from - 1, &["agent", "send", "--report", "kid", &merge]);
    }
    let read = read_until(&rampant, "kid", "It runs in the background");
    assert!(read.contains("It runs in the background"), "{read}");
    rampant
}

fn judge(rampant: &Rampant, verdict: &str) {
    let path = rampant.fake.path().join("verdict");
    std::fs::write(path.with_extension("new"), verdict).unwrap();
    std::fs::rename(path.with_extension("new"), path).unwrap();
}

/// Every prompt and reply of `address`.
fn read_all(rampant: &Rampant, address: &str) -> String {
    rampant.ok(&["agent", "read", address, "--turns", "50"])
}

/// [`read_all`] once it contains each of `wanted`, in any order.
fn read_all_until(rampant: &Rampant, address: &str, wanted: &[&str]) -> String {
    let began = std::time::Instant::now();
    loop {
        let read = read_all(rampant, address);
        if wanted.iter().all(|w| read.contains(w)) {
            return read;
        }
        assert!(began.elapsed().as_secs() < 30, "{wanted:?}: {read}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

const MERGED: &str = ") merged its worktree, sent through rampant.]";
const FINISHED: &str = "[Agent kid finished its turn, sent through rampant.]";

/// The end of a merge run in the background wakes the worker: the
/// worktree waits for that turn, whose reply is the one report.
#[test]
fn a_background_merge_is_reported_by_the_turn_it_wakes() {
    let rampant = landing("land", 1, "");
    judge(&rampant, "pass");
    let read = read_all_until(&rampant, "proj/1", &[FINISHED]);
    assert!(read.contains("The background command ended."), "{read}");
    wait_until_gone(&rampant);
    std::thread::sleep(PAST_GRACE);
    let read = read_all(&rampant, "proj/1");
    assert_eq!(read.matches(FINISHED).count(), 1, "{read}");
    assert_eq!(read.matches(MERGED).count(), 0, "{read}");
}

/// A merge that fails wakes the worker, whose next turn tries again.
#[test]
fn a_background_merge_retried_in_a_later_turn_is_reported_once() {
    let rampant = landing("land-retry", 1, "");
    judge(&rampant, "fail");
    let read = read_until(&rampant, "kid", "It runs again");
    assert!(read.contains("It runs again"), "{read}");
    assert!(kid_stays(&rampant));
    judge(&rampant, "pass");
    let read = read_all_until(&rampant, "proj/1", &[FINISHED]);
    assert!(read.contains("The background command ended."), "{read}");
    wait_until_gone(&rampant);
    let read = read_all(&rampant, "proj/1");
    assert_eq!(read.matches(FINISHED).count(), 1, "{read}");
}

/// A merge that keeps the worktree leaves the worker to report itself.
#[test]
fn a_background_merge_that_keeps_the_worktree_leaves_the_turns_report() {
    let rampant = landing("land-keep", 1, "--keep");
    judge(&rampant, "pass");
    let wanted = [FINISHED, "The background command ended.", MERGED];
    let read = read_all_until(&rampant, "proj/1", &wanted);
    assert!(read.contains("its worktree stays"), "{read}");
    assert_eq!(read.matches(FINISHED).count(), 1, "{read}");
}

/// Another agent than the worker's parent that asked for the work gets the
/// report.
#[test]
fn a_background_merge_is_reported_to_the_agent_that_asked() {
    let rampant = landing("land-other", 2, "");
    judge(&rampant, "pass");
    let read = read_all_until(&rampant, "proj/2", &[FINISHED]);
    assert!(read.contains("The background command ended."), "{read}");
    wait_until_gone(&rampant);
}

/// Quotes `s` as one POSIX shell word.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Gives `rampantd` a wrapper named `rampant` in its own directory, so `rampantd`
/// puts only that directory on its children's `PATH`. Each call records the
/// inherited `RAMPANT_*` environment variables (tab-separated) to `record`
/// before execing the matching `rampant` binary.
fn fixture_cli(rampant: &mut Rampant) -> std::path::PathBuf {
    let dir = rampant.home.path().join("cli");
    std::fs::create_dir(&dir).unwrap();
    let cli = dir.join("rampant");
    let record = rampant.fake.path().join("cli-env");
    let real = support::rampant_bin();
    let script = format!(
        "#!/bin/sh\n\
         printf '%s\\t%s\\t%s\\t%s\\t%s\\n' \
           \"$RAMPANT_SESSION\" \
           \"$RAMPANT_WORKTREE\" \
           \"$RAMPANT_CHANNEL\" \
           \"$RAMPANT_CHANNEL_DATA_DIR\" \
           \"$RAMPANT_CHANNEL_RUNTIME_DIR\" \
           >> {}\n\
         exec {} \"$@\"\n",
        sh_quote(&record.to_string_lossy()),
        sh_quote(&real.to_string_lossy()),
    );
    std::fs::write(&cli, script).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    rampant.vars.push(("RAMPANT_CLI_BIN", cli.into()));
    record
}

/// Writes `home/.config/rampant/config.yaml` and pins `RAMPANT_CONFIG` to it
/// before `rampantd` starts, so the invoking environment cannot affect either
/// the daemon or nested CLIs (which discover the same path via `HOME`).
fn write_config(rampant: &mut Rampant, yaml: &str) {
    let path = rampant.home.path().join(".config/rampant/config.yaml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, yaml).unwrap();
    rampant.vars.push(("RAMPANT_CONFIG", path.into()));
}

/// Removes `path` on drop so a detached worker gate exits if a test unwinds.
struct RemoveOnDrop(std::path::PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Polls `check` until it returns `true`, or panics after 60 seconds with
/// `what`.
fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let began = std::time::Instant::now();
    while !check() {
        assert!(
            began.elapsed().as_secs() < 60,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Returns the JSON lines of `rampant agent list --json` (plus any extra flags).
fn list_json(rampant: &Rampant, extra: &[&str]) -> Vec<serde_json::Value> {
    let mut args = vec!["agent", "list", "--json"];
    args.extend_from_slice(extra);
    rampant
        .ok(&args)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Reads `agent`'s JSON view including up to 20 turns.
fn read_agent(rampant: &Rampant, address: &str) -> serde_json::Value {
    serde_json::from_str(&rampant.ok(&["agent", "read", address, "--turns", "20", "--json"]))
        .unwrap()
}

/// Waits for `agent` and asserts the expected exit code, returning stdout.
fn wait_agent(rampant: &Rampant, address: &str, expected_exit: i32) -> String {
    let out = rampant.run(&["agent", "wait", address, "--timeout", "60s"]);
    assert_eq!(out.status.code(), Some(expected_exit), "{}", text(&out));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Counts occurrences of `needle` across every turn prompt in `read`'s JSON.
fn prompt_count(read: &serde_json::Value, needle: &str) -> usize {
    read["turns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| {
            t["prompt"]["text"]
                .as_str()
                .is_some_and(|s| s.contains(needle))
        })
        .count()
}

/// A coordinator spawned without any `RAMPANT_SESSION` from the test runs
/// `rampant agent new` inside its own shell, inheriting the matching CLI,
/// channel roots, `RAMPANT_WORKTREE` and `RAMPANT_SESSION` from `rampantd`. The
/// worker lands in a different checkout with the expected parent, inherited
/// harness (overriding `agents.default_harness`), and marker file.
#[test]
fn a_coordinator_spawns_a_worker_through_its_inherited_cli_env() {
    let mut rampant = Rampant::prepare("coord-env", 2);
    let cli_env = fixture_cli(&mut rampant);
    write_config(&mut rampant, "agents:\n  default_harness: pi\n");
    rampant.vars.push((
        "RAMPANT_PI_BIN",
        rampant.home.path().join("missing-pi").into(),
    ));
    rampant.up();

    // No RAMPANT_SESSION is injected by the test; Rampant::command strips it.
    let out = rampant.ok(&[
        "agent",
        "new",
        "--harness",
        "claude",
        "--wait",
        "--timeout",
        "60s",
        r#"run rampant agent new --branch worker 'run printf "done\n" > worker-marker'"#,
    ]);
    assert_eq!(started(&out), "proj", "{out}");

    wait_for("worker to appear", || {
        list_json(&rampant, &[])
            .iter()
            .any(|a| a["address"] == "worker")
    });
    wait_agent(&rampant, "worker", 0);

    let agents = list_json(&rampant, &[]);
    assert_eq!(agents.len(), 2, "{agents:?}");
    assert_eq!(
        rampant.sessions().lines().count(),
        2,
        "{}",
        rampant.sessions()
    );
    let boss = agents.iter().find(|a| a["address"] == "proj").unwrap();
    let worker = agents.iter().find(|a| a["address"] == "worker").unwrap();
    let boss_id = boss["session"].as_str().unwrap();
    let boss_wt = boss["worktree"].as_str().unwrap();
    let worker_wt = worker["worktree"].as_str().unwrap();
    assert!(!worker_wt.is_empty(), "{worker}");
    assert_ne!(worker_wt, boss_wt, "{agents:?}");

    // Verify the coordinator's shell invoked our matching CLI wrapper with
    // the exact RAMPANT_* environment injected by rampantd.
    let recorded = std::fs::read_to_string(&cli_env).expect("matching CLI wrapper was not run");
    let first = recorded.lines().next().expect("empty cli-env record");
    let fields: Vec<&str> = first.split('\t').collect();
    assert_eq!(fields.len(), 5, "{first:?}");
    assert_eq!(fields[0], boss_id, "RAMPANT_SESSION: {first:?}");
    assert_eq!(fields[1], boss_wt, "RAMPANT_WORKTREE: {first:?}");
    assert_eq!(fields[2], rampant.channel, "RAMPANT_CHANNEL: {first:?}");
    #[cfg(target_os = "linux")]
    {
        let uid = std::os::unix::fs::MetadataExt::uid(&rampant.home.path().metadata().unwrap());
        let expected = rampant_core::channel::ChannelPaths::new(
            rampant_core::channel::Channel::parse(&rampant.channel).unwrap(),
            rampant.home.path(),
            uid,
        );
        let [(_, data_dir), (_, runtime_dir)] = expected.channel_env();
        assert_eq!(fields[3], data_dir, "RAMPANT_CHANNEL_DATA_DIR: {first:?}");
        assert_eq!(
            fields[4], runtime_dir,
            "RAMPANT_CHANNEL_RUNTIME_DIR: {first:?}"
        );
    }

    let worker_read = read_agent(&rampant, "worker");
    assert_eq!(worker_read["agent"]["parent"], boss_id, "{worker_read}");
    assert_eq!(worker_read["agent"]["harness"], "Claude", "{worker_read}");

    let worker_marker = Path::new(worker_wt).join("worker-marker");
    assert_eq!(
        std::fs::read_to_string(&worker_marker).unwrap(),
        "done\n",
        "{worker_marker:?}"
    );
    assert!(!Path::new(boss_wt).join("worker-marker").exists());
}

/// A worker gated on disk until the coordinator has been idle-stopped
/// stages and commits `worker-marker`, then runs `rampant worktree merge`.
/// The report of the worker's turn, and no other, wakes the stopped
/// coordinator and runs its next turn.
#[test]
fn a_worker_merge_wakes_an_idle_stopped_coordinator() {
    let mut rampant = Rampant::prepare("coord-wake", 3);
    fixture_cli(&mut rampant);
    write_config(&mut rampant, "agents:\n  idle_stop: 1h\n");
    // fake-claude writes transcripts (needed for resume) only when
    // CLAUDE_CONFIG_DIR is set.
    let claude_dir = rampant.home.path().join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    rampant.vars.push(("CLAUDE_CONFIG_DIR", claude_dir.into()));
    rampant.up();

    let ready = rampant.fake.path().join("worker-ready");
    let _ready_guard = RemoveOnDrop(ready.clone());
    let go = rampant.fake.path().join("worker-go");
    let ready_q = sh_quote(&ready.to_string_lossy());
    let go_q = sh_quote(&go.to_string_lossy());
    // Self-terminating gate: exits if the test removes `ready` or after 60s.
    let worker_prompt = format!(
        "run printf \"done\\n\" > worker-marker && touch {ready_q} && \
         i=0; while [ ! -f {go_q} ]; do \
           [ -f {ready_q} ] || exit 1; \
           [ \"$i\" -lt 1200 ] || exit 1; \
           i=$((i + 1)); sleep 0.05; \
         done && \
         git add worker-marker && \
         git -c user.name=t -c user.email=t@t commit -q -m worker && \
         rampant worktree merge worker",
    );
    let coord_prompt = format!(
        "run rampant agent new --branch worker {}",
        sh_quote(&worker_prompt)
    );
    let out = rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", &coord_prompt]);
    assert_eq!(started(&out), "proj", "{out}");

    wait_for("worker gate ready file", || ready.exists());
    let agents = list_json(&rampant, &[]);
    let boss_id = agents.iter().find(|a| a["address"] == "proj").unwrap()["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let worker = agents.iter().find(|a| a["address"] == "worker").unwrap();
    let worker_id = worker["session"].as_str().unwrap().to_owned();
    let worker_wt = std::path::PathBuf::from(worker["worktree"].as_str().unwrap());
    wait_agent(&rampant, "proj", 0);
    assert_eq!(
        rampant.sessions().lines().count(),
        2,
        "{}",
        rampant.sessions()
    );

    // Capture the coordinator's live run before idle-stop.
    let before_info: serde_json::Value =
        serde_json::from_str(&rampant.ok(&["ctl", "session", "info", &boss_id, "--json"])).unwrap();
    let initial_run = before_info["runs"]
        .as_array()
        .and_then(|runs| runs.iter().find(|r| r["current"] == true))
        .expect("missing current run")["run"]
        .as_str()
        .unwrap()
        .to_owned();

    // Stop the idle coordinator's shim/run before releasing the worker.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let future_ms = (now_ms + 2 * 60 * 60 * 1000).to_string();
    let stopped = rampant.ok(&["ctl", "idle-stop", "--now-ms", &future_ms]);
    assert!(
        stopped.lines().any(|l| l.trim() == boss_id),
        "idle-stop did not stop coordinator {boss_id}: {stopped:?}"
    );
    wait_for("coordinator run to idle-stop", || {
        let info: serde_json::Value =
            serde_json::from_str(&rampant.ok(&["ctl", "session", "info", &boss_id, "--json"]))
                .unwrap();
        let terminated = info["runs"].as_array().is_some_and(|runs| {
            runs.iter().any(|r| {
                r["run"] == initial_run.as_str()
                    && r["current"] == true
                    && r["pid"].is_null()
                    && r["state"]
                        .as_str()
                        .is_some_and(|s| s == "killed by signal 15" || s.starts_with("exited "))
            })
        });
        terminated && read_agent(&rampant, "proj")["agent"]["state"] == "idle"
    });

    // Release the worker to commit and merge.
    std::fs::write(&go, "").unwrap();

    let began = std::time::Instant::now();
    loop {
        let last_boss = read_agent(&rampant, "proj");
        let turn_ready = last_boss["agent"]["state"] == "idle"
            && last_boss["queued"] == 0
            && last_boss["turns"].as_array().is_some_and(|t| t.len() == 2)
            && last_boss["turns"][1]["prompt"]["text"]
                .as_str()
                .is_some_and(|s| s.contains("finished its turn, sent through rampant.]"))
            && last_boss["turns"][1]["reply"] == "Done. Everything is in place.";
        let worker_removed = !worker_wt.exists()
            && list_json(&rampant, &["--archived"])
                .iter()
                .any(|a| a["session"] == worker_id.as_str() && a["state"] == "archived");
        if turn_ready && worker_removed {
            break;
        }
        if began.elapsed().as_secs() >= 30 {
            let worker_read = rampant.run(&["agent", "read", "worker", "--tools", "--turns", "5"]);
            let list = rampant.ok(&["agent", "list", "--archived"]);
            let info = rampant.ok(&["ctl", "session", "info", &boss_id, "--json"]);
            panic!(
                "timed out waiting for the worker's report and resumed turn\n\
                 sessions:\n{}\n\
                 list:\n{list}\n\
                 boss info:\n{info}\n\
                 boss:\n{last_boss}\n\
                 worker:\n{}",
                rampant.sessions(),
                text(&worker_read)
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    // Wait for any queued/in-flight coordinator work to settle before counting.
    wait_agent(&rampant, "proj", 0);
    let final_boss = read_agent(&rampant, "proj");
    assert_eq!(
        final_boss["turns"].as_array().map(Vec::len),
        Some(2),
        "{final_boss}"
    );
    assert_eq!(
        prompt_count(&final_boss, "finished its turn, sent through rampant.]"),
        1,
        "expected exactly one report:\n{final_boss}"
    );
    assert_eq!(
        prompt_count(&final_boss, "merged its worktree"),
        0,
        "expected no report of the merge itself:\n{final_boss}"
    );
    assert_eq!(
        final_boss["turns"][1]["reply"], "Done. Everything is in place.",
        "{final_boss}"
    );
    assert_eq!(
        std::fs::read_to_string(rampant.repo.join("worker-marker")).unwrap(),
        "done\n"
    );
    // Coordinator resumed in a new process/run.
    let boss_runs = rampant
        .sessions()
        .lines()
        .filter(|l| l.trim() == boss_id)
        .count();
    assert_eq!(boss_runs, 2, "{}", rampant.sessions());
}

/// A worker whose prompt triggers `question` waits for one explicit
/// response without auto-answering, and resumes cleanly only after that
/// explicit response.
#[test]
fn a_worker_question_waits_for_one_explicit_response() {
    let mut rampant = Rampant::prepare("coord-question", 2);
    fixture_cli(&mut rampant);
    write_config(&mut rampant, "");
    rampant.up();

    let out = rampant.ok(&[
        "agent",
        "new",
        "--wait",
        "--timeout",
        "60s",
        "run rampant agent new --branch asker question",
    ]);
    assert_eq!(started(&out), "proj", "{out}");

    wait_for("asker to appear", || {
        list_json(&rampant, &[])
            .iter()
            .any(|a| a["address"] == "asker")
    });
    let asker_id = list_json(&rampant, &[])
        .into_iter()
        .find(|a| a["address"] == "asker")
        .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let shown = wait_agent(&rampant, "asker", 3);
    assert!(
        shown.contains("Which database should the cache use?"),
        "{shown}"
    );
    let before = read_agent(&rampant, "asker");
    assert_eq!(
        before["requests"].as_array().map(Vec::len),
        Some(1),
        "{before}"
    );

    // Wait for the coordinator to receive and finish processing the waiting
    // report, then confirm the exact same request is still open.
    wait_for("coordinator waiting report", || {
        prompt_count(
            &read_agent(&rampant, "proj"),
            "is waiting for the user, sent through rampant.",
        ) == 1
    });
    wait_agent(&rampant, "proj", 0);
    let after_wait = read_agent(&rampant, "asker");
    assert_eq!(
        after_wait["requests"], before["requests"],
        "worker request should remain open until explicitly answered: {after_wait}"
    );

    rampant.ok(&["agent", "answer", "asker", "SQLite"]);
    wait_agent(&rampant, "asker", 0);
    let final_asker = read_agent(&rampant, "asker");
    assert_eq!(
        final_asker["requests"].as_array().map(Vec::len),
        Some(0),
        "{final_asker}"
    );
    assert_eq!(
        final_asker["turns"].as_array().map(Vec::len),
        Some(1),
        "{final_asker}"
    );
    assert_eq!(
        final_asker["turns"][0]["reply"], "That worked. All set.",
        "{final_asker}"
    );
    let timeline = rampant.ok(&["ctl", "timeline", &asker_id]);
    assert!(
        timeline.contains("The user answered:") && timeline.contains("SQLite"),
        "{timeline}"
    );

    wait_for("coordinator completion report", || {
        prompt_count(
            &read_agent(&rampant, "proj"),
            "finished its turn, sent through rampant.",
        ) == 1
    });
    wait_agent(&rampant, "proj", 0);
    let boss_read = read_agent(&rampant, "proj");
    assert_eq!(
        prompt_count(&boss_read, "is waiting for the user, sent through rampant."),
        1,
        "{boss_read}"
    );
    assert_eq!(
        prompt_count(&boss_read, "finished its turn, sent through rampant."),
        1,
        "{boss_read}"
    );
}

/// Records the command's first connection, stopping rampantd if requested.
/// A reconnect goes straight to rampantd.
fn trace_command(
    rampant: &Rampant,
    command: &mut Command,
    stop_after: impl FnMut(&ClientMsg) -> bool,
) -> (std::process::Child, Vec<ClientMsg>) {
    trace_both(rampant, command, stop_after, |_| {})
}

/// [`trace_command`], with `on_reply` called for each message of rampantd's
/// once the command was sent it.
fn trace_both(
    rampant: &Rampant,
    command: &mut Command,
    mut stop_after: impl FnMut(&ClientMsg) -> bool,
    mut on_reply: impl FnMut(&ServerMsg) + Send,
) -> (std::process::Child, Vec<ClientMsg>) {
    use rampant_protocol::wire;
    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::{Duration, Instant};

    let timeout = Duration::from_secs(30);
    let mut daemon = UnixStream::connect(&rampant.socket).unwrap();
    let original = rampant.socket.with_file_name("original.sock");
    std::fs::rename(&rampant.socket, &original).unwrap();
    let listener = UnixListener::bind(&rampant.socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut waiting = command
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + timeout;
    let mut waiter = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("the waiter did not connect: {e}"),
        }
    };
    // BSD sockets inherit the listener's nonblocking flag on accept.
    waiter.set_nonblocking(false).unwrap();
    std::fs::rename(original, &rampant.socket).unwrap();
    for socket in [&daemon, &waiter] {
        socket.set_read_timeout(Some(timeout)).unwrap();
        socket.set_write_timeout(Some(timeout)).unwrap();
    }
    let mut messages = Vec::new();
    std::thread::scope(|scope| {
        let mut replies = daemon.try_clone().unwrap();
        let mut client = waiter.try_clone().unwrap();
        scope.spawn(move || {
            let mut forward = || -> Result<(), wire::Error> {
                while let Some(msg) = wire::read::<ServerMsg>(&mut replies)? {
                    wire::write(&mut client, &msg)?;
                    on_reply(&msg);
                }
                Ok(())
            };
            // The CLI can exit while rampantd still sends updates, and a rampantd
            // that stops can leave a message half sent.
            if let Err(e) = forward().map_err(wire::io_error) {
                assert!(
                    matches!(
                        e.kind(),
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::UnexpectedEof
                    ),
                    "{e}"
                );
            }
        });
        loop {
            let msg = match wire::read::<ClientMsg>(&mut waiter).map_err(wire::io_error) {
                Ok(Some(msg)) => msg,
                Ok(None) => break,
                // On Linux, a command that exits with updates unread resets
                // the connection, once all it sent was read here.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {
                    while waiting.try_wait().unwrap().is_none() {
                        assert!(Instant::now() < deadline, "reset by a command that runs on");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    break;
                }
                Err(e) => panic!("{e}"),
            };
            wire::write(&mut daemon, &msg).unwrap();
            let stop = stop_after(&msg);
            messages.push(msg);
            if stop {
                rampant.ok(&["ctl", "stop"]);
                return;
            }
        }
        daemon.shutdown(std::net::Shutdown::Write).unwrap();
    });
    (waiting, messages)
}

/// The subscriptions still active just before a request.
fn followed_before(messages: &[ClientMsg], request: impl Fn(&ClientMsg) -> bool) -> Vec<Topic> {
    let end = messages.iter().rposition(request).unwrap();
    let mut topics = std::collections::HashMap::new();
    for msg in &messages[..end] {
        match msg {
            ClientMsg::Subscribe { sub, topic } => {
                topics.insert(sub, topic.clone());
            }
            ClientMsg::Unsubscribe { sub } => {
                // Resolving names and checking the target before sending
                // need snapshots, but neither needs a timeline.
                let topic = topics.remove(sub).unwrap();
                assert!(!matches!(topic, Topic::Timeline { .. }), "{topic:?}");
            }
            _ => {}
        }
    }
    topics.into_values().collect()
}

#[test]
fn wait_shares_the_index_and_follows_only_the_callers_timeline() {
    let rampant = Rampant::start("wait-first", 3);
    rampant.ok(&["agent", "new", "work"]);
    rampant.ok(&["agent", "new", "--wait", "done second"]);
    rampant.ok(&["agent", "new", "--wait", "done caller"]);
    let ids = ids(&rampant);
    let (waiting, messages) = trace_command(
        &rampant,
        rampant
            .command(&[
                "agent",
                "wait",
                "proj/1",
                "proj/2",
                "--timeout",
                "15s",
                "--json",
            ])
            .env("RAMPANT_SESSION", &ids[2]),
        |_| false,
    );
    let out = waiting.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["agent"], "proj/2");
    assert_eq!(json["outcome"], "done");

    // The final Index snapshot refreshes addresses for printing.
    let topics = followed_before(&messages, |msg| {
        matches!(
            msg,
            ClientMsg::Subscribe {
                topic: Topic::Index {},
                ..
            }
        )
    });
    assert_eq!(topics.len(), 4, "{topics:?}");
    assert!(topics.contains(&Topic::Index {}));
    for id in &ids[..2] {
        assert!(topics.contains(&Topic::Live {
            session: id.parse().unwrap()
        }));
    }
    assert!(topics.contains(&Topic::Timeline {
        session: ids[2].parse().unwrap(),
        scope: rampant_model::ScopeId::Main {},
        tail: 64,
    }));

    // The first target stays busy. With --all its timeout wins.
    let all = rampant.run(&[
        "agent",
        "wait",
        "proj/1",
        "proj/2",
        "--all",
        "--timeout",
        "1s",
    ]);
    assert_eq!(all.status.code(), Some(5), "{}", text(&all));
    let stdout = String::from_utf8_lossy(&all.stdout);
    assert!(stdout.contains("timed out waiting on proj/1"), "{stdout}");
    assert!(stdout.contains("done second"), "{stdout}");
}

#[test]
fn send_follows_the_prompt_before_sending_it() {
    let rampant = Rampant::start("wait-fence", 1);
    rampant.ok(&["agent", "new", "--wait", "done first"]);
    let session = ids(&rampant)[0].parse().unwrap();
    for flags in [&["--wait"][..], &[]] {
        let mut command = rampant.command(&["agent", "send", "proj", "done again"]);
        let (sending, messages) = trace_command(&rampant, command.args(flags), |_| false);
        let out = sending.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let topics = followed_before(&messages, |msg| {
            matches!(
                msg,
                ClientMsg::Act {
                    action: rampant_protocol::Action::Send { .. },
                    ..
                }
            )
        });
        assert_eq!(topics.len(), 3, "{topics:?}");
        assert!(topics.contains(&Topic::Index {}));
        assert!(topics.contains(&Topic::Live { session }));
        assert!(topics.contains(&Topic::Timeline {
            session,
            scope: rampant_model::ScopeId::Main {},
            tail: 64,
        }));
    }
}

/// A CLI waiting on all turns reads both replies after rampantd restarts.
#[test]
fn wait_rides_out_a_rampantd_restart_quietly() {
    let rampant = Rampant::start("wait-restart", 2);
    rampant.ok(&["agent", "new", "--wait", "done first"]);
    rampant.ok(&[
        "agent",
        "new",
        "run while test ! -f finish && test -d .git; do sleep 0.02; done",
    ]);
    let mut live = 0;
    let (waiting, _) = trace_command(
        &rampant,
        &mut rampant.command(&[
            "agent",
            "wait",
            "proj/1",
            "proj/2",
            "--all",
            "--timeout",
            "15s",
        ]),
        |msg| {
            if matches!(
                msg,
                ClientMsg::Subscribe {
                    topic: Topic::Live { .. },
                    ..
                }
            ) {
                live += 1;
            }
            live == 2
        },
    );
    assert_eq!(live, 2);
    rampant.ok(&["ctl", "start"]);
    std::fs::write(rampant.repo.join("finish"), "").unwrap();
    let out = waiting.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (first, second) = stdout.split_once("proj/2:").expect(&stdout);
    assert!(first.contains("done first"), "{stdout}");
    assert!(second.contains("Done."), "{stdout}");
    assert!(out.stderr.is_empty(), "{}", text(&out));
}

/// A rampantd that starts lists the agents before it has read which worktrees
/// they are in, which their addresses need.
#[test]
fn agents_keep_their_addresses_while_a_restarted_rampantd_reads_the_worktrees() {
    use rampant_protocol::{Row, TopicSnapshot};

    let mut rampant = Rampant::prepare("unread", 2);
    // Lists no worktrees while `gate` is there.
    let bin = rampant.home.path().join("bin");
    let gate = bin.join("gate");
    std::fs::create_dir(&bin).unwrap();
    let path = std::env::var("PATH").unwrap();
    std::fs::write(
        bin.join("git"),
        format!(
            "#!/bin/sh\nPATH='{path}'\ncase \"$*\" in *'worktree list'*)\n\
             while [ -e '{}' ]; do sleep 0.05; done;; esac\nexec git \"$@\"\n",
            gate.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    rampant
        .vars
        .push(("PATH", format!("{}:{path}", bin.display()).into()));
    rampant.up();
    rampant.ok(&["agent", "new", "--wait", "done first"]);
    rampant.ok(&["agent", "new", "--wait", "done second"]);

    rampant.ok(&["ctl", "stop"]);
    std::fs::write(&gate, "").unwrap();
    rampant.ok(&["ctl", "start"]);
    let (waiting, _) = trace_both(
        &rampant,
        &mut rampant.command(&[
            "agent",
            "wait",
            "proj/1",
            "proj/2",
            "--all",
            "--timeout",
            "15s",
        ]),
        |_| false,
        // The worktrees are read only once the command has the agents
        // without them.
        |msg| {
            if let ServerMsg::Snapshot {
                body: TopicSnapshot::Index { rows },
                ..
            } = msg
                && gate.exists()
            {
                assert!(
                    rows.iter()
                        .any(|r| matches!(r, Row::Project(p) if p.worktrees_unread)),
                    "{rows:?}"
                );
                std::fs::remove_file(&gate).unwrap();
            }
        },
    );
    let out = waiting.wait_with_output().unwrap();
    assert!(!gate.exists());
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (first, second) = stdout.split_once("proj/2:").expect(&stdout);
    assert!(first.starts_with("proj/1:"), "{stdout}");
    assert!(first.contains("done first"), "{stdout}");
    assert!(second.contains("done second"), "{stdout}");
}

/// The prompt a `send --wait` waits on is no longer the newest row when
/// rampantd restarts in its turn.
#[test]
fn send_wait_hears_its_turn_end_across_a_rampantd_restart() {
    let rampant = Rampant::start("send-restart", 1);
    rampant.ok(&["agent", "new", "--wait", "done first"]);
    let prompt = "run while test ! -f finish && test -d .git; do sleep 0.02; done";
    let (sending, _) = trace_command(
        &rampant,
        &mut rampant.command(&[
            "agent",
            "send",
            "proj",
            "--wait",
            "--timeout",
            "15s",
            prompt,
        ]),
        |msg| {
            let sent = matches!(
                msg,
                ClientMsg::Act {
                    action: rampant_protocol::Action::Send { .. },
                    ..
                }
            );
            if sent {
                // Its command runs, a row after the prompt's.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                while !rampant
                    .ok(&["agent", "read", "proj", "--tools"])
                    .contains("Bash")
                {
                    assert!(std::time::Instant::now() < deadline, "no command runs");
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
            sent
        },
    );
    rampant.ok(&["ctl", "start"]);
    std::fs::write(rampant.repo.join("finish"), "").unwrap();
    let out = sending.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Done."), "{stdout}");
    assert!(out.stderr.is_empty(), "{}", text(&out));
}

#[test]
fn an_agent_preset_sets_the_start_and_flags_override_it() {
    let rampant = Rampant::start("preset", 2);
    let config = rampant.home.path().join("config.yaml");
    std::fs::write(
        &config,
        "agents:\n  presets:\n    quick: { model: opus, effort: low }\n    \
         bad: { harness: pi, model: gpt }\n    odd: { model: gpt }\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        rampant
            .command(args)
            .env("RAMPANT_CONFIG", &config)
            .output()
            .unwrap()
    };
    for (preset, wants) in [
        ("nope", "no agent preset \"nope\""),
        ("bad", "agents.presets.bad.model"),
        // Claude's models are those it lists.
        (
            "odd",
            "unknown model \"gpt\" for claude; one of opus, fable",
        ),
    ] {
        let out = run(&["agent", "new", "-a", preset, "done x"]);
        assert!(!out.status.success(), "{}", text(&out));
        assert!(text(&out).contains(wants), "{}", text(&out));
    }
    assert_eq!(rampant.sessions(), "");

    let info = |nth: usize| -> serde_json::Value {
        let id = rampant.sessions().lines().nth(nth).unwrap().to_owned();
        serde_json::from_str(&rampant.ok(&["ctl", "session", "info", &id, "--json"])).unwrap()
    };
    let out = run(&[
        "agent",
        "new",
        "-a",
        "quick",
        "--wait",
        "--timeout",
        "60s",
        "done y",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let first = info(0);
    assert_eq!(first["model"], "claude-opus-5-5", "{first}");
    assert_eq!(first["effort"], "low", "{first}");
    let out = run(&[
        "agent",
        "new",
        "--agent",
        "quick",
        "--effort",
        "high",
        "--wait",
        "--timeout",
        "60s",
        "done z",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(info(1)["effort"], "high");
}

#[test]
fn pr_is_an_alternative_to_branch_and_worktree() {
    let rampant = Rampant::start("pr", 0);
    for other in ["--branch=x", "--worktree=x"] {
        let out = rampant.run(&["agent", "new", "--pr", "1", other, "done x"]);
        assert!(!out.status.success(), "{}", text(&out));
        assert!(text(&out).contains("cannot be used with"), "{}", text(&out));
    }
    let out = rampant.run(&["agent", "new", "--pr", "1", "--base", "main", "done x"]);
    assert!(!out.status.success());
    // The project has no GitHub remote: the daemon says so.
    let out = rampant.run(&["agent", "new", "--pr", "1", "done x"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        !text(&out).contains("unexpected argument"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_command_fails_at_once_with_a_hint_when_rampantd_is_not_running() {
    let rampant = Rampant::prepare("down", 0);
    let started = std::time::Instant::now();
    let out = rampant.run(&["agent", "list"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("isn't running on channel"), "{stderr}");
    assert!(stderr.contains("rampant ctl start"), "{stderr}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn a_new_agent_takes_the_calling_session_s_harness_and_the_harness_s_own_model_and_effort() {
    let mut rampant = Rampant::prepare("inherit", 3);
    // These cases exercise an unavailable Pi, even on a developer's PATH.
    rampant.vars.push((
        "RAMPANT_PI_BIN",
        rampant.home.path().join("missing-pi").into(),
    ));
    rampant.up();
    let config = rampant.home.path().join("config.yaml");
    std::fs::write(&config, "agents:\n  default_harness: pi\n").unwrap();
    // What a new Claude chat starts with.
    let claude = rampant.home.path().join(".claude");
    std::fs::create_dir(&claude).unwrap();
    std::fs::write(
        claude.join("settings.json"),
        r#"{"model": "sonnet", "modelSettings": {"sonnet": {"effortLevel": "medium"}}}"#,
    )
    .unwrap();
    let run = |args: &[&str], caller: Option<&str>| {
        let mut cmd = rampant.command(args);
        cmd.env("RAMPANT_CONFIG", &config);
        if let Some(caller) = caller {
            cmd.env("RAMPANT_SESSION", caller);
        }
        cmd.output().unwrap()
    };
    let wait = ["--wait", "--timeout", "60s"];

    // Outside an agent session the config's default harness is taken,
    // and rampant says where it came from when it can't run it.
    let out = run(&["agent", "new", "done x"], None);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("pi is from agents.default_harness; pass --harness"),
        "{}",
        text(&out)
    );
    assert_eq!(rampant.sessions(), "");

    let flags = ["--harness", "claude", "--model", "opus", "--effort", "low"];
    let out = run(
        &[&["agent", "new"][..], &flags, &wait, &["done first"]].concat(),
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        text(&out).contains("\nas claude · opus · low (from flags)\n"),
        "{}",
        text(&out)
    );
    let parent = rampant.sessions().lines().next().unwrap().to_owned();

    // Inside it, its harness carries over, but its model and effort
    // don't: the new agent starts on Claude's settings, as a new chat.
    let out = run(
        &[&["agent", "new"][..], &wait, &["done second"]].concat(),
        Some(&parent),
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        text(&out).contains(
            "\nas claude (from the calling session) · sonnet · medium (from claude's settings)\n"
        ),
        "{}",
        text(&out)
    );
    let id = rampant.sessions().lines().nth(1).unwrap().to_owned();
    let info: serde_json::Value =
        serde_json::from_str(&rampant.ok(&["ctl", "session", "info", &id, "--json"])).unwrap();
    // It runs neither its caller's model nor its effort, whatever it
    // has reported of its own so far.
    assert_ne!(info["model"], "claude-opus-5-5", "{info}");
    assert_ne!(info["effort"], "low", "{info}");

    // Without --wait: rampant's report on the second agent reaches the
    // caller whenever it's ready, and would end a wait with exit 6.
    let out = run(
        &["agent", "new", "--json", "--effort", "high", "done third"],
        Some(&parent),
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let start = &json["start"];
    assert_eq!(start["harness"]["value"], "claude", "{json}");
    assert_eq!(start["harness"]["source"], "caller", "{json}");
    assert_eq!(start["model"]["value"], "sonnet", "{json}");
    assert_eq!(start["model"]["source"], "settings", "{json}");
    assert_eq!(start["effort"]["value"], "high", "{json}");
    assert_eq!(start["effort"]["source"], "flag", "{json}");

    // A harness flag is over the caller's.
    let out = run(
        &["agent", "new", "--harness", "pi", "done z"],
        Some(&parent),
    );
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("rampant can't run pi"),
        "{}",
        text(&out)
    );
    assert!(!text(&out).contains("pass --harness"), "{}", text(&out));
}

/// An added watch runs at once, or isn't added and the command says why.
/// Stopping it again changes nothing.
#[test]
fn an_added_watch_runs_at_once_and_can_be_stopped() {
    let rampant = Rampant::start("watch", 0);
    let new: serde_json::Value =
        serde_json::from_str(&rampant.ok(&["ctl", "act", "new-session", "--cwd", "."])).unwrap();
    let id = new["result"]["Done"]["created"]["Session"]["session"]
        .as_str()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("watch.json");
    let proposal = |argv: &str| {
        format!(
            r#"{{"title":"Issues","brief":"Only crashes on startup.","matches":"New crash reports",
                "trigger":{{"New":{{}}}},"lifetime":{{"Ongoing":{{}}}},"every_ms":900000,
                "model":{{"harness":"Claude","model":"haiku"}},
                "sources":[{{"source":"issues","argv":{argv},"records":"/data",
                  "key":{{"Pointer":{{"pointer":"/id"}}}},"coverage":"newest 30"}}]}}"#
        )
    };
    let file_arg = file.to_str().unwrap();
    let add = ["agent", "watch", "add", "--agent", id, "--file", file_arg];

    for (argv, says) in [
        (r#"["./feed"]"#, "neither a name nor an absolute path"),
        (
            r#"["no-such-lookup"]"#,
            "no no-such-lookup on the profile's PATH",
        ),
    ] {
        std::fs::write(&file, proposal(argv)).unwrap();
        let out = rampant.run(&add);
        assert!(!out.status.success());
        assert!(text(&out).contains(says), "{}", text(&out));
    }
    let list = ["agent", "watch", "list", "--agent", id];
    assert_eq!(rampant.ok(&list), "no watches\n");

    std::fs::write(&file, proposal(r#"["/bin/echo","{}"]"#)).unwrap();
    let out = rampant.ok(&add);
    let watch = out
        .strip_prefix("watch ")
        .and_then(|rest| rest.split(':').next())
        .unwrap_or_else(|| panic!("{out}"))
        .to_owned();
    assert!(out.contains("active"), "{out}");
    assert!(rampant.ok(&list).contains("  active  "));

    for (verb, says) in [("pause", "paused"), ("resume", "resumed")] {
        let out = rampant.ok(&["agent", "watch", verb, &watch, "--agent", id]);
        assert_eq!(out, format!("{says} {watch}\n"));
    }
    let other = rampant.run(&["agent", "watch", "stop", "nosuch", "--agent", id]);
    assert!(text(&other).contains("not found"), "{}", text(&other));
    for _ in 0..2 {
        let out = rampant.ok(&["agent", "watch", "stop", &watch, "--agent", id]);
        assert_eq!(out, format!("stopped {watch}\n"));
    }
}

/// A CI target is looked for in the repository the command runs in, from a
/// detached checkout too, and only one can be named.
#[test]
fn ci_watch_names_a_target_from_a_detached_checkout() {
    let mut rampant = Rampant::prepare("ci-target", 1);
    let gh = rampant.home.path().join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\ncase \"$*\" in\n\
             *runs/5/attempts/1/jobs*) echo '{{\"total_count\":0,\"jobs\":[]}}';;\n\
             *repos/acme/widget/actions/runs/5) echo '{{\"name\":\"CI\",\"run_attempt\":1,\
             \"status\":\"queued\",\"head_sha\":\"{}\",\"check_suite_node_id\":\"CS\"}}';;\n\
             *) echo 'gh: Not Found (HTTP 404)' >&2; exit 1;;\nesac\n",
            "a".repeat(40)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    rampant.vars.push(("RAMPANT_GH_BIN", gh.into()));
    rampant.up();
    // The session's own project has no GitHub remote; this clone does.
    let release = rampant.home.path().join("release");
    for args in [
        &["clone", "-q", "proj", "release"][..],
        &["-C", "release", "checkout", "-q", "--detach"],
        &[
            "-C",
            "release",
            "remote",
            "set-url",
            "origin",
            "https://github.com/acme/widget",
        ],
    ] {
        let git = Command::new("git")
            .current_dir(rampant.home.path())
            .args(args)
            .status();
        assert!(git.unwrap().success(), "{args:?}");
    }
    rampant.ok(&["agent", "new", "--wait", "--timeout", "60s", "done first"]);
    let id = &ids(&rampant)[0];
    let watch = |args: &[&str]| {
        let args = [&["agent", "ci", "watch"], args].concat();
        rampant
            .command(&args)
            .current_dir(&release)
            .env("RAMPANT_SESSION", id)
            .output()
            .unwrap()
    };
    let out = watch(&["--run", "5"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("https://github.com/acme/widget/actions/runs/5"));
    let out = watch(&["--run", "6"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        text(&out).contains("no workflow run 6 in"),
        "{}",
        text(&out)
    );
    for args in [
        &["--run", "x"][..],
        &["--run", "5", "--tag", "v1"],
        &["--branch", "a", "--tag", "v1"],
    ] {
        assert_eq!(watch(args).status.code(), Some(2), "{args:?}");
    }
}

/// An agent that moves itself does so when its turn ends, and goes on in the
/// new worktree by itself; anyone else's moves at once when it is idle.
#[test]
fn an_agent_moves_itself_when_its_turn_ends_and_goes_on_there() {
    let mut rampant = Rampant::prepare("move", 3);
    // Where the fake keeps the transcript it goes on from.
    let config = rampant.fake.path().as_os_str().to_owned();
    rampant.vars.push(("CLAUDE_CONFIG_DIR", config));
    rampant.up();
    let wait = ["--wait", "--timeout", "60s"];
    let out = rampant.run(&[&["agent", "new"][..], &wait, &["approval please"]].concat());
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    let id = rampant.sessions().lines().next().unwrap().to_owned();

    // Outside an agent, whom to move must be said.
    let out = rampant.run(&["agent", "move", "--branch", "topic"]);
    assert!(text(&out).contains("name the agent to move"), "{out:?}");
    let own = |args: &[&str]| {
        let out = rampant
            .command(&[&["agent", "move"], args].concat())
            .env("RAMPANT_SESSION", &id)
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    let (ok, said) = own(&["--worktree", "proj"]);
    assert!(
        !ok && said.contains("can't move it: it is in that worktree already"),
        "{said}"
    );
    let (ok, said) = own(&["--worktree", "proj", "--with-changes"]);
    assert!(!ok && said.contains("cannot be used with"), "{said}");
    let (ok, said) = own(&["--branch", "topic"]);
    assert!(
        ok && said.contains("you move to topic when this turn ends"),
        "{said}"
    );
    assert_eq!(worktrees(&rampant, &[])[0].0, "proj");

    rampant.ok(&["agent", "approve", &id]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rampant.sessions().lines().filter(|s| *s == id).count() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "it didn't go on: {}",
            text(&rampant.run(&["agent", "read", &id, "--turns", "9"]))
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let out = rampant.run(&["agent", "wait", "topic", "--timeout", "60s"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));

    let out = rampant.ok(&["agent", "move", "topic", "--worktree", "proj"]);
    assert!(out.starts_with("moved topic to "), "{out}");
    assert!(out.trim_end().ends_with(", as proj"), "{out}");
    assert_eq!(worktrees(&rampant, &[])[0].0, "proj");
}
