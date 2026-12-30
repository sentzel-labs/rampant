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

/// Feeds the `Live` topic of session 1, as rampantd would once asked.
fn serve_live(h: &mut Harness, live: rampant_protocol::LiveSnapshot) {
    use rampant_client::{Event as SyncEvent, TopicHandle};
    use rampant_protocol::{ServerMsg, SubId, Topic, TopicSnapshot};
    let topic = Topic::Live { session: sid(1) };
    let handle = TopicHandle(40);
    assert_eq!(h.app.subscribed(topic, handle), None);
    let now = std::time::Instant::now();
    for event in [
        SyncEvent::Resubscribed {
            handle,
            sub: SubId(40),
        },
        SyncEvent::Topic {
            handle,
            msg: ServerMsg::Snapshot {
                sub: SubId(40),
                seq: 0,
                body: TopicSnapshot::Live {
                    live: Box::new(live),
                },
            },
        },
    ] {
        let effects = h.app.update(crate::event::Event::Sync(event), now);
        h.take(effects);
    }
    let effects = h.app.flush(now);
    h.take(effects);
}

#[test]
fn a_working_agent_s_menu_stops_its_turn_once_its_chat_says_which() {
    let mut h = Harness::new(SessionStatus::Working {});
    h.app.focus = Focus::Sidebar;
    h.app.sidebar.select(Item::Session(sid(1)));
    h.press('m');
    let text = h.screen();
    for label in [
        "Stop turn",
        "Copy session link",
        "Copy debug info",
        "Open in editor",
    ] {
        assert!(text.contains(label), "{label}: {text}");
    }
    h.ui(crate::views::Ui::Shell(super::pick::Pick::StopTurn(sid(1))));
    assert!(
        !h.acts
            .iter()
            .any(|(_, a)| matches!(a, Action::Interrupt { .. }))
    );
    serve_live(
        &mut h,
        crate::chat::tests::running(crate::chat::tests::live()),
    );
    let (_, stop) = h.sent(|a| matches!(a, Action::Interrupt { .. }));
    assert_eq!(
        stop,
        Action::Interrupt {
            session: sid(1),
            turn: crate::chat::tests::turn(),
        }
    );
    assert_eq!(h.app.sidebar.stopping, None);
}

#[test]
fn stop_turn_gives_up_once_its_chat_shows_the_turn_over() {
    let mut h = Harness::new(SessionStatus::Working {});
    h.ui(crate::views::Ui::Shell(super::pick::Pick::StopTurn(sid(1))));
    serve_live(&mut h, crate::chat::tests::live());
    assert!(
        !h.acts
            .iter()
            .any(|(_, a)| matches!(a, Action::Interrupt { .. }))
    );
    assert_eq!(h.message().as_deref(), Some("No turn is running."));
}

#[test]
fn line_menus_can_t_act_while_rampantd_is_away() {
    let mut h = three();
    let now = std::time::Instant::now();
    let lost = rampant_client::Event::State(rampant_client::ConnState::Connecting);
    h.app.update(crate::event::Event::Sync(lost), now);
    h.app.flush(now);
    h.press('m');
    let text = h.screen();
    assert!(text.contains("Archive  rampantd isn't available"), "{text}");
    // What needs nothing of rampantd still can.
    assert!(text.contains("Copy session link"), "{text}");
    assert!(!text.contains("Copy session link  rampantd"), "{text}");
    assert!(!text.contains("Open  rampantd"), "{text}");
}

#[test]
fn a_worktree_s_menu_opens_its_past_sessions_and_processes() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.app.focus = Focus::Sidebar;
    h.app
        .sidebar
        .select(Item::Worktree(crate::worktree::tests::at("/a")));
    h.press('m');
    let text = h.screen();
    for label in ["Open in editor", "Copy path", "Past sessions", "Processes…"] {
        assert!(text.contains(label), "{label}: {text}");
    }
    h.ui(crate::views::Ui::Shell(super::pick::Pick::PastSessions(
        crate::worktree::tests::at("/a"),
    )));
    let asked = h.asked(|r| matches!(r, rampant_protocol::FetchReq::BrowseHistory { .. }));
    let Some((_, rampant_protocol::FetchReq::BrowseHistory { filter, .. })) = asked else {
        panic!("{:?}", h.fetches);
    };
    assert!(format!("{:?}", filter.scope).contains("/a"), "{filter:?}");
}

