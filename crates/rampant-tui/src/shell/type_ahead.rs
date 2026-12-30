//! What is typed while a chat or terminal asked for isn't there yet, as the
//! desktop app's opening placeholders take it: a new agent tab or shell
//! tab takes a moment to be placed, and the keys and pastes that would
//! have gone to the main area meanwhile are kept, in order, and go to it
//! once it shows (the launch sheet over a new agent, a new shell's pane).
//! Until then they don't reach the TUI's own keys, so a `q` typed ahead
//! doesn't quit.

use std::time::{Duration, Instant};

use crossterm::event::KeyEvent;
use rampant_view::workspace::Selection;

use crate::app::{App, Focus};
use crate::status::Tone;
use crate::views::Out;

/// How long typed text waits for what was asked for.
const PATIENCE: Duration = Duration::from_secs(10);

/// Something typed ahead.
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    Key(KeyEvent),
    Paste(String),
}

/// A chat or terminal asked for, and what was typed for it.
#[derive(Debug)]
pub struct TypeAhead {
    /// The pane that had the keyboard when it was asked for.
    before: Option<Selection>,
    asked: Instant,
    pub typed: Vec<Typed>,
}

impl TypeAhead {
    /// What was typed, as text, for the main area to show meanwhile.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for typed in &self.typed {
            match typed {
                Typed::Key(key) => match key.code {
                    crossterm::event::KeyCode::Char(c) => text.push(c),
                    crossterm::event::KeyCode::Enter => text.push('⏎'),
                    _ => {}
                },
                Typed::Paste(paste) => text.push_str(paste),
            }
        }
        text
    }
}

impl App {
    /// A chat or terminal was asked for in the main area: what is typed
    /// until it shows is for it.
    pub(crate) fn type_ahead(&mut self) {
        self.shell.type_ahead = Some(TypeAhead {
            before: self.focused_pane(),
            asked: Instant::now(),
            typed: Vec::new(),
        });
    }

    /// What was asked for won't come: what was typed for it is said, not
    /// lost silently.
    pub(crate) fn drop_typed(&mut self, out: &mut Out) {
        let Some(ahead) = self.shell.type_ahead.take() else {
            return;
        };
        if !ahead.typed.is_empty() {
            out.message(
                Tone::Bad,
                format!("Nothing opened for what was typed: {}", ahead.text()),
            );
        }
    }

    /// Keeps `typed` for what was asked for, if something is on its way
    /// and the main area has the keyboard. Returns whether it kept it.
    /// Escape stops keeping what is typed.
    pub(crate) fn typed_ahead(&mut self, typed: Typed) -> bool {
        if self.focus != Focus::Main || self.overlay.is_some() {
            return false;
        }
        if matches!(&typed, Typed::Key(k) if k.code == crossterm::event::KeyCode::Esc) {
            self.shell.type_ahead = None;
            return false;
        }
        match &mut self.shell.type_ahead {
            Some(ahead) => {
                ahead.typed.push(typed);
                true
            }
            None => false,
        }
    }

    /// Hands what was typed ahead to what was asked for, once it shows, or
    /// lets it go once it took too long. Returns whether it handed some.
    pub(crate) fn deliver_typed(&mut self, now: Instant, out: &mut Out) -> bool {
        let Some(ahead) = &self.shell.type_ahead else {
            return false;
        };
        let focused = self.focused_pane();
        let arrived = self.overlay.is_some() || (focused.is_some() && focused != ahead.before);
        if !arrived {
            if now.duration_since(ahead.asked) > PATIENCE {
                self.drop_typed(out);
            }
            return false;
        }
        let ahead = self.shell.type_ahead.take().expect("checked");
        if ahead.typed.is_empty() {
            return false;
        }
        self.focus = Focus::Main;
        for typed in ahead.typed {
            match typed {
                Typed::Key(key) => self.key_event(&key, now, out),
                Typed::Paste(text) => self.paste_event(&text, now, out),
            }
        }
        true
    }
}
