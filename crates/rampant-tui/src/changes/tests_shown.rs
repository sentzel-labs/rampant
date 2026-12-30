//! How the diff shows: every file in one scroll, side by side, wrapped,
//! the choices kept in the `display` blob, and unchanged lines shown.

use super::*;

/// Only `src/main.rs` changed.
fn one() -> Changes {
    Changes {
        files: vec![file("src/main.rs", 'M', (1, 1))],
        live: true,
        ..Changes::default()
    }
}

/// The panel read, only `src/main.rs` changed.
fn read() -> Harness {
    let mut h = Harness::new();
    h.read(history(), one(), &[("src/main.rs", main_patch())]);
    h
}

/// The `display` blob the last `SetDisplayState` sent keeps.
fn kept(h: &Harness) -> rampant_view::changes::prefs::ChangesPrefs {
    let blob = (h.acts.iter().rev()).find_map(|(_, a)| match a {
        Action::SetDisplayState { display } => Some(display.clone()),
        _ => None,
    });
    rampant_view::changes::prefs::ChangesPrefs::parse(blob.as_deref())
}

#[test]
fn every_file_shows_in_one_scroll_and_the_choice_is_kept() {
    let mut h = Harness::new();
    let readme = hunks(vec![hunk(0, 1, &["+# Title", "+text"])]);
    h.read(
        history(),
        changes(),
        &[("README.md", readme), ("src/main.rs", main_patch())],
    );
    let screen = h.screen();
    assert!(screen.contains("+ # Title"), "{screen}");
    assert!(!screen.contains("new();"), "{screen}");
    h.press('a');
    assert!(kept(&h).all_files);
    let screen = h.screen();
    for want in ["+ # Title", "+     new();"] {
        assert!(screen.contains(want), "{want}:\n{screen}");
    }
    h.press('a');
    assert!(!kept(&h).all_files);
}

#[test]
fn side_by_side_puts_the_old_line_beside_the_new() {
    let mut h = read();
    h.press('|');
    assert!(kept(&h).split);
    // Too narrow beside the timeline and the files: one column still.
    assert!(
        !h.screen()
            .lines()
            .any(|l| l.contains("old();") && l.contains("new();"))
    );
    h.press('h');
    h.press('f');
    let screen = h.screen();
    let line = (screen.lines())
        .find(|l| l.contains("old();"))
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(line.contains("new();") && line.contains('│'), "{line}");
    // Enter on the pair writes a comment on its new line.
    for _ in 0..3 {
        h.press('j');
    }
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(h.screen().contains("Comment:"), "{}", h.screen());
}

#[test]
fn long_lines_wrap_when_asked() {
    let mut h = Harness::new();
    let long = format!("+{}", "word ".repeat(40));
    h.read(
        history(),
        one(),
        &[("src/main.rs", hunks(vec![hunk(1, 1, &[&long])]))],
    );
    let lines = |h: &Harness| h.screen().lines().filter(|l| l.contains("word")).count();
    assert_eq!(lines(&h), 1);
    h.press('z');
    assert_eq!(kept(&h).wrap, Some(true));
    assert!(lines(&h) > 1, "{}", h.screen());
}

#[test]
fn unchanged_lines_between_hunks_show_on_enter() {
    let mut h = Harness::new();
    let patch = FilePatch::Hunks {
        hunks: vec![
            hunk(1, 1, &[" one", "-two", "+TWO"]),
            hunk(30, 30, &[" thirty", "+new"]),
        ],
        within: Vec::new(),
        truncated: false,
        ends: Some(super::super::unchanged::ends("o1", "n1", 5)),
    };
    h.read(history(), one(), &[("src/main.rs", patch)]);
    let screen = h.screen();
    assert!(screen.contains("27 unchanged lines"), "{screen}");
    assert!(screen.contains("5 unchanged lines"), "{screen}");
    // The keys on the row between the hunks: past the header and the
    // first hunk's three lines.
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    for _ in 0..4 {
        h.press('j');
    }
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    let (id, req) = h
        .asked(|r| matches!(r, FetchReq::UnchangedLines { .. }))
        .expect("the lines asked for");
    // The 20 next to the change after them.
    assert!(
        matches!(
            req,
            FetchReq::UnchangedLines {
                start: 10,
                count: 20,
                ..
            }
        ),
        "{req:?}"
    );
    let lines = (10..30).map(|n| format!("line {n}")).collect();
    h.answer(id, FetchBody::UnchangedLines { lines });
    let screen = h.screen();
    assert!(screen.contains("line 29"), "{screen}");
    assert!(screen.contains("7 unchanged lines"), "{screen}");
}

#[test]
fn since_departure_shows_what_changed_after_the_files_came() {
    use rampant_remote::hosts::HostId;
    use rampant_remote::transfer::origin::{TransferOrigin, TransferOriginStore};
    let mut h = read();
    // Not moved here: nothing to show.
    h.press('e');
    assert!(h.message().is_some_and(|m| m.contains("didn't come")));
    let home = tempfile::tempdir().unwrap();
    let channel = rampant_core::channel::Channel::parse("dev-x").unwrap();
    let paths = rampant_core::channel::ChannelPaths::new(channel, home.path(), 1000);
    let tip = "d".repeat(40);
    TransferOriginStore::in_dir(&paths.data_dir).record(
        &HostId::Local,
        &at("/a"),
        TransferOrigin {
            transfer_id: rampant_protocol::TransferId("t1".into()),
            departure_transfer_id: None,
            departure_tip: Some(tip.clone()),
            // A project whose folder isn't a repository here.
            local_project: Some(rampant_protocol::ProjectId("p1".into())),
            local_branch: Some("main".into()),
            local_head_at_departure: Some("e".repeat(40)),
            return_transport_tip: None,
        },
    );
    h.app.env.paths = Some(paths);
    h.out.clear();
    h.press('e');
    h.reply(is_state, told(state()));
    let (id, req) = h.asked(is_listing).expect("the list asked for");
    assert!(
        matches!(&req, FetchReq::Changes { scope: ChangeScope::From { commit }, .. } if *commit == tip),
        "{req:?}"
    );
    h.answer(
        id,
        FetchBody::Changes {
            changes: Changes {
                unavailable: Some("the commit isn't here".into()),
                ..Changes::default()
            },
        },
    );
    let screen = h.screen();
    assert!(screen.contains("Since departure"), "{screen}");
    assert!(screen.contains("since the files left"), "{screen}");
    // How far the branch left has moved, read by git on a thread.
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while !h
        .screen()
        .contains("Departed from main at eeeeeeee (local branch")
    {
        assert!(Instant::now() < deadline, "{}", h.screen());
        std::thread::sleep(std::time::Duration::from_millis(10));
        let effects = h.app.flush(Instant::now());
        h.take(effects);
    }
    // Again: everything, without the note.
    h.press('e');
    assert!(!h.screen().contains("Departed from"), "{}", h.screen());
    h.reply(is_state, told(state()));
    let (_, req) = h.asked(is_listing).expect("the list asked for");
    assert!(
        matches!(
            req,
            FetchReq::Changes {
                scope: ChangeScope::Branch {},
                ..
            }
        ),
        "{req:?}"
    );
}
