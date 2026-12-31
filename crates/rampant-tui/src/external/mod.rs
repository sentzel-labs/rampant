//! What a terminal can't show, handed to the programs that can, as the
//! desktop app's panes showed it in the window:
//!
//! - [`browser`]: local pages, an agent's or the user's, open in the
//!   system browser (`open` on macOS, `xdg-open` elsewhere). An agent's
//!   `rampant browser` calls on the page are rampantd's own, on a headless
//!   engine; the TUI only shows where the page is.
//! - [`device`]: a worktree's simulator, started, stopped or chosen here
//!   and shown in Simulator.app (macOS).
//! - [`links`]: `rampant://` links, pasted or handed over by
//!   `rampant open <link>` through the channel's app socket, go where
//!   they point. No URL scheme is registered with the system.
//! - [`picture`]: pictures drawn with the terminal's graphics where it
//!   has them (kitty, iTerm2, sixel), else in half blocks, with the
//!   picture viewer that opens one whole or in the system's viewer.
//! - [`clipboard`]: copying, by OSC 52 and the system's clipboard
//!   programs.
//!
//! Dragging files onto the composer is the composer's paste
//! ([`crate::chat::composer::intake`]): a terminal pastes their paths.

pub mod browser;
pub mod clipboard;
pub mod device;
pub mod editor;
pub mod links;
pub mod picture;

#[cfg(test)]
mod tests;

use rampant_keymap::{Cmd, Pressed};

use crate::app::App;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// What the app keeps for the programs it hands things to.
#[derive(Debug, Default)]
pub struct State {
    /// The page each agent last asked to show.
    pub pages: browser::Pages,
    /// Links handed over from outside, until the sidebar is known.
    pub waiting: Vec<String>,
}

/// Runs `cmd` if it is about pages or devices. Returns whether it did.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    match cmd {
        Cmd::ToggleBrowser | Cmd::MaximiseBrowser => browser::show_selected(app, out),
        Cmd::ClearBrowserData => out.message(
            Tone::Plain,
            "Pages open in your browser: clear their site data there",
        ),
        Cmd::AnnotatePage | Cmd::ToggleBrowserNotes => out.message(
            Tone::Plain,
            "There are no page notes: pages open in your browser",
        ),
        Cmd::ToggleDevice | Cmd::ChooseDevice | Cmd::CloseDevice => device::command(app, cmd, out),
        Cmd::LookBackDevice | Cmd::InspectDevice => out.message(
            Tone::Plain,
            "There is no device look-back or inspector: the device shows in Simulator.app",
        ),
        _ => return false,
    }
    true
}

/// The sidebar's key for these: `o` asks for a link to open.
pub fn sidebar_key(pressed: &Pressed, out: &mut Out) -> bool {
    if !is(pressed, "o") {
        return false;
    }
    out.ui(Ui::Overlay(Box::new(links::Prompt::default())));
    true
}
