use crossterm::event::{KeyCode, KeyModifiers};
use rampant_keymap::Cmd;
use rampant_protocol::{
    Action, DiffStat, DiffStats, Evidence, EvidenceCheck, EvidenceUsage, FetchBody, FetchReq,
    FileStat, ProjectId, Row, RuleSuggestion, SessionStatus, SignalKind, TaskCall, WorktreeSignal,
};

use crate::app::Focus;
use crate::testing::{project, session, sid, worktree};
use crate::worktree::tests::{Harness, at};

fn changed(path: &str, branch: &str, lines: u64, signal: Option<SignalKind>) -> Row {
    let mut row = worktree("p1", path, Some(branch), false);
    if let Row::Worktree(w) = &mut row {
        w.base = Some("main".into());
        w.commits = 1;
        w.diff = Some(DiffStat {
            files: 2,
            added: lines,
            deleted: 1,
        });
        w.signals = signal
            .into_iter()
            .map(|kind| WorktreeSignal {
                kind,
                path: "src/lib.rs".into(),
                line: Some(3),
                matched: "#[ignore]".into(),
                text: "#[ignore]".into(),
            })
            .collect();
    }
    row
}

/// `/a` on `feature`, finished with a small change; `/b` on `risky`,
/// finished with a test skipped; `/c` on `busy`, its agent at work.
fn reviewing() -> Harness {
    let mut h = Harness::of(vec![
        project("p1", "alpha"),
        worktree("p1", "/alpha", Some("main"), true),
        changed("/a", "feature", 4, None),
        session(1, Some(("p1", "/a")), "add export", SessionStatus::Idle {}),
        changed("/b", "risky", 2, Some(SignalKind::TestSkipped)),
        session(2, Some(("p1", "/b")), "fix flake", SessionStatus::Idle {}),
        changed("/c", "busy", 9, None),
        session(3, Some(("p1", "/c")), "refactor", SessionStatus::Working {}),
    ]);
    h.app.focus = Focus::Sidebar;
    h
}

fn evidence(path: &str) -> Evidence {
    Evidence {
        project: ProjectId("p1".into()),
        worktree: path.into(),
        branch: Some("feature".into()),
        checks: vec![EvidenceCheck {
            check: "test".into(),
            trigger: "turn-end".into(),
            outcome: "fail".into(),
            exit_code: Some(101),
            duration_ms: 1200,
            passed: 7,
            failing: vec!["export::csv".into()],
            ..Default::default()
        }],
        signals_checked_ms: Some(1),
        diff: Some(DiffStats {
            base: "main".into(),
            files: vec![FileStat {
                path: "src/export.rs".into(),
                added: 4,
                removed: 1,
            }],
            ..Default::default()
        }),
        usage: Some(EvidenceUsage {
            tokens: 5400,
            cost_usd: Some(0.12),
        }),
        ..Default::default()
    }
}

/// Opens the queue with `v`, answering its fetches: no suggestions.
fn open_queue(h: &mut Harness) {
    h.press('v');
    while h
        .asked(|r| matches!(r, FetchReq::Evidence { .. }))
        .is_some()
    {}
    h.reply(
        |r| matches!(r, FetchReq::RuleSuggestions { fresh: false, .. }),
        FetchBody::RuleSuggestions {
            suggestions: Vec::new(),
        },
    );
}

fn down(h: &mut Harness) {
    h.key(KeyCode::Down, KeyModifiers::NONE);
}

/// Opens `/a`'s evidence from the queue, where it is second.
fn open_feature(h: &mut Harness) {
    open_queue(h);
    down(h);
    h.enter();
    h.reply(
        |r| matches!(r, FetchReq::Evidence { worktree } if worktree.path == "/a"),
        FetchBody::Evidence {
            evidence: Box::new(evidence("/a")),
        },
    );
}

#[test]
fn the_queue_lists_finished_worktrees_the_riskiest_first() {
    let mut h = reviewing();
    open_queue(&mut h);
    let screen = h.screen();
    let risky = screen.find("risky  alpha").expect(&screen);
    let feature = screen.find("feature  alpha").expect(&screen);
    assert!(risky < feature, "{screen}");
    assert!(screen.contains("⚑ 1 signal"), "{screen}");
    let queued = |branch: &str| (screen.lines()).any(|l| l.contains(branch) && l.contains("lines"));
    assert!(queued("feature") && !queued("busy"), "{screen}");
    assert!(screen.contains("Repeated corrections"), "{screen}");
}

#[test]
fn a_worktree_opens_on_its_evidence() {
    let mut h = reviewing();
    open_feature(&mut h);
    let screen = h.screen();
    for want in [
        "Review · feature",
        "Approve: merge into main",
        "Reject with a note…",
        "Open the changes",
        "FAIL `test`",
        "export::csv",
        "None found.",
        "1 file changed, +4 -1 against main",
        "src/export.rs",
        "5400 tokens, $0.12",
    ] {
        assert!(screen.contains(want), "{want}:\n{screen}");
    }
    // No evaluator verdict is stored: nothing shows for one.
    assert!(!screen.contains("Verdict"), "{screen}");
}

