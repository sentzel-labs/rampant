//! Find in a terminal: the shim searches its scrollback and screen, as
//! only it has every line ([`Viewer::find`]); the bar asks again as the
//! query changes and holds the latest answer's matches, oldest first. ↵
//! steps to the next older match and ⇧↵ (or ↓) to the next newer one,
//! wrapping; a new answer starts at the newest match at or above the
//! view's bottom, as the desktop's find bar does.

use rampant_client::terminal::{FindMatch, FindQuery, Found, MAX_FIND_QUERY, Viewer};
use rampant_shim_protocol::Rgb;
use rampant_terminal_model::viewport::LineId;

use super::render::Mark;

#[derive(Debug, Default)]
pub struct Find {
    pub query: String,
    /// The ID of the latest query sent.
    asked: u64,
    pub matches: Vec<FindMatch>,
    pub current: Option<usize>,
    pub error: Option<String>,
    pub truncated: bool,
}

impl Find {
    /// Asks the shim for the query's matches, or forgets them for none.
    pub fn ask(&mut self, viewer: Option<&Viewer>) {
        self.asked += 1;
        self.error = None;
        if self.query.is_empty() {
            self.matches.clear();
            self.current = None;
            return;
        }
        let Some(viewer) = viewer else {
            return;
        };
        let mut query = self.query.clone();
        while query.len() > MAX_FIND_QUERY {
            query.pop();
        }
        let sent = viewer.find(FindQuery {
            id: self.asked,
            query,
            regex: false,
            case_sensitive: false,
        });
        if let Err(e) = sent {
            self.error = Some(e.to_string());
        }
    }

    /// Takes the shim's answer; returns the match to show, if it is the
    /// latest question's and has one. `bottom` is the view's bottom line.
    pub fn found(&mut self, found: Found, bottom: u64) -> Option<FindMatch> {
        if found.id != self.asked || self.query.is_empty() {
            return None;
        }
        self.error = found.error;
        self.truncated = found.truncated;
        self.matches = found.matches;
        self.current = (self.matches.iter())
            .rposition(|m| m.start_line <= bottom)
            .or_else(|| self.matches.len().checked_sub(1));
        self.current.map(|i| self.matches[i])
    }

    /// Steps to the next older match, or newer; wraps.
    pub fn step(&mut self, older: bool) -> Option<FindMatch> {
        let n = self.matches.len();
        if n == 0 {
            return None;
        }
        let i = match self.current {
            None => n - 1,
            Some(i) if older => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
        };
        self.current = Some(i);
        Some(self.matches[i])
    }

    /// What the bar says of the matches.
    pub fn summary(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if self.query.is_empty() {
            return String::new();
        }
        match (self.current, self.matches.len()) {
            (_, 0) => "no matches".into(),
            (Some(i), n) => {
                let more = if self.truncated { "+" } else { "" };
                format!("{} of {n}{more}", n - i)
            }
            (None, n) => format!("{n} matches"),
        }
    }

    /// The marks of the matches on `lines`, the current one in `current`.
    pub fn marks(
        &self,
        lines: std::ops::Range<u64>,
        cols: usize,
        hit: Rgb,
        current: Rgb,
    ) -> Vec<Mark> {
        let mut marks = Vec::new();
        for (i, m) in self.matches.iter().enumerate() {
            if m.end_line < lines.start || m.start_line >= lines.end {
                continue;
            }
            let bg = if Some(i) == self.current {
                current
            } else {
                hit
            };
            for line in m.start_line.max(lines.start)..=m.end_line.min(lines.end - 1) {
                let from = if line == m.start_line {
                    usize::from(m.start_col)
                } else {
                    0
                };
                let to = if line == m.end_line {
                    usize::from(m.end_col)
                } else {
                    cols
                };
                marks.push(Mark {
                    line: LineId::Primary(line),
                    cols: from..to,
                    bg,
                    fg: None,
                });
            }
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(line: u64, col: u16) -> FindMatch {
        FindMatch {
            start_line: line,
            start_col: col,
            end_line: line,
            end_col: col + 2,
        }
    }

    fn asked(query: &str) -> Find {
        let mut find = Find {
            query: query.into(),
            ..Default::default()
        };
        find.ask(None);
        find
    }

    #[test]
    fn an_answer_starts_at_the_newest_match_above_the_bottom_and_steps_wrap() {
        let mut find = asked("ab");
        let found = Found {
            id: find.asked,
            history_gen: 1,
            matches: vec![m(1, 0), m(5, 3), m(40, 0)],
            truncated: false,
            error: None,
        };
        assert_eq!(find.found(found, 20), Some(m(5, 3)));
        assert_eq!(find.summary(), "2 of 3");
        assert_eq!(find.step(true), Some(m(1, 0)));
        assert_eq!(find.step(true), Some(m(40, 0)));
        assert_eq!(find.step(false), Some(m(1, 0)));
    }

    #[test]
    fn an_answer_to_an_older_query_is_dropped() {
        let mut find = asked("a");
        let old = find.asked;
        find.query.push('b');
        find.ask(None);
        let found = Found {
            id: old,
            matches: vec![m(1, 0)],
            ..Default::default()
        };
        assert_eq!(find.found(found, 10), None);
        assert!(find.matches.is_empty());
    }

    #[test]
    fn marks_cover_the_lines_shown() {
        let mut find = asked("x");
        find.matches = vec![
            FindMatch {
                start_line: 3,
                start_col: 2,
                end_line: 4,
                end_col: 1,
            },
            m(9, 0),
        ];
        find.current = Some(0);
        let hit = Rgb { r: 1, g: 1, b: 1 };
        let cur = Rgb { r: 2, g: 2, b: 2 };
        let marks = find.marks(4..9, 10, hit, cur);
        assert_eq!(
            marks,
            [Mark {
                line: LineId::Primary(4),
                cols: 0..1,
                bg: cur,
                fg: None,
            }]
        );
    }
}