#[test]
fn a_project_s_menu_sets_its_github_level_and_moves_it_to_another_profile() {
    let mut rows = vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
        session(1, Some(("p1", "/a")), "one", SessionStatus::Idle {}),
    ];
    if let rampant_protocol::Row::Project(p) = &mut rows[0] {
        p.github = Some(rampant_protocol::ProjectGithub {
            url: "https://github.com/acme/app".into(),
            choice: None,
            level: Some(rampant_model::config::GithubLevel::ForMe),
            new_issues: 0,
            new_prs: 0,
            open_issues: 0,
            open_prs: 0,
        });
    }
    let mut h = Harness::of(rows);
    h.app.focus = Focus::Sidebar;
    h.app
        .sidebar
        .select(Item::Project(rampant_protocol::ProjectId("p1".into())));
    h.press('m');
    assert!(
        h.screen().contains("New on GitHub (For me)…"),
        "{}",
        h.screen()
    );
    h.ui(crate::views::Ui::Close);
    let p1 = rampant_protocol::ProjectId("p1".into());
    h.ui(crate::views::Ui::Shell(super::pick::Pick::GithubLevels(
        p1.clone(),
    )));
    let text = h.screen();
    assert!(text.contains("Use default · For me"), "{text}");
    h.ui(crate::views::Ui::Shell(super::pick::Pick::GithubLevel(
        p1.clone(),
        Some(rampant_model::config::GithubLevel::Off),
    )));
    h.sent(|a| {
        matches!(
            a,
            Action::SetGithubLevel {
                level: Some(rampant_model::config::GithubLevel::Off),
                ..
            }
        )
    });
    h.ui(crate::views::Ui::Close);
    h.ui(crate::views::Ui::Shell(
        super::pick::Pick::MoveProjectProfile(p1, "work".into()),
    ));
    h.sent(|a| matches!(a, Action::MoveProjectProfile { profile, .. } if profile == "work"));
}

#[test]
fn a_terminal_line_s_menu_lists_its_processes() {
    let mut h = Harness::of(vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
        crate::testing::shell(9, "p1", "/a", "zsh"),
    ]);
    h.app.focus = Focus::Sidebar;
    h.app.sidebar.select(Item::Shell(crate::testing::tid(9)));
    h.press('m');
    let text = h.screen();
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("Processes…"), "{text}");
}

#[test]
fn worktree_rows_chosen_together_are_cleaned_up_together() {
    use crate::worktree::tests::{at, candidate};
    let mut h = Harness::of(vec![
        project("p1", "alpha"),
        worktree("p1", "/alpha", Some("main"), true),
        worktree("p1", "/a", Some("one"), false),
        worktree("p1", "/b", Some("two"), false),
        worktree("p1", "/c", Some("three"), false),
        session(1, Some(("p1", "/a")), "a", SessionStatus::Idle {}),
        session(2, Some(("p1", "/b")), "b", SessionStatus::Idle {}),
        session(3, Some(("p1", "/c")), "c", SessionStatus::Idle {}),
    ]);
    h.app.focus = Focus::Sidebar;
    h.app.sidebar.select(Item::Worktree(at("/a")));
    // Space chooses the row, shift-j the next worktree's with it.
    h.press(' ');
    h.key(KeyCode::Char('J'), KeyModifiers::SHIFT);
    let order = h.app.sidebar.worktree_order();
    let next = order[order.iter().position(|w| *w == at("/a")).unwrap() + 1].clone();
    assert_eq!(
        h.app.sidebar.chosen_worktrees.ids(),
        [at("/a"), next.clone()]
    );
    assert_eq!(h.app.sidebar.selected(), Some(Item::Worktree(next)));
    // Choosing a session lets go of them.
    h.app.sidebar.select(Item::Session(sid(3)));
    h.press(' ');
    assert!(h.app.sidebar.chosen_worktrees.ids().is_empty());
    h.press(' ');
    h.app.sidebar.select(Item::Worktree(at("/a")));
    h.press(' ');
    h.key(KeyCode::Char('J'), KeyModifiers::SHIFT);
    h.press('m');
    assert!(h.screen().contains("Remove 2 worktrees…"), "{}", h.screen());
    h.ui(crate::views::Ui::Close);
    h.ui(crate::views::Ui::Shell(super::pick::Pick::RemoveWorktrees(
        vec![at("/a"), at("/b")],
    )));
    assert!(h.app.sidebar.chosen_worktrees.ids().is_empty());
    h.reply(
        |r| {
            matches!(
                r,
                rampant_protocol::FetchReq::CleanupCandidates { project: None }
            )
        },
        rampant_protocol::FetchBody::CleanupCandidates {
            rows: vec![
                candidate("/a", &[]),
                candidate("/b", &[]),
                candidate("/c", &[]),
            ],
            failed: Vec::new(),
        },
    );
    let text = h.screen();
    // Only those chosen are listed, each selected.
    assert!(text.contains("2 candidates, 2 selected"), "{text}");
}

