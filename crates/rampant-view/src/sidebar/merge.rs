//! A merge on its worktree's line, on its target's and in its card, as the
//! desktop app's sidebar shows them (`rampant-app`'s `sidebar/merge.rs`
//! and `shell/merge.rs`): the line's end says the stage, the branch it
//! lands on counts what landed, and the card tells the rest — what it
//! waits for, the hook running and its latest line, why the try before
//! failed. Nothing here estimates how far along a merge is, as rampantd
//! can't know.

use std::collections::HashMap;

use rampant_protocol::{
    DiffStat, MergeFailed, MergeFailure, MergeState, SessionStatus, WorktreeMergeRow, WorktreeRef,
};

use super::GlyphTone;
use super::model::{AgentRow, SidebarModel};

/// How many branches or files a card names.
const NAMED: usize = 4;

/// What the agent that asked for a failed merge does about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    /// Its turn runs on.
    Working,
    /// It waits on the user.
    Asks,
    /// The turn that asked for the merge ended, or the agent is gone.
    Stopped,
}

impl Follow {
    pub fn of(row: &WorktreeMergeRow, agent: Option<&AgentRow>) -> Self {
        match agent {
            // What it does since may have nothing to do with the merge.
            _ if matches!(&row.state, MergeState::Failed(f) if f.turn_over) => Self::Stopped,
            Some(a) if a.needs_you => Self::Asks,
            Some(a) => match a.status {
                SessionStatus::Working {} => Self::Working,
                SessionStatus::Blocked {} => Self::Asks,
                _ => Self::Stopped,
            },
            None => Self::Stopped,
        }
    }
}

/// A merge as the sidebar shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Merge {
    pub row: WorktreeMergeRow,
    pub follow: Follow,
}

/// The glyph a merge's line shows while the merge, not its agent's turn,
/// is what the line is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// It waits its turn: a clock.
    Queued,
    /// It runs: a spinner.
    Running,
    /// It landed: a tick.
    Landed,
}

/// The merges a branch's line counts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LandedCount {
    /// The branches that landed, in the order they were asked to.
    pub branches: Vec<String>,
    /// When the count goes, once nothing else merges there.
    pub until_ms: Option<i64>,
}

impl LandedCount {
    /// Whether it shows at `now_ms`.
    pub fn shows(&self, now_ms: i64) -> bool {
        self.until_ms.is_none_or(|until| until > now_ms)
    }

    /// What it says: `2 landed`.
    pub fn label(&self) -> String {
        format!("{} landed", self.branches.len())
    }

    /// What its tooltip says: the branches that landed.
    pub fn tip(&self) -> String {
        format!("Landed: {}", named(&self.branches, ", "))
    }
}

/// The landed merges to count on each branch's line, by its worktree.
pub fn landed(model: &SidebarModel) -> HashMap<WorktreeRef, LandedCount> {
    let mut merges: Vec<_> = model.merges.values().collect();
    merges.sort_by_key(|m| (m.asked_ms, m.id));
    let mut counts: HashMap<WorktreeRef, LandedCount> = HashMap::new();
    for m in merges {
        let MergeState::Landed { until_ms, .. } = m.state else {
            continue;
        };
        let target = (model.projects.iter().find(|p| p.id == m.worktree.project)).and_then(|p| {
            p.worktrees
                .iter()
                .find(|w| !w.detached && w.label == m.into)
        });
        let Some(target) = target else { continue };
        let count = counts
            .entry(WorktreeRef {
                project: m.worktree.project.clone(),
                path: target.path.clone(),
            })
            .or_default();
        count.branches.push(m.branch.clone());
        count.until_ms = until_ms;
    }
    counts
}

