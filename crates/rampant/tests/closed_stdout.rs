#![cfg(unix)]
//! A closed stdout, as `rampant … | head` leaves it, ends rampant as SIGPIPE
//! ends other CLIs: no message and no crash report.

mod support;

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use support::{Rampant, rampant_bin, text};

const SIGPIPE: i32 = 13;

/// Runs `cmd` with its stdout a pipe nothing reads any more.
fn closed(mut cmd: Command) -> Output {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    cmd.stdout(writer).stderr(Stdio::piped());
    cmd.spawn().unwrap().wait_with_output().unwrap()
}

fn assert_quiet(out: &Output, home: &Path, channel: &str) {
    assert_eq!(out.status.signal(), Some(SIGPIPE), "{}", text(out));
    // What the command says of its own on stderr, such as `ctl watch`'s
    // progress, stays; nothing about the pipe joins it.
    let stderr = String::from_utf8_lossy(&out.stderr);
    for word in ["panicked", "Broken pipe", "Error"] {
        assert!(!stderr.contains(word), "{}", text(out));
    }
    let crashes = rampant_core::channel::ChannelPaths::new(
        rampant_core::channel::Channel::parse(channel).unwrap(),
        home,
        0,
    )
    .crashes_dir();
    assert!(!crashes.exists(), "a crash report in {}", crashes.display());
}

#[test]
fn printing_to_a_closed_stdout_ends_rampant_quietly() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = rampant_fake::locate::channel_command(rampant_bin());
    cmd.arg("skill")
        .env("HOME", home.path())
        .env("RAMPANT_CHANNEL", "test-closed-stdout");
    assert_quiet(&closed(cmd), home.path(), "test-closed-stdout");
}

#[test]
fn doctor_ends_quietly_on_a_closed_pipe() {
    let c = Rampant::prepare("closed-doctor", 0);
    for args in [&["doctor"][..], &["doctor", "--json"]] {
        assert_quiet(&closed(c.command(args)), c.home.path(), &c.channel);
    }
}

#[test]
fn writing_to_a_closed_stdout_ends_rampant_quietly() {
    let rampant = Rampant::start("closed-stdout", 0);
    let out = closed(rampant.command(&["ctl", "watch", "workspace"]));
    assert_quiet(&out, rampant.home.path(), &rampant.channel);
    let cmd = rampant.command(&["terminal", "create", "--wait", "--command", "echo out"]);
    assert_quiet(&closed(cmd), rampant.home.path(), &rampant.channel);
}
