//! Copying text: OSC 52 to the terminal the TUI runs in ([`crate::term::copy`]),
//! which reaches the clipboard of the machine the terminal is on, even over
//! SSH, where the terminal lets it; and, on this machine's own desktop,
//! its clipboard program as well (`pbcopy`, `wl-copy`, `xclip` or `xsel`),
//! for the terminals and multiplexers that don't pass OSC 52 on.

use std::io::Write as _;
use std::process::{Command, Stdio};

/// The program that puts its input on this machine's clipboard, by what
/// the environment says of the desktop; `None` over SSH, where it would
/// copy on the wrong machine, or without a desktop.
pub fn program(var: impl Fn(&str) -> Option<String>) -> Option<(&'static str, Vec<&'static str>)> {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    if set("SSH_CONNECTION") || set("SSH_TTY") {
        return None;
    }
    if cfg!(target_os = "macos") {
        return Some(("pbcopy", Vec::new()));
    }
    if set("WAYLAND_DISPLAY") {
        return Some(("wl-copy", Vec::new()));
    }
    if set("DISPLAY") {
        return Some(("xclip", vec!["-selection", "clipboard"]));
    }
    None
}

/// Puts `text` on the clipboard: OSC 52, and this machine's clipboard
/// program where there is one. A program that is missing or fails is
/// passed over: OSC 52 may have done it.
pub fn copy(text: &str) {
    crate::term::copy(text);
    let Some((program, args)) = program(|name| std::env::var(name).ok()) else {
        return;
    };
    let text = text.to_owned();
    let _ = std::thread::Builder::new()
        .name("rampant-tui-clipboard".into())
        .spawn(move || {
            let tried = [(program, args), ("xsel", vec!["--clipboard", "--input"])];
            let tries = match program {
                "xclip" => &tried[..],
                _ => &tried[..1],
            };
            for (program, args) in tries {
                if pipe(program, args, &text) {
                    return;
                }
            }
        });
}

/// Runs `program` with `text` as its input; whether it took it.
fn pipe(program: &str, args: &[&str], text: &str) -> bool {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().is_ok_and(|s| s.success())
}
