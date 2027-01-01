//! Which worktrees wait for review, and in what order: the riskiest
//! first.
//!
//! A worktree waits when it isn't a project's main checkout, has changes
//! against its base, isn't merging, and has agents, none of them at work
//! or asking something: their work is done and nothing has merged it.
//!
//! Risk, highest first: reward-hacking signals other than protected
//! paths, then changes to protected paths, then checks whose latest run
//! failed or quarantined tests, then the diff's size.

use std::collections::HashMap;

use rampant_protocol::{Evidence, SessionStatus, SignalKind, WorktreeRef};
use rampant_view::sidebar::SidebarModel;
use rampant_view::sidebar::model::{AgentRow, WorktreeGroup};

/// A worktree waiting for review, with what ranks it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub worktree: WorktreeRef,
    pub label: String,
    pub project: String,
    /// The branch it merges into.
    pub base: Option<String>,
    /// The agent to send a rejection's note to: the latest there.
    pub agent: Option<rampant_model::SessionId>,
    pub risk: Risk,
}

/// What ranks a worktree, compared field by field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Risk {
    /// Signals other than protected paths.
    pub signals: usize,
    /// Protected paths changed.
    pub protected: usize,
    /// Checks whose latest run failed, and tests quarantined in them.
    pub checks: usize,
    /// Lines added and removed.
    pub lines: u64,
    pub files: u64,
}

impl Risk {
    /// The risk of `group` as the sidebar has it, with its evidence if
    /// fetched: the evidence's signals and diff are the fresher.
    pub fn of(group: &WorktreeGroup, evidence: Option<&Evidence>) -> Self {
        let signals = evidence
            .filter(|e| e.signals_checked_ms.is_some())
            .map_or(&group.signals, |e| &e.signals);
        let protected = (signals.iter())
            .filter(|s| s.kind == SignalKind::Protected)
            .count();
        let checks = evidence.map_or(0, |e| {
            (e.latest_checks().iter())
                .map(|r| usize::from(r.outcome == "fail") + r.quarantined.len())
                .sum()
        });
        let (lines, files) = match (evidence.and_then(|e| e.diff.as_ref()), group.diff) {
            (Some(d), _) => (d.added() + d.removed(), d.files.len() as u64),
            (None, Some(d)) => (d.added + d.deleted, d.files),
            (None, None) => (0, 0),
        };
        Self {
            signals: signals.len() - protected,
            protected,
            checks,
            lines,
            files,
        }
    }

    /// What it says in a line, the riskiest first; empty for none.
    pub fn flags(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.signals > 0 {
            out.push(rampant_view::fmt::plural(self.signals, "signal", "signals"));
        }
        if self.protected > 0 {
            out.push(rampant_view::fmt::plural(
                self.protected,
                "protected path",
                "protected paths",
            ));
        }
        if self.checks > 0 {
            out.push(rampant_view::fmt::plural(
                self.checks,
                "check failing",
                "checks failing",
            ));
        }
        out
    }
}

/// Whether the agent's work is done: not at work, asking nothing.
fn done(agent: &AgentRow) -> bool {
    matches!(
        agent.status,
        SessionStatus::Idle {} | SessionStatus::Ended { .. }
    ) && !agent.underway
        && !agent.unprompted
        && agent.open_request.is_none()
}

fn changed(group: &WorktreeGroup) -> bool {
    let some = |d: Option<rampant_protocol::DiffStat>| d.is_some_and(|d| d.files > 0);
    some(group.diff) || some(group.uncommitted)
}

/// The worktrees of `model` that wait for review, the riskiest first,
/// ranked with the evidence fetched so far.
pub fn waiting(model: &SidebarModel, evidence: &HashMap<String, Evidence>) -> Vec<Waiting> {
    let mut out = Vec::new();
    for project in &model.projects {
        for group in &project.worktrees {
            if group.main || group.folder || group.agents.is_empty() {
                continue;
            }
            let at = WorktreeRef {
                project: project.id.clone(),
                path: group.path.clone(),
            };
            if !changed(group)
                || !group.agents.iter().all(done)
                || rampant_view::sidebar::merge::of_worktree(model, &at).is_some()
            {
                continue;
            }
            out.push(Waiting {
                risk: Risk::of(group, evidence.get(&group.path)),
                label: group.label.clone(),
                project: project.name.clone(),
                base: group.base.clone(),
                agent: group.agents.last().map(|a| a.id),
                worktree: at,
            });
        }
    }
    out.sort_by(|a, b| b.risk.cmp(&a.risk).then_with(|| a.label.cmp(&b.label)));
    out
}

