//! `rampant tui`: runs `rampant-tui`, the terminal UI, which ships as a
//! binary of its own beside `rampant`, as `rampantd` does.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};

/// Names a `rampant-tui` to run in place of the one beside `rampant`.
pub const BIN_ENV: &str = "RAMPANT_TUI_BIN";

const NAME: &str = "rampant-tui";

/// The `rampant-tui` to run: [`BIN_ENV`], else the one next to the running
/// executable, symlinks resolved, so a `rampant` linked onto `PATH` runs
/// its own installation's, else the first on `PATH`.
pub fn binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(BIN_ENV) {
        return Some(path.into());
    }
    let beside = rampant_core::executable()
        .and_then(rampant_core::os::canonicalize)
        .ok()
        .map(|exe| exe.with_file_name(rampant_core::os::binary(NAME)))
        .filter(|path| path.is_file());
    beside.or_else(|| on_path(std::env::var_os("PATH")?))
}

fn on_path(path: OsString) -> Option<PathBuf> {
    std::env::split_paths(&path)
        .map(|dir| dir.join(rampant_core::os::binary(NAME)))
        .find(|candidate| candidate.is_file())
}

/// Runs `rampant-tui` with `args` on this terminal and returns its exit
/// status. On Unix it takes this process's place.
pub fn run(args: Vec<OsString>) -> Result<ExitCode> {
    let Some(bin) = binary() else {
        bail!(
            "{NAME} isn't installed: it goes next to rampant, or on PATH \
             (build it with `cargo build -p rampant-tui`)"
        );
    };
    launch(&bin, args)
}

#[cfg(unix)]
fn launch(bin: &Path, args: Vec<OsString>) -> Result<ExitCode> {
    use std::os::unix::process::CommandExt;
    let error = Command::new(bin).args(args).exec();
    Err(error).with_context(|| format!("run {}", bin.display()))
}

#[cfg(not(unix))]
fn launch(bin: &Path, args: Vec<OsString>) -> Result<ExitCode> {
    let status = Command::new(bin)
        .args(args)
        .status()
        .with_context(|| format!("run {}", bin.display()))?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_found_on_path() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(on_path(dir.path().into()), None);
        let bin = dir.path().join(rampant_core::os::binary(NAME));
        std::fs::write(&bin, "").unwrap();
        let path = std::env::join_paths(["/nonexistent".as_ref(), dir.path()]).unwrap();
        assert_eq!(on_path(path), Some(bin));
    }
}
