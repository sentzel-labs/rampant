//! `rampant-tui`: Rampant's terminal UI on this channel. `rampant tui`
//! runs it.

use std::process::ExitCode;

use rampant_core::channel::ChannelPaths;
use rampant_tui::Exit;

fn main() -> ExitCode {
    rampant_core::startup("rampant-tui", rampant_build::BUILD_ID);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let control = match options(&args) {
        Ok(control) => control,
        Err(why) => {
            eprintln!("usage: rampant-tui {USAGE} ({why})");
            return ExitCode::from(2);
        }
    };
    let result = ChannelPaths::current()
        .map_err(anyhow::Error::from)
        .and_then(|paths| match control {
            #[cfg(unix)]
            Some(options) => rampant_tui::control::run(paths, options),
            #[cfg(not(unix))]
            Some(never) => match never {},
            None => rampant_tui::run(paths),
        });
    match result {
        Ok(Exit::Quit) => ExitCode::SUCCESS,
        Ok(Exit::Relaunch) => {
            // The terminal is restored by now; the new build sets it up.
            let why = rampant_tui::updates::relaunch::exec(&args);
            eprintln!("rampant-tui: start the new build: {why:#}");
            ExitCode::FAILURE
        }
        Ok(Exit::Refused(why)) => {
            eprintln!("rampant-tui: {why}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("rampant-tui: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
const USAGE: &str = "[--control SOCKET [--headless] [--size WxH]]";
#[cfg(not(unix))]
const USAGE: &str = "";

#[cfg(unix)]
fn options(args: &[String]) -> Result<Option<rampant_tui::control::Options>, String> {
    rampant_tui::control::Options::parse(args)
}

#[cfg(not(unix))]
fn options(args: &[String]) -> Result<Option<std::convert::Infallible>, String> {
    match args.first() {
        Some(arg) => Err(format!("unexpected argument {arg:?}")),
        None => Ok(None),
    }
}
