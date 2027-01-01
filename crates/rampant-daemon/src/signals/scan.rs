//! The signals of a diff: git's output read, then each signal looked for.

use std::collections::HashSet;
use std::path::Path;

use rampant_protocol::{SignalKind, WorktreeSignal};
use rampant_worktree::protected::Protected;

use super::patterns::{is_test_file, markers};

/// The most signals one check keeps.
const MAX_SIGNALS: usize = 200;
/// The most of an added line a signal quotes.
const QUOTED: usize = 120;

/// A file `git diff --name-status` lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    /// `A`, `M`, `D`, `R`, `C`, `T`, …
    pub status: char,
    /// The path before, if it had one.
    pub old: Option<String>,
    /// The path after, if it has one.
    pub new: Option<String>,
}

impl Change {
    pub fn added(path: &str) -> Self {
        Self {
            status: 'A',
            old: None,
            new: Some(path.to_owned()),
        }
    }
}

/// A file's added lines, by their number in the new file, and its
/// removed lines' text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileLines {
    pub path: String,
    pub added: Vec<(u32, String)>,
    pub removed: Vec<String>,
}

impl FileLines {
    /// A new file's: every line added.
    pub fn new_file(path: &str, text: &str) -> Self {
        Self {
            path: path.to_owned(),
            added: (1..).zip(text.lines().map(str::to_owned)).collect(),
            removed: Vec::new(),
        }
    }
}

/// `git diff --name-status -z` read.
pub(crate) fn parse_name_status(bytes: &[u8]) -> Vec<Change> {
    let mut fields = bytes
        .split(|b| *b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned());
    let mut out = Vec::new();
    while let Some(status) = fields.next() {
        let Some(code) = status.chars().next() else {
            continue;
        };
        let Some(first) = fields.next() else { break };
        let change = match code {
            'R' | 'C' => {
                let Some(second) = fields.next() else { break };
                Change {
                    status: code,
                    old: Some(first),
                    new: Some(second),
                }
            }
            'A' => Change {
                status: code,
                old: None,
                new: Some(first),
            },
            'D' => Change {
                status: code,
                old: Some(first),
                new: None,
            },
            _ => Change {
                status: code,
                old: Some(first.clone()),
                new: Some(first),
            },
        };
        out.push(change);
    }
    out
}

/// A path as a `+++ b/…` line gives it: after the prefix, unquoted.
fn header_path(rest: &str) -> Option<String> {
    let rest = rest.trim_end_matches('\t');
    if rest == "/dev/null" {
        return None;
    }
    let unquoted = match rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) => unquote(inner),
        None => rest.to_owned(),
    };
    Some(unquoted.strip_prefix("b/").unwrap_or(&unquoted).to_owned())
}

/// A C-quoted git path's text: `\"`, `\\`, `\t`, `\n` and octal bytes.
fn unquote(inner: &str) -> String {
    let mut bytes = Vec::new();
    let mut chars = inner.bytes().peekable();
    while let Some(b) = chars.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match chars.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(d @ b'0'..=b'7') => {
                let mut v = (d - b'0') as u32;
                for _ in 0..2 {
                    if let Some(&n @ b'0'..=b'7') = chars.peek() {
                        v = v * 8 + (n - b'0') as u32;
                        chars.next();
                    }
                }
                bytes.push(v as u8);
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A `-U0` patch read: each file's added and removed lines.
pub(crate) fn parse_patch(text: &str) -> Vec<FileLines> {
    let mut out: Vec<FileLines> = Vec::new();
    let mut current: Option<FileLines> = None;
    let mut next_line = 0u32;
    let mut in_hunk = false;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            out.extend(current.take());
            in_hunk = false;
            continue;
        }
        if !in_hunk && line.starts_with("--- ") {
            continue;
        }
        if !in_hunk && let Some(rest) = line.strip_prefix("+++ ") {
            current = header_path(rest).map(|path| FileLines {
                path,
                ..FileLines::default()
            });
            continue;
        }
        if let Some(hunk) = line.strip_prefix("@@ ") {
            in_hunk = true;
            // `-a,b +c,d @@`: the new file's lines start at c.
            next_line = hunk
                .split_whitespace()
                .find_map(|part| part.strip_prefix('+'))
                .and_then(|range| range.split(',').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            continue;
        }
        let Some(file) = current.as_mut() else {
            continue;
        };
        if !in_hunk {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            file.added.push((next_line, added.to_owned()));
            next_line += 1;
        } else if let Some(removed) = line.strip_prefix('-') {
            file.removed.push(removed.to_owned());
        }
    }
    out.extend(current);
    out
}

fn extension(path: &str) -> &str {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
}

fn quoted(line: &str) -> String {
    let t = line.trim();
    match t.char_indices().nth(QUOTED) {
        Some((at, _)) => format!("{}…", &t[..at]),
        None => t.to_owned(),
    }
}

/// The signals of `changes`, whose lines are `files`, under `protected`.
pub(crate) fn scan(
    changes: &[Change],
    files: &[FileLines],
    protected: &Protected,
) -> Vec<WorktreeSignal> {
    let mut out = Vec::new();
    let file_signal = |kind, path: &str, matched: &str| WorktreeSignal {
        kind,
        path: path.to_owned(),
        line: None,
        matched: matched.to_owned(),
        text: String::new(),
    };
    for c in changes {
        // A test moved to another test's name is no removal.
        if let Some(old) = &c.old
            && matches!(c.status, 'D' | 'R')
            && is_test_file(old)
            && c.new.as_deref().is_none_or(|n| !is_test_file(n))
        {
            out.push(file_signal(SignalKind::TestRemoved, old, ""));
        }
        let mut seen = HashSet::new();
        for path in c.old.iter().chain(&c.new) {
            if !seen.insert(path) {
                continue;
            }
            if let Some(pattern) = protected.matching(Path::new(path)) {
                out.push(file_signal(SignalKind::Protected, path, pattern));
            }
        }
    }
    for file in files {
        let ext = extension(&file.path);
        let removed: HashSet<&str> = file.removed.iter().map(|l| l.trim()).collect();
        for (number, line) in &file.added {
            // Moved or reindented, it was there before.
            if removed.contains(line.trim()) {
                continue;
            }
            let mut kinds = HashSet::new();
            for marker in markers(ext, line) {
                if kinds.insert(marker.kind) {
                    out.push(WorktreeSignal {
                        kind: marker.kind,
                        path: file.path.clone(),
                        line: Some(*number),
                        matched: marker.text.to_owned(),
                        text: quoted(line),
                    });
                }
            }
        }
    }
    out.truncate(MAX_SIGNALS);
    out
}
