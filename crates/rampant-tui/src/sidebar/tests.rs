use std::collections::HashMap;

use rampant_protocol::{Key, ProjectId, SessionStatus};

use super::*;
use crate::testing::{project, session, shell, sid, tid, workspace, worktree};

fn rows() -> Vec<IndexRow> {
    vec![
        project("p1", "alpha"),
        project("p2", "beta"),
        worktree("p1", "/a", Some("main"), true),
        worktree("p1", "/a-feat", Some("feat"), false),
        worktree("p2", "/b", Some("main"), true),
        session(1, Some(("p1", "/a")), "first", SessionStatus::Idle {}),
        session(
            2,
            Some(("p1", "/a-feat")),
            "second",
            SessionStatus::Working {},
        ),
        session(3, None, "stray", SessionStatus::Idle {}),
        shell(9, "p1", "/a", "zsh"),
    ]
}

fn index(rows: Vec<IndexRow>) -> HashMap<Key, IndexRow> {
    rows.into_iter().map(|r| (r.key(), r)).collect()
}

fn sidebar(rows: Vec<IndexRow>, order: &[&str]) -> Sidebar {
    let mut sidebar = Sidebar::default();
    let ws = workspace(order);
    sidebar.rebuild(&index(rows), Some(&ws));
    sidebar.relayout(&Shown {
        view: Some(&ws),
        ..Shown::default()
    });
    sidebar
}

fn keys(sidebar: &Sidebar) -> Vec<RowKey> {
    sidebar.rows().iter().map(|r| r.key.clone()).collect()
}

fn wt(project: &str, path: &str) -> WorktreeRef {
    WorktreeRef {
        project: ProjectId(project.into()),
        path: path.into(),
    }
}

#[test]
fn projects_with_live_work_list_cards_and_lines_as_the_desktop_app_does() {
    let s = sidebar(rows(), &["p1"]);
    assert_eq!(
        keys(&s),
        [
            RowKey::Project(ProjectId("p1".into())),
            RowKey::Card(wt("p1", "/a")),
            RowKey::Line(Selection::Terminal(tid(9))),
            RowKey::Line(Selection::Agent(sid(1))),
            RowKey::Card(wt("p1", "/a-feat")),
            RowKey::Line(Selection::Agent(sid(2))),
            RowKey::OtherHeading,
            RowKey::Line(Selection::Agent(sid(3))),
        ]
    );
    // beta has no live work and isn't kept: it isn't listed.
    let RowKind::Agent { glyph, .. } = &s.rows()[5].kind else {
        panic!("{:?}", s.rows()[5]);
    };
    assert_eq!(*glyph, rampant_view::sidebar::StatusGlyph::Running);
    // The first lines are numbered.
    let RowKind::Agent { shortcut, .. } = &s.rows()[3].kind else {
        panic!();
    };
    assert_eq!(*shortcut, Some(2));
}

