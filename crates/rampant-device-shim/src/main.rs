//! `rampant-device-shim <run-dir>` serves the device run in that directory.

use std::process::ExitCode;

fn main() -> ExitCode {
    rampant_core::startup("rampant-device-shim", rampant_build::BUILD_ID);
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [dir] = args.as_slice() else {
        eprintln!("usage: rampant-device-shim <run-dir>");
        return ExitCode::from(2);
    };
    match serve(dir.as_ref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rampant-device-shim: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
fn serve(dir: &std::path::Path) -> Result<(), rampant_device_shim::StartError> {
    rampant_device_shim::main(dir)
}

#[cfg(not(unix))]
fn serve(_: &std::path::Path) -> Result<(), &'static str> {
    Err("no device can be driven on this system")
}