/// The merge of `worktree` rampantd tells of, unless there is nothing
/// left to say of it: the latest asked for that is still about what the
/// worktree holds, as one that landed stays for its target's count while
/// the next runs or the work goes on.
pub fn of_worktree(model: &SidebarModel, worktree: &WorktreeRef) -> Option<Merge> {
    let (_, group) = model.worktree(worktree)?;
    let clean = group.uncommitted.is_none_or(|d| d == DiffStat::default());
    let stands = |m: &WorktreeMergeRow| match &m.state {
        // Its rebase may have the branch detached.
        MergeState::Running { .. } => true,
        _ if group.label != m.branch => false,
        MergeState::Queued { .. } => true,
        // Its commits may have got there some other way since.
        MergeState::Failed(_) => {
            group.base.as_ref() != Some(&m.into)
                || group.diff.is_none()
                || group.commits > 0
                || !clean
        }
        // It holds nothing else yet.
        MergeState::Landed { removed, head, .. } => {
            let same = match (head, &group.head) {
                (Some(landed), Some(head)) => landed == head,
                _ => true,
            };
            !removed && same && clean
        }
    };
    let row = (model.merges.values())
        .filter(|m| m.worktree == *worktree && stands(m))
        .max_by_key(|m| (m.asked_ms, m.id))?;
    Some(Merge {
        row: row.clone(),
        follow: Follow::of(row, row.from.and_then(|id| model.agent(id))),
    })
}

/// `0:36`, `12:05` or `1:02:00`: a time that ticks each second.
pub fn clock(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

/// How long something over took; a glance can't tell parts of a second.
pub fn took(ms: i64) -> String {
    if ms < 1000 {
        "<1s".to_owned()
    } else {
        clock(ms)
    }
}

/// The first [`NAMED`] of `names`, then `3 more` if there are.
pub fn listed(names: &[String]) -> Vec<String> {
    let mut lines: Vec<_> = names.iter().take(NAMED).cloned().collect();
    if names.len() > NAMED {
        lines.push(format!("{} more", names.len() - NAMED));
    }
    lines
}

/// `a, b` or, past [`NAMED`], `a, b, c, d and 3 more`, joined by `sep`.
pub fn named(names: &[String], sep: &str) -> String {
    if names.len() <= NAMED {
        return names.join(sep);
    }
    format!(
        "{} and {} more",
        names[..NAMED].join(sep),
        names.len() - NAMED
    )
}

fn commits(n: u64) -> String {
    match n {
        1 => "1 commit".to_owned(),
        n => format!("{n} commits"),
    }
}

/// A line of a merge's card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardLine {
    /// A step: its glyph, what it says, and its time at the end.
    Step {
        glyph: StepGlyph,
        text: String,
        time: Option<String>,
    },
    /// Lines as they were printed, under the step above.
    Output(Vec<String>),
    /// A note under the step above.
    Note(String),
}

/// What leads a step of a merge's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepGlyph {
    Clock,
    Spinner,
    Done,
    /// A done step that isn't news: faint.
    Passed,
    Failed,
    Warn,
    Ask,
    Stopped,
}

impl Merge {
    /// When its line or card next reads differently after `now_ms`.
    pub fn next_change(&self, now_ms: i64) -> Option<i64> {
        // The line counts the checks, its card the hook at work.
        let since = match &self.row.state {
            MergeState::Queued { .. } => [Some(self.row.asked_ms), None],
            MergeState::Running {
                started_ms,
                checks_ms,
                hook,
                ..
            } => match hook {
                Some(hook) => [*checks_ms, Some(hook.started_ms)],
                None => [Some(*started_ms), None],
            },
            MergeState::Failed(_) | MergeState::Landed { .. } => return None,
        };
        (since.into_iter().flatten())
            .map(|since| now_ms + 1000 - (now_ms - since).rem_euclid(1000))
            .min()
    }

    /// What its line's end says, and in what tone.
    pub fn tag(&self, now_ms: i64) -> (String, GlyphTone) {
        match &self.row.state {
            MergeState::Queued { ahead } => (
                match ahead.len() {
                    0 | 1 => "next".to_owned(),
                    n => format!("{n} ahead"),
                },
                GlyphTone::Muted,
            ),
            MergeState::Running {
                checks_ms, hook, ..
            } => {
                let text = match (self.row.attempt, hook, checks_ms) {
                    (n @ 2.., Some(_), Some(since)) => {
                        format!("try {n} {}", clock(now_ms - since))
                    }
                    (_, Some(_), Some(since)) => format!("checks {}", clock(now_ms - since)),
                    _ => "merging…".to_owned(),
                };
                (text, GlyphTone::Muted)
            }
            MergeState::Landed { .. } => ("landed".to_owned(), GlyphTone::Done),
            MergeState::Failed(_) if self.follow == Follow::Stopped => {
                ("not merged".to_owned(), GlyphTone::Fail)
            }
            MergeState::Failed(f) => match f.why {
                MergeFailed::Hook { .. } => ("checks failed".to_owned(), GlyphTone::Muted),
                MergeFailed::Conflict { .. } => ("conflict".to_owned(), GlyphTone::Wait),
                MergeFailed::Refused { .. } => ("merge refused".to_owned(), GlyphTone::Wait),
            },
        }
    }

