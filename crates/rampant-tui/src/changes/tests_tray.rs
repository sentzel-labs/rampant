//! Who gets the comments, a new chat among them, and the tray that lists
//! them.

use super::*;

/// One comment saved on the removed line, the keys in the diff.
fn commented(text: &str) -> Harness {
    let mut h = uncommitted();
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    h.typed("jjj");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed(text);
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h
}

#[test]
fn comments_can_go_to_a_new_chat_started_for_them() {
    let mut h = commented("Why rename it?");
    // The worktree's chat, then a new one.
    h.press('s');
    assert_eq!(
        h.message().as_deref(),
        Some("Comments go to New chat (Claude Code)")
    );
    assert!(
        h.screen().contains("→ New chat (Claude Code)"),
        "{}",
        h.screen()
    );
    h.press('S');
    let (id, action) = h.acts.pop().expect("started");
    assert!(
        matches!(&action, Action::NewSession { cwd, last_picked: true, .. } if cwd == "/a"),
        "{action:?}"
    );
    // Started, it gets them as its first prompt.
    h.ack(
        id,
        ActResult::Done {
            created: Some(Created::Session { session: sid(9) }),
            draft_rev: None,
        },
    );
    let (id, action) = h.acts.pop().expect("sent");
    assert!(
        matches!(&action, Action::Send { session, text, .. }
            if *session == sid(9) && text.contains("Why rename it?")),
        "{action:?}"
    );
    h.ack(id, done());
    assert_eq!(
        h.message().as_deref(),
        Some("Sent 1 comment to a new chat.")
    );
    assert!(!h.screen().contains("1 comment →"), "{}", h.screen());
}

#[test]
fn comments_come_back_when_no_chat_starts() {
    let mut h = commented("Why rename it?");
    h.press('s');
    h.press('S');
    let (id, _) = h.acts.pop().expect("started");
    h.ack(
        id,
        ActResult::Rejected {
            reason: Rejection::NotFound {},
        },
    );
    let message = h.message().unwrap_or_default();
    assert!(
        message.starts_with("Not sent, as no chat started"),
        "{message}"
    );
    assert!(h.screen().contains("1 comment"), "{}", h.screen());
}

#[test]
fn the_tray_lists_the_comments_to_go_to_remove_or_send() {
    let mut h = commented("first thought");
    h.typed("j");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed("second thought");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.press('C');
    let screen = h.screen();
    assert!(screen.contains(" Comments "), "{screen}");
    assert!(
        screen.contains("main.rs:2 (removed)  first thought"),
        "{screen}"
    );
    assert!(screen.contains("second thought"), "{screen}");
    assert!(screen.contains("2 comments  → fix the bug"), "{screen}");
    // The first removed.
    h.press('d');
    let screen = h.screen();
    assert!(!screen.contains("first thought"), "{screen}");
    assert!(screen.contains("1 comment  → fix the bug"), "{screen}");
    // Enter goes to the other and closes the tray.
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!h.screen().contains(" Comments "), "{}", h.screen());
    // Sent from the tray, as one prompt.
    h.press('C');
    h.press('S');
    let (_, action) = h.acts.pop().expect("sent");
    assert!(
        matches!(&action, Action::Send { session, text, .. }
            if *session == sid(1) && text.contains("second thought") && !text.contains("first")),
        "{action:?}"
    );
}

#[test]
fn comments_not_sent_are_kept_on_disk_for_the_next_tui() {
    let dir = tempfile::tempdir().unwrap();
    crate::kept::init(dir.path());
    let h = commented("keep me");
    // The TUI ends with the panel open.
    drop(h);
    let file = std::fs::read_to_string(dir.path().join(crate::kept::FILE)).unwrap();
    assert!(file.contains("keep me"), "{file}");
    // The next panel on the worktree has it.
    let mut h = uncommitted();
    assert!(h.screen().contains("1 comment"), "{}", h.screen());
    h.press('C');
    assert!(h.screen().contains("keep me"), "{}", h.screen());
}
