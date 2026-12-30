//! What opens over a row to change it: a menu of its values, or a field
//! to type one in.

use rampant_keymap::Pressed;
use rampant_model::config::SoundPlatform;

use crate::keys::is;
use crate::pickers::input::{Edit as Typed, Input};

/// A menu or a field over the row of `key`.
#[derive(Debug)]
pub enum Edit {
    Menu {
        key: &'static str,
        /// Each value and its label.
        options: Vec<(String, String)>,
        at: usize,
    },
    Text {
        key: &'static str,
        input: Input,
    },
}

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    /// It stays open.
    Open,
    Cancel,
    /// Writes the value as `key`, or takes `key` out of the file.
    Set(&'static str, Option<String>),
}

impl Edit {
    /// The menu of `options`, `value` highlighted; one in force that isn't
    /// among them is listed as it is written.
    pub fn menu(key: &'static str, mut options: Vec<(String, String)>, value: &str) -> Self {
        if !value.is_empty() && !options.iter().any(|(v, _)| v == value) {
            options.push((value.to_owned(), value.to_owned()));
        }
        let at = options.iter().position(|(v, _)| v == value).unwrap_or(0);
        Self::Menu { key, options, at }
    }

    pub fn text(key: &'static str, input: Input) -> Self {
        Self::Text { key, input }
    }

    pub fn key(&mut self, p: &Pressed) -> Done {
        if is(p, "escape") {
            return Done::Cancel;
        }
        match self {
            Self::Menu { key, options, at } => {
                if is(p, "up") || is(p, "k") {
                    *at = at.saturating_sub(1);
                } else if is(p, "down") || is(p, "j") {
                    *at = (*at + 1).min(options.len().saturating_sub(1));
                } else if is(p, "enter") || is(p, "space") {
                    return match options.get(*at) {
                        Some((value, _)) => Done::Set(key, Some(value.clone())),
                        None => Done::Cancel,
                    };
                }
                Done::Open
            }
            Self::Text { key, input } => {
                if is(p, "enter") {
                    let text = input.text().trim();
                    // Nothing typed leaves it to its default.
                    let value = (!text.is_empty()).then(|| text.to_owned());
                    return Done::Set(key, value);
                }
                let _: Typed = input.key(p);
                Done::Open
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Self::Text { input, .. } = self {
            input.insert(text.lines().next().unwrap_or_default());
        }
    }
}

/// The notification sounds offered: none, then this platform's own.
pub fn sounds() -> Vec<(String, String)> {
    let mut out = vec![("none".to_owned(), "No sound".to_owned())];
    out.extend(
        (SoundPlatform::CURRENT.built_in().iter())
            .map(|(name, label)| ((*name).to_owned(), (*label).to_owned())),
    );
    out
}
