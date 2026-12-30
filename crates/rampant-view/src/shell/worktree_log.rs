//! What a worktree without tabs says of its branch, so the user can tell
//! whether it is done with: where it stands against its base, what is
//! uncommitted, its pull request, and the commits only it has, from the
//! `WorktreeLog` rampantd reads.

use rampant_protocol::{LogCommit, PrState, PullRequest, WorktreeLog};

use crate::fmt::plural;

/// Commits of its own the log lists before counting the rest.
pub const LISTED: u32 = 8;

/// Where the branch stands against its base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Everything it committed is in `into`.
    Merged { into: String },
    /// It has commits its base lacks.
    Ahead {
        ahead: u64,
        behind: u64,
        base: String,
    },
    /// It never had commits of its own.
    Level { behind: u64, base: String },
}

impl Verdict {
    /// The verdict as the badge says it.
    pub fn text(&self) -> String {
        match self {
            Self::Merged { into } => format!("Merged into {into}"),
            Self::Ahead {
                ahead,
                behind: 0,
                base,
            } => format!("{ahead} ahead of {base}"),
            Self::Ahead {
                ahead,
                behind,
                base,
            } => format!("{ahead} ahead, {behind} behind {base}"),
            Self::Level { behind: 0, base } => format!("Nothing beyond {base}"),
            Self::Level { behind, base } => format!("Nothing beyond {base}, {behind} behind"),
        }
    }
}

/// A commit as a line of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub oid: String,
    pub subject: String,
    pub sha: String,
    pub age: String,
}

impl Line {
    pub fn of(c: &LogCommit, now_ms: i64) -> Self {
        Self {
            oid: c.oid.clone(),
            subject: c.subject.clone(),
            sha: c.oid.chars().take(7).collect(),
            age: age(c.committed_ms, now_ms),
        }
    }
}

/// How much a fact asks to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Nothing to act on.
    Quiet,
    Plain,
    /// Work that removing the worktree would lose.
    Warn,
}

/// A fact about the branch beside its verdict: what it is, and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub label: &'static str,
    pub value: String,
    pub tone: Tone,
}

impl Part {
    pub fn new(label: &'static str, value: impl Into<String>, tone: Tone) -> Self {
        Self {
            label,
            value: value.into(),
            tone,
        }
    }
}

/// What the view says of a worktree's branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// None without a base: the main worktree, or a detached HEAD.
    pub verdict: Option<Verdict>,
    /// The facts beside the verdict.
    pub parts: Vec<Part>,
    /// Merged, with nothing uncommitted: removing it loses nothing.
    pub done: bool,
    /// Its own commits, newest first, and how many more it has.
    pub commits: Vec<Line>,
    pub more: u64,
    /// With none of its own, the commit it sits on.
    pub sits_on: Option<Line>,
}