    /// Its line's name for dev control: what stage which branch is at.
    pub fn target(&self) -> String {
        let stage = match &self.row.state {
            MergeState::Queued { ahead } => format!("queued{}", ahead.len()),
            MergeState::Running { hook: None, .. } => "merging".to_owned(),
            MergeState::Running { .. } => "checks".to_owned(),
            MergeState::Landed { .. } => "landed".to_owned(),
            MergeState::Failed(_) if self.follow == Follow::Stopped => "stopped".to_owned(),
            MergeState::Failed(_) => "failed".to_owned(),
        };
        format!("merge-{stage}-{}", self.row.branch)
    }

    /// The glyph for its line, if the merge has one.
    pub fn stage(&self) -> Option<Stage> {
        match self.row.state {
            MergeState::Queued { .. } => Some(Stage::Queued),
            MergeState::Running { .. } => Some(Stage::Running),
            MergeState::Landed { .. } => Some(Stage::Landed),
            MergeState::Failed(_) => None,
        }
    }

    /// What its card says under the head (`branch into target`): what it
    /// waits for, does or came to.
    pub fn card(&self, now_ms: i64) -> Vec<CardLine> {
        let row = &self.row;
        let step = |glyph, text: String, time: Option<String>| CardLine::Step { glyph, text, time };
        let mut c = Vec::new();
        if let Some(last) = &row.last {
            let what = format!("Try {}. {}", row.attempt - 1, reason(last));
            c.push(failed_step(last, what));
        }
        match &row.state {
            MergeState::Queued { ahead } => c.push(step(
                StepGlyph::Clock,
                format!("Waiting for {}", named(ahead, ", then ")),
                Some(clock(now_ms - row.asked_ms)),
            )),
            MergeState::Running {
                started_ms,
                rebased,
                hook,
                usual_ms,
                ..
            } => {
                if *rebased {
                    c.push(step(
                        StepGlyph::Passed,
                        format!("Rebased onto {}", row.into),
                        None,
                    ));
                }
                match hook {
                    Some(hook) => {
                        let of = match hook.count {
                            0 | 1 => String::new(),
                            n => format!(" · hook {} of {n}", hook.index),
                        };
                        c.push(step(
                            StepGlyph::Spinner,
                            format!("{}{of}", hook.command),
                            Some(clock(now_ms - hook.started_ms)),
                        ));
                        if let Some(line) = &hook.line {
                            c.push(CardLine::Output(vec![line.clone()]));
                        }
                    }
                    None => c.push(step(
                        StepGlyph::Spinner,
                        "Merging".to_owned(),
                        Some(clock(now_ms - started_ms)),
                    )),
                }
                if let Some(ms) = usual_ms {
                    c.push(CardLine::Note(format!(
                        "Merges into {} usually take {}",
                        row.into,
                        took(*ms)
                    )));
                }
            }
            MergeState::Failed(f) => {
                c.push(failed_step(f, reason(f)));
                match &f.why {
                    MergeFailed::Hook { output, .. } if !output.is_empty() => {
                        c.push(CardLine::Output(output.clone()))
                    }
                    MergeFailed::Conflict { files } if !files.is_empty() => {
                        c.push(CardLine::Output(listed(files)))
                    }
                    MergeFailed::Refused { message } => {
                        c.push(CardLine::Output(vec![message.clone()]))
                    }
                    _ => {}
                }
                c.push(match self.follow {
                    Follow::Working => step(
                        StepGlyph::Spinner,
                        "The agent is still working".to_owned(),
                        None,
                    ),
                    Follow::Asks => {
                        step(StepGlyph::Ask, "The agent waits for you".to_owned(), None)
                    }
                    Follow::Stopped => step(
                        StepGlyph::Stopped,
                        "The agent's turn ended without merging".to_owned(),
                        None,
                    ),
                });
            }
            MergeState::Landed { commits: n, .. } => c.push(step(
                StepGlyph::Done,
                match n {
                    Some(n) => format!("Landed on {}, {}", row.into, commits(*n)),
                    None => format!("Landed on {}", row.into),
                },
                None,
            )),
        }
        c
    }
}