#[cfg(test)]
mod tests {
    use rampant_protocol::{
        DiffStat, DiffStats, EvidenceCheck, FileStat, ProjectId, Row, WorktreeSignal,
    };

    use super::*;
    use crate::testing::{project, session, worktree};

    fn changed_worktree(path: &str, lines: u64, signals: &[SignalKind]) -> Row {
        let mut row = worktree("p1", path, Some(&path[1..]), false);
        if let Row::Worktree(w) = &mut row {
            w.diff = Some(DiffStat {
                files: 1,
                added: lines,
                deleted: 0,
            });
            w.signals = (signals.iter())
                .map(|&kind| WorktreeSignal {
                    kind,
                    path: "src/x.rs".into(),
                    line: None,
                    matched: String::new(),
                    text: String::new(),
                })
                .collect();
        }
        row
    }

    fn model(rows: Vec<Row>) -> SidebarModel {
        crate::app::tests::connected(rows).sidebar.model.clone()
    }

    fn idle(n: u8, path: &str) -> Row {
        session(n, Some(("p1", path)), "work", SessionStatus::Idle {})
    }

    #[test]
    fn only_finished_changed_worktrees_wait() {
        let m = model(vec![
            project("p1", "alpha"),
            worktree("p1", "/alpha", Some("main"), true),
            changed_worktree("/done", 5, &[]),
            idle(1, "/done"),
            changed_worktree("/busy", 5, &[]),
            session(2, Some(("p1", "/busy")), "work", SessionStatus::Working {}),
            worktree("p1", "/clean", Some("clean"), false),
            idle(3, "/clean"),
            changed_worktree("/alone", 5, &[]),
        ]);
        let got: Vec<String> = (waiting(&m, &HashMap::new()).into_iter())
            .map(|w| w.label)
            .collect();
        assert_eq!(got, ["done"]);
    }

    #[test]
    fn signals_rank_before_protected_paths_before_checks_before_size() {
        let mut rows = vec![project("p1", "alpha")];
        for (n, (path, lines, signals)) in [
            ("/big", 900, vec![]),
            ("/small", 3, vec![]),
            ("/guarded", 1, vec![SignalKind::Protected]),
            ("/skips", 1, vec![SignalKind::TestSkipped]),
            ("/failing", 2, vec![]),
        ]
        .into_iter()
        .enumerate()
        {
            rows.push(changed_worktree(path, lines, &signals));
            rows.push(idle(n as u8 + 1, path));
        }
        let m = model(rows);
        let failing = Evidence {
            project: ProjectId("p1".into()),
            worktree: "/failing".into(),
            checks: vec![EvidenceCheck {
                check: "test".into(),
                outcome: "fail".into(),
                ..Default::default()
            }],
            diff: Some(DiffStats {
                files: vec![FileStat {
                    path: "a".into(),
                    added: 2,
                    removed: 0,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let evidence = HashMap::from([("/failing".to_owned(), failing)]);
        let got: Vec<String> = (waiting(&m, &evidence).into_iter())
            .map(|w| w.label)
            .collect();
        assert_eq!(got, ["skips", "guarded", "failing", "big", "small"]);
    }

    #[test]
    fn a_checks_latest_pass_clears_it() {
        let run = |outcome: &str| EvidenceCheck {
            check: "test".into(),
            outcome: outcome.into(),
            ..Default::default()
        };
        let e = Evidence {
            checks: vec![run("fail"), run("pass")],
            ..Default::default()
        };
        let m = model(vec![
            project("p1", "alpha"),
            changed_worktree("/a", 1, &[]),
            idle(1, "/a"),
        ]);
        let group = &m.projects[0].worktrees[0];
        assert_eq!(Risk::of(group, Some(&e)).checks, 0);
    }
}
