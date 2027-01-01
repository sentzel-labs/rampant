//! Worktree operations in the app, their results acked by hand: the
//! actions sent for rebase, merge, update and remove, what their results
//! say, the sheets they open and what confirming them sends.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_keymap::Cmd;
use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, BusyAgent, BusyReason, Created, FetchBody, FetchId, FetchReq, GitAct,
    ProjectId, Rejection, RemovalPolicy, SessionStatus, WorktreeInspection, WorktreeRef,
};

use super::{Do, run};
use crate::app::tests::connected;
use crate::app::{App, Effect};
use crate::event::Event;
use crate::testing::{project, session, sid, worktree};
use crate::views::{Out, Ui};

pub(crate) const W: u16 = 140;
pub(crate) const H: u16 = 34;

pub(crate) fn at(path: &str) -> WorktreeRef {
    WorktreeRef {
        project: ProjectId("p1".into()),
        path: path.into(),
    }
}

/// The app with its fetches and actions collected, answered by hand.
pub(crate) struct Harness {
    pub app: App,
    next: u32,
    pub fetches: Vec<(FetchId, FetchReq)>,
    pub acts: Vec<(ActionId, Action)>,
}

impl Harness {
    /// Project alpha: its main checkout `/alpha` on `main`, a worktree
    /// `/a` on `feature`, and session 1 there `status`.
    pub fn new(status: SessionStatus) -> Self {
        Self::of(vec![
            project("p1", "alpha"),
            worktree("p1", "/alpha", Some("main"), true),
            worktree("p1", "/a", Some("feature"), false),
            session(1, Some(("p1", "/a")), "fix the bug", status),
        ])
    }

    pub fn of(rows: Vec<rampant_protocol::Row>) -> Self {
        Self::of_app(connected(rows))
    }

    pub fn of_app(app: App) -> Self {
        Self {
            app,
            next: 100,
            fetches: Vec::new(),
            acts: Vec::new(),
        }
    }

    pub fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Fetch(req) => {
                    let id = FetchId(self.next);
                    self.next += 1;
                    self.app.fetch_sent(id, &req);
                    self.fetches.push((id, req));
                }
                Effect::Act { id, action } => self.acts.push((id, action)),
                _ => {}
            }
        }
    }

    pub fn run(&mut self, what: Do) {
        let mut out = Out::default();
        run(&mut self.app, what, &mut out);
        let effects = self.app.apply(out);
        self.take(effects);
    }

    pub fn ui(&mut self, ui: Ui) {
        let mut out = Out::default();
        out.ui(ui);
        let effects = self.app.apply(out);
        self.take(effects);
    }

    pub fn command(&mut self, cmd: Cmd) {
        self.ui(Ui::Command(cmd));
    }

    pub fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let event = Event::Key(KeyEvent::new(code, modifiers));
        let effects = self.app.update(event, Instant::now());
        self.take(effects);
    }

    pub fn press(&mut self, c: char) {
        self.key(KeyCode::Char(c), KeyModifiers::NONE);
    }

    pub fn typed(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(c));
    }

    pub fn enter(&mut self) {
        self.key(KeyCode::Enter, KeyModifiers::NONE);
    }

    pub fn asked(&mut self, pick: impl Fn(&FetchReq) -> bool) -> Option<(FetchId, FetchReq)> {
        let at = self.fetches.iter().position(|(_, r)| pick(r))?;
        Some(self.fetches.remove(at))
    }

    pub fn answer(&mut self, id: FetchId, body: FetchBody) {
        let now = Instant::now();
        let fetched = rampant_client::Event::Fetched {
            req: id,
            body: Ok(body),
        };
        let effects = self.app.update(Event::Sync(fetched), now);
        self.take(effects);
        let effects = self.app.flush(now);
        self.take(effects);
    }

    pub fn reply(&mut self, pick: impl Fn(&FetchReq) -> bool, body: FetchBody) {
        let (id, _) = (self.asked(pick)).unwrap_or_else(|| panic!("not asked: {:?}", self.fetches));
        self.answer(id, body);
    }

    pub fn ack(&mut self, id: ActionId, result: ActResult) {
        let now = Instant::now();
        let ack = rampant_client::Event::Ack {
            action_id: id,
            result,
        };
        let effects = self.app.update(Event::Sync(ack), now);
        self.take(effects);
        let effects = self.app.flush(now);
        self.take(effects);
    }

    /// The action sent last that `pick` takes, taken out.
    pub fn sent(&mut self, pick: impl Fn(&Action) -> bool) -> (ActionId, Action) {
        let at = (self.acts.iter().rposition(|(_, a)| pick(a)))
            .unwrap_or_else(|| panic!("not sent: {:?}", self.acts));
        self.acts.remove(at)
    }

    pub fn screen(&self) -> String {
        crate::screen(&self.app, W, H)
    }

    pub fn message(&self) -> Option<String> {
        self.app.messages.current().map(|m| m.text.clone())
    }
}

