//! A line of text typed into: the query of a picker, a path. Emacs keys
//! as a shell's line editor has them, the arrows, Home and End.

use rampant_keymap::Pressed;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::keys::is;
use crate::style::Styles;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    text: String,
    /// Where the cursor is, in bytes, on a character boundary.
    cursor: usize,
}

/// What a key did to the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// The text changed.
    Changed,
    /// Only the cursor moved.
    Moved,
    /// The line doesn't take the key.
    Ignored,
}

impl Input {
    /// A line holding `text`, the cursor at its end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            cursor: text.len(),
            text,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Replaces the text, the cursor at its end.
    pub fn set(&mut self, text: impl Into<String>) {
        *self = Self::new(text);
    }

    /// Where the cursor is, in bytes.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Types `text` at the cursor, its line breaks as spaces.
    pub fn insert(&mut self, text: &str) {
        let text: String = (text.chars())
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    fn prev(&self, at: usize) -> usize {
        self.text[..at].char_indices().last().map_or(0, |(i, _)| i)
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }

    /// The start of the word before `at`, as ⌃W and ⌥⌫ take it: spaces
    /// and `/` end a word, so a path loses one folder at a time.
    fn word_start(&self, at: usize) -> usize {
        let stop = |c: char| c.is_whitespace() || c == '/';
        let before = &self.text[..at];
        let trimmed = before.trim_end_matches(stop);
        trimmed.rfind(stop).map_or(0, |i| i + 1)
    }

    fn word_end(&self, at: usize) -> usize {
        let rest = &self.text[at..];
        let skip = rest.len()
            - rest
                .trim_start_matches(|c: char| !c.is_alphanumeric())
                .len();
        let word = rest[skip..]
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(rest.len() - skip);
        at + skip + word
    }

    /// Applies `pressed`, if it edits the line.
    pub fn key(&mut self, pressed: &Pressed) -> Edit {
        let k = &pressed.key;
        if let Some(typed) = &pressed.typed
            && !k.ctrl
            && !k.alt
            && !k.cmd
        {
            self.insert(typed);
            return Edit::Changed;
        }
        let at = self.cursor;
        let (from, to) = if is(pressed, "backspace") || is(pressed, "ctrl-h") {
            (self.prev(at), at)
        } else if is(pressed, "delete") || is(pressed, "ctrl-d") {
            (at, self.next(at))
        } else if is(pressed, "ctrl-w") || is(pressed, "alt-backspace") {
            (self.word_start(at), at)
        } else if is(pressed, "alt-d") {
            (at, self.word_end(at))
        } else if is(pressed, "ctrl-u") {
            (0, at)
        } else if is(pressed, "ctrl-k") {
            (at, self.text.len())
        } else {
            let to = if is(pressed, "left") || is(pressed, "ctrl-b") {
                self.prev(at)
            } else if is(pressed, "right") || is(pressed, "ctrl-f") {
                self.next(at)
            } else if is(pressed, "home") || is(pressed, "ctrl-a") {
                0
            } else if is(pressed, "end") || is(pressed, "ctrl-e") {
                self.text.len()
            } else if is(pressed, "alt-left") || is(pressed, "alt-b") {
                self.word_start(at)
            } else if is(pressed, "alt-right") || is(pressed, "alt-f") {
                self.word_end(at)
            } else {
                return Edit::Ignored;
            };
            self.cursor = to;
            return Edit::Moved;
        };
        if from == to {
            return Edit::Moved;
        }
        self.text.replace_range(from..to, "");
        self.cursor = from;
        Edit::Changed
    }

    /// Draws `prompt` and the text on the first row of `area`, with
    /// `placeholder` faint while nothing is typed.
    pub fn render(
        &self,
        prompt: &str,
        placeholder: &str,
        styles: &Styles,
        area: Rect,
        buf: &mut Buffer,
    ) {
        let mut spans = vec![Span::styled(prompt.to_owned(), styles.accent())];
        let (shown, _) = self.window(prompt, area.width);
        if self.text.is_empty() {
            spans.push(Span::styled(placeholder.to_owned(), styles.faint()));
        } else {
            spans.push(Span::styled(shown.to_owned(), styles.text()));
        }
        Paragraph::new(Line::from(spans)).render(area, buf);
    }

    /// The text shown in `width` columns after `prompt`, scrolled so the
    /// cursor shows, and the cursor's column in it.
    fn window(&self, prompt: &str, width: u16) -> (&str, u16) {
        let room = usize::from(width).saturating_sub(Span::raw(prompt).width() + 1);
        let before = &self.text[..self.cursor];
        let mut start = 0;
        while Span::raw(&before[start..]).width() > room && start < before.len() {
            start = self.next(start);
        }
        let column = Span::raw(&before[start..]).width();
        (&self.text[start..], column as u16)
    }

    /// Where the terminal's cursor goes, for the line drawn in `area`.
    pub fn cursor_at(&self, prompt: &str, area: Rect) -> (u16, u16) {
        let (_, column) = self.window(prompt, area.width);
        let x = area.x + Span::raw(prompt).width() as u16 + column;
        (x.min(area.right().saturating_sub(1)), area.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(key: &str) -> Pressed {
        let mut pressed = Pressed::parse(key).unwrap();
        let k = &pressed.key;
        if !k.ctrl && !k.cmd && !k.alt && k.key.chars().count() == 1 {
            pressed.typed = Some(k.key.clone());
        }
        pressed
    }

    fn typed(text: &str) -> Input {
        let mut input = Input::default();
        for c in text.chars() {
            let pressed = Pressed {
                typed: Some(c.to_string()),
                ..p("a")
            };
            input.key(&pressed);
        }
        input
    }

    #[test]
    fn typing_inserts_at_the_cursor() {
        let mut input = typed("hllo");
        assert_eq!(input.key(&p("home")), Edit::Moved);
        input.key(&p("right"));
        assert_eq!(input.key(&p("e")), Edit::Changed);
        assert_eq!(input.text(), "hello");
        assert_eq!(input.cursor(), 2);
    }

    #[test]
    fn backspace_delete_and_line_keys() {
        let mut input = typed("héllo");
        input.key(&p("backspace"));
        assert_eq!(input.text(), "héll");
        input.key(&p("left"));
        input.key(&p("left"));
        input.key(&p("left"));
        input.key(&p("delete"));
        assert_eq!(input.text(), "hll");
        input.key(&p("ctrl-k"));
        assert_eq!(input.text(), "h");
        input.key(&p("ctrl-u"));
        assert_eq!(input.text(), "");
        assert_eq!(input.key(&p("backspace")), Edit::Moved);
    }

    #[test]
    fn ctrl_w_takes_a_word_or_a_folder() {
        let mut input = Input::new("~/code/rampant/");
        input.key(&p("ctrl-w"));
        assert_eq!(input.text(), "~/code/");
        let mut input = Input::new("open the file");
        input.key(&p("alt-backspace"));
        assert_eq!(input.text(), "open the ");
    }

    #[test]
    fn pasted_lines_become_one() {
        let mut input = Input::default();
        input.insert("a\nb\r\n");
        assert_eq!(input.text(), "a b  ");
    }

    #[test]
    fn the_cursor_shows_in_a_narrow_field() {
        let input = Input::new("abcdefghijklmnopqrstuvwxyz");
        let area = Rect::new(0, 0, 12, 1);
        let (x, _) = input.cursor_at("> ", area);
        assert!(x < 12, "{x}");
    }
}
