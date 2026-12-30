//! What the panel says of the writes it asks rampantd for
//! ([`rampant_protocol::GitAct`]): what the shell tells it of the worktree,
//! what can be undone, why something can't be done, the write under way and
//! the patch a hunk is discarded from, and the text said when one ends.

use std::rc::Rc;

use rampant_model::ActionId;
use rampant_protocol::{FilePatch, GitState, PullRequest, WorktreeRef};

use super::short_oid;
use crate::fmt::plural;

/// What the shell knows of the worktree shown that the panel doesn't.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Standing {
    /// rampantd can't be asked for anything now.
    pub offline: bool,
    pub pr: Option<PullRequest>,
    /// The rebase or merge under way, as the base's row says it.
    pub busy: Option<String>,
    /// The branch's commits landed in the base, and it has none since.
    pub landed: bool,
    /// An agent in a turn there, by its harness's name.
    pub working: Option<&'static str>,
    /// The agent a new chat there starts, by name, while it has none.
    pub starts: Option<&'static str>,
    /// Its branch, its HEAD, and the commits it has past its base, as the
    /// sidebar has them: for what shows before its history is read.
    pub branch: Option<String>,
    pub head: Option<String>,
    pub commits: usize,
}

/// Something done that can be undone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitUndo {
    pub worktree: WorktreeRef,
    pub id: ActionId,
    /// It was a rebase, not a discard.
    pub rebase: bool,
    /// What was said when it was done.
    pub said: String,
}

/// Why something can't be done now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocked {
    /// For a menu.
    pub short: String,
    /// For a tooltip.
    pub tip: String,
}

/// A menu's Discard.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Discards {
    pub worktree: WorktreeRef,
    /// Why it can't be picked.
    pub blocked: Option<String>,
}

/// A write under way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doing {
    Discard { said: String },
    Undo(GitUndo),
    PutBack { rebase: ActionId },
    Continue { onto: String },
    Abort,
    Push { commits: usize, replace: bool },
    Branch,
}

impl Doing {
    /// What didn't happen.
    pub fn failed(&self) -> &'static str {
        match self {
            Self::Discard { .. } => "Nothing was discarded",
            Self::Undo(_) => "Nothing was undone",
            Self::PutBack { .. } => "Nothing was put back",
            Self::Continue { .. } => "The rebase didn't go on",
            Self::Abort => "The rebase wasn't stopped",
            Self::Push { .. } => "Nothing was pushed",
            Self::Branch => "The branch wasn't created",
        }
    }

    pub fn says(&self) -> &'static str {
        match self {
            Self::Discard { .. } => "discarding",
            Self::Undo(_) => "undoing",
            Self::PutBack { .. } => "putting changes back",
            Self::Continue { .. } => "rebasing",
            Self::Abort => "stopping the rebase",
            Self::Push { .. } => "pushing",
            Self::Branch => "creating the branch",
        }
    }
}

/// A patch of uncommitted changes as rampantd gave it, to discard its hunks.
pub struct Source {
    pub hunks: Vec<rampant_model::Hunk>,
    pub within: Vec<String>,
    /// Its end was cut off: the last hunk isn't whole.
    pub cut: bool,
    /// The state read before it.
    pub seen: Option<Rc<GitState>>,
}

impl Source {
    pub fn of(patch: &FilePatch, seen: Option<Rc<GitState>>) -> Option<Rc<Self>> {
        let FilePatch::Hunks {
            hunks,
            within,
            truncated,
            ..
        } = patch
        else {
            return None;
        };
        Some(Rc::new(Source {
            hunks: hunks.clone(),
            within: within.clone(),
            cut: *truncated,
            seen,
        }))
    }

    /// What hunk `k` is called: the function it is in, else its first line
    /// changed.
    pub fn name(&self, k: usize) -> String {
        if let Some(within) = self.within.get(k).filter(|w| !w.is_empty()) {
            return within.clone();
        }
        let Some(hunk) = self.hunks.get(k) else {
            return String::new();
        };
        let (mut old, mut new) = (hunk.old_start, hunk.new_start);
        for line in &hunk.lines {
            match line.as_bytes().first() {
                Some(b'+') => return format!("line {new}"),
                Some(b'-') => return format!("line {old}"),
                _ => (old, new) = (old + 1, new + 1),
            }
        }
        format!("line {new}")
    }
}

/// Said where the undo of a rebase took the branch back but couldn't put
/// back all of the changes set aside.
pub const HALF_UNDONE: &str = "The branch is back as it was before the rebase, but its \
     uncommitted changes aren't all in the files yet. They are safe: “Put them back” finishes it.";

/// What asks an agent to commit what is uncommitted, as the desktop app's
/// `actions::commit::PROMPT` says it.
pub const COMMIT_PROMPT: &str = "Commit what is uncommitted, following the project's commit \
     conventions, in separate commits where the changes are unrelated. Don't merge, push or open \
     a pull request. Leave out what looks unintended, such as secrets or build output, and say so.";

/// What a finished rebase says.
pub fn rebased(commits: Option<u64>, onto: &str) -> String {
    match commits {
        Some(n) => format!(
            "Rebased {} onto {onto}",
            plural(n as usize, "commit", "commits")
        ),
        None => format!("Rebased onto {onto}"),
    }
}

/// `text` within a sentence.
pub fn lowered(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What asks an agent to resolve the conflict the rebase stopped at.
pub fn resolve_prompt(history: &rampant_protocol::WorktreeHistory) -> Option<String> {
    let rebase = history.rebase.as_ref()?;
    let branch = history.branch.as_deref().unwrap_or("this branch");
    let base = (history.base.as_ref()).map_or("its base", |b| b.name.as_str());
    let at = match &rebase.commit {
        Some(c) => format!(" at commit {} (“{}”)", short_oid(&c.oid), c.subject),
        None => String::new(),
    };
    let mut files: Vec<String> = (rebase.conflicts.iter())
        .filter(|c| !c.resolved)
        .map(|c| format!("- {}", c.path))
        .collect();
    let more = (rebase.conflicts_total as usize).saturating_sub(rebase.conflicts.len());
    if more > 0 {
        files.push(format!("- and {more} more, which `git status` lists"));
    }
    Some(format!(
        "The rebase of {branch} onto {base} stopped{at}. These files are in conflict:\n\n{}\n\n\
         Resolve the conflicts so that what both sides meant is kept, and leave no conflict \
         markers. `git add` or `git rm` only a file that can't have markers, such as one a side \
         deleted. Don't continue or abort the rebase: I read the result first and continue it \
         myself.",
        files.join("\n")
    ))
}
