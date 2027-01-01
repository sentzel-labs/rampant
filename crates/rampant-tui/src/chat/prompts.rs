//! The list of every prompt, as the desktop's minimap lists a long chat's
//! (`P` in the transcript): filterable as typed, the prompts in view
//! marked `●`, ↑↓ and ↵ (or a click) to go to one, Esc to close. Prompts
//! on pages the transcript hasn't loaded come from rampantd
//! ([`FetchReq::SessionPrompts`]); going to one loads pages until it
//! arrives ([`super::found`]).

use std::cell::Cell;

use rampant_model::{ItemBody, ItemId, ScopeId};
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq, PromptSummary, TimelinePos};
use rampant_view::chat::model::RowKey;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::Data;
use super::timeline::Timeline;
use super::timeline::lines::ellipsis;
use crate::keys::is;
use crate::style::Styles;
use crate::views::{Key, Out};

/// The most rows the list takes of the transcript.
const MOST: u16 = 16;

/// A prompt listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: ItemId,
    pub pos: TimelinePos,
    pub text: String,
    pub at_ms: i64,
    /// Its row is in view.
    pub shown: bool,
}

pub struct PromptList {
    pub filter: String,
    /// The prompts before the loaded pages, once rampantd says.
    earlier: Option<Result<Vec<PromptSummary>, String>>,
    asking: Option<FetchId>,
    /// Among the entries filtered; `None` for the newest.
    selected: Option<usize>,
    /// The list's rows on screen and the first entry they show, for the
    /// mouse.
    drawn: Cell<(Rect, usize)>,
}

/// What a key or click on the list did.
#[derive(Debug, PartialEq, Eq)]
pub enum Picked {
    Stay,
    Close,
    Go(Entry),
}

impl PromptList {
    /// The list, asking rampantd for the prompts on pages not loaded.
    pub fn new(session: rampant_model::SessionId, data: &Data, out: &mut Out) -> Self {
        let earlier = match data.main {
            Some(view) if view.older.is_some() => {
                out.fetch(FetchReq::SessionPrompts {
                    session,
                    before: view.low(),
                });
                None
            }
            _ => Some(Ok(Vec::new())),
        };
        Self {
            filter: String::new(),
            earlier,
            asking: None,
            selected: None,
            drawn: Cell::new((Rect::default(), 0)),
        }
    }

