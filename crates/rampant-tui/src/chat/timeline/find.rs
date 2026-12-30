//! Find in the chat: the query's matches in the transcript's lines as
//! laid out, case-insensitive, stepped through in order.

use std::rc::Rc;

use unicode_width::UnicodeWidthStr;

use super::lines::{Lines, text_of};

/// A match: row `row`'s line `line`, `width` cells from cell `col`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub row: usize,
    pub line: usize,
    pub col: usize,
    pub width: usize,
}

#[derive(Debug, Default)]
pub struct Find {
    pub query: String,
    /// The rows or the query changed since the matches were found.
    pub stale: bool,
    matches: Vec<Match>,
    at: Option<usize>,
}

impl Find {
    /// Finds `query` in `rows`, keeping the current match's place.
    pub fn search(&mut self, query: &str, rows: &[Rc<Lines>]) {
        let was = self.current();
        self.matches.clear();
        self.stale = false;
        let needle = query.to_lowercase();
        if !needle.is_empty() {
            for (row, lines) in rows.iter().enumerate() {
                for (line, l) in lines.lines.iter().enumerate() {
                    let text = text_of(l);
                    let hay = text.to_lowercase();
                    // Lowercasing can change byte lengths; count cells in
                    // the lowered text, which reads the same width.
                    let mut from = 0;
                    while let Some(at) = hay[from..].find(&needle) {
                        let start = from + at;
                        self.matches.push(Match {
                            row,
                            line,
                            col: hay[..start].width(),
                            width: needle.width(),
                        });
                        from = start + needle.len().max(1);
                    }
                }
            }
        }
        self.at = match was {
            _ if self.matches.is_empty() => None,
            Some(m) => Some(
                (self.matches.iter())
                    .position(|n| (n.row, n.line, n.col) >= (m.row, m.line, m.col))
                    .unwrap_or(self.matches.len() - 1),
            ),
            // The newest first: the transcript is read from its end.
            None => Some(self.matches.len() - 1),
        };
    }

    /// The next match, or the one before, wrapping round.
    pub fn step(&mut self, forward: bool) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.at = Some(match (self.at, forward) {
            (None, _) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
    }

    /// Goes to the first match on row `row` or after it, if there is one.
    pub fn first_from(&mut self, row: usize) {
        if let Some(at) = self.matches.iter().position(|m| m.row >= row) {
            self.at = Some(at);
        }
    }

    pub fn current(&self) -> Option<Match> {
        self.matches.get(self.at?).copied()
    }

    /// The matches on row `row`'s line `line`.
    pub fn on(&self, row: usize, line: usize) -> impl Iterator<Item = Match> + '_ {
        (self.matches.iter())
            .filter(move |m| m.row == row && m.line == line)
            .copied()
    }

    /// "2 of 5", or "No matches".
    pub fn summary(&self) -> String {
        match (self.at, self.matches.len()) {
            _ if self.query.is_empty() => String::new(),
            (_, 0) => "No matches".into(),
            (Some(i), n) => format!("{} of {n}", i + 1),
            (None, n) => format!("{n} matches"),
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Style;

    use super::*;

    fn lines(texts: &[&str]) -> Rc<Lines> {
        let mut l = Lines::new(40);
        for t in texts {
            l.text(t, Style::new(), &[]);
        }
        Rc::new(l)
    }

    #[test]
    fn finds_and_steps_from_the_end() {
        let rows = [lines(&["Alpha beta"]), lines(&["gamma", "BETA beta"])];
        let mut find = Find {
            query: "beta".into(),
            ..Find::default()
        };
        find.search("beta", &rows);
        assert_eq!(find.summary(), "3 of 3");
        assert_eq!(
            find.current(),
            Some(Match {
                row: 1,
                line: 1,
                col: 5,
                width: 4
            })
        );
        find.step(true);
        assert_eq!(find.current().map(|m| m.row), Some(0));
        find.step(false);
        find.step(false);
        assert_eq!(find.summary(), "2 of 3");
        find.search("nothing", &rows);
        assert_eq!(find.summary(), "No matches");
    }
}
