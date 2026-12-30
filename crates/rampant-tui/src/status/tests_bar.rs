//! The bar derived from what rampantd sent, drawn at several widths, and
//! its details.

use std::time::Instant;

use rampant_client::{Event as ClientEvent, TopicHandle};
use rampant_model::config::{BarEntry, BarPart};
use rampant_model::{Harness, PlanSpan, PlanUsage, PlanWindow};
use rampant_protocol::{
    DaemonPhase, DaemonRow, HarnessUsage, JobOwner, JobRole, PullRequest, Row, ServerMsg,
    SessionStatus, StatusItemRow, StatusItemState, SubId, Topic, TopicSnapshot,
};
use rampant_view::status::{Conn, Pace};

use super::*;
use crate::app::{Effect, Setup};
use crate::attention::tests::{job, snapshot};
use crate::event::Event;
use crate::testing::{app_config, connect_with, layout_rows, project, session, worktree};

const MB: u64 = 1024 * 1024;
const NOW_MS: i64 = 1_800_000_000_000;

fn snap(handle: u32, sub: u32, body: TopicSnapshot) -> ClientEvent {
    ClientEvent::Topic {
        handle: TopicHandle(handle),
        msg: ServerMsg::Snapshot {
            sub: SubId(sub),
            seq: 0,
            body,
        },
    }
}

fn pr() -> PullRequest {
    serde_json::from_value(serde_json::json!({
        "number": 42,
        "url": "https://github.com/o/r/pull/42",
        "state": "Open",
        "checks": "Failing",
        "title": "Fix the login",
        "mergeable": true,
    }))
    .unwrap()
}

fn usage() -> HarnessUsage {
    HarnessUsage {
        harness: Harness::Claude,
        usage: PlanUsage {
            at_ms: NOW_MS,
            windows: vec![
                PlanWindow {
                    span: PlanSpan::FiveHours,
                    used_pct: 95,
                    resets_at_ms: Some(NOW_MS + 3_600_000),
                    group: None,
                },
                PlanWindow {
                    span: PlanSpan::SevenDays,
                    used_pct: 20,
                    resets_at_ms: Some(NOW_MS + 6 * 86_400_000),
                    group: None,
                },
            ],
        },
        account: None,
    }
}