#[test]
fn the_evaluators_verdict_shows_with_the_evidence() {
    let evaluation = |verdict| rampant_protocol::EvidenceEvaluation {
        session: sid(9),
        harness: "claude".into(),
        model: Some("opus".into()),
        tree: "t".into(),
        head: None,
        verdict,
        reasons: "The new test asserts nothing.".into(),
        started_ms: 1,
        finished_ms: None,
    };
    for (verdict, want) in [
        (
            Some(rampant_protocol::Verdict::Reject),
            "✗ Reject  by an independent evaluator (claude, opus)",
        ),
        (None, "Evaluating… (claude, opus)"),
    ] {
        let mut h = reviewing();
        open_queue(&mut h);
        down(&mut h);
        h.enter();
        let mut e = evidence("/a");
        e.evaluation = Some(evaluation(verdict));
        h.reply(
            |r| matches!(r, FetchReq::Evidence { worktree } if worktree.path == "/a"),
            FetchBody::Evidence {
                evidence: Box::new(e),
            },
        );
        let screen = h.screen();
        assert!(screen.contains("Verdict"), "{screen}");
        assert!(screen.contains(want), "{want}:\n{screen}");
        assert_eq!(
            screen.contains("The new test asserts nothing."),
            verdict.is_some(),
            "{screen}"
        );
    }
}

#[test]
fn approving_merges_it() {
    let mut h = reviewing();
    open_feature(&mut h);
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::MergeWorktree { .. }));
    let Action::MergeWorktree { worktree, .. } = action else {
        unreachable!()
    };
    assert_eq!(worktree, at("/a"));
}

#[test]
fn approving_a_flagged_worktree_asks_first() {
    let mut h = reviewing();
    open_queue(&mut h);
    h.enter();
    h.reply(
        |r| matches!(r, FetchReq::Evidence { .. }),
        FetchBody::Evidence {
            evidence: Box::new(evidence("/b")),
        },
    );
    h.enter();
    assert!(h.screen().contains("Merge anyway"), "{}", h.screen());
    assert!(
        !(h.acts.iter()).any(|(_, a)| matches!(a, Action::MergeWorktree { .. })),
        "{:?}",
        h.acts
    );
}

#[test]
fn rejecting_sends_the_note_and_can_make_it_a_rule() {
    let mut h = reviewing();
    open_feature(&mut h);
    down(&mut h);
    h.enter();
    assert!(h.screen().contains("Reject · feature"), "{}", h.screen());
    h.typed("use the csv crate instead of hand-rolled quoting");
    h.enter();
    let (_, sent) = h.sent(|a| matches!(a, Action::Send { .. }));
    let Action::Send { session, text, .. } = sent else {
        unreachable!()
    };
    assert_eq!(session, sid(1));
    assert_eq!(text, "use the csv crate instead of hand-rolled quoting");
    assert!(h.screen().contains("Make this a rule"), "{}", h.screen());
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::Task(_)));
    let Action::Task(TaskCall::Add {
        project,
        title,
        body,
        accept,
        ..
    }) = action
    else {
        unreachable!()
    };
    assert_eq!(project, ProjectId("p1".into()));
    assert!(
        title.starts_with("Make a rule: use the csv crate"),
        "{title}"
    );
    assert!(
        body.contains("> use the csv crate instead of hand-rolled quoting"),
        "{body}"
    );
    assert!(
        body.contains("rejecting the changes on `feature`"),
        "{body}"
    );
    assert!(
        accept.contains("fails on the corrected pattern"),
        "{accept}"
    );
    assert!(
        !(h.acts.iter()).any(|(_, a)| matches!(a, Action::CreateWorktree { .. })),
        "{:?}",
        h.acts
    );
}

#[test]
fn suggested_rules_list_afresh_from_the_palette() {
    let mut h = reviewing();
    h.command(Cmd::CommandPalette);
    let _ = h.asked(|r| matches!(r, FetchReq::Watches { .. }));
    h.typed("suggest-rules");
    h.enter();
    assert!(
        !(h.fetches.iter()).any(|(_, r)| matches!(r, FetchReq::Evidence { .. })),
        "{:?}",
        h.fetches
    );
    h.reply(
        |r| matches!(r, FetchReq::RuleSuggestions { fresh: true, .. }),
        FetchBody::RuleSuggestions {
            suggestions: vec![RuleSuggestion {
                text: "never unwrap in library code".into(),
                sessions: 4,
                examples: Vec::new(),
            }],
        },
    );
    let screen = h.screen();
    assert!(
        screen.contains("“never unwrap in library code”"),
        "{screen}"
    );
    assert!(screen.contains("said in 4 sessions"), "{screen}");
    h.enter();
    // The ledger refuses the task: a worktree's agent gets it instead.
    let (id, _) = h.sent(|a| matches!(a, Action::Task(_)));
    h.ack(
        id,
        crate::worktree::tests::rejected(rampant_protocol::Rejection::NotReady {}),
    );
    let (_, action) = h.sent(|a| matches!(a, Action::CreateWorktree { .. }));
    let Action::CreateWorktree { prompt, .. } = action else {
        unreachable!()
    };
    assert!(prompt.unwrap().contains("> never unwrap in library code"));
}
