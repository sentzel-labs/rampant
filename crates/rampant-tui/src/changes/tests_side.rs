//! The panel beside the main area: shown and hidden, maximised, the keys
//! moved to it and from it, and another worktree's changes arriving
//! together as it follows the one in view.

use super::*;
use rampant_keymap::Cmd;
use rampant_protocol::layout::Direction;

/// Two worktrees, the panel shown beside the main area on `/a`'s.
fn beside() -> Harness {
    let app = connected(vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("feature"), false),
        worktree("p1", "/b", Some("other"), false),
        session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
        session(2, Some(("p1", "/b")), "elsewhere", SessionStatus::Idle {}),
    ]);
    let mut h = Harness {
        app,
        next: 100,
        out: Vec::new(),
        acts: Vec::new(),
    };
    assert!(h.app.sidebar.select(Item::Worktree(at("/a"))));
    h.command(Cmd::ToggleChanges);
    h
}

/// The columns of the screen's second line right of the sidebar.
fn right_of_sidebar(screen: &str, line: usize) -> String {
    let line = screen.lines().nth(line).unwrap_or_default();
    line.split_once('│')
        .map(|(_, r)| r.to_owned())
        .unwrap_or_default()
}

#[test]
fn the_panel_shows_beside_the_main_area_and_hides_again() {
    let mut h = beside();
    assert!(crate::changes::side::has_keys(&h.app));
    let screen = h.screen();
    let top = right_of_sidebar(&screen, 0);
    // The main area's title, then the panel's beyond the line between.
    let (main, panel) = top.split_once('│').expect("a line between them");
    assert!(main.contains("Rampant"), "{screen}");
    assert!(panel.contains("Changes · feature"), "{screen}");
    // The keys move to the main area and back.
    h.command(Cmd::Focus(Direction::Left));
    assert!(!crate::changes::side::has_keys(&h.app));
    h.command(Cmd::Focus(Direction::Right));
    assert!(crate::changes::side::has_keys(&h.app));
    // Esc in the panel hides it, as the toggle does.
    h.key(KeyCode::Esc, KeyModifiers::NONE);
    assert!(h.app.changes.is_none());
    assert!(!h.screen().contains("Changes · "), "{}", h.screen());
}

#[test]
fn the_resize_keys_move_the_line_and_the_share_is_kept() {
    let mut h = beside();
    h.command(Cmd::Resize(Direction::Left));
    let kept = (h.acts.iter().rev()).find_map(|(_, a)| match a {
        Action::SetDisplayState { display } => Some(display.clone()),
        _ => None,
    });
    let kept = kept.expect("kept");
    assert_eq!(
        rampant_view::display_blob::share(Some(&kept), "changes_panel_share"),
        Some(500)
    );
}

#[test]
fn maximised_it_covers_the_tabs_and_goes_back_beside_them() {
    let mut h = beside();
    h.command(Cmd::MaximiseChanges);
    let screen = h.screen();
    let top = right_of_sidebar(&screen, 0);
    assert!(top.contains("Changes · feature"), "{screen}");
    assert!(top.contains("maximised"), "{screen}");
    assert!(!top.contains('│'), "{screen}");
    assert!(crate::changes::side::has_keys(&h.app));
    h.command(Cmd::MaximiseChanges);
    let screen = h.screen();
    assert!(right_of_sidebar(&screen, 0).contains('│'), "{screen}");
}

#[test]
fn another_worktree_s_changes_show_together_once_read() {
    let mut h = beside();
    h.command(Cmd::MaximiseChanges);
    h.read(history(), changes(), &[("src/main.rs", main_patch())]);
    assert!(h.screen().contains("second change"), "{}", h.screen());
    // The sidebar goes to the other worktree; the panel follows it.
    h.out.clear();
    h.app.focus = crate::app::Focus::Sidebar;
    assert!(h.app.sidebar.select(Item::Worktree(at("/b"))));
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    let screen = h.screen();
    assert!(screen.contains("Changes · other"), "{screen}");
    assert!(screen.contains("Reading the changes of other"), "{screen}");
    let (id, req) = h.asked(is_state).expect("its state asked for");
    assert!(
        matches!(&req, FetchReq::GitState { worktree, .. } if *worktree == at("/b")),
        "{req:?}"
    );
    h.answer(id, told(state()));
    h.reply(
        is_history,
        FetchBody::WorktreeHistory {
            history: Box::new(history()),
        },
    );
    // The commits alone are held back for the files.
    let screen = h.screen();
    assert!(screen.contains("Reading the changes of other"), "{screen}");
    assert!(!screen.contains("second change"), "{screen}");
    h.reply(is_listing, FetchBody::Changes { changes: changes() });
    h.reply(
        |r| matches!(r, FetchReq::ChangedFile { path, .. } if path == "src/main.rs"),
        FetchBody::ChangedFile {
            patch: main_patch(),
        },
    );
    h.reply(
        |r| matches!(r, FetchReq::ChangedFile { path, .. } if path == "README.md"),
        FetchBody::ChangedFile {
            patch: hunks(vec![hunk(0, 1, &["+# Title", "+text"])]),
        },
    );
    let screen = h.screen();
    assert!(!screen.contains("Reading the changes"), "{screen}");
    assert!(screen.contains("second change"), "{screen}");
    assert!(screen.contains("# Title"), "{screen}");
}

#[test]
fn a_part_much_slower_than_the_rest_is_not_waited_for() {
    let mut h = beside();
    h.command(Cmd::MaximiseChanges);
    h.read(history(), changes(), &[("src/main.rs", main_patch())]);
    h.app.focus = crate::app::Focus::Sidebar;
    assert!(h.app.sidebar.select(Item::Worktree(at("/b"))));
    h.out.clear();
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.reply(is_state, told(state()));
    h.reply(
        is_history,
        FetchBody::WorktreeHistory {
            history: Box::new(history()),
        },
    );
    assert!(h.screen().contains("Reading the changes of other"));
    // The list never comes: the commits show a moment later.
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while h.screen().contains("Reading the changes of other") {
        assert!(Instant::now() < deadline, "{}", h.screen());
        std::thread::sleep(std::time::Duration::from_millis(20));
        let effects = h.app.flush(Instant::now());
        h.take(effects);
    }
    assert!(h.screen().contains("second change"), "{}", h.screen());
}