pub(crate) fn done(created: Option<Created>) -> ActResult {
    ActResult::Done {
        created,
        draft_rev: None,
    }
}

pub(crate) fn rejected(reason: Rejection) -> ActResult {
    ActResult::Rejected { reason }
}

fn inspection(extra: serde_json::Value) -> WorktreeInspection {
    let mut v = serde_json::json!({
        "path": "/a",
        "branch": "feature",
        "unpushed_count": 0,
        "upstream": {"None": {}},
        "token": "t",
    });
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}

#[test]
fn a_rebase_sends_its_action_and_says_how_it_went() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Rebase(at("/a")));
    let (id, action) = h.sent(|a| matches!(a, Action::RebaseWorktree { .. }));
    assert_eq!(
        action,
        Action::RebaseWorktree {
            worktree: at("/a"),
            onto: None,
            from: None,
            set_aside: None,
        }
    );
    assert_eq!(h.message().as_deref(), Some("Rebasing feature…"));
    h.ack(
        id,
        done(Some(Created::Rebased {
            branch: "feature".into(),
            onto: "main".into(),
            moved: true,
            commits: Some(2),
            set_aside: None,
        })),
    );
    // Its toast offers to undo it, which `u` takes.
    let toast = h.app.shell.toasts.current().cloned().expect("a toast");
    assert_eq!(toast.text, "Rebased feature onto main, 2 commits.");
    let screen = h.screen();
    let line = (screen.lines()).find(|l| l.contains("Rebased feature onto main"));
    assert!(
        line.is_some_and(|l| l.contains(" u ") && l.contains("Undo")),
        "{screen}"
    );
    h.app.focus = crate::app::Focus::Sidebar;
    h.press('u');
    let (undo, action) = h.sent(|a| matches!(a, Action::Git { .. }));
    assert_eq!(
        action,
        Action::Git {
            worktree: at("/a"),
            act: GitAct::UndoRebase { rebase: id },
        }
    );
    h.ack(undo, done(None));
    assert_eq!(h.message().as_deref(), Some("Undone"));
    assert!(h.app.shell.toasts.current().is_none());

    h.run(Do::Rebase(at("/a")));
    let (id, _) = h.sent(|a| matches!(a, Action::RebaseWorktree { .. }));
    let stopped = Rejection::RebaseStopped {
        onto: "main".into(),
        conflicts: vec!["a.rs".into()],
        set_aside: false,
    };
    h.ack(id, rejected(stopped));
    let said = h.message().unwrap();
    assert!(
        said.starts_with("Rebasing feature onto main stopped at a conflict in a.rs."),
        "{said}"
    );
}

#[test]
fn a_rebase_waits_while_one_is_on_its_way() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Rebase(at("/a")));
    assert!(h.app.shell.work.busy(&at("/a")).is_some());
    assert!(super::rebase::rebase_blocked(&h.app, Some(&at("/a"))).is_some());
    assert!(
        super::rebase::rebase_blocked(&h.app, Some(&at("/alpha"))).is_some(),
        "main"
    );
}

#[test]
fn a_merge_asks_to_remove_the_worktree_after() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Merge {
        allow_flagged: false,
        worktree: at("/a"),
        rebase_busy: false,
    });
    let (id, action) = h.sent(|a| matches!(a, Action::MergeWorktree { .. }));
    assert!(matches!(
        action,
        Action::MergeWorktree {
            wait: false,
            remove: false,
            rebase_busy: false,
            no_verify: false,
            ..
        }
    ));
    h.ack(
        id,
        done(Some(Created::Merged {
            branch: "feature".into(),
            into: "main".into(),
            moved: true,
            commits: Some(1),
            rebased: false,
        })),
    );
    let screen = h.screen();
    assert!(screen.contains("Merged feature"), "{screen}");
    assert!(screen.contains("Remove the worktree now?"), "{screen}");
    assert!(screen.contains("Remove worktree…"), "{screen}");
    // Confirming opens the remove sheet, which looks first.
    h.enter();
    assert!(
        h.asked(|r| matches!(r, FetchReq::InspectWorktree { .. }))
            .is_some()
    );
}

