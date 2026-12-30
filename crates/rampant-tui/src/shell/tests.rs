//! The sidebar's keys on chosen sessions, the undo toast and the commands
//! that walk the agents, as the desktop app's `chosen_tests`,
//! `archive_row_tests` and `shell/keys.rs` tests pin them.

use crossterm::event::{KeyCode, KeyModifiers};
use rampant_keymap::Cmd;
use rampant_protocol::{Action, Rejection, SessionStatus};

use crate::app::Focus;
use crate::sidebar::Item;
use crate::testing::{project, session, sid, worktree};
use crate::worktree::tests::{Harness, done, rejected};

/// Project alpha with three idle agents in its main checkout, the sidebar
/// on the first.
fn three() -> Harness {
    let mut h = Harness::of(vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
        session(1, Some(("p1", "/a")), "one", SessionStatus::Idle {}),
        session(2, Some(("p1", "/a")), "two", SessionStatus::Idle {}),
        session(3, Some(("p1", "/a")), "three", SessionStatus::Idle {}),
    ]);
    h.app.focus = Focus::Sidebar;
    h.app.sidebar.select(Item::Session(sid(1)));
    h
}

fn archived(h: &Harness) -> Vec<rampant_model::SessionId> {
    (h.acts.iter())
        .filter_map(|(_, a)| match a {
            Action::Archive { session, .. } => Some(*session),
            _ => None,
        })
        .collect()
}

#[test]
fn archive_takes_every_session_chosen_with_one_undo() {
    let mut h = three();
    // Space chooses the first, shift-j the next with it.
    h.press(' ');
    h.key(KeyCode::Char('J'), KeyModifiers::SHIFT);
    assert_eq!(h.app.sidebar.chosen.ids().len(), 2);
    h.press('a');
    let mut gone = archived(&h);
    gone.sort_by_key(|s| s.to_string());
    let mut want = vec![sid(1), sid(2)];
    want.sort_by_key(|s| s.to_string());
    assert_eq!(gone, want);
    for (id, _) in std::mem::take(&mut h.acts) {
        h.ack(id, done(None));
    }
    // One toast offers to undo both.
    let text = h.screen();
    assert_eq!(text.matches("Undo").count(), 1, "{text}");
    h.press('u');
    let mut undone: Vec<_> = (h.acts.iter())
        .filter_map(|(_, a)| match a {
            Action::UndoArchive { session, .. } => Some(*session),
            _ => None,
        })
        .collect();
    undone.sort_by_key(|s| s.to_string());
    assert_eq!(undone, want);
}

#[test]
fn a_refused_archive_says_why() {
    let mut h = three();
    h.press('a');
    let (id, _) = h.sent(|a| matches!(a, Action::Archive { .. }));
    h.ack(id, rejected(Rejection::Archived {}));
    let said = h.message().unwrap_or_default();
    assert!(said.contains("rchive"), "{said}");
    assert!(!h.screen().contains(" u  Undo"));
}

#[test]
fn hiding_the_sidebar_lets_go_of_the_chosen_rows() {
    let mut h = three();
    h.press(' ');
    assert!(!h.app.sidebar.chosen.ids().is_empty());
    h.command(Cmd::ToggleSidebar);
    assert!(h.app.sidebar.chosen.ids().is_empty());
}

#[test]
fn next_attention_says_when_no_agent_needs_you() {
    let mut h = three();
    h.command(Cmd::NextAttention);
    assert_eq!(h.message().as_deref(), Some("No agent needs you"));
}

#[test]
fn one_profile_has_no_switcher() {
    let mut h = three();
    h.command(Cmd::SwitchProfile);
    assert_eq!(h.message().as_deref(), Some("config.yaml sets one profile"));
    h.command(Cmd::LastProfile);
    assert_eq!(h.message().as_deref(), Some("No profile before this one"));
}
