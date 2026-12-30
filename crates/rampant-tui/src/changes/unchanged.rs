//! The unchanged lines around a file's hunks, as the GUI panel's
//! `unchanged.rs` shows them: a row says how many there are, Enter on it
//! shows [`STEP`] of them (those next to the change after it, else before
//! it) and `E` all of them.
//!
//! A patch names the two versions it compares ([`PatchEnds`]), and
//! rampantd answers lines of those versions only
//! ([`FetchReq::UnchangedLines`]), so what is shown never mixes with
//! another. The lines shown are kept by their number in the old file and
//! stay when the patch is read again comparing the same versions
//! ([`Patch::keeping`]).

use std::ops::Range;

use rampant_protocol::{FetchBody, FetchError, FetchReq};
use rampant_view::changes::diff::{DiffRows, Hidden, Row};
use rampant_view::changes::items::Item;
use rampant_view::changes::reading;

use super::ChangesView;
use super::rows::{Patch, Rows};
use crate::views::Out;

/// Lines Enter shows.
pub(super) const STEP: u32 = 20;

/// The lines of a hidden row `which` shows, by their numbers in the old
/// file: with a change after it, the last ones over it, else the first.
fn range(lines: Hidden, after: bool, all: bool) -> Range<u32> {
    let (start, end) = (lines.old, lines.old + lines.count);
    match () {
        _ if all || lines.count <= STEP => start..end,
        _ if after => end - STEP..end,
        _ => start..start + STEP,
    }
}

impl ChangesView {
    /// The unchanged lines `item` stands for: its file, the lines and
    /// whether a change comes after them.
    pub(super) fn hidden_in(&self, item: Item) -> Option<(usize, Hidden, bool)> {
        let (f, row) = self.gap_of(item)?;
        let rows = self.patch(f).and_then(Patch::rows)?;
        match rows.rows().get(row)? {
            Row::Hidden(lines) => Some((f, *lines, row + 1 < rows.rows().len())),
            _ => None,
        }
    }

    /// Shows the unchanged lines `item` stands for: [`STEP`] of them, or
    /// `all`.
    pub(super) fn expand(&mut self, item: Item, all: bool, out: &mut Out) {
        let Some((f, lines, after)) = self.hidden_in(item) else {
            return;
        };
        let Some(req) = self.lines_want(f, range(lines, after, all)) else {
            return;
        };
        if !self.reads.is_asked(&req) {
            self.ask_lines(req, out);
        }
    }

    /// What asks for `lines` of the old version of the file at `index`.
    fn lines_want(&self, index: usize, lines: Range<u32>) -> Option<FetchReq> {
        let file = self.files().get(index)?;
        let Some(Patch::Ready {
            ends: Some(ends), ..
        }) = self.patch(index)
        else {
            return None;
        };
        Some(FetchReq::UnchangedLines {
            worktree: self.worktree.clone(),
            scope: self.scope.clone(),
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            ignore_whitespace: self.ignore_whitespace,
            ends: ends.clone(),
            start: lines.start,
            count: lines.end - lines.start,
        })
    }

    /// The lines asked for came: they show if the file's patch still
    /// compares the versions they are of.
    pub(super) fn lines_came(&mut self, req: &FetchReq, body: &Result<FetchBody, FetchError>) {
        let FetchReq::UnchangedLines {
            path, ends, start, ..
        } = req
        else {
            return;
        };
        let Ok(FetchBody::UnchangedLines { lines }) = body else {
            return;
        };
        let Some(Patch::Ready {
            rows,
            hunks,
            ends: Some(now),
            shown,
            ..
        }) = self.patches.get_mut(path)
        else {
            return;
        };
        if now != ends {
            return;
        }
        for (k, text) in lines.iter().enumerate() {
            shown.insert(start + k as u32, text.clone());
        }
        let Some(laid) = Rows::laid(hunks, ends, shown) else {
            return;
        };
        let old = std::mem::replace(rows, laid);
        let new = rows.clone();
        let carried = reading::carry(&old, &new);
        self.follow(path, &old, &new, &carried);
    }
}

/// How many unchanged lines a hidden row stands for, as it says.
pub(super) fn says(lines: Hidden) -> String {
    match lines.count {
        1 => "1 unchanged line".to_owned(),
        n => format!("{n} unchanged lines"),
    }
}

/// The versions a patch compares, for tests that build one.
#[cfg(test)]
pub(super) fn ends(old: &str, new: &str, after: u32) -> rampant_protocol::PatchEnds {
    rampant_protocol::PatchEnds {
        old: old.into(),
        new: new.into(),
        after,
    }
}
