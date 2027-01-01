//! A file opened from the file pickers, in the main pane: its text with
//! line numbers, read once as it opens, scrolled with the arrows, j k,
//! PageUp PageDown and g G. The line it was opened at is marked and in
//! view.

use std::cell::Cell;
use std::io::Read;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The most of a file read.
pub const MOST: u64 = 4 << 20;

/// What reading a file found.
#[derive(Debug, PartialEq, Eq)]
pub enum Text {
    Lines(Vec<String>),
    /// It holds a NUL: not text.
    Binary,
    Unreadable(String),
}

/// The lines of the file at `path`, at most [`MOST`] bytes of it.
pub fn read(path: &Path) -> Text {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return Text::Unreadable(e.to_string()),
    };
    let mut bytes = Vec::new();
    if let Err(e) = file.take(MOST).read_to_end(&mut bytes) {
        return Text::Unreadable(e.to_string());
    }
    if bytes.contains(&0) {
        return Text::Binary;
    }
    let text = String::from_utf8_lossy(&bytes);
    Text::Lines(text.lines().map(|l| l.replace('\t', "    ")).collect())
}

pub struct FileView {
    /// As the picker showed it: relative to its worktree.
    shown: String,
    path: PathBuf,
    text: Text,
    /// The line opened at, from 1.
    at: Option<usize>,
    /// The first line in view, from 0.
    top: Cell<usize>,
    /// The pane's height at the last draw, for paging.
    height: Cell<usize>,
}

impl FileView {
    /// Opens `shown`, under `root`, at line `at`.
    pub fn open(root: &Path, shown: &str, at: Option<usize>) -> Self {
        let path = root.join(shown);
        let text = read(&path);
        Self {
            shown: shown.to_owned(),
            path,
            text,
            at,
            top: Cell::new(at.map_or(0, |a| a.saturating_sub(5))),
            height: Cell::new(20),
        }
    }

    fn len(&self) -> usize {
        match &self.text {
            Text::Lines(lines) => lines.len(),
            _ => 0,
        }
    }

    fn scroll(&self, by: isize) {
        let max = self.len().saturating_sub(1);
        let to = (self.top.get() as isize + by).clamp(0, max as isize);
        self.top.set(to as usize);
    }
}

impl View for FileView {
    fn title(&self, _: &Ctx) -> String {
        match self.at {
            Some(at) => format!("{}:{at}", self.shown),
            None => self.shown.clone(),
        }
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        self.height.set(usize::from(area.height));
        let lines = match &self.text {
            Text::Lines(lines) => lines,
            Text::Binary => {
                let text = format!(" {} is binary", self.path.display());
                Paragraph::new(Span::styled(text, styles.muted())).render(area, buf);
                return;
            }
            Text::Unreadable(why) => {
                let text = format!(" Can't read {}: {why}", self.path.display());
                Paragraph::new(Span::styled(text, styles.muted())).render(area, buf);
                return;
            }
        };
        let width = lines.len().to_string().len().max(3);
        let shown: Vec<Line> = (lines.iter().enumerate())
            .skip(self.top.get())
            .take(usize::from(area.height))
            .map(|(i, text)| {
                let n = i + 1;
                let here = Some(n) == self.at;
                let number = if here {
                    styles.accent()
                } else {
                    styles.faint()
                };
                let body = if here { styles.strong() } else { styles.text() };
                Line::from(vec![
                    Span::styled(format!("{n:>width$} "), number),
                    Span::styled(text.clone(), body),
                ])
            })
            .collect();
        Paragraph::new(shown).render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let page = self.height.get().saturating_sub(2).max(1) as isize;
        if is(p, "down") || is(p, "j") {
            self.scroll(1);
        } else if is(p, "up") || is(p, "k") {
            self.scroll(-1);
        } else if is(p, "pagedown") || is(p, "space") || is(p, "ctrl-d") {
            self.scroll(page);
        } else if is(p, "pageup") || is(p, "ctrl-u") {
            self.scroll(-page);
        } else if is(p, "home") || is(p, "g") {
            self.top.set(0);
        } else if is(p, "end") || is(p, "shift-g") {
            self.top.set(self.len().saturating_sub(page as usize));
        } else if is(p, "escape") {
            out.ui(Ui::FocusSidebar);
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::testing::Parts;

    #[test]
    fn it_shows_the_file_at_its_line() {
        let dir = tempfile::tempdir().unwrap();
        let text: String = (1..=100).map(|n| format!("line {n}\n")).collect();
        std::fs::write(dir.path().join("a.txt"), text).unwrap();
        let view = FileView::open(dir.path(), "a.txt", Some(50));
        let parts = Parts::default();
        let ctx = parts.ctx();
        assert_eq!(view.title(&ctx), "a.txt:50");
        let screen =
            crate::pickers::list::tests::draw(30, 10, |area, buf| view.render(&ctx, area, buf));
        let lines: Vec<&str> = screen.lines().collect();
        assert!(lines[0].starts_with(" 46 line 46"), "{screen}");
        assert!(lines[4].starts_with(" 50 line 50"), "{screen}");
    }

    #[test]
    fn binary_and_missing_files_say_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b"), b"a\0b").unwrap();
        assert_eq!(read(&dir.path().join("b")), Text::Binary);
        assert!(matches!(read(&dir.path().join("c")), Text::Unreadable(_)));
    }
}
