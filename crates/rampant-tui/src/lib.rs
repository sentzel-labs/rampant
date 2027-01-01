//! Rampant's terminal UI, the `rampant-tui` binary that `rampant tui`
//! runs: rampantd's UI client, holding the channel's UI lock, drawn with
//! ratatui on crossterm.
//!
//! The parts, each its own module so features can grow apart:
//!
//! - [`app`]: the state and [`App::update`](app::App::update), events in
//!   and effects out, with no I/O; [`commands`] runs the keymap's
//!   commands the app handles itself.
//! - [`event`]: input and rampantd's events, merged onto one channel.
//! - [`keys`]: crossterm keys as the keymap's, the prefix and the TUI's
//!   own keys.
//! - [`sync`]: the topics held and their views.
//! - [`sidebar`], [`status`] (the footer), [`card`] (the keys after the
//!   prefix), [`views`] (the main pane and overlays): what is drawn, and
//!   [`ui`], which lays them out.
//! - [`changes`]: the changes panel of a worktree, its diff and review
//!   comments.
//! - [`terminal`]: the terminal pane, a shell's PTY shim attached
//!   directly.
//! - [`palette`]: the command palette and the list of every key;
//!   [`pickers`]: the window chooser, the project pickers, the file
//!   pickers and the search of past sessions, all made of
//!   [`pickers::list::FuzzyList`].
//! - [`theme`]: the configured colours as the terminal's; [`themes`]: the
//!   theme picker and the terminal's background.
//! - [`settings`]: the settings page; [`diagnostics`]: the checks of the
//!   installation, support info and the files a bug report needs;
//!   [`updates`]: Rampant updating itself, and starting again as the new
//!   build.
//! - [`remote`]: the registered servers: a client of each one's
//!   rampantd, their part of the sidebar, setting one up, launches,
//!   forwarded ports and what happened while away.
//! - [`runtime`]: the client, the terminal and the loop; [`term`] sets the
//!   terminal up and restores it.
//! - [`notify`]: banners through the terminal (OSC 9 and 777) and its
//!   bell; [`attention`]: the peek, pull request, processes and GitHub
//!   cards the sidebar's keys open.
//! - [`external`]: what the terminal can't show, handed to other
//!   programs: pages to the browser, devices to Simulator.app, `rampant://`
//!   links, pictures in the terminal's graphics, and the clipboard.
//! - [`history`]: History, the past sessions of every harness, an
//!   archived session's transcript and the archived sessions to restore;
//!   [`usage`]: what used up the plans.
//! - [`control`]: the dev control socket (`--control`), by which agents
//!   and tests drive the TUI, headless or not.

pub mod app;
pub mod attention;
pub mod card;
pub mod changes;
pub mod chat;
pub mod commands;
pub mod control;
pub mod diagnostics;
pub mod event;
pub mod external;
pub mod history;
pub mod kept;
pub mod keys;
pub mod launch;
pub mod metrics;
pub mod notify;
pub mod palette;
pub mod pickers;
pub mod remote;
pub mod review;
pub mod runtime;
pub mod settings;
pub mod shell;
pub mod sidebar;
pub mod status;
pub mod sync;
pub mod tasks;
pub mod term;
pub mod terminal;
pub mod theme;
pub mod themes;
pub mod ui;
pub mod updates;
pub mod usage;
pub mod views;
pub mod worktree;

#[cfg(test)]
mod testing;

pub use app::{App, Exit, Setup};
pub use runtime::{Driver, run, run_opening};

/// Draws `app` on a `width` by `height` screen and returns its text, a
/// line per row, for tests to read.
pub fn screen(app: &App, width: u16, height: u16) -> String {
    let area = ratatui::layout::Rect::new(0, 0, width, height);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    ui::draw(app, area, &mut buf);
    let mut text = String::new();
    for y in 0..height {
        for x in 0..width {
            text.push_str(buf[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}