#[test]
fn a_merge_under_a_working_agent_asks_before_it_rebases() {
    let mut h = Harness::new(SessionStatus::Working {});
    h.run(Do::Merge {
        allow_flagged: false,
        worktree: at("/a"),
        rebase_busy: false,
    });
    let (id, _) = h.sent(|a| matches!(a, Action::MergeWorktree { .. }));
    let busy = Rejection::Busy {
        reason: BusyReason::Turn {},
        agent: Some(BusyAgent {
            session: sid(1),
            checkout: "/a".into(),
            rebase_onto: Some("main".into()),
        }),
    };
    h.ack(id, rejected(busy));
    let screen = h.screen();
    assert!(screen.contains("Rebase and merge"), "{screen}");
    assert!(
        screen.contains("main has commits feature lacks"),
        "{screen}"
    );
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::MergeWorktree { .. }));
    assert!(
        matches!(
            action,
            Action::MergeWorktree {
                rebase_busy: true,
                ..
            }
        ),
        "{action:?}"
    );
}

#[test]
fn update_main_sends_a_git_update() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Update {
        worktree: at("/alpha"),
        busy: false,
    });
    let (id, action) = h.sent(|a| matches!(a, Action::Git { .. }));
    assert!(matches!(
        action,
        Action::Git {
            act: GitAct::Update { busy: false, .. },
            ..
        }
    ));
    h.ack(
        id,
        done(Some(Created::Git(rampant_protocol::GitDone::Updated {
            branch: "main".into(),
            from: "origin/main".into(),
            commits: 3,
        }))),
    );
    assert_eq!(
        h.message().as_deref(),
        Some("Updated main, 3 commits from origin/main.")
    );
}

#[test]
fn a_clean_worktree_is_removed_straight_away() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Remove {
        worktree: at("/a"),
        merge: false,
    });
    let clean = inspection(serde_json::json!({}));
    h.reply(
        |r| matches!(r, FetchReq::InspectWorktree { .. }),
        FetchBody::InspectWorktree {
            inspection: Box::new(clean),
        },
    );
    let (_, action) = h.sent(|a| matches!(a, Action::RemoveWorktree { .. }));
    assert!(
        matches!(
            &action,
            Action::RemoveWorktree {
                token,
                policy: RemovalPolicy::Manual { allow_processes: false },
                ..
            } if token == "t"
        ),
        "{action:?}"
    );
}

#[test]
fn a_worktree_with_changes_asks_before_it_goes() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Remove {
        worktree: at("/a"),
        merge: false,
    });
    let dirty = inspection(serde_json::json!({"changed": ["src/a.rs"], "untracked": ["notes.md"]}));
    h.reply(
        |r| matches!(r, FetchReq::InspectWorktree { .. }),
        FetchBody::InspectWorktree {
            inspection: Box::new(dirty),
        },
    );
    assert!(
        !h.acts
            .iter()
            .any(|(_, a)| matches!(a, Action::RemoveWorktree { .. }))
    );
    let screen = h.screen();
    assert!(screen.contains("Remove worktree · feature"), "{screen}");
    assert!(screen.contains("1 uncommitted · 1 untracked"), "{screen}");
    h.enter();
    let (id, _) = h.sent(|a| matches!(a, Action::RemoveWorktree { .. }));
    h.ack(
        id,
        done(Some(Created::Removed {
            snapshot: "s".into(),
            branch: rampant_protocol::RemovedBranch::Kept {},
            config_error: None,
        })),
    );
    // Its toast restores it from the snapshot.
    let toast = h.app.shell.toasts.current().cloned().expect("a toast");
    assert_eq!(toast.text, "Removed feature");
    assert_eq!(toast.offer.label(), "Restore");
    h.app.focus = crate::app::Focus::Sidebar;
    h.press('u');
    let (_, action) = h.sent(|a| matches!(a, Action::RestoreWorktree { .. }));
    assert_eq!(
        action,
        Action::RestoreWorktree {
            project: ProjectId("p1".into()),
            snapshot: "s".into(),
        }
    );
}