#[test]
fn a_line_s_menu_moves_its_tab_along_the_strip() {
    use crate::testing::{pid, wid};
    use rampant_protocol::layout::{Binding, LayoutAction, Node, Window};
    let mut workspace = crate::testing::layout_rows("p1", "/a", 1, None);
    if let rampant_protocol::Row::WorktreeLayout(layout) = &mut workspace[0] {
        layout.windows.push(Window {
            id: wid(2),
            name: None,
            root: Node::leaf(pid(2), Binding::Agent { session: sid(2) }),
            selected: pid(2),
            zoomed: false,
        });
    }
    let rows = vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
        session(1, Some(("p1", "/a")), "one", SessionStatus::Idle {}),
        session(2, Some(("p1", "/a")), "two", SessionStatus::Idle {}),
    ];
    let mut h = Harness::of_app(crate::app::tests::connected_with(rows, workspace));
    h.app.focus = Focus::Sidebar;
    h.app.sidebar.select(Item::Session(sid(2)));
    h.press('m');
    let text = h.screen();
    assert!(text.contains("Move tab left"), "{text}");
    assert!(!text.contains("Move tab right"), "{text}");
    h.ui(crate::views::Ui::Close);
    h.ui(crate::views::Ui::Shell(super::pick::Pick::MoveTab(
        crate::worktree::tests::at("/a"),
        wid(2),
        Some(wid(1)),
    )));
    h.sent(|a| {
        matches!(a, Action::Layout(LayoutAction::MoveTab { window, before, .. })
            if *window == wid(2) && *before == Some(wid(1)))
    });
}

#[test]
fn a_worktree_without_tabs_lists_its_past_sessions() {
    use crate::history::tests::hit;
    let mut h = Harness::new(SessionStatus::Idle {});
    h.app.focus = Focus::Sidebar;
    h.app
        .sidebar
        .select(Item::Worktree(crate::worktree::tests::at("/a")));
    h.enter();
    let (id, req) = h
        .asked(|r| matches!(r, rampant_protocol::FetchReq::BrowseHistory { .. }))
        .expect("asked for its past sessions");
    let rampant_protocol::FetchReq::BrowseHistory { filter, limit, .. } = &req else {
        unreachable!()
    };
    assert_eq!(*limit, 6);
    assert!(format!("{:?}", filter.scope).contains("/a"), "{filter:?}");
    let hits: Vec<_> = (1..=7).map(|n| hit(n, 60_000)).collect();
    h.answer(
        id,
        rampant_protocol::FetchBody::BrowseHistory {
            hits: hits[..6].to_vec(),
            next: None,
            indexing: false,
        },
    );
    // Shown again, it isn't asked again.
    assert!(
        h.asked(|r| matches!(r, rampant_protocol::FetchReq::BrowseHistory { .. }))
            .is_none()
    );
    let text = h.screen();
    assert!(text.contains("Past sessions"), "{text}");
    assert!(text.contains("past work 5"), "{text}");
    assert!(!text.contains("past work 6"), "{text}");
    assert!(text.contains("More, and continuing one"), "{text}");
}

