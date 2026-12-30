//! A file's diff as rows: the sign of each line, the hunks it came in,
//! and what the review and the panel's other parts ask of them
//! ([`DiffRows`]). A front end keeps the rows with what it draws them with.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Same,
    Added,
    Removed,
}

/// Part of an edit: its lines, and where it starts in the old and the new
/// file if known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub start: Option<(u32, u32)>,
    pub lines: Vec<(Sign, String)>,
}

/// The hunks of a unified diff whose hunks say where they are.
pub fn patch_hunks(patch: &[rampant_model::Hunk]) -> Vec<Hunk> {
    (patch.iter())
        .map(|hunk| Hunk {
            start: Some((hunk.old_start, hunk.new_start)),
            lines: (hunk.lines.iter())
                // `\ No newline at end of file` is no line.
                .filter(|line| !line.starts_with('\\'))
                .map(|line| {
                    let sign = match line.as_bytes().first() {
                        Some(b'+') => Sign::Added,
                        Some(b'-') => Sign::Removed,
                        _ => Sign::Same,
                    };
                    (sign, line.get(1..).unwrap_or("").to_owned())
                })
                .collect(),
        })
        .collect()
}

/// One row of a diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Between hunks.
    Gap,
    /// Unchanged lines that can be shown.
    Hidden(Hidden),
    Line {
        sign: Sign,
        /// The new file's line, or the old file's for a removed line.
        number: Option<u32>,
        /// Which side's text the line is in: the new file's, or for a
        /// removed line the old file's.
        new: bool,
        range: Range<usize>,
        /// Its line in the old file and in the new, where it is in them and
        /// the hunk says where that is: a removed line has no new one, an
        /// added line no old one.
        at: (Option<u32>, Option<u32>),
        /// The hunk it is in, by its order in the edit.
        hunk: usize,
        /// The new file's line a click on it opens the file at, where the
        /// hunk says: its own, or for a removed line the one now where it
        /// was.
        line: Option<u32>,
    },
}

/// `count` unchanged lines not shown, from line `old` of the old file and
/// line `new` of the new one on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hidden {
    pub old: u32,
    pub new: u32,
    pub count: u32,
}

/// A file's diff, as comments and the panel read it: its rows, each line's
/// text, and its blocks of replaced lines side by side.
pub trait DiffRows {
    fn rows(&self) -> &[Row];

    /// Row `row`'s text, without its sign.
    fn text(&self, row: usize) -> Option<&str>;

    /// The rows of the block of removed and then added lines that starts at
    /// `row` side by side, removed ones and added ones, either missing;
    /// `None` if none starts there.
    fn beside(&self, row: usize) -> Option<impl Iterator<Item = (Option<usize>, Option<usize>)>>;
}

impl<T: DiffRows + ?Sized> DiffRows for Box<T> {
    fn rows(&self) -> &[Row] {
        (**self).rows()
    }

    fn text(&self, row: usize) -> Option<&str> {
        (**self).text(row)
    }

    fn beside(&self, row: usize) -> Option<impl Iterator<Item = (Option<usize>, Option<usize>)>> {
        (**self).beside(row)
    }
}
