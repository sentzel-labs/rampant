//! The comment being written while what it is on changes: it stays on its
//! lines, in its file.

use rampant_protocol::ChangeScope;

use super::diff::DiffRows;
use super::review::{self, Anchor};

/// A comment being written. Its text is in the panel's editor.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Drafting {
    pub path: String,
    pub anchor: Anchor,
    /// The line the pick started on, which a shift-press extends from.
    pub press: (Option<u32>, Option<u32>),
    /// The saved comment it edits, by id.
    pub edit: Option<u64>,
    /// The scope it was written in, as its prompt names it.
    pub scope: String,
    /// That scope, whose rows its lines are followed in; none if it isn't
    /// known, and then its lines are only looked up by their numbers.
    #[serde(default)]
    pub home: Option<ChangeScope>,
    /// Its lines changed or went: whatever has their numbers now isn't
    /// them.
    #[serde(default)]
    pub lost: bool,
}

impl Drafting {
    /// Its lines, once read as `new`: found by where the rows `old` had
    /// went, `rows`, or without those, by their text if it is there once.
    pub fn follow<R: DiffRows>(
        &mut self,
        old: Option<&R>,
        rows: Option<&[Option<usize>]>,
        new: &R,
    ) {
        let placed = (old.filter(|_| !self.lost))
            .and_then(|old| Some((old, review::place(old, &self.anchor)?)))
            .filter(|(_, placed)| !placed.stale);
        let found = match (placed, rows) {
            (Some((old, placed)), Some(rows)) => {
                let now = |row: usize| rows.get(row).copied().flatten();
                let found = now(placed.a).zip(now(placed.b));
                let press = review::row_of(old, self.press).and_then(now);
                let found = found.and_then(|(a, b)| self.moved_to(new, a, b, press));
                self.lost = found.is_none();
                found
            }
            _ if !self.lost && review::place(new, &self.anchor).is_some_and(|p| !p.stale) => None,
            _ => review::find(new, &self.anchor).and_then(|(a, b)| self.moved_to(new, a, b, None)),
        };
        if let Some((anchor, press)) = found {
            (self.anchor, self.press, self.lost) = (anchor, press, false);
        }
    }

    /// Its anchor and the line it is extended from at rows `a` to `b`, if
    /// those are its lines as they were.
    #[allow(clippy::type_complexity)]
    fn moved_to(
        &self,
        rows: &impl DiffRows,
        a: usize,
        b: usize,
        press: Option<usize>,
    ) -> Option<(Anchor, (Option<u32>, Option<u32>))> {
        let anchor = review::anchor(rows, a, b, self.anchor.side)?;
        if anchor.lines != self.anchor.lines {
            return None;
        }
        let press = (press.and_then(|row| review::line(rows, row)))
            .map_or(anchor.first, |line| (line.old, line.new));
        Some((anchor, press))
    }
}

/// The scope shows the files as they are now, whose lines have the same
/// numbers in every such scope.
pub fn is_live(scope: &ChangeScope) -> bool {
    matches!(
        scope,
        ChangeScope::Uncommitted {}
            | ChangeScope::Branch {}
            | ChangeScope::Since { .. }
            | ChangeScope::From { .. }
            | ChangeScope::Stopped {}
    )
}

/// Ported from the desktop app's changes panel tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_kept_by_an_earlier_version_is_read() {
        let kept = r#"{"path":"a.txt","anchor":{"side":null,"first":[null,1],"last":[null,1],
        "lines":["b"],"range":"1","excerpt":["+b"]},"press":[null,1],"edit":null,
        "scope":"the branch's changes"}"#;
        let drafting: Drafting = serde_json::from_str(kept).unwrap();
        assert_eq!((drafting.home, drafting.lost), (None, false));
    }
}
