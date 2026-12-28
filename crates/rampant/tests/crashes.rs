//! Each binary's panic hook writes a crash report with a symbolized
//! backtrace, whatever `RUST_BACKTRACE` says, and `rampant ctl crashes` lists
//! the reports.

use std::path::{Path, PathBuf};

use rampant_fake::locate::cargo_bin;

const CHANNEL: &str = "test-crash";

fn run(exe: &Path, binary: &str, home: &Path) -> String {
    // Debug builds leave line tables in the object files, whose paths a
    // build may record relative to the profile's target directory.
    let target = Path::new(env!("CARGO_BIN_EXE_rampant")).parent().unwrap();
    let mut command = rampant_fake::locate::channel_command(exe);
    // cargo_bin copies the executable to fixtures/bin, leaving its PDB in debug.
    #[cfg(windows)]
    if let Some(fixtures) = exe.parent().and_then(Path::parent)
        && fixtures.ends_with("fixtures")
    {
        let debug = fixtures.join("debug");
        command.env(
            "_NT_SYMBOL_PATH",
            std::env::join_paths([debug.clone(), debug.join("deps")]).unwrap(),
        );
    }
    let out = command
        .current_dir(target)
        .env("HOME", home)
        .env("RAMPANT_CHANNEL", CHANNEL)
        .env("RAMPANT_TEST_PANIC", binary)
        .env("RUST_BACKTRACE", "0")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{binary} exited cleanly");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn crashes_dir(home: &Path) -> PathBuf {
    rampant_core::channel::ChannelPaths::new(
        rampant_core::channel::Channel::parse(CHANNEL).unwrap(),
        home,
        0,
    )
    .crashes_dir()
}

#[test]
fn panics_leave_a_report_with_source_lines() {
    let home = tempfile::tempdir().unwrap();
    let binaries = [
        ("rampant", rampant_bin()),
        (
            "rampantd",
            cargo_bin("rampant-daemon", "rampantd", "RAMPANT_TEST_RAMPANTD_BIN"),
        ),
        (
            "rampant-shim",
            cargo_bin("rampant-shim", "rampant-shim", "RAMPANT_TEST_SHIM_BIN"),
        ),
    ];
    for (binary, exe) in &binaries {
        let stderr = run(exe, binary, home.path());
        assert!(stderr.contains("crash log written to"), "{stderr}");
        let report = std::fs::read_dir(crashes_dir(home.path()))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(&format!("Z-{binary}-"))
            })
            .unwrap_or_else(|| panic!("no report for {binary}"));
        let text = std::fs::read_to_string(&report).unwrap();
        assert!(
            text.starts_with(&format!("{binary} panicked at ")),
            "{text}"
        );
        for field in [
            "build: ",
            "pid: ",
            "thread: main\n",
            "channel: test-crash\n",
        ] {
            assert!(text.contains(field), "{field} missing: {text}");
        }
        let (_, backtrace) = text.split_once("\nbacktrace:\n").unwrap();
        assert!(
            backtrace.lines().any(|l| l.trim_start().starts_with("at ")
                && l.replace('\\', "/").contains("src/crash.rs:")),
            "no file:line frame for {binary}: {backtrace}"
        );
    }

    let out = rampant_fake::locate::channel_command(rampant_bin())
        .args(["ctl", "crashes"])
        .env("HOME", home.path())
        .env_remove("RAMPANT_TEST_PANIC")
        .env("RAMPANT_CHANNEL", CHANNEL)
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    for (binary, _) in &binaries {
        assert!(
            stdout.contains(&format!("  {binary}  {binary} panicked at ")),
            "{stdout}"
        );
    }
}

/// The `rampant` under test; see [`rampant_fake::locate::own_bin`].
fn rampant_bin() -> PathBuf {
    rampant_fake::locate::own_bin("RAMPANT_TEST_RAMPANT_BIN", env!("CARGO_BIN_EXE_rampant"))
}
