//! File mode: a changed file whole and read-only in place of the diff, at
//! the line the diff was on, the lines the scope added marked and those
//! after lines it removed; a conflict's two sides told apart by their
//! markers ([`conflict::part`]); a picture drawn with the terminal's
//! graphics ([`crate::external::picture`]), Enter opening it in the
//! system's viewer; a Markdown file rendered as the chat renders a reply
//! ([`Rendered`]), `r` switching to its source and back, the choice
//! holding for the file while the panel is open. `o` or Esc goes back to
//! the diff where it was.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::Path;

use rampant_view::changes::conflict::{self, Part};
use rampant_view::changes::diff::{DiffRows, Row, Sign};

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
    /// It is a picture, which shows as one.
    pub picture: bool,
    /// The file's path here, which a picture is read from.
    pub full: std::path::PathBuf,
    /// The picture, decoded when it is first drawn.
    pub image: OnceCell<crate::external::picture::Picture>,
    /// A Markdown file's rendering, shown unless its source is.
    pub rendered: Option<Rendered>,
}

/// A Markdown file rendered: its top-level blocks, each with the line of
/// the source it starts on, drawn as lines for the width last drawn at.
pub struct Rendered {
    blocks: Vec<(u32, markup::Block)>,
    /// Shown, rather than the source.
    pub shown: bool,
    /// The first line in view.
    pub top: Cell<usize>,
    /// The lines as drawn, each with the source line its block starts on,
    /// and the width they were drawn to.
    drawn: RefCell<Option<(u16, Drawn)>>,
    /// The source line (from 0) whose block goes at the top once drawn.
    pending: Cell<Option<usize>>,
}

/// The rendered lines, each with the source line its block starts on.
pub type Drawn = std::rc::Rc<(Vec<ratatui::text::Line<'static>>, Vec<u32>)>;

impl Rendered {
    fn new(lines: &[String], at: usize) -> Self {
        let (blocks, _) = rampant_view::changes::rendered::parse(lines);
        Self {
            blocks,
            shown: true,
            top: Cell::new(0),
            drawn: RefCell::new(None),
            pending: Cell::new(Some(at)),
        }
    }

    /// The lines at `width`, drawn once for it.
    pub fn lines(&self, styles: &crate::style::Styles, width: u16) -> Drawn {
        if let Some((w, drawn)) = &*self.drawn.borrow()
            && *w == width
        {
            return drawn.clone();
        }
        let md = crate::chat::timeline::markdown::Md::new(styles);
        let mut out = crate::chat::timeline::lines::Lines::new(usize::from(width));
        let mut from = Vec::new();
        for (n, (line, block)) in self.blocks.iter().enumerate() {
            if n > 0 {
                out.blank();
            }
            md.block(block, &mut out, &[]);
            from.resize(out.len(), *line);
        }
        let drawn = std::rc::Rc::new((out.lines, from));
        *self.drawn.borrow_mut() = Some((width, drawn.clone()));
        if let Some(at) = self.pending.take() {
            self.show_source_line(at);
        }
        drawn
    }

    /// The source line, from 0, the line in view at the top is of.
    fn source_at(&self) -> Option<usize> {
        let drawn = self.drawn.borrow();
        let (_, drawn) = drawn.as_ref()?;
        let line = drawn.1.get(self.top.get())?;
        Some((*line as usize).saturating_sub(1))
    }

    /// Puts the block source line `at` (from 0) is in at the top.
    fn show_source_line(&self, at: usize) {
        let drawn = self.drawn.borrow();
        let Some((_, drawn)) = drawn.as_ref() else {
            return;
        };
        let line = at as u32 + 1;
        let block = (self.blocks.iter().rev())
            .find(|(start, _)| *start <= line)
            .map_or(1, |(start, _)| *start);
        self.top
            .set(drawn.1.iter().position(|l| *l == block).unwrap_or(0));
    }

    /// Scrolls `by` lines, within those drawn.
    pub fn step(&self, by: isize) {
        let len = (self.drawn.borrow().as_ref()).map_or(0, |(_, d)| d.0.len());
        let max = len.saturating_sub(1) as isize;
        self.top
            .set((self.top.get() as isize + by).clamp(0, max.max(0)) as usize);
    }
}

impl Viewing {
    pub fn open(root: &Path, path: &str, rows: Option<&Rows>, line: Option<u32>) -> Self {
        let picture = crate::external::picture::is_picture(path);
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
        let rendered = (rampant_view::changes::rendered::is_markdown(Path::new(path)))
            .then(|| match &text {
                Text::Lines(lines) => Some(Rendered::new(lines, at)),
                _ => None,
            })
            .flatten();
        Self {
            path: path.to_owned(),
            text,
            rows: whole,
            marks,
            at,
            top: Cell::new(at.saturating_sub(5)),
            picture,
            full: root.join(path),
            image: OnceCell::new(),
            rendered,
        }
    }

    /// The Markdown file shows rendered.
    pub fn rendering(&self) -> Option<&Rendered> {
        self.rendered.as_ref().filter(|r| r.shown)
    }

    /// Shows a Markdown file's source in place of its rendering, or its
    /// rendering again, at the same part of it. Returns whether it is one.
    pub fn switch(&mut self) -> bool {
        let Some(rendered) = &mut self.rendered else {
            return false;
        };
        match rendered.shown {
            true => {
                if let Some(at) = rendered.source_at() {
                    self.at = at;
                    self.top.set(at);
                }
            }
            false => match rendered.drawn.borrow().is_some() {
                true => rendered.show_source_line(self.at),
                false => rendered.pending.set(Some(self.at)),
            },
        }
        rendered.shown = !rendered.shown;
        true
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
        let at = self
            .items()
            .get(self.diff_at)
            .and_then(|i| self.line_of(*i));
        let line = match at {
            Some((_, row)) => rows.and_then(|rows| match rows.rows().get(row) {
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
        let mut viewing = Viewing::open(root, &file.path, rows, line);
        // Rendered unless its source was chosen.
        if let Some(rendered) = &mut viewing.rendered {
            rendered.shown = !self.sources.contains(&file.path);
        }
        self.viewing = Some(viewing);
        if let Some(find) = &mut self.find {
            find.stale = true;
        }
    }

    /// Opens on `path`, relative to the worktree, whole at `line`, as a
    /// chat's citation of it opens the panel.
    pub fn at_file(mut self, path: &str, line: Option<u32>) -> Self {
        let root = Path::new(&self.worktree.path);
        self.viewing = Some(Viewing::open(root, path, None, line));
        self
    }

    pub(super) fn close_whole(&mut self) {
        self.viewing = None;
        if let Some(find) = &mut self.find {
            find.stale = true;
        }
    }
}
