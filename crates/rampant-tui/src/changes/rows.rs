//! A file's patch as the panel keeps it: its rows
//! ([`rampant_view::changes::diff::Row`]) with their text, which the
//! review's helpers read through [`DiffRows`], and why there is no diff
//! when there isn't one.

use std::ops::Range;
use std::rc::Rc;

use rampant_protocol::FilePatch;
use rampant_view::changes::acting::Source;
use rampant_view::changes::diff::{self, DiffRows, Hunk, Row, Sign};

/// A file's rows and their text, as the GUI's prepared diff keeps them:
/// each line's text in the side it is of, an unchanged line in the new.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    rows: Vec<Row>,
    /// The old side's text and the new side's, a line each.
    sides: [String; 2],
    /// Where each hunk starts in the old and the new file.
    pub starts: Vec<Option<(u32, u32)>>,
    pub added: usize,
    pub removed: usize,
}

impl Rows {
    /// The rows of `hunks`, a gap between each two.
    pub fn new(hunks: &[Hunk]) -> Self {
        let mut out = Self {
            starts: hunks.iter().map(|h| h.start).collect(),
            ..Self::default()
        };
        for (i, hunk) in hunks.iter().enumerate() {
            if i > 0 {
                out.rows.push(Row::Gap);
            }
            let (mut old, mut new) = hunk.start.unwrap_or_default();
            let known = hunk.start.is_some();
            for (sign, text) in &hunk.lines {
                let number = match sign {
                    Sign::Removed => old,
                    _ => new,
                };
                match sign {
                    Sign::Added => out.added += 1,
                    Sign::Removed => out.removed += 1,
                    Sign::Same => {}
                }
                if *sign != Sign::Added {
                    old += 1;
                }
                if *sign != Sign::Removed {
                    new += 1;
                }
                let mut range: Range<usize> = 0..0;
                for (side, kept) in out.sides.iter_mut().enumerate() {
                    let wanted = match sign {
                        Sign::Same => true,
                        Sign::Added => side == 1,
                        Sign::Removed => side == 0,
                    };
                    if wanted {
                        range = kept.len()..kept.len() + text.len();
                        kept.push_str(text);
                        kept.push('\n');
                    }
                }
                let (was, is) = (
                    old - u32::from(*sign != Sign::Added),
                    new - u32::from(*sign != Sign::Removed),
                );
                out.rows.push(Row::Line {
                    sign: *sign,
                    number: known.then_some(number),
                    new: *sign != Sign::Removed,
                    range,
                    at: match (known, sign) {
                        (false, _) => (None, None),
                        (true, Sign::Added) => (None, Some(is)),
                        (true, Sign::Removed) => (Some(was), None),
                        (true, Sign::Same) => (Some(was), Some(is)),
                    },
                    hunk: i,
                    line: known.then_some(match sign {
                        Sign::Removed => new,
                        _ => is,
                    }),
                });
            }
        }
        out
    }

    /// A whole file's lines as one hunk of unchanged lines, for what reads
    /// a file through its rows (the sides of a conflict).
    pub fn whole(lines: &[String]) -> Self {
        Self::new(&[Hunk {
            start: Some((1, 1)),
            lines: lines.iter().map(|l| (Sign::Same, l.clone())).collect(),
        }])
    }

    /// The hunk row `row` is in.
    pub fn hunk_of(&self, row: usize) -> Option<usize> {
        match self.rows.get(row)? {
            Row::Line { hunk, .. } => Some(*hunk),
            _ => None,
        }
    }

    /// The first row of hunk `k`.
    pub fn hunk_start(&self, k: usize) -> Option<usize> {
        (self.rows.iter()).position(|r| matches!(r, Row::Line { hunk, .. } if *hunk == k))
    }

    /// The end of the block of removed then added lines at `row`, if a
    /// removed line starts one there.
    fn block_at(&self, row: usize) -> Option<(usize, usize, usize)> {
        let sign = |r: usize| match self.rows.get(r) {
            Some(Row::Line { sign, .. }) => Some(*sign),
            _ => None,
        };
        if sign(row) != Some(Sign::Removed) || (row > 0 && sign(row - 1) == Some(Sign::Removed)) {
            return None;
        }
        let mut end = row;
        while sign(end) == Some(Sign::Removed) {
            end += 1;
        }
        let added = end;
        while sign(end) == Some(Sign::Added) {
            end += 1;
        }
        (added < end).then_some((row, added, end))
    }
}

