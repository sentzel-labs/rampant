//! `rampant-shim --agent <session-dir>` runs an agent CLI on pipes;
//! `rampant-shim --pty <session-dir>` runs a program on a PTY.

use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: rampant-shim (--agent | --pty) <session-dir>";

fn main() -> ExitCode {
    rampant_core::startup("rampant-shim", rampant_build::BUILD_ID);
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [mode, dir] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = match mode.to_str() {
        Some("--agent") => rampant_shim::agent::run(Path::new(dir)),
        Some("--pty") => rampant_shim::pty::run(Path::new(dir)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rampant-shim: {e}");
            ExitCode::FAILURE
        }
    }
}