#[test]
fn a_worktree_without_tabs_lists_the_commits_only_it_has() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.app.focus = Focus::Sidebar;
    h.app
        .sidebar
        .select(Item::Worktree(crate::worktree::tests::at("/a")));
    h.enter();
    let (id, req) = h
        .asked(|r| matches!(r, rampant_protocol::FetchReq::WorktreeLog { .. }))
        .expect("asked for its log");
    let rampant_protocol::FetchReq::WorktreeLog { limit, .. } = &req else {
        unreachable!()
    };
    assert_eq!(*limit, rampant_view::shell::worktree_log::LISTED);
    assert!(h.screen().contains("Reading the branch's log"));
    let now = rampant_view::sidebar::now_ms();
    let commits: Vec<_> = (0..8)
        .map(|n| rampant_protocol::LogCommit {
            oid: format!("{n:02}{}", "ab".repeat(19)),
            subject: format!("change {n}"),
            committed_ms: now - 3_600_000,
        })
        .collect();
    let log = rampant_protocol::WorktreeLog {
        base: Some("main".into()),
        ahead: Some(10),
        behind: Some(2),
        moved: false,
        changed: Some(1),
        untracked: Some(0),
        head: commits.first().cloned(),
        commits,
    };
    h.answer(id, rampant_protocol::FetchBody::WorktreeLog { log });
    let text = h.screen();
    assert!(text.contains("10 ahead, 2 behind main"), "{text}");
    assert!(text.contains("00abab"), "{text}");
    assert!(text.contains("change 7"), "{text}");
    assert!(text.contains("+2 more"), "{text}");
    // Shown again, it isn't asked again.
    assert!(
        h.asked(|r| matches!(r, rampant_protocol::FetchReq::WorktreeLog { .. }))
            .is_none()
    );
}

#[test]
fn a_place_without_a_profile_is_asked_about_and_the_tab_asked_for_again() {
    let mut h = Harness::new(SessionStatus::Idle {});
    let profile = |id: &str, label: &str| rampant_protocol::ProfileRow {
        id: id.into(),
        label: label.into(),
        color: "#3366cc".into(),
        roots: Vec::new(),
        default: false,
        harnesses: Vec::new(),
    };
    h.app.sidebar.model.profiles = vec![profile("home", "Home"), profile("work", "Work")];
    h.run(crate::worktree::Do::NewAgent {
        worktree: crate::worktree::tests::at("/a"),
        form: false,
    });
    let place = |a: &Action| {
        matches!(
            a,
            Action::Layout(rampant_protocol::layout::LayoutAction::Place { .. })
        )
    };
    let (id, _) = h.sent(place);
    h.ack(
        id,
        rejected(Rejection::ProfileRequired { path: "/a".into() }),
    );
    let screen = h.screen();
    assert!(screen.contains("Which profile is /a for?"), "{screen}");
    assert!(screen.contains("Work"), "{screen}");
    let profile = "work".to_owned();
    h.ui(crate::views::Ui::Close);
    h.ui(crate::views::Ui::Shell(super::pick::Pick::AssignPlace(
        profile.clone(),
    )));
    let (id, assign) = h.sent(|a| matches!(a, Action::AssignPlaceProfile { .. }));
    assert_eq!(
        assign,
        Action::AssignPlaceProfile {
            path: "/a".into(),
            profile,
        }
    );
    assert!(!h.acts.iter().any(|(_, a)| place(a)));
    h.ack(id, done(None));
    let (id, _) = h.sent(place);
    // Placed now, its launch sheet opens over the blank session.
    h.ack(
        id,
        done(Some(rampant_protocol::Created::Placed {
            window: "01JEB6Q8Z3M4N5P6Q7R8S9T301".parse().unwrap(),
            pane: "01JEB6Q8Z3M4N5P6Q7R8S9T401".parse().unwrap(),
            resource: rampant_protocol::layout::Placed::Agent { session: sid(1) },
            row: None,
        })),
    );
    assert!(h.app.overlay.is_some());
}