    pub fn sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.earlier.is_none() && matches!(req, FetchReq::SessionPrompts { .. }) {
            self.asking = Some(id);
        }
    }

    pub fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        if self.asking != Some(id) {
            return;
        }
        self.asking = None;
        self.earlier = Some(match body {
            Ok(FetchBody::SessionPrompts { prompts }) => Ok(prompts.clone()),
            Ok(_) => Err("rampantd answered something else".into()),
            Err(e) => Err(crate::worktree::fetch_error(e)),
        });
    }

    /// Every prompt, oldest first, those matching the filter.
    pub fn entries(&self, data: &Data, timeline: &Timeline, styles: &Styles) -> Vec<Entry> {
        let shown = timeline.rows_in_view(data, styles);
        let shown: Vec<&ItemId> = (shown.iter())
            .filter_map(|ix| match &timeline.rows[*ix].key {
                RowKey::Item(ScopeId::Main {}, id) => Some(id),
                _ => None,
            })
            .collect();
        let low = data.main.map_or(TimelinePos(0), |v| v.low());
        let mut all: Vec<Entry> = Vec::new();
        if let Some(Ok(earlier)) = &self.earlier {
            all.extend(earlier.iter().filter(|p| p.pos < low).map(|p| Entry {
                id: p.id.clone(),
                pos: p.pos,
                text: p.text.clone(),
                at_ms: p.at_ms,
                shown: false,
            }));
        }
        for row in data.main.iter().flat_map(|v| v.rows.values()) {
            if let ItemBody::UserMessage { text, .. } = &row.item.body {
                all.push(Entry {
                    id: row.item.id.clone(),
                    pos: row.pos,
                    text: text.trim_start().to_owned(),
                    at_ms: row.item.at_ms,
                    shown: shown.contains(&&row.item.id),
                });
            }
        }
        let filter = self.filter.to_lowercase();
        all.retain(|e| e.text.to_lowercase().contains(&filter));
        all
    }

    fn selected(&self, n: usize) -> usize {
        self.selected
            .unwrap_or(n.saturating_sub(1))
            .min(n.saturating_sub(1))
    }

    pub fn key(&mut self, data: &Data, timeline: &Timeline, styles: &Styles, key: &Key) -> Picked {
        let p = key.pressed;
        let entries = self.entries(data, timeline, styles);
        let n = entries.len();
        let at = self.selected(n);
        let page = usize::from(MOST.saturating_sub(2)).max(1);
        if is(p, "escape") {
            return Picked::Close;
        } else if is(p, "enter") {
            return match entries.get(at) {
                Some(e) => Picked::Go(e.clone()),
                None => Picked::Stay,
            };
        } else if is(p, "up") {
            self.selected = Some(at.saturating_sub(1));
        } else if is(p, "down") {
            self.selected = Some((at + 1).min(n.saturating_sub(1)));
        } else if is(p, "pageup") {
            self.selected = Some(at.saturating_sub(page));
        } else if is(p, "pagedown") {
            self.selected = Some((at + page).min(n.saturating_sub(1)));
        } else if is(p, "backspace") {
            self.filter.pop();
            self.selected = None;
        } else if let Some(text) = &p.typed {
            self.filter.push_str(text);
            self.selected = None;
        }
        Picked::Stay
    }

    /// A click at `(x, y)`: the prompt under it, or nothing outside.
    pub fn click(
        &self,
        data: &Data,
        timeline: &Timeline,
        styles: &Styles,
        x: u16,
        y: u16,
    ) -> Option<Picked> {
        let (rows, first) = self.drawn.get();
        let pos = ratatui::layout::Position { x, y };
        if !rows.contains(pos) {
            return None;
        }
        let entries = self.entries(data, timeline, styles);
        let at = first + usize::from(y - rows.y);
        Some(entries.get(at).cloned().map_or(Picked::Stay, Picked::Go))
    }

    /// Draws the list at the foot of `area`, the transcript's.
    pub fn render(
        &self,
        data: &Data,
        timeline: &Timeline,
        styles: &Styles,
        area: Rect,
        buf: &mut Buffer,
    ) -> Rect {
        let entries = self.entries(data, timeline, styles);
        let height = (entries.len() as u16 + 2).clamp(3, MOST).min(area.height);
        let rect = Rect::new(area.x, area.bottom() - height, area.width, height);
        buf.set_style(rect, styles.panel());
        let width = usize::from(area.width);
        let count = match &self.earlier {
            None => format!("{} so far, asking for the rest…", entries.len()),
            Some(Err(why)) => format!("{}; earlier ones: {why}", entries.len()),
            Some(Ok(_)) => format!("{}", entries.len()),
        };
        let head = Line::from(vec![
            Span::styled(" Prompts ", styles.key()),
            Span::styled(format!(" {}", self.filter), styles.strong()),
            Span::styled("▏", styles.accent()),
            Span::styled(format!(" {count} "), styles.muted()),
            Span::styled(" ↑↓ ↵ goes  ● in view  Esc closes", styles.faint()),
        ]);
        buf.set_line(rect.x, rect.y, &head, rect.width);
        let rows = height.saturating_sub(1);
        let at = self.selected(entries.len());
        let first = (at + 1).saturating_sub(usize::from(rows));
        let list = Rect::new(rect.x, rect.y + 1, rect.width, rows);
        self.drawn.set((list, first));
        for (n, e) in entries
            .iter()
            .enumerate()
            .skip(first)
            .take(usize::from(rows))
        {
            let y = list.y + (n - first) as u16;
            let mark = if e.shown { "●" } else { " " };
            let when = rampant_view::fmt::clock(e.at_ms, data.now_ms);
            let text = e.text.lines().next().unwrap_or_default();
            let room = width.saturating_sub(when.chars().count() + 6);
            let style = match n == at {
                true => styles.selected(true),
                false => styles.text(),
            };
            let line = Line::from(vec![
                Span::styled(format!(" {mark} "), styles.accent()),
                Span::styled(ellipsis(text, room), style),
                Span::styled(format!("  {when}"), styles.faint()),
            ]);
            buf.set_line(list.x, y, &line, list.width);
        }
        if entries.is_empty() {
            let text = match self.filter.is_empty() {
                true => " No prompts yet",
                false => " No prompt matches",
            };
            buf.set_string(list.x, list.y, text, styles.muted());
        }
        rect
    }
}
