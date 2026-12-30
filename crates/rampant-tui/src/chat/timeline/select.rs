//! The mouse on the transcript: the wheel scrolls it; a click on a link
//! opens it ([`Taken::Link`]), on a pill does what it says; a drag
//! selects text by the character across rows, as the desktop's
//! selectable text does. A finished selection is copied when
//! `terminal.copy_on_select` says (as a terminal pane's is), else with
//! `y`; `>` quotes it into the draft, Esc clears it.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthChar;

use rampant_view::chat::model::RowKey;

use super::lines::text_of;
use super::{Data, GUTTER, Scroll, Taken, Timeline};
use crate::app::Effect;
use crate::status::Tone;
use crate::theme::Theme;
use crate::views::Out;

/// Lines the wheel scrolls a notch.
const NOTCH: i64 = 3;

/// A place in the rows' text: row, line and cell column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub row: RowKey,
    pub line: usize,
    pub col: usize,
}

/// Text selected with the mouse, from where the drag began to where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
}

/// What the mouse is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Gesture {
    #[default]
    None,
    Select,
    /// Pressed on this link, which opens if let go on it.
    Link(String),
}

/// A point by its row's index, for ordering.
type At = (usize, usize, usize);

impl Timeline {
    fn at(&self, p: &Point) -> Option<At> {
        let ix = self.rows.iter().position(|r| r.key == p.row)?;
        Some((ix, p.line, p.col))
    }

