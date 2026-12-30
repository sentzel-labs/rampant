//! Find in the panel: the text typed is looked for, without regard to
//! case, in the diff shown or the whole file; Enter and ↓ go to the next
//! match, ⇧Enter and ↑ to the one before, Esc closes. ⌃G takes a line's
//! number instead and goes to it.

use rampant_view::changes::diff::DiffRows;
use rampant_view::changes::items::Item;
use rampant_view::changes::review;

use super::rows::Patch;
use super::{Area, ChangesView};
use crate::pickers::input::Input;
use crate::views::Ctx;

pub(super) struct Find {
    pub input: Input,
    /// It takes a line's number, not text.
    pub line: bool,
    /// The text changed since the matches were found.
    pub stale: bool,
    /// The matches, as items of the diff or lines of the file, and the
    /// one gone to.
    pub matches: Vec<usize>,
    pub at: Option<usize>,
}

impl Find {
    pub fn prompt(&self) -> &'static str {
        match self.line {
            true => "Line: ",
            false => "Find: ",
        }
    }

    /// `text` has what is looked for, as the matches are drawn.
    pub fn hits(&self, text: &str) -> Vec<(usize, usize)> {
        let query = self.input.text().to_lowercase();
        if self.line || query.is_empty() {
            return Vec::new();
        }
        let lower = text.to_lowercase();
        // Only where lowering keeps the text's length are the bytes the
        // same.
        if lower.len() != text.len() {
            return Vec::new();
        }
        lower
            .match_indices(&query)
            .map(|(at, m)| (at, at + m.len()))
            .collect()
    }
}

impl ChangesView {
    pub(super) fn open_find(&mut self, line: bool) {
        match &mut self.find {
            Some(find) => {
                find.line = line;
                if line {
                    find.input.set("");
                }
            }
            None => {
                self.find = Some(Find {
                    input: Input::default(),
                    line,
                    stale: true,
                    matches: Vec::new(),
                    at: None,
                });
            }
        }
    }

    /// The text of the diff's item `item`, as find reads it.
    pub(super) fn item_text(&self, item: Item) -> Option<String> {
        match item {
            Item::Header(f) => Some(self.files().get(f)?.path.clone()),
            Item::Row(f, row) => {
                let rows = self.patch(f).and_then(Patch::rows)?;
                rows.text(row).map(str::to_owned)
            }
            Item::Pair(f, k) => {
                let rows = self.patch(f).and_then(Patch::rows)?;
                let pair = *self.pairs_of(f).get(k)?;
                let side = |r: Option<usize>| r.and_then(|r| rows.text(r)).unwrap_or("");
                Some(format!("{}\n{}", side(pair.old), side(pair.new)))
            }
            Item::Card(_, id) => Some(self.comment(id)?.text.clone()),
            _ => None,
        }
    }

    /// Finds the matches again, if the query changed.
    fn refind(&mut self) {
        let Some(find) = &self.find else {
            return;
        };
        if !find.stale {
            return;
        }
        let matches: Vec<usize> = match &self.viewing {
            Some(viewing) => (viewing.lines().iter().enumerate())
                .filter(|(_, l)| !find.hits(l).is_empty())
                .map(|(i, _)| i)
                .collect(),
            None => (self.items().into_iter().enumerate())
                .filter(|(_, item)| {
                    self.item_text(*item)
                        .is_some_and(|t| !find.hits(&t).is_empty())
                })
                .map(|(i, _)| i)
                .collect(),
        };
        let find = self.find.as_mut().expect("checked");
        find.matches = matches;
        find.stale = false;
        find.at = None;
    }

    /// Goes to the next match from where the keys are, or the one before.
    pub(super) fn find_step(&mut self, _ctx: &Ctx, forward: bool) {
        self.refind();
        let here = match &self.viewing {
            Some(viewing) => viewing.at,
            None => self.diff_at,
        };
        let Some(find) = &mut self.find else {
            return;
        };
        if find.line {
            return;
        }
        let matches = &find.matches;
        if matches.is_empty() {
            return;
        }
        let next = match (find.at, forward) {
            (Some(at), true) => (at + 1) % matches.len(),
            (Some(at), false) => (at + matches.len() - 1) % matches.len(),
            (None, true) => matches.iter().position(|m| *m > here).unwrap_or(0),
            (None, false) => (matches.iter().rposition(|m| *m < here)).unwrap_or(matches.len() - 1),
        };
        find.at = Some(next);
        let to = matches[next];
        match &mut self.viewing {
            Some(viewing) => viewing.at = to,
            None => {
                // The keys go where the match is.
                self.diff_at = to;
                self.area = Area::Diff;
            }
        }
    }

    /// The query changed: goes to the first match from where the keys are.
    pub(super) fn find_typed(&mut self, ctx: &Ctx) {
        if let Some(find) = &mut self.find {
            find.stale = true;
            if find.line {
                return;
            }
        }
        self.find_step(ctx, true);
    }

    /// Goes to the line typed: in the file, or the row of the diff nearest
    /// it in the new file.
    pub(super) fn go_to_line(&mut self) {
        let Some(number) =
            (self.find.as_ref()).and_then(|f| f.input.text().trim().parse::<u32>().ok())
        else {
            return;
        };
        if let Some(viewing) = &mut self.viewing {
            viewing.at = (number as usize)
                .saturating_sub(1)
                .min(viewing.lines().len().saturating_sub(1));
            return;
        }
        let Some(f) = self.selected else {
            return;
        };
        let Some(rows) = self.patch(f).and_then(Patch::rows) else {
            return;
        };
        let Some(row) = review::nearest_row(rows, number) else {
            return;
        };
        if let Some(at) = self.item_of_row(f, row) {
            self.diff_at = at;
            self.area = Area::Diff;
        }
    }

    /// The match gone to, as the bar counts it.
    pub(super) fn find_count(&self) -> Option<(usize, usize)> {
        let find = self.find.as_ref()?;
        (!find.line && !find.stale).then(|| (find.at.map_or(0, |a| a + 1), find.matches.len()))
    }
}
