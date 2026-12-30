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

/// The largest image file copied.
const MAX_IMAGE: u64 = 64 * 1024 * 1024;

/// The image file at `path` as PNG, as the desktop app's
/// `image_clipboard.rs` reads it: its own bytes if it is one, else its
/// first frame encoded.
pub fn png_of(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).map_err(|e| format!("Can't read the image: {e}"))?;
    let mut bytes = Vec::new();
    (file.take(MAX_IMAGE + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Can't read the image: {e}"))?;
    if bytes.len() as u64 > MAX_IMAGE {
        return Err("The image is too large to copy".into());
    }
    let unreadable = || "Can't copy this kind of image".to_owned();
    match image::guess_format(&bytes).map_err(|_| unreadable())? {
        image::ImageFormat::Png => Ok(bytes),
        _ => {
            let image = image::load_from_memory(&bytes).map_err(|_| unreadable())?;
            let mut out = Vec::new();
            (image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png))
                .map_err(|_| unreadable())?;
            Ok(out)
        }
    }
}

/// How this machine's clipboard takes a PNG: `osascript` reading a file
/// on macOS, `wl-copy` or `xclip` reading their input elsewhere. `None`
/// over SSH or without a desktop, where only text goes, by OSC 52.
fn image_program(
    var: impl Fn(&str) -> Option<String>,
) -> Option<(&'static str, Vec<&'static str>)> {
    let (program, _) = program(var)?;
    Some(match program {
        "pbcopy" => ("osascript", Vec::new()),
        "wl-copy" => ("wl-copy", vec!["--type", "image/png"]),
        _ => (
            "xclip",
            vec!["-selection", "clipboard", "-t", "image/png", "-i"],
        ),
    })
}

/// Puts the image file at `path` on this machine's clipboard as PNG,
/// which pastes into other apps as an image. Blocks: run it off the loop.
pub fn copy_image(path: &std::path::Path) -> Result<(), String> {
    let Some((program, args)) = image_program(|name| std::env::var(name).ok()) else {
        return Err("Images copy only on this machine's own desktop".into());
    };
    let png = png_of(path)?;
    if program == "osascript" {
        let nanos = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
            .map_or(0, |d| d.as_nanos());
        let file =
            std::env::temp_dir().join(format!("rampant-copy-{}-{nanos}.png", std::process::id()));
        std::fs::write(&file, &png).map_err(|e| format!("Can't copy the image: {e}"))?;
        let at = file
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let script = format!("set the clipboard to (read (POSIX file \"{at}\") as «class PNGf»)");
        let ok = (Command::new("osascript").args(["-e", &script]))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let _ = std::fs::remove_file(&file);
        return if ok {
            Ok(())
        } else {
            Err("osascript couldn't copy the image".into())
        };
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| format!("Copying an image needs {program}"))?;
    let written = child.stdin.take().map(|mut stdin| stdin.write_all(&png));
    let status = child.wait().map_err(|e| format!("{program} failed: {e}"))?;
    match written {
        Some(Ok(())) if status.success() => Ok(()),
        _ => Err(format!("{program} couldn't copy the image")),
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;

    fn encoded(
        dir: &std::path::Path,
        name: &str,
        format: image::ImageFormat,
    ) -> std::path::PathBuf {
        let image = image::RgbImage::from_pixel(3, 2, image::Rgb([200, 30, 30]));
        let path = dir.join(name);
        image.save_with_format(&path, format).unwrap();
        path
    }

    #[test]
    fn images_copy_as_png_and_what_is_none_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let png = encoded(dir.path(), "a.png", image::ImageFormat::Png);
        assert_eq!(png_of(&png).unwrap(), std::fs::read(&png).unwrap());
        let jpeg = encoded(dir.path(), "a.jpg", image::ImageFormat::Jpeg);
        let out = png_of(&jpeg).unwrap();
        assert_eq!(image::guess_format(&out).unwrap(), image::ImageFormat::Png);
        let svg = dir.path().join("a.svg");
        std::fs::write(&svg, "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        assert!(png_of(&svg).is_err());
        assert!(png_of(&dir.path().join("none.png")).is_err());
    }

    #[test]
    fn images_go_to_the_desktop_s_clipboard_only() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                (vars.iter())
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(image_program(env(&[("SSH_TTY", "/dev/ttys1")])), None);
        if !cfg!(target_os = "macos") {
            assert_eq!(
                image_program(env(&[("WAYLAND_DISPLAY", "wayland-0")])).map(|p| p.0),
                Some("wl-copy")
            );
        }
    }
}
