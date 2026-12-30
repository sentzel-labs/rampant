//! The terminal while the TUI runs: raw mode, the alternate screen,
//! bracketed paste, focus reports, the mouse and, where the terminal takes them,
//! unambiguous key codes (so ⌃I isn't Tab). All of it is undone when the
//! [`Guard`] drops, and by a panic hook before a panic's message prints.

use std::io::{self, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use crossterm::{cursor, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

/// Whether the terminal is set up, so it is restored once only.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether the keyboard flags were pushed, to pop them.
static ENHANCED: AtomicBool = AtomicBool::new(false);

pub type Tty = Terminal<CrosstermBackend<Stdout>>;

/// The terminal, set up; dropping it restores the terminal.
pub struct Guard {
    pub terminal: Tty,
}

impl Guard {
    pub fn enter() -> io::Result<Self> {
        install_panic_hook();
        set_up()?;
        match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(e) => {
                restore();
                Err(e)
            }
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        restore();
    }
}

/// Sets the terminal up for the TUI; undone by [`restore`].
fn set_up() -> io::Result<()> {
    enable_raw_mode()?;
    ACTIVE.store(true, Ordering::SeqCst);
    let mut stdout = io::stdout();
    let entered = execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange,
        EnableMouseCapture
    );
    if let Err(e) = entered {
        restore();
        return Err(e);
    }
    if crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false)
        && execute!(
            stdout,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
        .is_ok()
    {
        ENHANCED.store(true, Ordering::SeqCst);
    }
    Ok(())
}

/// Whether the input thread is to leave the terminal's input alone, as
/// while another program has the terminal ([`suspend`]).
static INPUT_PAUSED: AtomicBool = AtomicBool::new(false);

/// Whether the TUI's input thread is to leave the terminal's input to
/// another program for now.
pub fn input_paused() -> bool {
    INPUT_PAUSED.load(Ordering::SeqCst)
}

/// Gives the terminal to `f`, as it was before the TUI set it up, and sets
/// it up again after: for an editor or a pager to run on it. The input
/// thread stops reading meanwhile, so it doesn't take the program's keys.
pub fn suspend<R>(f: impl FnOnce() -> R) -> io::Result<R> {
    INPUT_PAUSED.store(true, Ordering::SeqCst);
    // The input thread is between two polls by then.
    std::thread::sleep(std::time::Duration::from_millis(60));
    restore();
    let r = f();
    let back = set_up();
    INPUT_PAUSED.store(false, Ordering::SeqCst);
    back.map(|()| r)
}

/// Puts the terminal back as it was, if the TUI set it up.
pub fn restore() {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut stdout = io::stdout();
    if ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        stdout,
        DisableMouseCapture,
        DisableFocusChange,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        cursor::Show
    );
    let _ = disable_raw_mode();
    let _ = stdout.flush();
}

/// Puts `text` on the clipboard of the terminal the TUI runs in, with
/// OSC 52; a terminal that doesn't take it ignores it.
pub fn copy(text: &str) {
    let mut stdout = io::stdout();
    let _ = write!(stdout, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = stdout.flush();
}

/// Writes `seq`, an escape sequence for the terminal itself, as a
/// notification's.
pub fn write(seq: &str) {
    let mut stdout = io::stdout();
    let _ = stdout.write_all(seq.as_bytes());
    let _ = stdout.flush();
}

/// Opens `url` in the system's browser, in the background; one that
/// doesn't open says nothing, as there is nowhere to say it.
pub fn open_url(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Rings the terminal's bell.
pub fn bell() {
    let mut stdout = io::stdout();
    let _ = stdout.write_all(b"\x07");
    let _ = stdout.flush();
}

/// `bytes` in standard base64, padded, as OSC 52 takes them.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Restores the terminal before the previous hook prints the panic, so
/// it is readable.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_pads_as_osc_52_wants() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(b"hello world"), "aGVsbG8gd29ybGQ=");
    }
}
