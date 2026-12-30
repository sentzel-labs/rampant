//! A file's patch as the panel keeps it: its rows
//! ([`rampant_view::changes::diff::Row`]) with their text, which the
//! review's helpers read through [`DiffRows`], and why there is no diff
//! when there isn't one.

use std::ops::Range;
use std::rc::Rc;

use rampant_protocol::{FilePatch, PatchEnds};
use rampant_view::changes::acting::Source;
use rampant_view::changes::diff::{self, DiffRows, Hidden, Hunk, Row, Sign};
use rampant_view::changes::review;

/// Unchanged lines shown, by their number in the old file.
pub type Shown = std::collections::BTreeMap<u32, String>;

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
    /// The rows side by side, worked out once.
    pairs: PairsOnce,
}

/// [`Rows::pairs`], kept: rows that are alike are alike whether worked
/// out or not.
#[derive(Clone, Debug, Default)]
struct PairsOnce(std::cell::OnceCell<Rc<Vec<review::Pair>>>);

impl PartialEq for PairsOnce {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for PairsOnce {}

/// What [`Rows`] are laid out of, from the top.
enum Piece<'a> {
    /// Between hunks whose lines between aren't known.
    Gap,
    /// Unchanged lines that can be shown.
    Hidden(Hidden),
    Line {
        sign: Sign,
        text: &'a str,
        /// The old file's line and the new file's at it, before it.
        at: (u32, u32),
        /// The hunk of the patch it is in, or is next to.
        hunk: usize,
        /// The hunk says where it is.
        known: bool,
    },
}

/// The lines of `hunk`, the patch's `k`th, from where it starts.
fn hunk_pieces<'a>(hunk: &'a Hunk, k: usize, out: &mut Vec<Piece<'a>>) {
    let (mut old, mut new) = hunk.start.unwrap_or_default();
    let known = hunk.start.is_some();
    for (sign, text) in &hunk.lines {
        out.push(Piece::Line {
            sign: *sign,
            text,
            at: (old, new),
            hunk: k,
            known,
        });
        if *sign != Sign::Added {
            old += 1;
        }
        if *sign != Sign::Removed {
            new += 1;
        }
    }
}

impl Rows {
    /// The rows of `hunks`, a gap between each two.
    pub fn new(hunks: &[Hunk]) -> Self {
        let mut pieces = Vec::new();
        for (i, hunk) in hunks.iter().enumerate() {
            if i > 0 {
                pieces.push(Piece::Gap);
            }
            hunk_pieces(hunk, i, &mut pieces);
        }
        Self::of(hunks, pieces)
    }

