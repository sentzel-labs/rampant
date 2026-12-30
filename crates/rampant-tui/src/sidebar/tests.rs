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