#[test]
fn a_kept_project_without_work_is_listed_in_the_workspace_s_order() {
    let s = sidebar(rows(), &["p2", "p1"]);
    let projects: Vec<_> = (s.rows().iter())
        .filter_map(|r| match &r.kind {
            RowKind::Project { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(projects, ["beta", "alpha"]);
}

#[test]
fn the_cursor_skips_headings_and_keeps_to_its_row() {
    let mut s = sidebar(rows(), &["p1"]);
    assert_eq!(s.cursor(), Some(&RowKey::Project(ProjectId("p1".into()))));
    s.last();
    assert_eq!(s.selected(), Some(Item::Session(sid(3))));
    s.step(-1);
    // "Other agents" isn't a stop.
    assert_eq!(s.selected(), Some(Item::Session(sid(2))));
    let mut more = rows();
    more.push(session(
        4,
        Some(("p1", "/a")),
        "fourth",
        SessionStatus::Idle {},
    ));
    let ws = workspace(&["p1"]);
    s.rebuild(&index(more), Some(&ws));
    s.relayout(&Shown {
        view: Some(&ws),
        ..Shown::default()
    });
    assert_eq!(s.selected(), Some(Item::Session(sid(2))));
}

#[test]
fn folds_are_patched_into_the_ui_state_keeping_its_other_keys() {
    let mut s = sidebar(rows(), &["p1"]);
    let mut ws = workspace(&["p1"]);
    ws.ui_state = Some(r#"{"v":3,"visits":{"x":1}}"#.into());
    s.rebuild(&index(rows()), Some(&ws));
    s.toggle_fold(&ProjectId("p1".into()));
    s.relayout(&Shown {
        view: Some(&ws),
        ..Shown::default()
    });
    assert_eq!(s.rows().len(), 3, "{:?}", keys(&s));
    let Some(Action::SetUiState { ui_state, .. }) = s.save(Some(&ws), true) else {
        panic!("no store");
    };
    let blob: serde_json::Value = serde_json::from_str(&ui_state).unwrap();
    assert_eq!(blob["visits"]["x"], 1);
    assert_eq!(blob["focus"]["folded"], serde_json::json!(["p1"]));
    // One store at a time.
    s.saving(rampant_client::new_action_id());
    s.toggle_fold(&ProjectId("p1".into()));
    assert_eq!(s.save(Some(&ws), true), None);
}

#[test]
fn the_files_opened_are_kept_beside_the_folds() {
    let mut s = sidebar(rows(), &["p1"]);
    let mut ws = workspace(&["p1"]);
    ws.ui_state = Some(r#"{"opened_files":[{"in":"/w","files":["a.rs"]}]}"#.into());
    s.rebuild(&index(rows()), Some(&ws));
    assert_eq!(s.opened.of("/w"), ["a.rs"]);
    s.note_opened("/w", "b.rs");
    let Some(Action::SetUiState { ui_state, .. }) = s.save(Some(&ws), true) else {
        panic!("no store");
    };
    let blob: serde_json::Value = serde_json::from_str(&ui_state).unwrap();
    assert_eq!(
        blob["opened_files"][0]["files"],
        serde_json::json!(["b.rs", "a.rs"])
    );
}

#[test]
fn folds_come_from_the_stored_ui_state() {
    let mut s = Sidebar::default();
    let mut ws = workspace(&["p1"]);
    ws.ui_state = Some(r#"{"v":3,"focus":{"folded":["p1"]}}"#.into());
    s.rebuild(&index(rows()), Some(&ws));
    s.relayout(&Shown {
        view: Some(&ws),
        ..Shown::default()
    });
    assert!(matches!(
        s.rows()[0].kind,
        RowKind::Project { folded: true, .. }
    ));
}

#[test]
fn a_profile_lists_its_own_projects() {
    let mut rows = rows();
    if let IndexRow::Project(p) = &mut rows[1] {
        p.profile = Some("work".into());
    }
    let mut s = Sidebar::default();
    let mut ws = workspace(&["p1", "p2"]);
    ws.profile = Some("home".into());
    s.rebuild(&index(rows), Some(&ws));
    s.relayout(&Shown {
        view: Some(&ws),
        ..Shown::default()
    });
    assert!(!keys(&s).contains(&RowKey::Project(ProjectId("p2".into()))));
}

#[test]
fn the_sidebar_draws_status_glyphs_numbers_and_the_shown_line() {
    let mut s = sidebar(rows(), &["p1"]);
    let ws = workspace(&["p1"]);
    s.relayout(&Shown {
        view: Some(&ws),
        worktree: None,
        selection: Some(Selection::Agent(sid(1))),
    });
    let theme = crate::theme::Theme::new(
        rampant_model::config::ThemeId::default(),
        crate::theme::Depth::default(),
    );
    let area = ratatui::layout::Rect::new(0, 0, 34, 9);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    render(&s, &theme, true, area, &mut buf);
    let text: Vec<String> = (0..9)
        .map(|y| (0..34).map(|x| buf[(x, y)].symbol()).collect())
        .collect();
    assert!(text[0].contains("▾ alpha"), "{text:#?}");
    assert!(text[1].contains("⎇ main"), "{text:#?}");
    assert!(text[2].contains("$ zsh"), "{text:#?}");
    assert!(text[2].trim_end().ends_with('1'), "{text:#?}");
    assert!(text[3].starts_with("▍"), "{text:#?}");
    assert!(text[3].contains("○ first"), "{text:#?}");
    assert!(text[3].trim_end().ends_with('2'), "{text:#?}");
    assert!(text[4].contains("⎇ feat"), "{text:#?}");
    assert!(text[6].contains("Other agents"), "{text:#?}");
}

fn drawn(s: &Sidebar, width: u16, height: u16) -> Vec<String> {
    let theme = crate::theme::Theme::new(
        rampant_model::config::ThemeId::default(),
        crate::theme::Depth::default(),
    );
    let area = ratatui::layout::Rect::new(0, 0, width, height);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    render(s, &theme, true, area, &mut buf);
    (0..height)
        .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

fn job(owner: rampant_protocol::JobOwner, pid: i32) -> rampant_protocol::Job {
    rampant_protocol::Job {
        owner,
        worktree: Some(wt("p1", "/a")),
        role: rampant_protocol::JobRole::Command {},
        run: None,
        pid,
        start_us: 1,
        pgid: pid,
        command: format!("cmd{pid}"),
        procs: Vec::new(),
        cpu: Some(1.),
        cpu5: None,
        footprint: 0,
        growing: false,
        runaway: None,
        dismissed: false,
        ports: Vec::new(),
    }
}

fn snapshot(jobs: Vec<rampant_protocol::Job>) -> rampant_protocol::JobsSnapshot {
    rampant_protocol::JobsSnapshot {
        daemon_footprint: None,
        sampled_at_ms: 0,
        host: rampant_protocol::Host {
            cpus: 8,
            memory: 16 << 30,
            used: None,
            pressure: None,
        },
        jobs,
        removed: Vec::new(),
    }
}

#[test]
fn lines_show_their_clocks_armed_marks_runaways_and_ports() {
    let now = rampant_view::sidebar::now_ms();
    let mut rows = rows();
    if let IndexRow::Session(s) = &mut rows[5] {
        // Idle for three hours, a wake-up armed.
        s.last_activity_ms = now - 3 * 3_600_000 - 1_000;
        s.armed = Some(rampant_protocol::Armed {
            wake_ups: 1,
            wake_at_ms: Some(now + 3_600_000),
            ..Default::default()
        });
    }
    if let IndexRow::Session(s) = &mut rows[6] {
        // Working for 12 seconds.
        s.clock = Some(rampant_protocol::TurnClock::Working {
            since_ms: now - 12_400,
            prior_ms: 0,
        });
    }
    let mut s = sidebar(rows, &["p1"]);
    let mut server = job(rampant_protocol::JobOwner::Agent { session: sid(1) }, 10);
    server.ports = vec![
        rampant_protocol::Port {
            port: 3000,
            web: Some(true),
            named_url: None,
        },
        rampant_protocol::Port {
            port: 3001,
            web: None,
            named_url: None,
        },
    ];
    let mut hot = job(
        rampant_protocol::JobOwner::Terminal { terminal: tid(9) },
        11,
    );
    hot.cpu5 = Some(250.);
    hot.runaway = Some(rampant_protocol::Runaway {
        kind: rampant_protocol::RunawayKind::Cpu {},
        since_ms: now - 600_000,
        over: 1.5,
    });
    assert!(s.jobs(Some(&snapshot(vec![server, hot])), now));
    let text = drawn(&s, 44, 8);
    assert!(text[2].contains("$ zsh"), "{text:#?}");
    assert!(text[2].contains("▲250%"), "{text:#?}");
    assert!(text[3].contains("○ first"), "{text:#?}");
    assert!(text[3].contains(":3000+1 ◷ 3h 2"), "{text:#?}");
    assert!(text[5].contains("12s"), "{text:#?}");
    // The working line's clock changes on the second.
    let due = s.next_change(now).expect("a clock");
    assert!(due > now && due <= now + 1_000, "{due} {now}");
    // Nothing runs any more: the chips go.
    assert!(s.jobs(None, now));
    assert!(!drawn(&s, 44, 8)[2].contains('▲'));
}

#[test]
fn the_active_profile_s_name_heads_the_sidebar_when_there_are_several() {
    let mut s = sidebar(rows(), &["p1"]);
    assert!(drawn(&s, 34, 3)[0].contains("▾ alpha"));
    let profile = |id: &str, label: &str| rampant_protocol::ProfileRow {
        id: id.into(),
        label: label.into(),
        color: "#3366cc".into(),
        roots: Vec::new(),
        default: false,
        harnesses: Vec::new(),
    };
    s.model.profiles = vec![profile("home", "Home"), profile("work", "Work")];
    s.model.scope = Some("work".into());
    let text = drawn(&s, 34, 3);
    assert!(text[0].contains("● Work"), "{text:#?}");
    assert!(text[1].contains("▾ alpha"), "{text:#?}");
}
