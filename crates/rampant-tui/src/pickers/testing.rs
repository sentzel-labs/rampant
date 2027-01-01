//! Driving the app by keys, for the palette's and the pickers' tests.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::event::Event;

pub fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    app.update(Event::Key(KeyEvent::new(code, modifiers)), Instant::now());
}

/// Types `text` a key at a time.
pub fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

/// Runs the command the config file calls `name` from the palette, and
/// returns the effects choosing it brought.
pub fn run(app: &mut App, name: &str) -> Vec<crate::app::Effect> {
    press(app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    press(app, KeyCode::Char(':'), KeyModifiers::SHIFT);
    type_text(app, name);
    let text = crate::screen(app, 120, 30);
    assert!(text.contains(&format!(" {name} · Tab")), "{text}");
    let event = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.update(event, Instant::now())
}

/// What a view's [`Ctx`](crate::views::Ctx) lends it, for a view tested
/// by itself.
pub struct Parts {
    pub sync: crate::sync::Sync,
    pub sidebar: crate::sidebar::SidebarModel,
    pub styles: crate::style::Styles,
    pub keymap: rampant_keymap::Keymap,
    pub env: crate::views::Env,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            sync: Default::default(),
            sidebar: Default::default(),
            styles: crate::pickers::list::tests::styles(),
            keymap: Default::default(),
            env: Default::default(),
        }
    }
}

impl Parts {
    pub fn ctx(&self) -> crate::views::Ctx<'_> {
        crate::views::Ctx {
            sync: &self.sync,
            sidebar: &self.sidebar,
            styles: &self.styles,
            keymap: &self.keymap,
            env: &self.env,
            hosts: crate::remote::Hosts::none(),
            focused: true,
            now: Instant::now(),
        }
    }
}
