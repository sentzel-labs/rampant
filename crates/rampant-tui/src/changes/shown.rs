//! How the diff shows, as the GUI panel's toolbar picks it
//! ([`ChangesPrefs`]): one file or every file in one scroll (`a`), side by
//! side when there is room (`|`), long lines wrapped or scrolled (`z`),
//! whitespace and test files hidden (`w` `T`), commits by turn (`t`).
//! The choices are kept in the `Workspace` topic's `display` blob, the
//! same blob and key the desktop app keeps them under, so both read the
//! same.
//!
//! Side by side, a row of the diff is a [`Pair`] of the file's rows: what
//! the keys and the comments do on it is done on its new line, else its
//! old.

use rampant_protocol::Action;
use rampant_view::changes::diff::DiffRows;
use rampant_view::changes::items::Item;
use rampant_view::changes::prefs::ChangesPrefs;
use rampant_view::changes::review::Pair;

use super::ChangesView;
use super::rows::Patch;
use crate::views::{Ctx, Out};

/// Narrower than this, the diff shows one column even side by side.
pub(super) const SPLIT_MIN: u16 = 90;
/// Narrower than this, lines wrap unless the user chose.
pub(super) const WRAP_BELOW: u16 = 60;

impl ChangesView {
    /// The choices as kept.
    pub(super) fn prefs(&self) -> ChangesPrefs {
        ChangesPrefs {
            all_files: self.all_files,
            split: self.split,
            wrap: self.wrap,
            ignore_whitespace: self.ignore_whitespace,
            hide_tests: self.hide_tests,
            by_turn: self.by_turn,
            ..self.kept_prefs
        }
    }

    /// Takes the choices kept in the `display` blob, as the panel opens.
    pub(super) fn read_prefs(&mut self, ctx: &Ctx) {
        let blob = ctx.sync.workspace().and_then(|w| w.display.clone());
        let prefs = ChangesPrefs::parse(blob.as_deref());
        self.kept_prefs = prefs;
        self.all_files = prefs.all_files;
        self.split = prefs.split;
        self.wrap = prefs.wrap;
        self.ignore_whitespace = prefs.ignore_whitespace;
        self.hide_tests = prefs.hide_tests;
        self.by_turn = prefs.by_turn;
    }

    /// Keeps the choices in the `display` blob, if they changed since
    /// they were read or kept.
    pub(super) fn keep_prefs(&mut self, ctx: &Ctx, out: &mut Out) {
        let prefs = self.prefs();
        if prefs == self.kept_prefs {
            return;
        }
        self.kept_prefs = prefs;
        let blob = ctx.sync.workspace().and_then(|w| w.display.clone());
        if let Some(display) = prefs.patch(blob.as_deref()) {
            out.act(Action::SetDisplayState { display });
        }
    }

    /// The diff shows side by side: chosen, and there is room.
    pub(super) fn splits(&self) -> bool {
        self.split && self.width.get() >= SPLIT_MIN
    }

    /// Long lines wrap: chosen, else in a narrow panel.
    pub(super) fn wraps(&self) -> bool {
        self.wrap.unwrap_or(self.width.get() < WRAP_BELOW)
    }

    /// The pairs of the rows of the file at `index`, side by side.
    pub(super) fn pairs_of(&self, index: usize) -> std::rc::Rc<Vec<Pair>> {
        match self.patch(index).and_then(Patch::rows) {
            Some(rows) => rows.pairs(),
            None => Default::default(),
        }
    }

    /// The file and the row an item of the diff stands for, if a line: a
    /// pair's new line, else its old.
    pub(super) fn line_of(&self, item: Item) -> Option<(usize, usize)> {
        let (f, row) = match item {
            Item::Row(f, row) => (f, row),
            Item::Pair(f, k) => {
                let pair = *self.pairs_of(f).get(k)?;
                (f, pair.new.or(pair.old)?)
            }
            _ => return None,
        };
        let rows = self.patch(f).and_then(Patch::rows)?;
        matches!(
            rows.rows().get(row),
            Some(rampant_view::changes::diff::Row::Line { .. })
        )
        .then_some((f, row))
    }

    /// The item row `row` of the file at `index` shows in.
    pub(super) fn item_of_row(&self, index: usize, row: usize) -> Option<usize> {
        let items = self.items();
        if let Some(at) = items.iter().position(|i| *i == Item::Row(index, row)) {
            return Some(at);
        }
        let pairs = self.pairs_of(index);
        let k = pairs
            .iter()
            .position(|p| p.old == Some(row) || p.new == Some(row))?;
        items.iter().position(|i| *i == Item::Pair(index, k))
    }