#[test]
fn fork_and_hand_over_send_their_actions() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Fork(sid(1)));
    let (_, action) = h.sent(|a| matches!(a, Action::ForkSession { .. }));
    assert_eq!(
        action,
        Action::ForkSession {
            session: sid(1),
            at: None
        }
    );
    h.run(Do::HandOver(sid(1), rampant_model::Harness::Pi));
    let (id, action) = h.sent(|a| matches!(a, Action::HandOver { .. }));
    assert_eq!(
        action,
        Action::HandOver {
            session: sid(1),
            to: rampant_model::Harness::Pi
        }
    );
    h.ack(id, rejected(Rejection::NotFound {}));
    assert!(h.message().unwrap().starts_with("Couldn't hand over:"));
}

#[test]
fn a_move_to_a_new_branch_sends_it() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Move {
        session: sid(1),
        to: rampant_protocol::MoveTarget::NewBranch {
            name: "next".into(),
            base: None,
        },
        with_changes: true,
    });
    let (id, action) = h.sent(|a| matches!(a, Action::MoveSession { .. }));
    assert!(matches!(
        action,
        Action::MoveSession {
            with_changes: true,
            go_on: false,
            ..
        }
    ));
    h.ack(id, rejected(Rejection::WorktreeBusy {}));
    assert_eq!(
        h.message().as_deref(),
        Some("Couldn't move the session: another worktree operation is running")
    );
}

#[test]
fn the_worktree_menu_offers_its_operations() {
    let h = Harness::new(SessionStatus::Idle {});
    let entries = super::base::worktree_entries(&h.app, &at("/a"));
    let labels: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
    for label in [
        "Rebase onto its base",
        "Merge into its base",
        "Remove worktree…",
    ] {
        assert!(labels.contains(&label), "{labels:?}");
    }
    let main = super::base::worktree_entries(&h.app, &at("/alpha"));
    assert!(!main.iter().any(|e| e.label == "Remove worktree…"));
}

#[test]
fn removing_from_the_keymap_needs_a_worktree() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.command(Cmd::RecentlyRemoved);
    // The project is the one shown: its recently removed list asks.
    let asked = h.asked(|r| matches!(r, FetchReq::RemovedWorktrees { .. }));
    if asked.is_none() {
        assert_eq!(h.message().as_deref(), Some("No project is selected."));
    }
}

pub(crate) fn candidate(
    path: &str,
    reasons: &[rampant_protocol::CleanupReason],
) -> rampant_protocol::CleanupCandidate {
    serde_json::from_value(serde_json::json!({
        "worktree": {"project": "p1", "path": path},
        "branch": path.trim_start_matches('/'),
        "reasons": reasons,
        "holds": [],
    }))
    .unwrap()
}

/// Opens the clean-up sheet on `rows`, rampantd listing them.
fn clean_up(rows: Vec<rampant_protocol::CleanupCandidate>) -> Harness {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.command(Cmd::CleanUpWorktrees);
    h.reply(
        |r| matches!(r, FetchReq::CleanupCandidates { .. }),
        FetchBody::CleanupCandidates {
            rows,
            failed: Vec::new(),
        },
    );
    h
}

/// Answers each check the sheet asks, as clean, until it asks no more;
/// returns how many it asked at once at most.
fn check_all(h: &mut Harness) -> usize {
    let mut most = 0;
    loop {
        let asked: Vec<_> = (h.fetches.iter())
            .filter(|(_, r)| matches!(r, FetchReq::InspectWorktree { .. }))
            .cloned()
            .collect();
        if asked.is_empty() {
            return most;
        }
        most = most.max(asked.len());
        for (id, req) in asked {
            h.fetches.retain(|(i, _)| *i != id);
            let FetchReq::InspectWorktree { worktree } = req else {
                unreachable!()
            };
            let inspection = inspection(serde_json::json!({ "path": worktree.path }));
            h.answer(
                id,
                FetchBody::InspectWorktree {
                    inspection: Box::new(inspection),
                },
            );
        }
    }
}

