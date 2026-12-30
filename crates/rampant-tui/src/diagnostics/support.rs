//! Where the channel keeps what a bug report needs, as the desktop app's
//! `shell/support.rs`: its logs, data folder and crash reports, shown in
//! the file manager (`open` on macOS, `xdg-open` elsewhere), the daemon
//! log in `$PAGER` on the terminal, and support info to paste into a
//! report ([`super::Mode::SupportInfo`]). Nothing is sent anywhere.

use std::path::{Path, PathBuf};

use rampant_core::channel::ChannelPaths;

use super::External;
use crate::app::Effect;
use crate::status::Tone;
use crate::views::Out;

/// The daemon's log in the channel's data folder.
pub fn daemon_log(paths: &ChannelPaths) -> PathBuf {
    paths.data_dir.join(rampant_core::daemon::LOG_FILE)
}

/// The file manager showing `path`: the folder, or the file selected in
/// its folder where the file manager can.
pub fn reveal_command(path: &Path, is_file: bool) -> External {
    let (program, args) = if cfg!(target_os = "macos") {
        let mut args = Vec::new();
        if is_file {
            args.push("-R".to_owned());
        }
        args.push(path.display().to_string());
        ("open", args)
    } else {
        let shown = if is_file {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        ("xdg-open", vec![shown.display().to_string()])
    };
    External {
        program: program.to_owned(),
        args,
        wait: false,
    }
}

/// `$PAGER`, else `less`, on `path`, from its end.
pub fn pager_command(pager: Option<String>, path: &Path) -> External {
    let words: Vec<String> = pager
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let (program, mut args) = match words.split_first() {
        Some((program, rest)) => (program.clone(), rest.to_vec()),
        None => ("less".to_owned(), Vec::new()),
    };
    if Path::new(&program).file_name().is_some_and(|n| n == "less") {
        args.push("+G".to_owned());
    }
    args.push(path.display().to_string());
    External {
        program,
        args,
        wait: true,
    }
}

/// Shows `path` in the file manager, or says `missing` where it isn't.
fn reveal_existing(path: &Path, missing: &str, out: &mut Out) {
    if path.exists() {
        out.effect(Effect::Run(reveal_command(path, path.is_file())));
    } else {
        out.message(Tone::Plain, missing);
    }
}

fn no_channel(out: &mut Out) {
    out.message(Tone::Bad, "No channel to show the files of");
}

/// Shows the daemon log in the file manager, else the data folder.
pub fn reveal_logs(paths: Option<&ChannelPaths>, out: &mut Out) {
    let Some(paths) = paths else {
        return no_channel(out);
    };
    let log = daemon_log(paths);
    let shown = if log.is_file() {
        log
    } else {
        paths.data_dir.clone()
    };
    reveal_existing(&shown, "The data folder doesn't exist yet.", out);
}

/// Opens the daemon log in the pager on the terminal.
pub fn open_daemon_log(paths: Option<&ChannelPaths>, out: &mut Out) {
    let Some(paths) = paths else {
        return no_channel(out);
    };
    let log = daemon_log(paths);
    if !log.is_file() {
        return out.message(Tone::Plain, format!("No daemon log at {}.", log.display()));
    }
    let pager = std::env::var("PAGER").ok().filter(|p| !p.is_empty());
    out.effect(Effect::Run(pager_command(pager, &log)));
}

/// Shows the channel's data folder in the file manager.
pub fn reveal_data_folder(paths: Option<&ChannelPaths>, out: &mut Out) {
    let Some(paths) = paths else {
        return no_channel(out);
    };
    reveal_existing(&paths.data_dir, "The data folder doesn't exist yet.", out);
}

/// Shows the channel's crash reports in the file manager.
pub fn reveal_crash_reports(paths: Option<&ChannelPaths>, out: &mut Out) {
    let Some(paths) = paths else {
        return no_channel(out);
    };
    reveal_existing(
        &paths.crashes_dir(),
        "No crash reports on this channel.",
        out,
    );
}

/// The diagnostics report's text, which leads with the version and leaves
/// out paths, profile names and raw errors, with the channel and the OS
/// under its heading.
pub fn support_info(paths: &ChannelPaths, os: &str, report: &str) -> String {
    let (heading, rest) = report.split_once("\n\n").unwrap_or((report.trim_end(), ""));
    format!(
        "{heading}\nChannel: {}\nOS: {os} · {}\nUI: terminal ({})\n\n{rest}",
        paths.channel,
        std::env::consts::ARCH,
        std::env::var("TERM_PROGRAM")
            .or_else(|_| std::env::var("TERM"))
            .unwrap_or_else(|_| "unknown".to_owned()),
    )
}

/// The OS's name and version, as far as it says.
pub fn os_name() -> String {
    let os = std::env::consts::OS;
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        && out.status.success()
    {
        return format!("macOS {}", String::from_utf8_lossy(&out.stdout).trim());
    }
    #[cfg(target_os = "linux")]
    if let Ok(release) = std::fs::read_to_string("/etc/os-release")
        && let Some(name) = pretty_name(&release)
    {
        return format!("{os} ({name})");
    }
    os.to_owned()
}

/// `PRETTY_NAME` of an os-release file.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn pretty_name(release: &str) -> Option<String> {
    let value = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))?
        .trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(home: &Path) -> ChannelPaths {
        let channel = rampant_core::channel::Channel::parse("dev-x").unwrap();
        ChannelPaths::new(channel, home, 1000)
    }

    #[test]
    fn it_reveals_the_channels_files_and_says_when_one_is_missing() {
        let home = tempfile::tempdir().unwrap();
        let paths = paths(home.path());
        let mut out = Out::default();
        reveal_crash_reports(Some(&paths), &mut out);
        assert!(out.effects.is_empty());
        assert!(matches!(
            out.ui.as_slice(),
            [crate::views::Ui::Message(_, text)] if text == "No crash reports on this channel."
        ));
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(daemon_log(&paths), "log").unwrap();
        let mut out = Out::default();
        reveal_logs(Some(&paths), &mut out);
        reveal_data_folder(Some(&paths), &mut out);
        open_daemon_log(Some(&paths), &mut out);
        let runs: Vec<&External> = (out.effects.iter())
            .filter_map(|e| match e {
                Effect::Run(r) => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(runs.len(), 3, "{:?}", out.effects);
        assert!(!runs[0].wait && !runs[1].wait);
        assert!(runs[2].wait, "the log is paged on the terminal");
        assert!(
            runs[2]
                .args
                .last()
                .unwrap()
                .ends_with(rampant_core::daemon::LOG_FILE)
        );
    }

    #[test]
    fn the_pager_reads_the_log_from_its_end() {
        let log = Path::new("/tmp/rampantd.log");
        let less = pager_command(None, log);
        assert_eq!(less.program, "less");
        assert_eq!(less.args, ["+G", "/tmp/rampantd.log"]);
        let more = pager_command(Some("more -d".into()), log);
        assert_eq!(more.args, ["-d", "/tmp/rampantd.log"]);
    }

    #[test]
    fn reads_the_pretty_name() {
        let release = "NAME=\"CachyOS Linux\"\nPRETTY_NAME=\"CachyOS\"\nID=cachyos\n";
        assert_eq!(pretty_name(release).as_deref(), Some("CachyOS"));
        assert_eq!(pretty_name("PRETTY_NAME=Arch\n").as_deref(), Some("Arch"));
        assert_eq!(pretty_name("ID=x\n"), None);
    }

    #[test]
    fn support_info_puts_the_channel_and_os_under_the_reports_heading() {
        let paths = paths(Path::new("/home/u"));
        let report = "Rampant 1 · linux\nComplete\n\nInstallation\n  Pass\n";
        let text = support_info(&paths, "linux (Arch)", report);
        let arch = std::env::consts::ARCH;
        assert!(
            text.starts_with(&format!(
                "Rampant 1 · linux\nComplete\nChannel: dev-x\nOS: linux (Arch) · {arch}\nUI: terminal ("
            )),
            "{text}"
        );
        assert!(text.ends_with("\n\nInstallation\n  Pass\n"), "{text}");
    }
}
