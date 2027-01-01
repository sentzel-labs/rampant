//! A shim's screen painted into a ratatui [`Buffer`]: the rows the
//! viewport shows (the live screen or scrollback), each cell's colours
//! through the [`Palette`] and its attributes, wide graphemes over two
//! columns, and over them the selection and find's matches.

use std::ops::Range;

use rampant_shim_protocol::{Cell, Color, Screen, Width};
use rampant_terminal_model::selection::Selection;
use rampant_terminal_model::viewport::{LineId, Scrollback};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::colors::Palette;

/// Cells painted over a row's own colours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub line: LineId,
    pub cols: Range<usize>,
    pub style: Style,
}

pub struct Paint<'a> {
    pub screen: &'a Screen,
    pub scroll: &'a Scrollback,
    pub palette: Palette<'a>,
    /// Drawn reversed.
    pub selection: Option<&'a Selection>,
    /// Find's matches and the copy cursor, painted last.
    pub marks: &'a [Mark],
}

impl Paint<'_> {
    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        let blank = Style::new()
            .fg(self.palette.draw(Color::fg()))
            .bg(self.palette.draw(Color::bg()));
        buf.set_style(area, blank);
        let cols = usize::from(self.screen.size.0);
        for y in 0..area.height {
            for x in 0..area.width {
                buf[(area.x + x, area.y + y)].reset();
                buf[(area.x + x, area.y + y)].set_style(blank);
            }
            let Some(line) = self.scroll.line(self.screen, usize::from(y)) else {
                continue;
            };
            let Some((row, _)) = self.scroll.row(self.screen, line) else {
                continue;
            };
            let selected = (self.selection).and_then(|s| s.cells_on(line, row, cols));
            let width = usize::from(area.width).min(row.cells.len());
            let mut x = 0;
            while x < width {
                let cell = &row.cells[x];
                let mut style = self.style(cell);
                if selected.as_ref().is_some_and(|r| r.contains(&x)) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                for mark in self.marks {
                    if mark.line == line && mark.cols.contains(&x) {
                        style = style.patch(mark.style);
                    }
                }
                let at = (area.x + x as u16, area.y + y);
                let wide = cell.width == Width::Wide && x + 1 < width;
                let symbol = match cell.width {
                    Width::Spacer => " ",
                    Width::Wide if !wide => " ",
                    _ if cell.text.is_empty() || cell.text.contains(char::is_control) => " ",
                    _ => cell.text.as_str(),
                };
                buf[at].set_symbol(symbol).set_style(style);
                x += 1;
                if wide {
                    // The grapheme covers it: drawn as ratatui draws a wide
                    // one, in its colours.
                    let next = (area.x + x as u16, area.y + y);
                    buf[next].reset();
                    buf[next].set_style(style);
                    x += 1;
                }
            }
        }
    }

    /// A cell's colours and attributes.
    fn style(&self, cell: &Cell) -> Style {
        let flag = |f: u16| cell.flags & f != 0;
        // Inverse and hidden are left to the terminal, as the default
        // colours are its own and can't be swapped or matched here.
        let mut style = Style::new()
            .fg(self.palette.draw(cell.fg))
            .bg(self.palette.draw(cell.bg));
        for (bit, modifier) in [
            (Cell::FLAG_BOLD, Modifier::BOLD),
            (Cell::FLAG_DIM, Modifier::DIM),
            (Cell::FLAG_ITALIC, Modifier::ITALIC),
            (Cell::FLAG_STRIKEOUT, Modifier::CROSSED_OUT),
            (Cell::FLAG_INVERSE, Modifier::REVERSED),
            (Cell::FLAG_HIDDEN, Modifier::HIDDEN),
        ] {
            if flag(bit) {
                style = style.add_modifier(modifier);
            }
        }
        let underlines = Cell::FLAG_UNDERLINE
            | Cell::FLAG_DOUBLE_UNDERLINE
            | Cell::FLAG_UNDERCURL
            | Cell::FLAG_DOTTED_UNDERLINE
            | Cell::FLAG_DASHED_UNDERLINE;
        if cell.flags & underlines != 0 {
            style = style.add_modifier(Modifier::UNDERLINED);
            if let Some(color) = cell.underline {
                style = style.underline_color(self.palette.draw(color));
            }
        }
        style
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;

    use super::super::colors::Depth;
    use super::*;
    use rampant_shim_protocol::{Cursor, CursorShape, DefaultColors, Frame, NamedColor, Row};
    use rampant_terminal_model::selection::Point;
    use ratatui::style::Color as Tui;

    pub fn cell(text: &str) -> Cell {
        Cell {
            text: text.into(),
            width: Width::Single,
            fg: Color::fg(),
            bg: Color::bg(),
            underline: None,
            flags: 0,
            link: None,
        }
    }

    pub fn row(text: &str) -> Row {
        Row {
            wrapped: false,
            cells: text.chars().map(|c| cell(&c.to_string())).collect(),
        }
    }

    /// A `cols` by `rows.len()` screen showing `rows`.
    pub fn screen(cols: u16, rows: Vec<Row>) -> Screen {
        let n = rows.len() as u16;
        let rows = rows
            .into_iter()
            .map(|mut r| {
                r.cells.resize(usize::from(cols), cell(" "));
                r
            })
            .enumerate()
            .map(|(i, r)| (i as u16, r))
            .collect();
        Screen::from_full(&Frame {
            stream_gen: 1,
            rev: 1,
            full: true,
            size: (cols, n),
            cursor: Cursor {
                col: 0,
                row: 0,
                shape: CursorShape::Block,
                visible: true,
                blinking: false,
            },
            alt_screen: false,
            history_len: 0,
            rows,
            palette: None,
            title: None,
            history_start: 0,
            history_gen: Some(1),
            modes: None,
            palette_resets: Vec::new(),
            default_colors: None,
            links: Vec::new(),
            shift: None,
            packed: None,
        })
        .unwrap()
    }

    fn paint(screen: &Screen, area: Rect, selection: Option<&Selection>, marks: &[Mark]) -> Buffer {
        let scroll = Scrollback::default();
        let changed = BTreeMap::new();
        let mut buf = Buffer::empty(area);
        Paint {
            screen,
            scroll: &scroll,
            palette: Palette {
                depth: Depth::TrueColor,
                changed: &changed,
                defaults: DefaultColors::default(),
            },
            selection,
            marks,
        }
        .render(area, &mut buf);
        buf
    }

    fn text(buf: &Buffer) -> Vec<String> {
        let a = buf.area;
        (0..a.height)
            .map(|y| (0..a.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn rows_are_drawn_in_the_host_terminal_s_colours() {
        let mut r = row("hi");
        r.cells[1].fg = Color::Indexed(1);
        r.cells[1].flags = Cell::FLAG_BOLD | Cell::FLAG_UNDERLINE;
        r.cells[1].underline = Some(Color::Indexed(2));
        let s = screen(4, vec![r, row("yo")]);
        let buf = paint(&s, Rect::new(0, 0, 5, 3), None, &[]);
        assert_eq!(text(&buf), ["hi   ", "yo   ", "     "]);
        let h = &buf[(0, 0)];
        assert_eq!(h.fg, Tui::Reset);
        assert_eq!(h.bg, Tui::Reset);
        let i = &buf[(1, 0)];
        assert_eq!(i.fg, Tui::Indexed(1));
        assert!(i.modifier.contains(Modifier::BOLD | Modifier::UNDERLINED));
        assert_eq!(i.underline_color, Tui::Indexed(2));
        // Past the screen, the terminal's background.
        assert_eq!(buf[(4, 2)].bg, Tui::Reset);
    }

    #[test]
    fn inverse_and_hidden_are_left_to_the_terminal() {
        let mut r = row("ab");
        r.cells[0].flags = Cell::FLAG_INVERSE;
        r.cells[1].flags = Cell::FLAG_HIDDEN;
        r.cells[1].bg = Color::Named(NamedColor::Cursor);
        let s = screen(2, vec![r]);
        let buf = paint(&s, Rect::new(0, 0, 2, 1), None, &[]);
        assert!(buf[(0, 0)].modifier.contains(Modifier::REVERSED));
        assert_eq!(buf[(0, 0)].fg, Tui::Reset);
        assert!(buf[(1, 0)].modifier.contains(Modifier::HIDDEN));
    }

    #[test]
    fn a_wide_grapheme_takes_two_columns() {
        let mut r = row("x  y");
        r.cells[1] = Cell {
            width: Width::Wide,
            ..cell("世")
        };
        r.cells[2] = Cell {
            width: Width::Spacer,
            ..cell("")
        };
        let s = screen(4, vec![r]);
        let buf = paint(&s, Rect::new(0, 0, 4, 1), None, &[]);
        assert_eq!(buf[(1, 0)].symbol(), "世");
        assert_eq!(buf[(2, 0)].symbol(), " ");
        assert_eq!(buf[(3, 0)].symbol(), "y");
        // Cut by the pane's edge, it is a blank.
        let buf = paint(&s, Rect::new(0, 0, 2, 1), None, &[]);
        assert_eq!(text(&buf), ["x "]);
    }

    #[test]
    fn a_smaller_pane_shows_the_top_left_of_the_screen() {
        let s = screen(6, vec![row("abcdef"), row("ghijkl")]);
        let buf = paint(&s, Rect::new(0, 0, 3, 1), None, &[]);
        assert_eq!(text(&buf), ["abc"]);
    }

    #[test]
    fn the_selection_and_marks_paint_over_cells() {
        let s = screen(4, vec![row("abcd"), row("efgh")]);
        let selection = Selection::between(
            Point {
                line: LineId::Primary(0),
                col: 2,
            },
            Point {
                line: LineId::Primary(1),
                col: 1,
            },
        );
        let mark = Mark {
            line: LineId::Primary(1),
            cols: 3..4,
            style: Style::new().bg(Tui::Yellow),
        };
        let buf = paint(&s, Rect::new(0, 0, 4, 2), Some(&selection), &[mark]);
        let sel = |x, y| buf[(x, y)].modifier.contains(Modifier::REVERSED);
        let selected: Vec<_> = (0..4).map(|x| sel(x, 0)).collect();
        assert_eq!(selected, [false, false, true, true]);
        assert!(sel(0, 1));
        assert!(!sel(1, 1));
        assert_eq!(buf[(3, 1)].bg, Tui::Yellow);
    }
}
