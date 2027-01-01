//! Whether the terminal's background is light, which terminal panes tell
//! a program that asks for their colours: asked of the terminal with OSC 11, which most terminals answer with
//! their background colour (`ESC ] 11 ; rgb:RRRR/GGGG/BBBB BEL`). A
//! Primary Device Attributes query follows it, which every terminal
//! answers, so one that doesn't know OSC 11 doesn't keep the TUI waiting.
//!
//! It is asked once, as the TUI starts, before the input thread reads the
//! terminal: an answer later would reach the TUI as keys.

use std::time::Duration;

/// How long the terminal may take to answer.
const WAIT: Duration = Duration::from_millis(300);

/// Whether the terminal says its background is light; `None` when it
/// doesn't say. The terminal must be in raw mode.
pub fn query() -> Option<bool> {
    let answer = ask()?;
    parse(&answer).map(|rgb| light(&rgb))
}

/// The terminal's answer to the queries, as far as it came in [`WAIT`].
fn ask() -> Option<Vec<u8>> {
    use std::io::Write as _;
    use std::os::fd::AsRawFd as _;
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    tty.write_all(b"\x1b]11;?\x07\x1b[c").ok()?;
    tty.flush().ok()?;
    let fd = tty.as_raw_fd();
    let deadline = std::time::Instant::now() + WAIT;
    let mut answer = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, for the duration of the call.
        let ready = unsafe { libc::poll(&mut poll, 1, left.as_millis() as libc::c_int) };
        if ready <= 0 {
            break;
        }
        let mut chunk = [0u8; 256];
        // SAFETY: reads at most the chunk's length into it.
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n <= 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..n as usize]);
        if attributes_answered(&answer) {
            break;
        }
    }
    Some(answer)
}

/// Whether `answer` holds the device attributes' answer, `ESC [ ? … c`,
/// which comes after the colour's.
fn attributes_answered(answer: &[u8]) -> bool {
    let Some(at) = answer.windows(3).position(|w| w == b"\x1b[?") else {
        return false;
    };
    answer[at + 3..].contains(&b'c')
}

/// Whether `COLORFGBG` (`fg;bg`, as rxvt, Konsole and iTerm2 set it)
/// names a light background: white or light grey. Dark when it says
/// nothing.
pub fn light_background(var: impl Fn(&str) -> Option<String>) -> bool {
    let Some(value) = var("COLORFGBG") else {
        return false;
    };
    let bg = value.rsplit(';').next().unwrap_or_default();
    matches!(bg, "7" | "15")
}

/// The colour in an OSC 11 answer, each channel from 0 to 1.
pub fn parse(answer: &[u8]) -> Option<[f32; 3]> {
    let text = String::from_utf8_lossy(answer);
    let start = text.find("]11;")? + 4;
    let rest = &text[start..];
    let end = rest.find(['\x07', '\x1b']).unwrap_or(rest.len());
    let spec = rest[..end].trim();
    let spec = spec
        .strip_prefix("rgba:")
        .or_else(|| spec.strip_prefix("rgb:"))?;
    let mut channels = spec.split('/').map(|hex| {
        let digits = hex.len().clamp(1, 4) as u32;
        let value = u32::from_str_radix(hex, 16).ok()?;
        let max = 16u32.pow(digits) - 1;
        Some(value as f32 / max as f32)
    });
    Some([channels.next()??, channels.next()??, channels.next()??])
}

/// Whether `rgb` is a light colour: its relative luminance over half.
pub fn light(rgb: &[f32; 3]) -> bool {
    let [r, g, b] = *rgb;
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_colour_however_it_is_spelt() {
        let white = parse(b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1b[?62;22c").unwrap();
        assert_eq!(white, [1., 1., 1.]);
        assert!(light(&white));
        let dark = parse(b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\").unwrap();
        assert!(!light(&dark));
        let short = parse(b"\x1b]11;rgb:f/f/e\x07").unwrap();
        assert!(light(&short));
        assert!(parse(b"\x1b]11;rgba:0000/0000/0000/ffff\x07").is_some());
    }

    #[test]
    fn colorfgbg_names_a_light_background() {
        let env = |value: &'static str| move |_: &str| Some(value.to_owned());
        assert!(light_background(env("0;15")));
        assert!(!light_background(env("15;0")));
        assert!(!light_background(|_: &str| None));
    }

    #[test]
    fn a_terminal_that_says_nothing_of_its_colour_says_nothing() {
        assert_eq!(parse(b"\x1b[?62;22c"), None);
        assert_eq!(parse(b"\x1b]11;?\x07"), None);
        assert!(attributes_answered(b"\x1b[?62;22c"));
        assert!(!attributes_answered(b"\x1b]11;rgb:0/0/0\x07"));
    }
}
