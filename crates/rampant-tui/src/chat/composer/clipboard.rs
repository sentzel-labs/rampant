//! An image on the system's clipboard, for the composer's paste of one
//! ([`super::PASTE_IMAGE`]). A terminal pastes only text, so the TUI asks
//! the system for the picture itself, as the desktop app's paste takes it:
//! `osascript` on macOS, `wl-paste` under Wayland, `xclip` under X.

#[cfg(unix)]
use std::process::{Command, Stdio};

/// The largest image taken.
const MAX_BYTES: usize = 64 << 20;

/// What there is to say when the clipboard holds no image.
pub const NO_IMAGE: &str = "The clipboard holds no image";

/// The image on the clipboard, as the bytes of its file (PNG or TIFF on
/// macOS, PNG elsewhere). Blocks while the system answers.
pub fn image() -> Result<Vec<u8>, String> {
    let bytes = read()?;
    if bytes.is_empty() {
        return Err(NO_IMAGE.into());
    }
    if bytes.len() > MAX_BYTES {
        return Err("The image on the clipboard is too large".into());
    }
    Ok(bytes)
}

#[cfg(target_os = "macos")]
fn read() -> Result<Vec<u8>, String> {
    // PNG as screenshots and browsers copy it, else TIFF as other apps do.
    for class in ["PNGf", "TIFF"] {
        let script = format!("try\nthe clipboard as «class {class}»\nend try");
        let out = run("osascript", &["-e", &script])?;
        if let Some(bytes) = osascript_data(&String::from_utf8_lossy(&out)) {
            return Ok(bytes);
        }
    }
    Ok(Vec::new())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read() -> Result<Vec<u8>, String> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let (program, args): (&str, &[&str]) = match wayland {
        true => ("wl-paste", &["--no-newline", "--type", "image/png"]),
        false => (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        ),
    };
    // Either fails when the clipboard holds no PNG: that is no error.
    match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => Ok(out.stdout),
        Ok(_) => Ok(Vec::new()),
        Err(_) => Err(format!("Pasting an image needs {program}")),
    }
}

#[cfg(not(unix))]
fn read() -> Result<Vec<u8>, String> {
    Err("Pasting an image from the clipboard isn't in the TUI here: paste its file's path".into())
}

#[cfg(target_os = "macos")]
fn run(program: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("Can't read the clipboard: {e}"))?;
    Ok(out.stdout)
}

/// The bytes of AppleScript's `«data PNGf89504E47…»`, as `osascript`
/// prints a clipboard's picture; `None` for anything else.
pub fn osascript_data(out: &str) -> Option<Vec<u8>> {
    let hex = out.trim().strip_prefix("«data ")?.strip_suffix('»')?;
    let hex = hex.get(4..)?;
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osascript_s_picture_is_read_from_its_hex() {
        assert_eq!(
            osascript_data("«data PNGf89504E47»\n"),
            Some(vec![0x89, 0x50, 0x4E, 0x47])
        );
        assert_eq!(osascript_data(""), None);
        assert_eq!(osascript_data("some text"), None);
        assert_eq!(osascript_data("«data PNGf895»"), None);
    }
}
