//! The composer's text field: several lines of text on
//! [`rampant_text`]'s buffer, soft-wrapped at word boundaries, with its
//! undo history, a kill ring of one, and chips: ranges the caret and
//! deletion take as one unit, as the desktop app's editor has them.
//!
//! Keys are a shell's line editor's and the desktop editor's: the arrows
//! (with Shift to select, ⌥ or Ctrl by words), Home and End, ⌃A ⌃E ⌃B ⌃P
//! ⌃N, ⌥B ⌥F, ⌫ and Delete (⌃H ⌃D), ⌥⌫ and ⌃W (the selection, when there
//! is one), ⌥D, ⌃U and ⌃K, which kill, and ⌃Y, which yanks what they
//! killed; ⌥W copies the selection. ⌃Z or ⌃_ undoes and ⌃⇧Z or ⌥/
//! redoes. Line breaks, sending and the completion menu are the
//! composer's.

use std::cell::Cell;
use std::ops::Range;
use std::time::Instant;

use rampant_keymap::Pressed;
use rampant_text::buffer::{Affinity, Buffer, Selection};
use rampant_text::chips;
use rampant_text::movement::{RowGeometry, next_grapheme, next_word, prev_grapheme, prev_word};
use ratatui::buffer::Buffer as Screen;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::keys::is;

/// What a key did to the text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// The text changed; `typed` when by typing, which opens a mention's
    /// menu, rather than by deleting or yanking.
    Changed { typed: bool },
    /// Only the caret or the selection moved.
    Moved,
    /// The field doesn't take the key.
    Ignored,
}

/// The text's rows as laid out in a width: each a range of the text
/// without its line break, a soft-wrapped row ending where the next
/// starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rows {
    rows: Vec<Range<usize>>,
    text: String,
}

impl Rows {
    /// `text` wrapped into `width` columns, between words where it can.
    pub fn new(text: &str, width: u16) -> Self {
        let width = usize::from(width.max(1));
        let mut rows = Vec::new();
        let mut line_start = 0;
        for line in text.split('\n') {
            let end = line_start + line.len();
            let mut start = line_start;
            let mut used = 0;
            // The offset after the last space in the row, where it can break.
            let mut space = None;
            for (i, g) in line.grapheme_indices(true) {
                let at = line_start + i;
                let w = g.width();
                if used + w > width && at > start {
                    let cut = space.filter(|s| *s > start).unwrap_or(at);
                    rows.push(start..cut);
                    used = text[cut..at].width();
                    start = cut;
                    space = None;
                }
                used += w;
                if g.chars().all(char::is_whitespace) {
                    space = Some(at + g.len());
                }
            }
            rows.push(start..end);
            line_start = end + 1;
        }
        Self {
            rows,
            text: text.to_owned(),
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Never: an empty text has one empty row.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, row: usize) -> Range<usize> {
        self.rows[row].clone()
    }
}

impl RowGeometry for Rows {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn row_range(&self, row: usize) -> Range<usize> {
        self.rows[row].clone()
    }

    fn position(&self, offset: usize, affinity: Affinity) -> (usize, f32) {
        let row = self.row_for(offset, affinity);
        let start = self.rows[row].start;
        let x = self.text[start..offset.max(start)].width();
        (row, x as f32)
    }

    fn offset_at(&self, row: usize, x: f32) -> usize {
        let range = self.rows[row].clone();
        let mut used = 0.;
        for (i, g) in self.text[range.clone()].grapheme_indices(true) {
            let w = g.width() as f32;
            if used + w / 2. > x {
                return range.start + i;
            }
            used += w;
        }
        range.end
    }
}

/// A run of the text drawn in a style of its own: a chip, a pill.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    pub range: Range<usize>,
    pub style: Style,
}

pub struct Editor {
    buf: Buffer,
    /// The chips' ranges, in order: the composer sets them as the text
    /// changes.
    chips: Vec<Range<usize>>,
    /// What ⌃K, ⌃U, ⌃W and the word kills took last, for ⌃Y.
    killed: String,
    /// What ⌥W copied, for the host to put on the clipboard.
    copied: Option<String>,
    /// The width the text was last laid out in, for vertical movement.
    width: Cell<u16>,
    /// The first row shown.
    scroll: Cell<usize>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            buf: Buffer::with_clock("", Instant::now),
            chips: Vec::new(),
            killed: String::new(),
            copied: None,
            width: Cell::new(80),
            scroll: Cell::new(0),
        }
    }
}

