//! The way back to the transcript's end and the "New" mark, as the
//! desktop's chat has them ([`rampant_view::chat::away`]).
//!
//! Read from above, a pill over the transcript's foot goes back to the
//! end (End or G, or a click): it says how many rows came below since the
//! reader left the end, or that a question waits. A chat come back to
//! marks with a "New" rule where what came since the reader left begins;
//! while that rule is above the view and hasn't been seen, a pill at the
//! top goes up to it (`n`, or a click). Sending a prompt clears the mark.

use std::collections::HashSet;

use rampant_model::{ItemId, ScopeId};
use rampant_view::chat::away::{self, Boundary};
use rampant_view::chat::model::{Row, RowKey};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::lines::Lines;
use super::{Data, Scroll, Slice, Timeline};
use crate::theme::Theme;

/// The pills drawn, where, for the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pills {
    pub jump: Option<Rect>,
    pub new: Option<Rect>,
}

/// The main transcript's items `rows` show.
fn items(rows: &[Row]) -> HashSet<ItemId> {
    let mut items = HashSet::new();
    for row in rows {
        match &row.key {
            RowKey::Item(ScopeId::Main {}, id) | RowKey::Part(ScopeId::Main {}, id, _) => {
                items.insert(id.clone());
            }
            RowKey::Run(ScopeId::Main {}, _)
            | RowKey::Explored(ScopeId::Main {}, _)
            | RowKey::Live(ScopeId::Main {}, _) => items.extend(row.members.iter().cloned()),
            _ => {}
        }
    }
    items
}

impl Timeline {
    /// Before the rows change: notes what was at the end as the reader
    /// left it, or forgets it at the end.
    pub(super) fn note_leave(&mut self) {
        match self.scroll {
            Scroll::Follow => self.left_with = None,
            Scroll::At { .. } if self.left_with.is_none() && !self.rows.is_empty() => {
                self.left_with = Some(items(&self.rows));
            }
            Scroll::At { .. } => {}
        }
    }

    /// The rows' items that came since the reader left the end.
    pub fn new_below(&self) -> usize {
        match (&self.scroll, &self.left_with) {
            (Scroll::At { .. }, Some(seen)) => items(&self.rows).difference(seen).count(),
            _ => 0,
        }
    }

    /// Marks `boundary` "New", or nothing.
    pub fn set_away(&mut self, boundary: Option<Boundary>) {
        self.away = boundary;
        self.new_seen.set(false);
        self.place_away();
    }

    /// Clears the "New" mark, as a prompt sent does.
    pub fn dismiss_new(&mut self) {
        self.set_away(None);
    }

    /// Finds the row the "New" mark goes over, laying it and the row it
    /// was over out again.
    pub(super) fn place_away(&mut self) {
        let row = (self.away.as_ref()).and_then(|b| away::row_of(&self.rows, b));
        if row != self.away_row {
            for ix in [self.away_row, row].into_iter().flatten() {
                self.forget(ix);
            }
            self.away_row = row;
        }
    }

    /// The rows in view, as last drawn.
    pub fn rows_in_view(&self, data: &Data, theme: &Theme) -> Vec<usize> {
        let scene = self.scene(data, theme);
        (self.layout(&scene, self.height.get().max(1)).iter())
            .map(|s| s.ix)
            .collect()
    }

    /// The row the "New" mark is over.
    pub fn away_row(&self) -> Option<usize> {
        self.away_row
    }

    /// Goes up to the "New" mark.
    pub fn to_new(&mut self, data: &Data, theme: &Theme) -> bool {
        let Some(ix) = self.away_row else {
            return false;
        };
        self.scroll = Scroll::At {
            key: self.rows[ix].key.clone(),
            line: 0,
        };
        self.new_seen.set(true);
        self.settle_scroll(data, theme);
        true
    }

    /// After a draw of `layout`: the mark seen once in view, and whether
    /// it lies above.
    pub(super) fn note_new(&self, layout: &[Slice]) -> bool {
        let Some(ix) = self.away_row else {
            return false;
        };
        if layout.iter().any(|s| s.ix == ix) {
            self.new_seen.set(true);
        }
        !self.new_seen.get() && layout.first().is_some_and(|s| s.ix > ix)
    }

    /// Draws the pills over the rows in `area`: "New messages" at the top
    /// if `new_above`, the way back to the end at the foot.
    pub(super) fn pills(
        &self,
        data: &Data,
        theme: &Theme,
        area: Rect,
        new_above: bool,
        buf: &mut Buffer,
    ) {
        let mut pills = Pills::default();
        if new_above && area.height > 1 {
            let spans = vec![
                Span::styled(" ↑ ", theme.accent()),
                Span::styled("New messages ", theme.strong()),
                Span::styled("n ", theme.key()),
            ];
            pills.new = Some(pill(spans, area, area.y, theme, buf));
        }
        if matches!(self.scroll, Scroll::At { .. }) && area.height > 2 {
            let asked = data.live.is_some_and(|l| !l.state.open_requests.is_empty());
            let s = theme.scheme;
            let spans = match (asked, self.new_below()) {
                (true, _) => vec![
                    Span::styled(" ? ", theme.fg(s.wait)),
                    Span::styled("Question waiting", theme.strong()),
                    Span::styled(" · Jump ", theme.fg(s.wait)),
                ],
                (false, 0) => vec![
                    Span::styled(" ↓ ", theme.muted()),
                    Span::styled("Jump to bottom ", theme.strong()),
                ],
                (false, n) => vec![
                    Span::styled(" ↓ ", theme.accent()),
                    Span::styled(format!("{n} new"), theme.strong()),
                    Span::styled(" · Jump to bottom ", theme.muted()),
                ],
            };
            let y = area.y + area.height - 1;
            pills.jump = Some(pill(spans, area, y, theme, buf));
        }
        self.pills.set(pills);
    }
}

/// `spans` centred on line `y` of `area`, on the panel; where it went.
fn pill(spans: Vec<Span<'static>>, area: Rect, y: u16, theme: &Theme, buf: &mut Buffer) -> Rect {
    let width = (spans.iter().map(|s| s.content.width()).sum::<usize>() as u16).min(area.width);
    let x = area.x + (area.width - width) / 2;
    let rect = Rect::new(x, y, width, 1);
    buf.set_style(rect, theme.panel());
    buf.set_line(x, y, &Line::from(spans), width);
    rect
}

/// `lines` under a "New" rule across `width`.
pub fn with_rule(lines: Lines, theme: &Theme, width: usize) -> Lines {
    let label = " New ";
    let side = width.saturating_sub(label.width()) / 2;
    let rule = Line::from(vec![
        Span::styled("─".repeat(side), theme.accent()),
        Span::styled(label, theme.accent()),
        Span::styled(
            "─".repeat(width.saturating_sub(side + label.width())),
            theme.accent(),
        ),
    ]);
    let mut out = Lines::new(width);
    out.push(rule);
    out.lines.extend(lines.lines);
    out.links = (lines.links.into_iter())
        .map(|mut l| {
            l.line += 1;
            l
        })
        .collect();
    out
}