    /// The rows of `hunks` with the unchanged lines around them: those
    /// `shown`, by their number in the old file, as lines, the rest as
    /// rows that stand for them ([`Row::Hidden`]); none if the hunks
    /// don't tell what is between them. The lines shown are part of the
    /// hunk before them, or the first, so a hunk's rows start where its
    /// own lines do.
    pub fn laid(hunks: &[Hunk], ends: &PatchEnds, shown: &Shown) -> Option<Self> {
        let mut pieces = Vec::new();
        // The next line of each file.
        let (mut old, mut new) = (1u32, 1u32);
        let unchanged = |pieces: &mut Vec<Piece<'_>>, (old, new): (u32, u32), end: u32, k| {
            let mut at = old;
            let hide = |pieces: &mut Vec<Piece<'_>>, from: u32, to: u32| {
                if from < to {
                    pieces.push(Piece::Hidden(Hidden {
                        old: from,
                        new: new + (from - old),
                        count: to - from,
                    }));
                }
            };
            for (&line, _) in shown.range(old..end.max(old)) {
                hide(pieces, at, line);
                pieces.push(Piece::Line {
                    sign: Sign::Same,
                    text: "",
                    at: (line, new + (line - old)),
                    hunk: k,
                    known: true,
                });
                at = line + 1;
            }
            hide(pieces, at, end);
        };
        for (k, hunk) in hunks.iter().enumerate() {
            let count = |not: Sign| hunk.lines.iter().filter(|(s, _)| *s != not).count() as u32;
            let (olds, news) = (count(Sign::Added), count(Sign::Removed));
            // A side with no lines starts at the line before it.
            let (at_old, at_new) = hunk.start?;
            let to_old = at_old + u32::from(olds == 0);
            let to_new = at_new + u32::from(news == 0);
            if to_old.checked_sub(old)? != to_new.checked_sub(new)? {
                return None;
            }
            unchanged(&mut pieces, (old, new), to_old, k.saturating_sub(1));
            hunk_pieces(hunk, k, &mut pieces);
            (old, new) = (to_old + olds, to_new + news);
        }
        let last = hunks.len().saturating_sub(1);
        unchanged(&mut pieces, (old, new), old + ends.after, last);
        // The lines shown have their text from `shown`.
        let texts: Vec<Option<&str>> = (pieces.iter())
            .map(|p| match p {
                Piece::Line {
                    sign: Sign::Same,
                    text: "",
                    at: (line, _),
                    known: true,
                    ..
                } => shown.get(line).map(String::as_str),
                _ => None,
            })
            .collect();
        for (piece, text) in pieces.iter_mut().zip(texts) {
            if let (Piece::Line { text: t, .. }, Some(text)) = (piece, text) {
                *t = text;
            }
        }
        Some(Self::of(hunks, pieces))
    }

    fn of(hunks: &[Hunk], pieces: Vec<Piece<'_>>) -> Self {
        let mut out = Self {
            starts: hunks.iter().map(|h| h.start).collect(),
            ..Self::default()
        };
        for piece in pieces {
            let (sign, text, (was, is), hunk, known) = match piece {
                Piece::Gap => {
                    out.rows.push(Row::Gap);
                    continue;
                }
                Piece::Hidden(hidden) => {
                    out.rows.push(Row::Hidden(hidden));
                    continue;
                }
                Piece::Line {
                    sign,
                    text,
                    at,
                    hunk,
                    known,
                } => (sign, text, at, hunk, known),
            };
            match sign {
                Sign::Added => out.added += 1,
                Sign::Removed => out.removed += 1,
                Sign::Same => {}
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
            out.rows.push(Row::Line {
                sign,
                number: known.then_some(match sign {
                    Sign::Removed => was,
                    _ => is,
                }),
                new: sign != Sign::Removed,
                range,
                at: match (known, sign) {
                    (false, _) => (None, None),
                    (true, Sign::Added) => (None, Some(is)),
                    (true, Sign::Removed) => (Some(was), None),
                    (true, Sign::Same) => (Some(was), Some(is)),
                },
                hunk,
                line: known.then_some(is),
            });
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

    /// The rows side by side ([`review::pairs`]).
    pub fn pairs(&self) -> Rc<Vec<review::Pair>> {
        (self.pairs.0)
            .get_or_init(|| Rc::new(review::pairs(self)))
            .clone()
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
#[allow(clippy::large_enum_variant)]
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
        /// Its own hunks, which the unchanged lines shown go around.
        hunks: Rc<Vec<Hunk>>,
        /// The versions it compares, to ask for the lines between its
        /// hunks; none when there are none to ask for.
        ends: Option<PatchEnds>,
        /// The unchanged lines shown.
        shown: Shown,
    },
    /// Why there is no diff to show.
    Note(String),
}

impl Patch {
    /// `patch` ready to draw, as the GUI's panel says of one with no diff,
    /// with the unchanged lines `was` showed where `patch` compares the
    /// same versions: they are the old file's, but for their whitespace
    /// where that isn't compared.
    pub fn keeping(patch: &FilePatch, was: Option<&Patch>, ignore_whitespace: bool) -> Self {
        match patch {
            FilePatch::Hunks {
                hunks,
                within,
                truncated,
                ends,
                ..
            } => {
                let hunks = Rc::new(diff::patch_hunks(hunks));
                let shown = match (was, ends) {
                    (
                        Some(Patch::Ready {
                            ends: Some(was),
                            shown,
                            ..
                        }),
                        Some(ends),
                    ) if was.old == ends.old && (!ignore_whitespace || was.new == ends.new) => {
                        shown.clone()
                    }
                    _ => Shown::new(),
                };
                let laid = (ends.as_ref()).and_then(|e| Rows::laid(&hunks, e, &shown));
                Patch::Ready {
                    rows: laid.unwrap_or_else(|| Rows::new(&hunks)),
                    within: within.clone(),
                    cut: *truncated,
                    stale: false,
                    source: None,
                    hunks,
                    ends: ends.clone(),
                    shown,
                }
            }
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