impl Editor {
    pub fn text(&self) -> &str {
        self.buf.text()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn selection(&self) -> Range<usize> {
        self.buf.selection().range()
    }

    pub fn caret(&self) -> usize {
        self.buf.selection().head
    }

    /// Shows `text` as loaded, not typed: no undo step, the caret at its
    /// end.
    pub fn load(&mut self, text: &str) {
        self.buf.set_text(text);
        let end = self.buf.len();
        self.buf.set_selection(Selection::caret(end));
        self.scroll.set(0);
    }

    /// Puts `text` in place of everything, as one undo step, the caret at
    /// `caret`.
    pub fn replace_all(&mut self, text: &str, caret: usize) {
        self.buf.replace_all(text);
        self.place(caret);
    }

    /// Puts `text` in place of `range` as one undo step, the caret at
    /// `caret`.
    pub fn replace(&mut self, range: Range<usize>, text: &str, caret: usize) {
        self.buf.replace_range(range, text);
        self.place(caret);
    }

    /// Types `text` over the selection.
    pub fn insert(&mut self, text: &str) {
        self.buf.insert(text);
    }

    /// Puts the caret at `at`.
    pub fn place(&mut self, at: usize) {
        let at = self.buf.clamp(at);
        self.buf.set_selection(Selection::caret(at));
    }

    pub fn set_chips(&mut self, chips: Vec<Range<usize>>) {
        self.chips = chips;
    }

    pub fn chips(&self) -> &[Range<usize>] {
        &self.chips
    }

    /// What ⌥W copied since the last call.
    pub fn take_copied(&mut self) -> Option<String> {
        self.copied.take()
    }

    pub fn rows(&self) -> Rows {
        Rows::new(self.text(), self.width.get())
    }

    /// The text's rows in `width` columns of text.
    pub fn rows_in(&self, width: u16) -> usize {
        Rows::new(self.text(), width).len()
    }

    /// Whether the caret, with nothing selected, is on the first row (or
    /// the last, with `last`): where ↑ (↓) leaves the text.
    pub fn on_edge_row(&self, last: bool) -> bool {
        let sel = self.buf.selection();
        if !sel.is_empty() {
            return false;
        }
        let rows = self.rows();
        let (row, _) = rows.position(sel.head, sel.affinity);
        if last {
            row + 1 == rows.len()
        } else {
            row == 0
        }
    }

    pub fn undo(&mut self) -> bool {
        self.buf.undo()
    }

    pub fn redo(&mut self) -> bool {
        self.buf.redo()
    }

    /// Moves the caret, keeping it out of chips: one that lands in a chip
    /// from `from` goes on past it.
    fn snapped(&mut self, from: usize) {
        let sel = chips::snap(&self.chips, self.buf.selection(), from);
        self.buf.set_selection(sel);
    }

    /// Deletes `range`, grown to the chips it reaches into; with `kill`,
    /// keeps it for ⌃Y.
    fn delete(&mut self, range: Range<usize>, kill: bool) -> Edit {
        let range = chips::widen(&self.chips, range);
        if range.is_empty() {
            return Edit::Moved;
        }
        if kill {
            self.killed = self.text()[range.clone()].to_owned();
        }
        let at = range.start;
        self.buf.replace_range(range, "");
        self.place(at);
        Edit::Changed { typed: false }
    }

    /// The selection if there is one, else `range`.
    fn or_selection(&self, range: Range<usize>) -> Range<usize> {
        let sel = self.selection();
        if sel.is_empty() { range } else { sel }
    }

    /// Applies `pressed`, if it edits or moves in the text.
    pub fn key(&mut self, pressed: &Pressed) -> Edit {
        let k = &pressed.key;
        if let Some(typed) = &pressed.typed
            && !k.ctrl
            && !k.alt
            && !k.cmd
        {
            self.buf.insert(typed);
            return Edit::Changed { typed: true };
        }
        let head = self.caret();
        let text = self.text().to_owned();
        let rows = self.rows();
        let sel = self.buf.selection();
        if is(pressed, "backspace") || is(pressed, "shift-backspace") || is(pressed, "ctrl-h") {
            let range = match chips::deleted(&self.chips, head, false) {
                Some(chip) if sel.is_empty() => chip,
                _ => self.or_selection(prev_grapheme(&text, head)..head),
            };
            return self.delete(range, false);
        }
        if is(pressed, "delete") || is(pressed, "ctrl-d") {
            let range = match chips::deleted(&self.chips, head, true) {
                Some(chip) if sel.is_empty() => chip,
                _ => self.or_selection(head..next_grapheme(&text, head)),
            };
            return self.delete(range, false);
        }
        if is(pressed, "ctrl-w") {
            let range = self.or_selection(prev_word(&text, head)..head);
            return self.delete(range, true);
        }
        if is(pressed, "alt-backspace") || is(pressed, "ctrl-backspace") {
            return self.delete(self.or_selection(prev_word(&text, head)..head), true);
        }
        if is(pressed, "alt-d") || is(pressed, "alt-delete") || is(pressed, "ctrl-delete") {
            return self.delete(self.or_selection(head..next_word(&text, head)), true);
        }
        if is(pressed, "ctrl-u") {
            let (row, _) = rows.position(head, sel.affinity);
            let start = rows.row_range(row).start;
            let start = if start == head {
                prev_grapheme(&text, head)
            } else {
                start
            };
            return self.delete(start..head, true);
        }
        if is(pressed, "ctrl-k") {
            let (row, _) = rows.position(head, sel.affinity);
            let end = rows.row_range(row).end;
            let end = if end == head {
                next_grapheme(&text, head)
            } else {
                end
            };
            return self.delete(head..end, true);
        }
        if is(pressed, "ctrl-y") {
            if self.killed.is_empty() {
                return Edit::Moved;
            }
            let killed = self.killed.clone();
            self.buf.paste(&killed);
            return Edit::Changed { typed: false };
        }
        if is(pressed, "alt-w") {
            if !sel.is_empty() {
                self.copied = Some(self.buf.selected_text().to_owned());
            }
            return Edit::Moved;
        }
        let undo = ["ctrl-z", "ctrl-_", "ctrl-/", "ctrl-7"];
        if undo.iter().any(|k| is(pressed, k)) {
            return match self.undo() {
                true => Edit::Changed { typed: false },
                false => Edit::Moved,
            };
        }
        if is(pressed, "ctrl-shift-z") || is(pressed, "alt-/") {
            return match self.redo() {
                true => Edit::Changed { typed: false },
                false => Edit::Moved,
            };
        }
        let from = head;
        let select = k.shift;
        let moved = |p: &Pressed, keys: &[&str]| {
            keys.iter().any(|key| {
                is(p, key)
                    || (k.shift && is(p, &format!("shift-{key}")))
                    || (k.shift && is(p, &shift_after_mods(key)))
            })
        };
        if moved(pressed, &["left", "ctrl-b"]) {
            self.buf.move_left(select);
        } else if moved(pressed, &["right"]) {
            self.buf.move_right(select);
        } else if moved(pressed, &["alt-left", "ctrl-left", "alt-b"]) {
            self.buf.move_word_left(select);
        } else if moved(pressed, &["alt-right", "ctrl-right", "alt-f"]) {
            self.buf.move_word_right(select);
        } else if moved(pressed, &["home", "ctrl-a"]) {
            self.buf.move_to_row_start(&rows, select);
        } else if moved(pressed, &["end", "ctrl-e"]) {
            self.buf.move_to_row_end(&rows, select);
        } else if moved(pressed, &["ctrl-home", "alt-<"]) {
            self.buf.move_to_start(select);
        } else if moved(pressed, &["ctrl-end", "alt->"]) {
            self.buf.move_to_end(select);
        } else if moved(pressed, &["up", "ctrl-p"]) {
            self.buf.move_vertically(&rows, -1, select);
        } else if moved(pressed, &["down", "ctrl-n"]) {
            self.buf.move_vertically(&rows, 1, select);
        } else if moved(pressed, &["pageup"]) {
            self.buf.move_vertically(&rows, -(PAGE as isize), select);
        } else if moved(pressed, &["pagedown"]) {
            self.buf.move_vertically(&rows, PAGE as isize, select);
        } else {
            return Edit::Ignored;
        }
        self.snapped(from);
        Edit::Moved
    }

    /// How many rows the text shows in `width` columns, at most `max`.
    pub fn height(&self, width: u16, max: u16) -> u16 {
        (self.rows_in(width) as u16).clamp(1, max.max(1))
    }

    /// The first row to show of `rows`, `shown` rows tall, so the caret
    /// shows: as it was, unless the caret left it.
    fn first_shown(&self, rows: &Rows, shown: usize) -> usize {
        let sel = self.buf.selection();
        let (row, _) = rows.position(sel.head, sel.affinity);
        let mut first = self.scroll.get().min(rows.len().saturating_sub(shown));
        if row < first {
            first = row;
        } else if row >= first + shown {
            first = row + 1 - shown;
        }
        self.scroll.set(first);
        first
    }

    /// Draws the text in `area`, `paints` over it and the selection over
    /// those, or `placeholder` faint while there is no text.
    pub fn render(
        &self,
        area: Rect,
        screen: &mut Screen,
        base: Style,
        paints: &[Paint],
        placeholder: (&str, Style),
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.width.set(area.width);
        if self.is_empty() {
            screen.set_stringn(
                area.x,
                area.y,
                placeholder.0,
                usize::from(area.width),
                placeholder.1,
            );
            return;
        }
        let rows = Rows::new(self.text(), area.width);
        let shown = usize::from(area.height);
        let first = self.first_shown(&rows, shown);
        let sel = self.selection();
        let text = self.text();
        for (y, row) in (first..rows.len()).take(shown).enumerate() {
            let range = rows.get(row);
            let mut x = area.x;
            for (i, g) in text[range.clone()].grapheme_indices(true) {
                let at = range.start + i;
                let mut style = base;
                if let Some(p) = paints.iter().find(|p| p.range.contains(&at)) {
                    style = style.patch(p.style);
                }
                if sel.contains(&at) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                let w = g.width() as u16;
                if x + w > area.right() {
                    break;
                }
                let shown = if g == "\t" { " " } else { g };
                screen.set_stringn(x, area.y + y as u16, shown, usize::from(w.max(1)), style);
                x += w;
            }
        }
    }

    /// Where the terminal's cursor goes for the text drawn in `area`.
    pub fn cursor(&self, area: Rect) -> (u16, u16) {
        let rows = Rows::new(self.text(), area.width);
        let shown = usize::from(area.height.max(1));
        let first = self.first_shown(&rows, shown);
        let sel = self.buf.selection();
        let (row, x) = rows.position(sel.head, sel.affinity);
        let y = area.y + (row.saturating_sub(first)) as u16;
        let x = (area.x + x as u16).min(area.right().saturating_sub(1));
        (x, y)
    }
}

/// How far ⇞ and ⇟ move.
const PAGE: usize = 5;

/// `key` with Shift after its other modifiers, as the config spells it:
/// `alt-left` as `alt-shift-left`.
fn shift_after_mods(key: &str) -> String {
    match key.rsplit_once('-') {
        Some((mods, last)) if !last.is_empty() => format!("{mods}-shift-{last}"),
        _ => format!("shift-{key}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn p(key: &str) -> Pressed {
        let mut pressed = Pressed::parse(key).unwrap();
        let k = &pressed.key;
        if !k.ctrl && !k.cmd && !k.alt && k.key.chars().count() == 1 {
            pressed.typed = Some(if k.shift {
                k.key.to_uppercase()
            } else {
                k.key.clone()
            });
        }
        pressed
    }

    fn typed(text: &str) -> Editor {
        let mut e = Editor::default();
        for c in text.chars() {
            e.key(&Pressed {
                typed: Some(c.to_string()),
                ..p("a")
            });
        }
        e
    }

    #[test]
    fn rows_wrap_between_words_and_keep_line_breaks() {
        let rows = Rows::new("hello world again\n\nend", 12);
        let text = "hello world again\n\nend";
        let shown: Vec<_> = (0..rows.len()).map(|r| &text[rows.get(r)]).collect();
        assert_eq!(shown, ["hello world ", "again", "", "end"]);
        // A word longer than the row breaks inside it.
        let rows = Rows::new("abcdefgh", 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(Rows::new("", 10).len(), 1);
        assert_eq!(Rows::new("a\n", 10).len(), 2);
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut e = typed("hllo");
        assert_eq!(e.key(&p("home")), Edit::Moved);
        e.key(&p("right"));
        assert_eq!(e.key(&p("e")), Edit::Changed { typed: true });
        assert_eq!(e.text(), "hello");
        e.key(&p("end"));
        e.key(&p("backspace"));
        assert_eq!(e.text(), "hell");
        e.key(&p("ctrl-a"));
        e.key(&p("delete"));
        assert_eq!(e.text(), "ell");
    }

    #[test]
    fn words_go_by_alt_and_ctrl_w_kills_one_for_ctrl_y() {
        let mut e = typed("open the file");
        e.key(&p("alt-left"));
        assert_eq!(e.caret(), "open the ".len());
        e.key(&p("alt-b"));
        assert_eq!(e.caret(), "open ".len());
        e.key(&p("alt-f"));
        assert_eq!(e.caret(), "open the".len());
        e.key(&p("ctrl-w"));
        assert_eq!(e.text(), "open  file");
        e.key(&p("ctrl-e"));
        e.key(&p("ctrl-y"));
        assert_eq!(e.text(), "open  filethe");
    }

    #[test]
    fn ctrl_k_and_ctrl_u_kill_to_the_row_s_ends() {
        let mut e = typed("one two\nthree");
        e.place(4);
        e.key(&p("ctrl-k"));
        assert_eq!(e.text(), "one \nthree");
        // At the row's end, it takes the line break.
        e.key(&p("ctrl-k"));
        assert_eq!(e.text(), "one three");
        e.key(&p("ctrl-u"));
        assert_eq!(e.text(), "three");
        e.key(&p("ctrl-y"));
        assert_eq!(e.text(), "one three");
    }

    #[test]
    fn up_and_down_move_between_rows_and_say_when_on_an_edge() {
        let mut e = typed("first\nsecond");
        assert!(e.on_edge_row(true));
        assert!(!e.on_edge_row(false));
        e.key(&p("up"));
        assert!(e.on_edge_row(false));
        assert_eq!(e.caret(), "first".len());
        e.key(&p("down"));
        assert_eq!(e.caret(), "first\nsecon".len());
    }

    #[test]
    fn shift_selects_and_typing_replaces_the_selection() {
        let mut e = typed("abc");
        e.key(&p("shift-left"));
        e.key(&p("shift-left"));
        assert_eq!(e.selection(), 1..3);
        e.key(&p("x"));
        assert_eq!(e.text(), "ax");
        e.key(&p("alt-shift-left"));
        assert_eq!(e.selection(), 0..2);
        e.key(&p("alt-w"));
        assert_eq!(e.take_copied().as_deref(), Some("ax"));
    }

    #[test]
    fn undo_and_redo() {
        let mut e = typed("abc");
        e.key(&p("ctrl-w"));
        assert_eq!(e.text(), "");
        e.key(&p("ctrl-z"));
        assert_eq!(e.text(), "abc");
        e.key(&p("ctrl-shift-z"));
        assert_eq!(e.text(), "");
    }

    #[test]
    fn a_chip_is_one_unit_to_the_caret_and_to_deletion() {
        let mut e = typed("see @src/main.rs now");
        e.set_chips(std::iter::once(4..16).collect());
        e.place(16);
        e.key(&p("left"));
        assert_eq!(e.caret(), 4, "the caret steps over the chip");
        e.key(&p("right"));
        assert_eq!(e.caret(), 16);
        e.key(&p("backspace"));
        assert_eq!(e.text(), "see  now");
        let mut e = typed("@a.rs b");
        e.set_chips(std::iter::once(0..5).collect());
        e.place(0);
        e.key(&p("delete"));
        assert_eq!(e.text(), " b");
    }

    #[test]
    fn it_draws_the_rows_around_the_caret() {
        let mut e = typed("1\n2\n3\n4");
        let area = Rect::new(0, 0, 10, 2);
        let mut screen = Screen::empty(area);
        e.render(area, &mut screen, Style::new(), &[], ("", Style::new()));
        assert_eq!(screen[(0, 0)].symbol(), "3");
        assert_eq!(screen[(0, 1)].symbol(), "4");
        assert_eq!(e.cursor(area), (1, 1));
        e.key(&p("ctrl-home"));
        e.render(area, &mut screen, Style::new(), &[], ("", Style::new()));
        assert_eq!(screen[(0, 0)].symbol(), "1");
        assert_eq!(e.cursor(area), (0, 0));
    }
}