impl DiffRows for Rows {
    fn rows(&self) -> &[Row] {
        &self.rows
    }

    fn text(&self, row: usize) -> Option<&str> {
        let Some(Row::Line { new, range, .. }) = self.rows.get(row) else {
            return None;
        };
        self.sides[usize::from(*new)].get(range.clone())
    }

    fn beside(&self, row: usize) -> Option<impl Iterator<Item = (Option<usize>, Option<usize>)>> {
        let (removed, added, end) = self.block_at(row)?;
        let (olds, news) = (added - removed, end - added);
        Some((0..olds.max(news)).map(move |k| {
            (
                (k < olds).then_some(removed + k),
                (k < news).then_some(added + k),
            )
        }))
    }
}

/// A file's patch, as far as the panel has it.
#[derive(Clone)]
pub enum Patch {
    Ready {
        rows: Rows,
        /// Per hunk, the line git says it is in; empty where none is.
        within: Vec<String>,
        /// Lines past what a patch keeps were cut off.
        cut: bool,
        /// The files changed since it was read: it is read again when it
        /// next shows, and shown as it was meanwhile.
        stale: bool,
        /// It as rampantd gave it, of uncommitted changes with whitespace
        /// shown, whose hunks can be discarded.
        source: Option<Rc<Source>>,
    },
    /// Why there is no diff to show.
    Note(String),
}

impl Patch {
    /// `patch` ready to draw, as the GUI's panel says of one with no diff.
    pub fn of(patch: &FilePatch) -> Self {
        match patch {
            FilePatch::Hunks {
                hunks,
                within,
                truncated,
                ..
            } => Patch::Ready {
                rows: Rows::new(&diff::patch_hunks(hunks)),
                within: within.clone(),
                cut: *truncated,
                stale: false,
                source: None,
            },
            FilePatch::Binary {} => Patch::Note("A binary file: its changes aren't shown.".into()),
            FilePatch::TooLarge {} => Patch::Note("Its changes are too large to show.".into()),
            FilePatch::Unchanged {} => {
                Patch::Note("Its content is the same; only its mode or path changed.".into())
            }
        }
    }

    pub fn rows(&self) -> Option<&Rows> {
        match self {
            Patch::Ready { rows, .. } => Some(rows),
            Patch::Note(_) => None,
        }
    }

    pub fn is_current(&self) -> bool {
        match self {
            Patch::Ready { stale, .. } => !stale,
            Patch::Note(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_view::changes::review;

    fn hunk(start: (u32, u32), lines: &[&str]) -> Hunk {
        let sign = |l: &str| match l.as_bytes()[0] {
            b'+' => Sign::Added,
            b'-' => Sign::Removed,
            _ => Sign::Same,
        };
        Hunk {
            start: Some(start),
            lines: (lines.iter())
                .map(|l| (sign(l), l[1..].to_owned()))
                .collect(),
        }
    }

    #[test]
    fn rows_number_their_lines_on_each_side_with_a_gap_between_hunks() {
        let rows = Rows::new(&[
            hunk((1, 1), &[" a", "-b", "+B", " c"]),
            hunk((10, 10), &["+new"]),
        ]);
        let lines: Vec<_> = (0..rows.rows().len())
            .map(|r| review::line(&rows, r).map(|l| (l.old, l.new, l.text)))
            .collect();
        assert_eq!(
            lines,
            [
                Some((Some(1), Some(1), "a")),
                Some((Some(2), None, "b")),
                Some((None, Some(2), "B")),
                Some((Some(3), Some(3), "c")),
                None,
                Some((None, Some(10), "new")),
            ]
        );
        assert_eq!((rows.added, rows.removed), (2, 1));
        assert_eq!(rows.hunk_start(1), Some(5));
    }

    #[test]
    fn a_replaced_block_pairs_its_removed_lines_with_its_added_ones() {
        let rows = Rows::new(&[hunk((1, 1), &["-a", "-b", "+A", " c"])]);
        let pairs = review::pairs(&rows);
        assert_eq!(
            pairs,
            [
                review::Pair {
                    old: Some(0),
                    new: Some(2)
                },
                review::Pair {
                    old: Some(1),
                    new: None
                },
                review::Pair {
                    old: Some(3),
                    new: Some(3)
                },
            ]
        );
    }
}
