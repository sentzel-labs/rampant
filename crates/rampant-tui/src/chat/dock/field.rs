//! A one-line text field on a card: denial feedback, an own answer, a
//! form's value, a secret (masked). ← → move, Home End (⌃A ⌃E) go to its
//! ends, Backspace and Delete erase, ⌃U clears it.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::keys::is;
use crate::views::Key;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    /// The byte the cursor is before.
    cursor: usize,
    /// Shown as dots, as a secret is.
    pub masked: bool,
}

impl Field {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            cursor: text.len(),
            masked: false,
        }
    }

    pub fn masked() -> Self {
        Self {
            masked: true,
            ..Self::default()
        }
    }

    /// Empties it, returning what it held.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    pub fn insert(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    /// Takes the editing keys; Enter, Esc and Tab are the card's.
    pub fn key(&mut self, key: &Key) -> bool {
        let p = key.pressed;
        if is(p, "left") || is(p, "ctrl-b") {
            self.cursor = self.prev();
        } else if is(p, "right") {
            self.cursor = self.next();
        } else if is(p, "home") || is(p, "ctrl-a") {
            self.cursor = 0;
        } else if is(p, "end") || is(p, "ctrl-e") {
            self.cursor = self.text.len();
        } else if is(p, "backspace") {
            let at = self.prev();
            self.text.replace_range(at..self.cursor, "");
            self.cursor = at;
        } else if is(p, "delete") {
            let to = self.next();
            self.text.replace_range(self.cursor..to, "");
        } else if is(p, "ctrl-u") {
            self.take();
        } else if let Some(text) = &p.typed {
            self.insert(text);
        } else {
            return false;
        }
        true
    }

    /// What it shows: its text, or a dot a character.
    pub fn shown(&self) -> String {
        match self.masked {
            true => "•".repeat(self.text.chars().count()),
            false => self.text.clone(),
        }
    }

    /// The cells before the cursor.
    fn cursor_col(&self) -> usize {
        match self.masked {
            true => self.text[..self.cursor].chars().count(),
            false => self.text[..self.cursor].width(),
        }
    }

    /// Draws it on row `area.y`, scrolled to keep the cursor in, and
    /// returns where the cursor goes.
    pub fn render(&self, area: Rect, style: Style, buf: &mut Buffer) -> (u16, u16) {
        let shown = self.shown();
        let col = self.cursor_col();
        let width = area.width.max(1) as usize;
        let skip = (col + 1).saturating_sub(width);
        let mut x = 0;
        let mut out = String::new();
        for c in shown.chars() {
            let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            if x >= skip && x + w <= skip + width {
                out.push(c);
            }
            x += w;
        }
        buf.set_style(area, style);
        buf.set_stringn(area.x, area.y, &out, width, style);
        (area.x + (col - skip) as u16, area.y)
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::chat::tests::Press;

    #[test]
    fn edits_and_masks() {
        let mut f = Field::default();
        f.insert("héllo");
        assert!(f.key(&Press::new(KeyCode::Backspace, KeyModifiers::NONE).key()));
        assert!(f.key(&Press::new(KeyCode::Home, KeyModifiers::NONE).key()));
        f.insert(">");
        assert_eq!(f.text, ">héll");
        let mut s = Field::masked();
        s.insert("abc");
        assert_eq!(s.shown(), "•••");
        assert_eq!(s.take(), "abc");
        assert!(s.text.is_empty());
    }
}
