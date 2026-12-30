//! File mode: a changed file whole and read-only in place of the diff, at
//! the line the diff was on, the lines the scope added marked and those
//! after lines it removed; a conflict's two sides told apart by their
//! markers ([`conflict::part`]); an image as a line saying so. `o` or Esc
//! goes back to the diff where it was.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;

use rampant_view::changes::conflict::{self, Part};
use rampant_view::changes::diff::{DiffRows, Row, Sign};
use rampant_view::changes::items::Item;

use super::ChangesView;
use super::rows::{Patch, Rows};
use crate::pickers::viewer::{self, Text};

/// What the scope did to a line of the file now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Added,
    /// Lines were removed above it.
    After,
}

/// Extensions of the pictures the GUI shows as pictures, which the TUI
/// names instead.
const PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "avif", "svg",
];

pub(super) struct Viewing {
    /// Relative to the worktree.
    pub path: String,
    pub text: Text,
    /// The file as rows, to read a conflict's sides from.
    rows: Option<Rows>,
    pub marks: HashMap<u32, Mark>,
    /// The line the keys are on, from 0, and the first in view.
    pub at: usize,
    pub top: Cell<usize>,
    /// It is a picture, which shows as a line.
    pub picture: bool,
}

impl Viewing {
    pub fn open(root: &Path, path: &str, rows: Option<&Rows>, line: Option<u32>) -> Self {
        let extension =
            (path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())).unwrap_or_default();
        let picture = PICTURES.contains(&extension.as_str());
        let text = match picture {
            true => Text::Lines(Vec::new()),
            false => viewer::read(&root.join(path)),
        };
        let mut marks = HashMap::new();
        if let Some(rows) = rows {
            for row in rows.rows() {
                if let Row::Line {
                    sign,
                    line: Some(n),
                    ..
                } = row
                {
                    match sign {
                        Sign::Added => {
                            marks.insert(*n, Mark::Added);
                        }
                        Sign::Removed => {
                            marks.entry(*n).or_insert(Mark::After);
                        }
                        Sign::Same => {}
                    }
                }
            }
        }
        let whole = match &text {
            Text::Lines(lines) => Some(Rows::whole(lines)),
            _ => None,
        };
        let at = line.map_or(0, |n| (n as usize).saturating_sub(1));
        Self {
            path: path.to_owned(),
            text,
            rows: whole,
            marks,
            at,
            top: Cell::new(at.saturating_sub(5)),
            picture,
        }
    }

    pub fn lines(&self) -> &[String] {
        match &self.text {
            Text::Lines(lines) => lines,
            _ => &[],
        }
    }

    /// What line `at` (from 0) is of a conflict, if it is in one.
    pub fn part(&self, at: usize) -> Option<Part> {
        conflict::part(self.rows.as_ref()?, at)
    }

    pub fn step(&mut self, by: isize) {
        let max = self.lines().len().saturating_sub(1) as isize;
        self.at = (self.at as isize + by).clamp(0, max.max(0)) as usize;
    }
}

impl ChangesView {
    /// Shows the selected file whole, at the line the diff is on.
    pub(super) fn open_whole(&mut self) {
        let Some(f) = self.selected else {
            return;
        };
        let Some(file) = self.files().get(f) else {
            return;
        };
        let rows = self.patch(f).and_then(Patch::rows);
        let line = match self.items().get(self.diff_at) {
            Some(Item::Row(_, row)) => rows.and_then(|rows| match rows.rows().get(*row) {
                Some(Row::Line { line, .. }) => *line,
                _ => None,
            }),
            _ => None,
        };
        let line = line.or_else(|| {
            rows.and_then(|rows| {
                rows.rows().iter().find_map(|r| match r {
                    Row::Line { sign, line, .. } if *sign != Sign::Same => *line,
                    _ => None,
                })
            })
        });
        let root = Path::new(&self.worktree.path);
        self.viewing = Some(Viewing::open(root, &file.path, rows, line));
        if let Some(find) = &mut self.find {
            find.stale = true;
        }
    }

    pub(super) fn close_whole(&mut self) {
        self.viewing = None;
        if let Some(find) = &mut self.find {
            find.stale = true;
        }
    }
}