    /// The selection's ends, in order.
    fn span(&self) -> Option<(At, At)> {
        let s = self.selection.as_ref()?;
        let (a, b) = (self.at(&s.anchor)?, self.at(&s.head)?);
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    /// The columns of line `line` of row `ix` selected.
    pub(super) fn selected_cols(&self, ix: usize, line: usize) -> Option<(usize, usize)> {
        let (from, to) = self.span()?;
        if (ix, line) < (from.0, from.1) || (ix, line) > (to.0, to.1) {
            return None;
        }
        let start = if (ix, line) == (from.0, from.1) {
            from.2
        } else {
            0
        };
        let end = if (ix, line) == (to.0, to.1) {
            to.2
        } else {
            usize::MAX
        };
        (start < end).then_some((start, end))
    }

    /// The text the mouse selected.
    pub fn selection_text(&self, data: &Data, theme: &Theme) -> Option<String> {
        let (from, to) = self.span()?;
        let scene = self.scene(data, theme);
        let mut out: Vec<String> = Vec::new();
        for ix in from.0..=to.0 {
            let lines = self.lines(&scene, ix);
            for (line, row) in lines.lines.iter().enumerate() {
                let Some((a, b)) = self.selected_cols(ix, line) else {
                    continue;
                };
                let text = cols(&text_of(row), a, b);
                out.push(text.trim_end().to_owned());
            }
        }
        let text = out.join("\n").trim_matches('\n').to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// Marks the selected cells of line `line` of row `ix`, drawn in
    /// `at`.
    pub(super) fn draw_selection(
        &self,
        ix: usize,
        line: usize,
        at: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let Some((a, b)) = self.selected_cols(ix, line) else {
            return;
        };
        let a = (a as u16).min(at.width);
        let b = (b.min(usize::from(at.width)) as u16).max(a);
        let style = Style::new().bg(theme.color(theme.scheme.highlights.selection));
        buf.set_style(Rect::new(at.x + a, at.y, b - a, 1), style);
    }

    /// The place in the rows at screen cell `(x, y)`; `clamp` takes a
    /// cell outside the list to its nearest edge.
    fn hit(&self, data: &Data, theme: &Theme, x: u16, y: u16, clamp: bool) -> Option<Point> {
        let area = self.area.get();
        let inside = area.contains(ratatui::layout::Position { x, y });
        if !inside && !clamp || area.is_empty() {
            return None;
        }
        let y = y.clamp(area.y, area.bottom().saturating_sub(1));
        let dy = usize::from(y - area.y);
        let scene = self.scene(data, theme);
        let layout = self.layout(&scene, self.height.get().max(1));
        let slice = (layout.iter())
            .find(|s| (s.y..s.y + (s.to - s.from)).contains(&dy))
            .or_else(|| match dy < layout.first()?.y {
                true => layout.first(),
                false => layout.last(),
            })?;
        let line = (slice.from + dy.saturating_sub(slice.y)).min(slice.to.saturating_sub(1));
        let col = usize::from(x.saturating_sub(area.x + GUTTER));
        Some(Point {
            row: self.rows[slice.ix].key.clone(),
            line,
            col,
        })
    }

    /// The link at `point`.
    fn link_at(&self, data: &Data, theme: &Theme, point: &Point) -> Option<String> {
        let ix = self.rows.iter().position(|r| r.key == point.row)?;
        let lines = self.lines(&self.scene(data, theme), ix);
        (lines.links.iter())
            .find(|l| {
                l.line == point.line
                    && (usize::from(l.col)..usize::from(l.col + l.width)).contains(&point.col)
            })
            .map(|l| l.url.clone())
    }

    /// A mouse event in the window; `None` if it isn't the transcript's.
    /// `copy` copies a selection as it is finished.
    pub fn mouse(
        &mut self,
        data: &Data,
        theme: &Theme,
        event: &MouseEvent,
        copy: bool,
        out: &mut Out,
    ) -> Option<Taken> {
        let (x, y) = (event.column, event.row);
        let inside = self.area.get().contains(ratatui::layout::Position { x, y });
        let on =
            |r: Option<Rect>| r.is_some_and(|r| r.contains(ratatui::layout::Position { x, y }));
        match event.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if inside => {
                let by = match event.kind {
                    MouseEventKind::ScrollUp => NOTCH,
                    _ => -NOTCH,
                };
                self.scroll_by(data, theme, by, out);
                if self.gesture == Gesture::Select
                    && let Some(head) = self.hit(data, theme, x, y, true)
                    && let Some(s) = &mut self.selection
                {
                    s.head = head;
                }
                Some(Taken::Done)
            }
            MouseEventKind::Down(MouseButton::Left) if inside => {
                let pills = self.pills.get();
                if on(pills.jump) {
                    self.to_bottom();
                    return Some(Taken::Done);
                }
                if on(pills.new) {
                    self.to_new(data, theme);
                    return Some(Taken::Done);
                }
                self.selection = None;
                let point = self.hit(data, theme, x, y, false)?;
                if let Some(url) = self.link_at(data, theme, &point) {
                    self.gesture = Gesture::Link(url);
                    return Some(Taken::Done);
                }
                self.cursor = Some(point.row.clone());
                self.selection = Some(Selection {
                    anchor: point.clone(),
                    head: point,
                });
                self.gesture = Gesture::Select;
                Some(Taken::Done)
            }
            MouseEventKind::Drag(MouseButton::Left) if self.gesture == Gesture::Select => {
                let area = self.area.get();
                if y < area.y {
                    self.scroll_by(data, theme, 1, out);
                } else if y >= area.bottom() {
                    self.scroll_by(data, theme, -1, out);
                }
                let head = self.hit(data, theme, x, y, true)?;
                let anchor = self.selection.as_ref().map(|s| s.anchor.clone());
                let past = anchor.is_some_and(|a| self.at(&head) >= self.at(&a));
                if let Some(s) = &mut self.selection {
                    // The cell under the pointer is in, either way.
                    s.head = Point {
                        col: head.col + usize::from(past),
                        ..head
                    };
                }
                Some(Taken::Done)
            }
            MouseEventKind::Up(MouseButton::Left) if self.gesture != Gesture::None => {
                match std::mem::take(&mut self.gesture) {
                    Gesture::Link(url) => {
                        let point = self.hit(data, theme, x, y, false);
                        let over = point.and_then(|p| self.link_at(data, theme, &p));
                        if over.as_ref() == Some(&url) {
                            return Some(Taken::Link(url));
                        }
                    }
                    Gesture::Select => match self.selection_text(data, theme) {
                        None => self.selection = None,
                        Some(text) if copy => {
                            out.effect(Effect::Copy(text));
                            out.message(Tone::Plain, "Copied");
                        }
                        Some(_) => {}
                    },
                    Gesture::None => {}
                }
                Some(Taken::Done)
            }
            MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_) if inside => {
                Some(Taken::Done)
            }
            _ => None,
        }
    }

    /// Whether the reader is following the end.
    pub fn following(&self) -> bool {
        self.scroll == Scroll::Follow
    }
}

/// The cells `from..to` of `text`, a wide character in if it starts in.
pub fn cols(text: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut at = 0;
    for c in text.chars() {
        if at >= to {
            break;
        }
        if at >= from {
            out.push(c);
        }
        at += c.width().unwrap_or(0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::cols;

    #[test]
    fn cols_takes_cells_not_bytes() {
        assert_eq!(cols("héllo wörld", 2, 7), "llo w");
        assert_eq!(cols("ab", 0, usize::MAX), "ab");
        assert_eq!(cols("日本語", 2, 4), "本");
    }
}