    /// The row a gap of the diff is: between hunks, or unchanged lines
    /// that can be shown.
    pub(super) fn gap_of(&self, item: Item) -> Option<(usize, usize)> {
        let (f, row) = match item {
            Item::Row(f, row) => (f, row),
            // A gap is a pair of itself.
            Item::Pair(f, k) => (f, self.pairs_of(f).get(k)?.old?),
            _ => return None,
        };
        let rows = self.patch(f).and_then(Patch::rows)?;
        matches!(
            rows.rows().get(row),
            Some(
                rampant_view::changes::diff::Row::Gap | rampant_view::changes::diff::Row::Hidden(_)
            )
        )
        .then_some((f, row))
    }

    /// The items of the file at `index`: its header, then its rows (or
    /// pairs), their comments and the one being written.
    pub(super) fn file_items(&self, f: usize, items: &mut Vec<Item>) {
        let Some(file) = self.files().get(f) else {
            return;
        };
        items.push(Item::Header(f));
        if self.ignore_whitespace && file.whitespace_only {
            items.push(Item::Whitespace(f));
            return;
        }
        let Some(Patch::Ready { rows, .. }) = self.patch(f) else {
            items.push(Item::Note(f));
            return;
        };
        let hunks = self.hunks_of(f).is_some();
        let cards = self.cards_on(f);
        let draft = self.draft_end(f);
        let starts = |row: usize| {
            hunks
                && rows
                    .hunk_of(row)
                    .is_some_and(|k| rows.hunk_start(k) == Some(row))
        };
        let under = |items: &mut Vec<Item>, ends: &dyn Fn(usize) -> bool| {
            items.extend(
                (cards.iter())
                    .filter(|(b, _)| ends(*b))
                    .map(|(_, id)| Item::Card(f, *id)),
            );
            if draft.is_some_and(ends) {
                items.push(Item::Draft(f));
            }
        };
        if self.splits() {
            for (k, pair) in rows.pairs().iter().copied().enumerate() {
                let first = pair.old.into_iter().chain(pair.new).min();
                if first.is_some_and(starts)
                    && let Some(k) = first.and_then(|r| rows.hunk_of(r))
                {
                    items.push(Item::Hunk(f, k));
                }
                items.push(Item::Pair(f, k));
                under(items, &|b| pair.old == Some(b) || pair.new == Some(b));
            }
            return;
        }
        for row in 0..rows.rows().len() {
            if starts(row)
                && let Some(k) = rows.hunk_of(row)
            {
                items.push(Item::Hunk(f, k));
            }
            items.push(Item::Row(f, row));
            under(items, &|b| b == row);
        }
    }

    /// Every file in one scroll: the selected file follows the keys, and
    /// the patches of the files coming into view are asked for.
    pub(super) fn follow_keys(&mut self, out: &mut Out) {
        if !self.all_files {
            return;
        }
        let items = self.items();
        let f = items.get(self.diff_at).map(|i| i.file());
        if let Some(f) = f.filter(|f| *f < self.files().len())
            && self.selected != Some(f)
        {
            self.selected = Some(f);
            self.reveal_selected();
        }
        let (top, height) = (self.top.get(), self.height.get());
        let from = top.min(self.diff_at);
        let near: Vec<usize> = (items.iter().skip(from).take(height * 2 + 1))
            .filter_map(|i| match i {
                Item::Note(f) => Some(*f),
                _ => None,
            })
            .collect();
        self.want_selected(out);
        for f in near {
            self.want(f, out);
        }
    }

    /// Toggles every file in one scroll, keeping the keys on the file.
    pub(super) fn toggle_all_files(&mut self, out: &mut Out) {
        let item = self.items().get(self.diff_at).copied();
        self.all_files = !self.all_files;
        let at = item.and_then(|i| self.items().iter().position(|j| *j == i));
        let header =
            (self.selected).and_then(|f| self.items().iter().position(|i| *i == Item::Header(f)));
        self.diff_at = at.or(header).unwrap_or(0);
        self.top.set(self.diff_at);
        self.follow_keys(out);
    }

    /// Toggles side by side, keeping the keys on their line.
    pub(super) fn toggle_split(&mut self) {
        let line = self
            .items()
            .get(self.diff_at)
            .and_then(|i| self.line_of(*i));
        self.split = !self.split;
        if let Some(at) = line.and_then(|(f, row)| self.item_of_row(f, row)) {
            self.diff_at = at;
        }
        self.mark = None;
    }

    pub(super) fn toggle_wrap(&mut self) {
        self.wrap = Some(!self.wraps());
    }

    /// Keeps the keys on the item they were on, at the same height, after
    /// what is drawn above it changed.
    pub(super) fn keep_place(&mut self, was: Option<Item>, offset: usize) {
        let Some(was) = was else {
            return;
        };
        if let Some(at) = self.items().iter().position(|i| *i == was) {
            self.diff_at = at;
            self.top.set(at.saturating_sub(offset));
        }
    }
}
