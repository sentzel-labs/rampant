//! A small menu drawn over a page, for the page's own choices: History's
//! row menu, its filters and its confirmations, the usage page's ranges.
//! ↑ ↓ move, Enter picks, ← → step a choice that has values, Esc closes.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

use crate::keys::is;
use crate::style::Styles;
use crate::views::Key;

/// An entry of the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<A> {
    pub label: String,
    /// What it is set to, at the right, for a choice with values.
    pub value: Option<String>,
    /// Why it can't be picked, if it can't.
    pub disabled: Option<String>,
    pub act: A,
}

impl<A> Entry<A> {
    pub fn new(label: impl Into<String>, act: A) -> Self {
        Self {
            label: label.into(),
            value: None,
            disabled: None,
            act,
        }
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn disabled(mut self, why: Option<String>) -> Self {
        self.disabled = why;
        self
    }
}

/// What a key did in the menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Picked<A> {
    /// Enter on an entry, or ← → on one with a value (`by` -1 or 1).
    Act(A, i8),
    Close,
    /// The key moved the cursor, or did nothing the page should hear.
    Nothing,
}

#[derive(Clone, Debug)]
pub struct Popup<A> {
    pub title: String,
    pub entries: Vec<Entry<A>>,
    pub cursor: usize,
}

impl<A: Clone> Popup<A> {
    pub fn new(title: impl Into<String>, entries: Vec<Entry<A>>) -> Self {
        let mut popup = Self {
            title: title.into(),
            entries,
            cursor: 0,
        };
        popup.cursor = popup.next(0, 1).unwrap_or(0);
        popup
    }

    /// The labels, in order, for tests.
    pub fn labels(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.label.as_str()).collect()
    }

    /// Replaces the entries, the cursor kept where it was.
    pub fn set_entries(&mut self, entries: Vec<Entry<A>>) {
        self.entries = entries;
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
    }

    fn next(&self, at: usize, by: isize) -> Option<usize> {
        let n = self.entries.len() as isize;
        let mut i = at as isize;
        while (0..n).contains(&i) {
            if self.entries[i as usize].disabled.is_none() {
                return Some(i as usize);
            }
            i += by;
        }
        None
    }

    pub fn key(&mut self, key: &Key) -> Picked<A> {
        let p = key.pressed;
        if is(p, "escape") {
            return Picked::Close;
        }
        if is(p, "up") || is(p, "ctrl-p") || is(p, "k") {
            self.cursor = (self.cursor.checked_sub(1))
                .and_then(|at| self.next(at, -1))
                .unwrap_or(self.cursor);
            return Picked::Nothing;
        }
        if is(p, "down") || is(p, "ctrl-n") || is(p, "j") {
            self.cursor = self.next(self.cursor + 1, 1).unwrap_or(self.cursor);
            return Picked::Nothing;
        }
        let Some(entry) = (self.entries.get(self.cursor)).filter(|e| e.disabled.is_none()) else {
            return Picked::Nothing;
        };
        if is(p, "enter") || is(p, "space") {
            return Picked::Act(entry.act.clone(), 1);
        }
        if entry.value.is_some() && (is(p, "left") || is(p, "h")) {
            return Picked::Act(entry.act.clone(), -1);
        }
        if entry.value.is_some() && (is(p, "right") || is(p, "l")) {
            return Picked::Act(entry.act.clone(), 1);
        }
        Picked::Nothing
    }

    /// Draws it boxed, centred in `area`.
    pub fn render(&self, styles: &Styles, area: Rect, buf: &mut Buffer) {
        let label_w = (self.entries.iter())
            .map(|e| {
                let side = e.value.as_deref().or(e.disabled.as_deref());
                e.label.chars().count() + side.map_or(0, |s| s.chars().count() + 3)
            })
            .max()
            .unwrap_or(0)
            .max(self.title.chars().count() + 2);
        let width = (label_w as u16 + 6).min(area.width);
        let height = (self.entries.len() as u16 + 2).min(area.height);
        let at = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 3,
            width,
            height,
        );
        Clear.render(at, buf);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_style(styles.border())
            .title(Span::styled(format!(" {} ", self.title), styles.strong()));
        let inner = block.inner(at);
        block.render(at, buf);
        buf.set_style(inner, styles.panel());
        for (i, e) in self.entries.iter().enumerate().take(inner.height.into()) {
            let selected = i == self.cursor;
            let style = match (&e.disabled, selected) {
                (Some(_), _) => styles.faint(),
                (None, true) => styles.selected(true).patch(styles.strong()),
                (None, false) => styles.text(),
            };
            let y = inner.y + i as u16;
            let row = Rect::new(inner.x, y, inner.width, 1);
            if selected {
                buf.set_style(row, styles.selected(true));
            }
            let mark = if selected { "›" } else { " " };
            Paragraph::new(Line::from(vec![
                Span::styled(mark, styles.accent()),
                Span::styled(format!(" {}", e.label), style),
            ]))
            .render(row, buf);
            let side = match (&e.value, &e.disabled) {
                (Some(v), _) => Some((format!("‹ {v} ›"), styles.accent())),
                (None, Some(why)) => Some((why.clone(), styles.faint())),
                (None, None) => None,
            };
            if let Some((text, style)) = side {
                let w = (text.chars().count() as u16 + 1).min(inner.width);
                let x = inner.right() - w;
                buf.set_string(x, y, &text, style);
            }
        }
    }
}