#[test]
fn a_project_s_icon_is_chosen_from_its_menu_and_its_emoji_heads_its_row() {
    let mut rows = vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
    ];
    if let rampant_protocol::Row::Project(p) = &mut rows[0] {
        p.icon = Some(rampant_protocol::ProjectIcon::Emoji {
            emoji: "🚀".into()
        });
    }
    let mut h = Harness::of(rows);
    // An emoji takes two cells.
    let screen = h.screen();
    assert!(
        screen
            .lines()
            .any(|l| l.contains("🚀") && l.contains("alpha")),
        "{screen}"
    );
    h.app.focus = Focus::Sidebar;
    let p1 = rampant_protocol::ProjectId("p1".into());
    h.app.sidebar.select(Item::Project(p1.clone()));
    h.press('m');
    assert!(h.screen().contains("Icon…"), "{}", h.screen());
    h.ui(crate::views::Ui::Close);
    h.ui(crate::views::Ui::Shell(super::pick::Pick::IconMenu(
        p1.clone(),
    )));
    let screen = h.screen();
    for line in [
        "Automatic",
        "First letter",
        "✓ Emoji… · 🚀",
        "Choose image…",
    ] {
        assert!(screen.contains(line), "{line}: {screen}");
    }
    assert!(screen.contains("Ask an agent to make one…"), "{screen}");
    h.ui(crate::views::Ui::Close);
    // Found by its name, an emoji becomes the icon.
    h.ui(crate::views::Ui::Shell(super::pick::Pick::ChooseEmoji(
        p1.clone(),
    )));
    h.typed("bicycle");
    h.enter();
    h.sent(|a| {
        matches!(a, Action::SetProjectIcon {
            icon: Some(rampant_protocol::ProjectIcon::Emoji { emoji }), ..
        } if emoji == "🚲")
    });
    // Asked of an agent, a chat in the main checkout opens with it.
    h.ui(crate::views::Ui::Shell(super::pick::Pick::AskForIcon(p1)));
    h.sent(|a| {
        matches!(
            a,
            Action::Layout(rampant_protocol::layout::LayoutAction::Place { .. })
        )
    });
}

#[test]
fn the_tab_strip_takes_clicks_and_its_plus_opens_the_new_tab_menu() {
    use crate::shell::layout::StripHit;
    use crate::testing::{pid, wid};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use rampant_protocol::layout::{Binding, LayoutAction, Node, Window};
    let mut workspace = crate::testing::layout_rows("p1", "/a", 1, None);
    if let rampant_protocol::Row::WorktreeLayout(layout) = &mut workspace[0] {
        layout.windows.push(Window {
            id: wid(2),
            name: None,
            root: Node::leaf(pid(2), Binding::Agent { session: sid(2) }),
            selected: pid(2),
            zoomed: false,
        });
    }
    let rows = vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
        session(1, Some(("p1", "/a")), "one", SessionStatus::Idle {}),
        session(2, Some(("p1", "/a")), "two", SessionStatus::Idle {}),
    ];
    let mut h = Harness::of_app(crate::app::tests::connected_with(rows, workspace));
    h.app.focus = Focus::Sidebar;
    h.app.sidebar.select(Item::Session(sid(1)));
    let text = h.screen();
    assert!(text.contains(" + "), "{text}");
    let at = |h: &Harness, pick: &dyn Fn(&StripHit) -> bool| {
        let strip = h.app.shell.strip.borrow();
        let (rect, _) = strip
            .iter()
            .find(|(_, hit)| pick(hit))
            .expect("in the strip");
        (rect.x, rect.y)
    };
    let click = |h: &mut Harness, (column, row): (u16, u16), button| {
        let down = MouseEvent {
            kind: MouseEventKind::Down(button),
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        let effects = h
            .app
            .update(crate::event::Event::Mouse(down), std::time::Instant::now());
        h.take(effects);
        let effects = h.app.flush(std::time::Instant::now());
        h.take(effects);
    };
    // A click on the second tab selects it and gives the main area the keys.
    let second = at(
        &h,
        &|hit| matches!(hit, StripHit::Tab(_, w, _) if *w == wid(2)),
    );
    click(&mut h, second, MouseButton::Left);
    let selects = |a: &Action| matches!(a, Action::Layout(LayoutAction::SelectTab { window, .. }) if *window == wid(2));
    let (id, _) = h.sent(selects);
    h.ack(id, done(None));
    assert_eq!(h.app.focus, Focus::Main);
    // The + opens the menu of new tabs.
    h.screen();
    let plus = at(&h, &|hit| matches!(hit, StripHit::New(_)));
    click(&mut h, plus, MouseButton::Left);
    let text = h.screen();
    assert!(text.contains("New tab"), "{text}");
    assert!(text.contains("New agent"), "{text}");
    assert!(text.contains("New shell"), "{text}");
    h.ui(crate::views::Ui::Close);
    // A middle click closes a tab.
    h.screen();
    let second = at(
        &h,
        &|hit| matches!(hit, StripHit::Tab(_, w, _) if *w == wid(2)),
    );
    click(&mut h, second, MouseButton::Middle);
    let closes = |a: &Action| matches!(a, Action::Layout(LayoutAction::CloseTab { window, .. }) if *window == wid(2));
    h.sent(closes);
}
