//! Reward-hacking signals: what in a worktree's changes since its base
//! looks like an agent weakening a check rather than passing it.

use serde::{Deserialize, Serialize};

/// What kind of weakening a [`WorktreeSignal`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    /// A test file the base has is gone.
    TestRemoved,
    /// An added line skips or ignores a test.
    TestSkipped,
    /// An added line silences a linter, type checker or compiler warning.
    Suppression,
    /// A path `.rampant.yaml`'s `protected:` names changed.
    Protected,
}

impl SignalKind {
    /// How a list names it.
    pub fn label(self) -> &'static str {
        match self {
            SignalKind::TestRemoved => "test removed",
            SignalKind::TestSkipped => "test skipped",
            SignalKind::Suppression => "suppression",
            SignalKind::Protected => "protected path",
        }
    }
}

/// One flag on a worktree's changes since its base, committed or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSignal {
    pub kind: SignalKind,
    /// The file, relative to the checkout's root.
    pub path: String,
    /// The added line's number in the new file, for a line's signal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// What matched: the marker, the protecting pattern, or nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub matched: String,
    /// The added line, trimmed and bounded; empty for a file's signal.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

impl WorktreeSignal {
    /// One line saying it: `kind: path:line  text`.
    pub fn describe(&self) -> String {
        let mut out = format!("{}: {}", self.kind.label(), self.path);
        if let Some(line) = self.line {
            out.push_str(&format!(":{line}"));
        }
        if !self.text.is_empty() {
            out.push_str(&format!("  {}", self.text));
        } else if !self.matched.is_empty() {
            out.push_str(&format!("  ({})", self.matched));
        }
        out
    }
}