#[test]
fn clean_up_ticks_merged_worktrees_checks_two_at_a_time_and_removes_four() {
    use rampant_protocol::CleanupReason::{Idle, PrMerged};
    let mut rows: Vec<_> = (1..=6)
        .map(|n| candidate(&format!("/m{n}"), &[PrMerged]))
        .collect();
    rows.push(candidate("/idle", &[Idle]));
    let mut h = clean_up(rows);
    let text = h.screen();
    assert!(text.contains("PR merged"), "{text}");
    assert!(text.contains("Idle"), "{text}");
    assert_eq!(check_all(&mut h), super::cleanup::FETCHING_AT_ONCE);
    h.enter();
    let removing = |h: &Harness| {
        (h.acts.iter())
            .filter(|(_, a)| matches!(a, Action::RemoveWorktree { .. }))
            .count()
    };
    // Only the merged ones were ticked, and they go four at a time.
    assert_eq!(removing(&h), super::cleanup::REMOVING_AT_ONCE);
    let (id, first) = h.sent(|a| matches!(a, Action::RemoveWorktree { .. }));
    h.ack(id, done(None));
    assert_eq!(removing(&h), super::cleanup::REMOVING_AT_ONCE);
    let mut gone: Vec<_> = std::iter::once(first)
        .chain((h.acts.iter()).map(|(_, a)| a.clone()))
        .filter_map(|a| match a {
            Action::RemoveWorktree { worktree, .. } => Some(worktree.path),
            _ => None,
        })
        .collect();
    gone.sort();
    assert_eq!(gone, ["/m1", "/m2", "/m3", "/m4", "/m5"]);
    while let Some(at) =
        (h.acts.iter()).position(|(_, a)| matches!(a, Action::RemoveWorktree { .. }))
    {
        let (id, _) = h.acts.remove(at);
        h.ack(id, done(None));
    }
    let text = h.screen();
    assert!(text.contains("Removed"), "{text}");
    assert!(!(h.acts.iter()).any(
        |(_, a)| matches!(a, Action::RemoveWorktree { worktree, .. } if worktree.path == "/idle")
    ));
}

#[test]
fn clean_up_removes_only_what_is_ticked() {
    use rampant_protocol::CleanupReason::PrMerged;
    let mut h = clean_up(vec![
        candidate("/m1", &[PrMerged]),
        candidate("/m2", &[PrMerged]),
    ]);
    check_all(&mut h);
    // The cursor starts on the first group's heading; the next line is
    // /m1, which Space unticks.
    h.key(KeyCode::Down, KeyModifiers::NONE);
    h.press(' ');
    h.enter();
    let gone: Vec<_> = (h.acts.iter())
        .filter_map(|(_, a)| match a {
            Action::RemoveWorktree { worktree, .. } => Some(worktree.path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(gone, ["/m2"]);
}

/// A flagged worktree's merge asks first, listing the flags, and sends
/// the merge as allowed only once confirmed.
#[test]
fn a_flagged_worktrees_merge_asks_first() {
    let mut flagged = worktree("p1", "/a", Some("feature"), false);
    if let rampant_protocol::Row::Worktree(w) = &mut flagged {
        w.signals = vec![rampant_protocol::WorktreeSignal {
            kind: rampant_protocol::SignalKind::TestSkipped,
            path: "tests/a.rs".into(),
            line: Some(3),
            matched: "#[ignore".into(),
            text: "#[ignore]".into(),
        }];
    }
    let mut h = Harness::of(vec![
        project("p1", "alpha"),
        worktree("p1", "/alpha", Some("main"), true),
        flagged,
        session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
    ]);
    h.run(Do::Merge {
        allow_flagged: false,
        worktree: at("/a"),
        rebase_busy: false,
    });
    assert!(h.acts.is_empty(), "sent before confirming");
    let screen = h.screen();
    assert!(screen.contains("1 reward-hacking signal"), "{screen}");
    assert!(screen.contains("test skipped: tests/a.rs:3"), "{screen}");
    assert!(screen.contains("Merge anyway"), "{screen}");
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::MergeWorktree { .. }));
    assert!(matches!(
        action,
        Action::MergeWorktree {
            allow_flagged: true,
            ..
        }
    ));
}