/// What `log` says of a branch whose pull request is `pr`, at `now_ms`.
pub fn summary(log: &WorktreeLog, pr: Option<&PullRequest>, now_ms: i64) -> Summary {
    let head = log.head.as_ref();
    // A pull request merged with HEAD as its head, as a squash leaves it.
    let pr_merged = pr.filter(|p| {
        p.state == PrState::Merged
            && p.head_sha.is_some()
            && p.head_sha.as_deref() == head.map(|h| h.oid.as_str())
    });
    let verdict = log.base.as_ref().and_then(|base| {
        let behind = log.behind.unwrap_or(0);
        match log.ahead? {
            0 if log.moved => Some(Verdict::Merged { into: base.clone() }),
            _ if pr_merged.is_some() => Some(Verdict::Merged {
                into: (pr_merged?.base.as_ref()).map_or_else(|| base.clone(), |b| b.branch.clone()),
            }),
            0 => Some(Verdict::Level {
                behind,
                base: base.clone(),
            }),
            ahead => Some(Verdict::Ahead {
                ahead,
                behind,
                base: base.clone(),
            }),
        }
    });
    let dirty = match (log.changed, log.untracked) {
        (Some(c), Some(u)) => Some(c + u),
        _ => None,
    };
    let mut parts = Vec::new();
    match dirty {
        Some(0) => parts.push(Part::new("Uncommitted", "Nothing", Tone::Quiet)),
        Some(n) => parts.push(Part::new(
            "Uncommitted",
            plural(n as usize, "file", "files"),
            Tone::Warn,
        )),
        None => {}
    }
    if let Some(head) = head {
        parts.push(Part::new(
            "Last commit",
            crate::fmt::capitalised(&ago(head.committed_ms, now_ms)),
            Tone::Plain,
        ));
    }
    if let Some(pr) = pr {
        let state = match pr.state {
            PrState::Open => "open",
            PrState::Draft => "draft",
            PrState::Merged => "merged",
            PrState::Closed => "closed",
        };
        parts.push(Part::new(
            "Pull request",
            format!("#{} {state}", pr.number),
            Tone::Plain,
        ));
    }
    let done = matches!(verdict, Some(Verdict::Merged { .. })) && dirty == Some(0);
    let commits: Vec<Line> = (log.commits.iter()).map(|c| Line::of(c, now_ms)).collect();
    let more = (log.ahead.unwrap_or(0)).saturating_sub(commits.len() as u64);
    let sits_on = (commits.is_empty())
        .then(|| head.map(|h| Line::of(h, now_ms)))
        .flatten();
    Summary {
        verdict,
        parts,
        done,
        commits,
        more,
        sits_on,
    }
}

/// How long ago `ms` was, briefly: 5m, 3h, 6d, 3w, 4mo, 2y.
pub fn age(ms: i64, now_ms: i64) -> String {
    let days = (now_ms - ms).max(0) / 86_400_000;
    match days {
        0..14 => crate::sidebar::ago(ms, now_ms),
        14..63 => format!("{}w", days / 7),
        63..730 => format!("{}mo", days / 30),
        _ => format!("{}y", days / 365),
    }
}