/// An app that heard everything the bar reads: a worktree with a pull
/// request shown, plan usage, the jobs and a user's item, the config
/// listing it at the right.
fn full() -> App {
    let (mut app, _) = App::new(Setup::default());
    for (n, topic) in [
        Topic::Index {},
        Topic::Workspace {},
        Topic::Jobs {},
        Topic::StatusBar {},
    ]
    .into_iter()
    .enumerate()
    {
        app.subscribed(topic, TopicHandle(n as u32 + 1));
    }
    let mut wt = worktree("p1", "/a", Some("main"), true);
    if let Row::Worktree(w) = &mut wt {
        w.pr = Some(pr());
    }
    let rows = vec![
        project("p1", "alpha"),
        wt,
        session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
        session(
            2,
            Some(("p1", "/a")),
            "write docs",
            SessionStatus::Working {},
        ),
    ];
    let mut config = app_config();
    config
        .status_bar
        .right
        .insert(0, BarEntry::Program("cachy.py".into()));
    let now = Instant::now();
    let mut events = connect_with(
        TopicHandle(1),
        TopicHandle(2),
        rows.clone(),
        &["p1"],
        Some(config),
        layout_rows("p1", "/a", 1, None),
    );
    // The daemon's row, with usage, in place of the one `connect` lists.
    let mut index = rows;
    index.push(Row::Daemon(DaemonRow {
        profiles: Vec::new(),
        phase: DaemonPhase::Ready {},
        harnesses: Vec::new(),
        usage: vec![usage()],
        plugin_problem: None,
        disk_full: true,
    }));
    let daemon = index.pop().unwrap();
    events.push(ClientEvent::Topic {
        handle: TopicHandle(1),
        msg: ServerMsg::Delta {
            sub: SubId(1),
            seq: 1,
            ops: vec![rampant_protocol::Op::Upsert(Box::new(daemon))],
        },
    });
    let mut runaway = job(
        JobOwner::Agent {
            session: crate::testing::sid(2),
        },
        JobRole::Command {},
        7,
        900 * MB,
    );
    runaway.worktree = Some(rampant_protocol::WorktreeRef {
        project: rampant_protocol::ProjectId("p1".into()),
        path: "/a".into(),
    });
    runaway.runaway = Some(rampant_protocol::Runaway {
        kind: rampant_protocol::RunawayKind::Cpu {},
        since_ms: 0,
        over: 2.,
    });
    let mut jobs = snapshot(vec![runaway]);
    jobs.daemon_footprint = Some(40 * MB);
    let item = StatusItemRow {
        file: "cachy.py".into(),
        path: "/statusbar/cachy.py".into(),
        state: StatusItemState::Running { since_ms: 0 },
        picture: Some(Box::new(
            rampant_model::status_bar::read(r#"{"bar": ["cachy 81%"]}"#, &|_| Err(String::new()))
                .unwrap()
                .picture,
        )),
        printed_ms: None,
        warnings: Vec::new(),
    };
    for (handle, sub, body) in [
        (
            3,
            3,
            TopicSnapshot::Jobs {
                snapshot: Box::new(jobs),
            },
        ),
        (
            4,
            4,
            TopicSnapshot::StatusBar {
                rows: vec![Row::StatusItem(Box::new(item))],
            },
        ),
    ] {
        events.push(ClientEvent::Resubscribed {
            handle: TopicHandle(handle),
            sub: SubId(sub),
        });
        events.push(snap(handle, sub, body));
    }
    for event in events {
        app.update(Event::Sync(event), now);
    }
    app.flush(now);
    app
}

fn footer(app: &App, width: u16, height: u16) -> Vec<String> {
    let text = crate::screen(app, width, height);
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let rows = usize::from(height_of(app, width, height));
    lines[lines.len() - rows..].to_vec()
}

fn height_of(app: &App, width: u16, height: u16) -> u16 {
    super::height(app, width, height)
}

#[test]
fn the_bar_is_derived_from_what_rampantd_sent() {
    let app = full();
    let state = bar::derive(&app, NOW_MS);
    assert_eq!(state.conn, Conn::Connected);
    assert!(!state.launching);
    assert_eq!(state.agents.map(|a| a.sessions), Some(2));
    assert_eq!(state.pr.as_ref().map(|p| p.number), Some(42));
    assert!(state.disk_full);
    assert_eq!(state.meters.len(), 1);
    assert_eq!(state.meters[0].used_pct, 95);
    assert_eq!(state.meters[0].tone, Pace::Near);
    let resources = state.resources.clone().expect("sampled");
    assert!(
        resources.total.ends_with("MB") || resources.total == "—",
        "{resources:?}"
    );
    // The config's item has its place at the right, before Rampant's own.
    let [left, right] = state.slots();
    assert_eq!(
        right[0],
        rampant_view::status::Slot::Item("cachy.py".into())
    );
    assert!(left.contains(&rampant_view::status::Slot::Own(
        rampant_view::status::Own::DiskFull
    )));
}

#[test]
fn a_wide_footer_takes_one_row_with_every_part() {
    let app = full();
    assert_eq!(height_of(&app, 220, 30), 1);
    let footer = footer(&app, 220, 30);
    let line = &footer[0];
    for part in [
        "● Connected",
        "2 sessions · 1 working",
        "⚠ 1 runaway",
        "⎇ main #42 ✗",
        "⚠ Disk full",
        "cachy 81%",
        "Claude ",
        "quit",
    ] {
        assert!(line.contains(part), "{part}: {line}");
    }
    // The 5-hour window is nearly used up: its column is full.
    assert!(line.contains("Claude █▃"), "{line}");
}

#[test]
fn a_narrower_footer_puts_the_bar_over_the_keys() {
    let app = full();
    assert_eq!(height_of(&app, 100, 30), 2);
    let footer = footer(&app, 100, 30);
    // The connection stays on the last row, beside the keys.
    assert!(footer[0].contains("2 sessions"), "{footer:?}");
    assert!(footer[0].contains("cachy 81%"), "{footer:?}");
    assert!(!footer[0].contains("Connected"), "{footer:?}");
    assert!(footer[1].contains("● Connected"), "{footer:?}");
    assert!(footer[1].contains("quit"), "{footer:?}");
}

#[test]
fn a_short_window_keeps_one_row_and_drops_what_does_not_fit() {
    let app = full();
    assert_eq!(height_of(&app, 70, 10), 1);
    let footer = footer(&app, 70, 10);
    let line = &footer[0];
    assert!(line.contains("● Connected"), "{line}");
    assert!(line.contains("quit"), "{line}");
    // The problem stays as the rest goes.
    assert!(line.contains("Disk full"), "{line}");
    assert!(!line.contains("cachy"), "{line}");
}

#[test]
fn a_message_follows_the_connection_on_one_row() {
    let mut app = full();
    app.messages
        .show(Tone::Plain, "Copied the link", Instant::now());
    let footer = footer(&app, 220, 30);
    assert!(
        footer[0].contains("● Connected  │  Copied the link"),
        "{footer:?}"
    );
}

#[test]
fn the_details_list_everything_and_turn_banners_on() {
    let mut app = full();
    let now = Instant::now();
    app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('s'),
            crossterm::event::KeyModifiers::NONE,
        )),
        now,
    );
    assert!(app.overlay.is_some());
    let text = crate::screen(&app, 160, 60);
    for want in [
        "Connection",
        "Agents",
        "Working",
        "write docs",
        "Pull request",
        "#42",
        "Plan usage",
        "5 hours: 95% used",
        "nearly used up",
        "Memory",
        "Processes… 1 runs away",
        "Your items",
        "cachy · running",
        "Banners off",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    // The banner line is the last that does something: up from the top
    // wraps to it no more than End would, so walk down to it.
    for _ in 0..12 {
        app.update(
            Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Down,
                crossterm::event::KeyModifiers::NONE,
            )),
            now,
        );
    }
    let effects = app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )),
        now,
    );
    assert!(app.notifier.enabled, "{effects:?}");
    let text = crate::screen(&app, 160, 60);
    assert!(
        text.contains("Banners on, asked of the terminal with OSC 9"),
        "{text}"
    );
}

