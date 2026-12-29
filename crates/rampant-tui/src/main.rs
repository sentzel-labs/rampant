//! `rampant-tui`: Rampant's terminal UI on this channel. `rampant tui`
//! runs it.

use std::process::ExitCode;

use rampant_core::channel::ChannelPaths;
use rampant_tui::Exit;

fn main() -> ExitCode {
    rampant_core::startup("rampant-tui", rampant_build::BUILD_ID);
    if let Some(arg) = std::env::args().nth(1) {
        eprintln!("usage: rampant-tui (unexpected argument {arg:?})");
        return ExitCode::from(2);
    }
    let result = ChannelPaths::current()
        .map_err(anyhow::Error::from)
        .and_then(rampant_tui::run);
    match result {
        Ok(Exit::Quit) => ExitCode::SUCCESS,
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