/// Why a try failed, in a line.
pub fn reason(f: &MergeFailure) -> String {
    match &f.why {
        MergeFailed::Hook {
            command,
            exit_code,
            timed_out,
            ..
        } => {
            let how = match exit_code {
                _ if *timed_out => ", out of time".to_owned(),
                Some(code) => format!(", exit status {code}"),
                None => String::new(),
            };
            format!("Checks failed: {command}{how}")
        }
        MergeFailed::Conflict { files } => match files.len() {
            1 => "Conflicts in 1 file".to_owned(),
            n => format!("Conflicts in {n} files"),
        },
        MergeFailed::Refused { .. } => "Merge refused".to_owned(),
    }
}

fn failed_step(f: &MergeFailure, text: String) -> CardLine {
    let glyph = match f.why {
        MergeFailed::Hook { .. } => StepGlyph::Failed,
        MergeFailed::Conflict { .. } | MergeFailed::Refused { .. } => StepGlyph::Warn,
    };
    CardLine::Step {
        glyph,
        text,
        time: Some(took(f.ran_ms)),
    }
}

/// What a merge that joined the queue for its target says
/// ([`rampant_protocol::ServerMsg::MergeWaiting`]).
pub fn waiting(label: &str, into: &str, ahead: usize) -> String {
    match ahead {
        0 => format!("Merging {label} into {into} next"),
        1 => format!("Merging {label} into {into} after 1 other merge"),
        n => format!("Merging {label} into {into} after {n} other merges"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_protocol::ProjectId;

    pub(crate) fn merge(state: MergeState) -> Merge {
        Merge {
            row: WorktreeMergeRow {
                id: "01JEB6Q8Z3M4N5P6Q7R8S9T001".parse().unwrap(),
                worktree: WorktreeRef {
                    project: ProjectId("p".into()),
                    path: "/w/1".into(),
                },
                branch: "branch-001".into(),
                into: "main".into(),
                from: None,
                asked_ms: 0,
                attempt: 1,
                state,
                last: None,
            },
            follow: Follow::Working,
        }
    }

    fn running(hook: bool) -> MergeState {
        MergeState::Running {
            started_ms: 1_000,
            rebased: false,
            checks_ms: hook.then_some(1_000),
            hook: hook.then(|| rampant_protocol::MergeHook {
                command: "check".into(),
                index: 1,
                count: 1,
                started_ms: 1_000,
                line: None,
            }),
            usual_ms: None,
        }
    }

    fn failed(why: MergeFailed) -> MergeState {
        MergeState::Failed(MergeFailure {
            at_ms: 0,
            ran_ms: 1,
            turn_over: false,
            why,
        })
    }

    #[test]
    fn a_line_says_the_stage() {
        let says = |m: &Merge| m.tag(37_400).0;
        let queued = |n: usize| {
            merge(MergeState::Queued {
                ahead: vec!["x".into(); n],
            })
        };
        assert_eq!(says(&queued(1)), "next");
        assert_eq!(says(&queued(2)), "2 ahead");
        assert_eq!(says(&merge(running(false))), "merging…");
        let mut checks = merge(running(true));
        assert_eq!(says(&checks), "checks 0:36");
        checks.row.attempt = 2;
        assert_eq!(says(&checks), "try 2 0:36");
        assert_eq!(checks.next_change(37_400), Some(38_000));
        // A rebase before them isn't theirs, nor an earlier hook the last's.
        if let MergeState::Running {
            checks_ms,
            hook: Some(hook),
            ..
        } = &mut checks.row.state
        {
            *checks_ms = Some(21_000);
            hook.started_ms = 30_700;
        }
        assert_eq!(says(&checks), "try 2 0:16");
        assert_eq!(checks.next_change(37_400), Some(37_700));
        assert_eq!(queued(1).stage(), Some(Stage::Queued));
        assert_eq!(checks.stage(), Some(Stage::Running));
    }

    #[test]
    fn a_failure_is_red_only_once_its_agent_stopped() {
        let conflict = MergeFailed::Conflict {
            files: vec!["a".into()],
        };
        let hook = MergeFailed::Hook {
            command: "check".into(),
            exit_code: Some(1),
            timed_out: false,
            output: Vec::new(),
        };
        for (why, text, tone) in [
            (hook, "checks failed", GlyphTone::Muted),
            (conflict, "conflict", GlyphTone::Wait),
        ] {
            let mut m = merge(failed(why));
            assert_eq!(m.tag(0), (text.to_owned(), tone));
            assert_eq!(m.stage(), None);
            m.follow = Follow::Stopped;
            assert_eq!(m.tag(0), ("not merged".to_owned(), GlyphTone::Fail));
        }
    }

    #[test]
    fn a_count_shows_until_its_time() {
        let mut count = LandedCount {
            branches: vec!["a".into(), "b".into()],
            until_ms: None,
        };
        assert!(count.shows(i64::MAX));
        count.until_ms = Some(30_000);
        assert!(count.shows(29_999));
        assert!(!count.shows(30_000));
        assert_eq!(count.label(), "2 landed");
        assert_eq!(count.tip(), "Landed: a, b");
    }

    #[test]
    fn long_lists_are_cut() {
        let names = |n: usize| (1..=n).map(|i| format!("b{i}")).collect::<Vec<_>>();
        assert_eq!(named(&names(2), ", then "), "b1, then b2");
        assert_eq!(named(&names(6), ", "), "b1, b2, b3, b4 and 2 more");
        assert_eq!(listed(&names(2)), ["b1", "b2"]);
        assert_eq!(listed(&names(6)), ["b1", "b2", "b3", "b4", "2 more"]);
        assert_eq!((clock(65_000), took(400)), ("1:05".into(), "<1s".into()));
    }

    #[test]
    fn a_card_tells_the_wait_the_checks_and_the_failure() {
        let queued = merge(MergeState::Queued {
            ahead: vec!["a".into(), "b".into()],
        });
        assert_eq!(
            queued.card(65_000),
            [CardLine::Step {
                glyph: StepGlyph::Clock,
                text: "Waiting for a, then b".into(),
                time: Some("1:05".into()),
            }]
        );
        let mut checks = merge(running(true));
        checks.row.attempt = 2;
        checks.row.last = Some(MergeFailure {
            at_ms: 0,
            ran_ms: 2_000,
            turn_over: false,
            why: MergeFailed::Conflict {
                files: vec!["x".into(), "y".into()],
            },
        });
        let card = checks.card(4_000);
        assert_eq!(
            card[0],
            CardLine::Step {
                glyph: StepGlyph::Warn,
                text: "Try 1. Conflicts in 2 files".into(),
                time: Some("0:02".into()),
            }
        );
        assert!(
            matches!(&card[1], CardLine::Step { text, time, .. } if text == "check" && time.as_deref() == Some("0:03"))
        );
        let mut refused = merge(failed(MergeFailed::Refused {
            message: "no".into(),
        }));
        refused.follow = Follow::Asks;
        let card = refused.card(0);
        assert_eq!(card[1], CardLine::Output(vec!["no".into()]));
        assert!(
            matches!(&card[2], CardLine::Step { glyph: StepGlyph::Ask, text, .. } if text == "The agent waits for you")
        );
        let landed = merge(MergeState::Landed {
            head: None,
            commits: Some(3),
            removed: false,
            until_ms: None,
        });
        assert!(
            matches!(&landed.card(0)[0], CardLine::Step { text, .. } if text == "Landed on main, 3 commits")
        );
    }

    #[test]
    fn a_waiting_merge_says_how_many_go_first() {
        assert_eq!(waiting("feat", "main", 0), "Merging feat into main next");
        assert_eq!(
            waiting("feat", "main", 2),
            "Merging feat into main after 2 other merges"
        );
    }
}