#[test]
fn the_processes_card_has_rampantd_sample_often_while_it_shows() {
    let mut app = full();
    let now = Instant::now();
    let key = |code| {
        Event::Key(crossterm::event::KeyEvent::new(
            code,
            crossterm::event::KeyModifiers::NONE,
        ))
    };
    // `w` on the worktree: its processes, as its hover card has them.
    let effects = app.update(key(crossterm::event::KeyCode::Char('w')), now);
    let watch = |effects: &[Effect]| {
        effects.iter().find_map(|e| match e {
            Effect::WatchJobs(w) => Some(w.clone()),
            _ => None,
        })
    };
    let asked = watch(&effects).expect("asked");
    assert_eq!(asked.worktrees.len(), 1, "{asked:?}");
    assert!(asked.ports && !asked.all_worktrees, "{asked:?}");
    let text = crate::screen(&app, 160, 40);
    assert!(text.contains("900 MB"), "{text}");
    assert!(text.contains("write docs · command · cmd7"), "{text}");
    let effects = app.update(key(crossterm::event::KeyCode::Esc), now);
    assert_eq!(watch(&effects), Some(Default::default()));
}

#[test]
fn the_left_side_lists_what_the_config_puts_there() {
    let app = full();
    let state = bar::derive(&app, NOW_MS);
    let [left, _] = bar::parts(&app, &state);
    let slots: Vec<_> = left.iter().map(|p| p.slot.clone()).collect();
    use rampant_view::status::{Own, Slot};
    assert_eq!(
        slots,
        [
            Slot::Own(Own::Part(BarPart::Connection)),
            Slot::Own(Own::Part(BarPart::Agents)),
            Slot::Own(Own::Part(BarPart::Memory)),
            Slot::Own(Own::Part(BarPart::PullRequest)),
            Slot::Own(Own::DiskFull),
        ]
    );
}