/// [`age`] in a sentence: "just now", "3d ago".
pub fn ago(ms: i64, now_ms: i64) -> String {
    match age(ms, now_ms).as_str() {
        "now" => "just now".to_owned(),
        a => format!("{a} ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_protocol::PrBase;

    const NOW: i64 = 1_796_563_845_000;
    const DAY: i64 = 86_400_000;

    fn commit(n: u8, days_ago: i64) -> LogCommit {
        LogCommit {
            oid: format!("{n:02}{}", "ab".repeat(19)),
            subject: format!("change {n}"),
            committed_ms: NOW - days_ago * DAY,
        }
    }

    fn log(ahead: u64, behind: u64, moved: bool, dirty: (u32, u32)) -> WorktreeLog {
        let commits: Vec<LogCommit> = (0..ahead.min(LISTED as u64) as u8)
            .map(|n| commit(n, n as i64 + 1))
            .collect();
        WorktreeLog {
            base: Some("main".into()),
            ahead: Some(ahead),
            behind: Some(behind),
            moved,
            changed: Some(dirty.0),
            untracked: Some(dirty.1),
            head: Some(commits.first().cloned().unwrap_or_else(|| commit(9, 30))),
            commits,
        }
    }

    fn pr(state: PrState, head: Option<&str>) -> PullRequest {
        PullRequest {
            number: 42,
            url: "https://github.com/o/r/pull/42".into(),
            state,
            checks: None,
            review: None,
            head_sha: head.map(str::to_owned),
            base: Some(PrBase {
                owner: "o".into(),
                name: "r".into(),
                branch: "main".into(),
            }),
            ..Default::default()
        }
    }

    fn said(s: &Summary) -> Vec<String> {
        (s.parts.iter())
            .map(|p| format!("{}: {}", p.label, p.value))
            .collect()
    }

    #[test]
    fn a_merged_clean_branch_is_done_and_shows_what_it_sits_on() {
        let s = summary(&log(0, 118, true, (0, 0)), None, NOW);
        assert_eq!(
            s.verdict,
            Some(Verdict::Merged {
                into: "main".into()
            })
        );
        assert_eq!(s.verdict.as_ref().unwrap().text(), "Merged into main");
        assert_eq!(said(&s), ["Uncommitted: Nothing", "Last commit: 4w ago"]);
        assert_eq!(s.parts[0].tone, Tone::Quiet);
        assert!(s.done);
        assert!(s.commits.is_empty());
        let on = s.sits_on.unwrap();
        assert_eq!(
            (on.sha.as_str(), on.subject.as_str()),
            ("09ababa", "change 9")
        );
    }

    #[test]
    fn a_branch_ahead_lists_its_commits_and_counts_the_rest() {
        let s = summary(&log(11, 3, true, (0, 0)), None, NOW);
        assert_eq!(
            s.verdict.as_ref().unwrap().text(),
            "11 ahead, 3 behind main"
        );
        assert!(!s.done);
        assert_eq!(s.commits.len(), LISTED as usize);
        assert_eq!(s.commits[0].subject, "change 0");
        assert_eq!(s.commits[0].age, "1d");
        assert_eq!(s.more, 3);
        assert_eq!(s.sits_on, None);
        let level = summary(&log(2, 0, true, (0, 0)), None, NOW);
        assert_eq!(level.verdict.unwrap().text(), "2 ahead of main");
    }

    #[test]
    fn uncommitted_files_keep_a_merged_branch_from_being_done() {
        let s = summary(&log(0, 0, true, (2, 1)), None, NOW);
        assert!(matches!(s.verdict, Some(Verdict::Merged { .. })));
        assert_eq!(said(&s)[0], "Uncommitted: 3 files");
        assert_eq!(s.parts[0].tone, Tone::Warn);
        assert!(!s.done);
    }

    #[test]
    fn a_branch_that_never_moved_is_not_called_merged() {
        let s = summary(&log(0, 5, false, (0, 0)), None, NOW);
        assert_eq!(
            s.verdict,
            Some(Verdict::Level {
                behind: 5,
                base: "main".into()
            })
        );
        assert_eq!(s.verdict.unwrap().text(), "Nothing beyond main, 5 behind");
        assert!(!s.done);
        assert!(s.sits_on.is_some());
    }

    #[test]
    fn a_pull_request_merged_at_head_counts_as_merged() {
        let l = log(2, 4, true, (0, 0));
        let head = l.head.as_ref().unwrap().oid.clone();
        let s = summary(&l, Some(&pr(PrState::Merged, Some(&head))), NOW);
        assert!(matches!(s.verdict, Some(Verdict::Merged { .. })));
        assert!(s.done);
        assert_eq!(said(&s).last().unwrap(), "Pull request: #42 merged");
        // Commits after the merge are the branch's own again.
        let s = summary(&l, Some(&pr(PrState::Merged, Some("ffff"))), NOW);
        assert!(matches!(s.verdict, Some(Verdict::Ahead { .. })));
        let s = summary(&l, Some(&pr(PrState::Open, Some(&head))), NOW);
        assert_eq!(said(&s).last().unwrap(), "Pull request: #42 open");
        assert!(!s.done);
    }

    #[test]
    fn without_a_base_only_the_files_and_last_commit_show() {
        let mut l = log(0, 0, true, (0, 0));
        l.base = None;
        l.ahead = None;
        l.behind = None;
        let s = summary(&l, None, NOW);
        assert_eq!(s.verdict, None);
        assert!(!s.done);
        assert_eq!(s.parts.len(), 2);
    }

    #[test]
    fn ages_grow_coarser_with_time() {
        assert_eq!(age(NOW - 3 * DAY, NOW), "3d");
        assert_eq!(age(NOW - 20 * DAY, NOW), "2w");
        assert_eq!(age(NOW - 120 * DAY, NOW), "4mo");
        assert_eq!(age(NOW - 800 * DAY, NOW), "2y");
        assert_eq!(ago(NOW, NOW), "just now");
        assert_eq!(crate::fmt::capitalised(&ago(NOW, NOW)), "Just now");
    }
}
