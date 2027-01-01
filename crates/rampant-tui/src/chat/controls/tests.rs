//! The chat's controls: heartbeats, watches, MCP servers and speeds, as
//! the desktop's header popovers and composer pills change them.

use crossterm::event::{KeyCode, KeyModifiers};
use rampant_model::{RunSeq, RunState};
use rampant_protocol::{
    Action, BrowserAuth, FetchBody, FetchId, FetchReq, Heartbeat, HeartbeatCadence, LiveSnapshot,
    McpKey, McpServer, McpStatus, WatchId, WatchLifetime, WatchState, WatchSummary, WatchTrigger,
};

use super::Controls;
use crate::app::Effect;
use crate::chat::tests::{Press, World, live, running};
use crate::testing::sid;
use crate::views::{Out, Ui, View};

fn heartbeat(id: &str, prompt: &str) -> Heartbeat {
    Heartbeat {
        id: id.into(),
        name: None,
        prompt: prompt.into(),
        cadence: HeartbeatCadence::Every { every_ms: 600_000 },
        created_ms: 0,
        next_ms: None,
        pending_ms: None,
        runs: 0,
        max_runs: None,
        expires_ms: None,
        last_coalesced_ms: None,
        ended: None,
        wake: None,
    }
}

fn watch(id: &str, state: WatchState) -> WatchSummary {
    WatchSummary {
        id: WatchId(id.into()),
        session: sid(1),
        profile: "default".into(),
        title: format!("Crash reports {id}"),
        state,
        trigger: WatchTrigger::New {},
        lifetime: WatchLifetime::Ongoing {},
        repeat: rampant_protocol::Repeat::Every { every_ms: 900_000 },
        model: None,
        created_ms: 0,
        next_ms: None,
        last_attempt_ms: None,
        last_ok_ms: None,
        attempts: 0,
        failures: 0,
        max_runs: None,
        expires_ms: None,
        findings: 0,
        baselined: false,
    }
}

fn mcp(name: &str, status: McpStatus) -> McpServer {
    McpServer {
        key: McpKey {
            name: name.into(),
            environment: None,
        },
        status,
        can_sign_in: true,
        sign_in_failed: false,
        account: false,
    }
}

fn snapshot() -> LiveSnapshot {
    let mut l = running(live());
    l.state.run = RunState::Running { run: RunSeq(1) };
    l.heartbeats = vec![heartbeat("h1", "Check the build")];
    l.watches = vec![watch("w1", WatchState::Active {})];
    l.mcp = vec![mcp("linear", McpStatus::NeedsSignIn)];
    l
}

/// The chat with `live`, its controls opened with `m` from the transcript.
fn opened(live: LiveSnapshot) -> (World, Controls, Out) {
    let mut w = World::new(live, Vec::new());
    w.screen(100, 24);
    w.code(KeyCode::Tab);
    w.press(Press::char('m'));
    let title = (w.out.ui.iter()).find_map(|u| match u {
        Ui::Overlay(view) => Some(view.title(&w.ctx())),
        _ => None,
    });
    assert_eq!(title.as_deref(), Some("Chat controls"));
    let mut controls = Controls::new(sid(1));
    let mut out = Out::default();
    controls.opened(&w.ctx(), &mut out);
    (w, controls, out)
}

fn screen(w: &World, c: &Controls) -> String {
    let area = ratatui::layout::Rect::new(0, 0, 100, 12);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    c.render(&w.ctx(), area, &mut buf);
    let mut text = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            text.push_str(buf[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}

fn key(w: &World, c: &mut Controls, press: Press) -> Out {
    let mut out = Out::default();
    c.key(&w.ctx(), &press.key(), &mut out);
    out
}

fn ch(c: char) -> Press {
    Press::char(c)
}

fn code(code: KeyCode) -> Press {
    Press::new(code, KeyModifiers::NONE)
}

fn acts(out: &Out) -> Vec<Action> {
    (out.effects.iter())
        .filter_map(|e| match e {
            Effect::Act { action, .. } => Some(action.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn heartbeats_watches_and_servers_show_with_their_keys() {
    let (w, c, out) = opened(snapshot());
    let text = screen(&w, &c);
    assert!(text.contains("Heartbeat  Check the build"), "{text}");
    assert!(text.contains("x remove"), "{text}");
    assert!(text.contains("Watch  Crash reports w1"), "{text}");
    assert!(text.contains("p pause"), "{text}");
    assert!(text.contains("MCP  linear · needs sign-in"), "{text}");
    assert!(text.contains("enter sign in"), "{text}");
    // Opening asks the servers' state.
    assert!(
        out.effects
            .iter()
            .any(|e| matches!(e, Effect::Fetch(FetchReq::Mcp { sign_in: None, .. })))
    );
}

#[test]
fn x_removes_a_heartbeat_and_p_and_x_pause_and_stop_a_watch() {
    let (w, mut c, _) = opened(snapshot());
    let out = key(&w, &mut c, ch('x'));
    assert_eq!(
        acts(&out),
        [Action::RemoveHeartbeat {
            session: sid(1),
            heartbeat: "h1".into(),
        }]
    );
    key(&w, &mut c, code(KeyCode::Down));
    let out = key(&w, &mut c, ch('p'));
    assert_eq!(
        acts(&out),
        [Action::PauseWatch {
            session: sid(1),
            watch: WatchId("w1".into()),
        }]
    );
    let out = key(&w, &mut c, ch('x'));
    assert_eq!(
        acts(&out),
        [Action::StopWatch {
            session: sid(1),
            watch: WatchId("w1".into()),
        }]
    );
}

#[test]
fn a_paused_watch_resumes() {
    let mut l = snapshot();
    l.heartbeats.clear();
    l.watches = vec![watch(
        "w1",
        WatchState::Paused {
            reason: rampant_protocol::WatchPause::User {},
            since_ms: 0,
        },
    )];
    let (w, mut c, _) = opened(l);
    assert!(screen(&w, &c).contains("p resume"));
    let out = key(&w, &mut c, ch('p'));
    assert_eq!(
        acts(&out),
        [Action::ResumeWatch {
            session: sid(1),
            watch: WatchId("w1".into()),
        }]
    );
}

#[test]
fn enter_on_a_server_signs_in_in_the_browser() {
    let (w, mut c, mut out) = opened(snapshot());
    // The refresh asked on opening comes back with nothing to open.
    let refresh = out.effects.pop();
    assert!(matches!(refresh, Some(Effect::Fetch(_))));
    let req = FetchReq::Mcp {
        session: sid(1),
        run: RunSeq(1),
        sign_in: None,
        callback: None,
    };
    c.fetch_sent(FetchId(1), &req);
    let body = Ok(FetchBody::Mcp {
        browser: None,
        callback_expected: false,
    });
    c.fetched(&w.ctx(), FetchId(1), &body, &mut Out::default());

    key(&w, &mut c, code(KeyCode::Down));
    key(&w, &mut c, code(KeyCode::Down));
    let out = key(&w, &mut c, code(KeyCode::Enter));
    let Some(Effect::Fetch(req @ FetchReq::Mcp { sign_in, .. })) = out.effects.last() else {
        panic!("no sign-in asked: {:?}", out.effects.len());
    };
    assert_eq!(sign_in.as_ref().map(|k| k.name.as_str()), Some("linear"));
    c.fetch_sent(FetchId(2), req);
    let url = BrowserAuth::try_from("https://example.com/sign-in".to_owned()).unwrap();
    let body = Ok(FetchBody::Mcp {
        browser: Some(url),
        callback_expected: false,
    });
    let mut out = Out::default();
    c.fetched(&w.ctx(), FetchId(2), &body, &mut out);
    assert!(out.effects.iter().any(|e| matches!(
        e,
        Effect::OpenUrl(url) if url == "https://example.com/sign-in"
    )));
}

#[test]
fn esc_closes_and_an_ended_heartbeat_is_left_out() {
    let mut l = snapshot();
    l.heartbeats[0].ended = Some((rampant_protocol::HeartbeatEnd::Removed {}, 1));
    let (w, mut c, _) = opened(l);
    assert!(!screen(&w, &c).contains("Check the build"));
    let out = key(&w, &mut c, code(KeyCode::Esc));
    assert!(out.ui.iter().any(|u| matches!(u, Ui::Close)));
}

// ---- The transcript's own cards.

/// The chat with `rows`, the cursor on its last item.
fn at_last(live: LiveSnapshot, rows: Vec<rampant_protocol::TimelineRow>) -> World {
    let mut w = World::new(live, rows);
    w.screen(100, 24);
    w.code(KeyCode::Tab);
    for _ in 0..4 {
        w.code(KeyCode::Up);
        if let Some(rampant_view::chat::model::RowKey::Item(..)) = w.chat.timeline.cursor {
            break;
        }
    }
    w
}

fn disk(state: rampant_protocol::StatusItemState) -> rampant_protocol::StatusItemRow {
    rampant_protocol::StatusItemRow {
        file: "disk.py".into(),
        path: "/statusbar/disk.py".into(),
        state,
        picture: Some(Box::new(
            rampant_model::status_bar::read(r#"{"bar": ["disk 81%"]}"#, &|_| Err(String::new()))
                .unwrap()
                .picture,
        )),
        printed_ms: None,
        warnings: Vec::new(),
    }
}

#[test]
fn a_status_item_card_follows_the_item_and_x_removes_it() {
    use rampant_protocol::StatusItemState;
    let check = crate::chat::tests::call(
        1,
        "rampant statusbar check disk.py",
        "status bar item disk.py: drawn\n  disk 81%\n",
    );
    let mut w = at_last(running(live()), vec![check]);
    // Until rampantd lists the items, the card can't tell.
    let text = w.screen(100, 24);
    assert!(text.contains("disk · Added to your status bar"), "{text}");
    assert!(!text.contains("x remove"), "{text}");
    // In the bar: as it looks there, and Remove.
    w.serve_status_bar(vec![disk(StatusItemState::Running { since_ms: 0 })]);
    let text = w.screen(100, 24);
    assert!(text.contains("disk 81% · In your status bar"), "{text}");
    assert!(text.contains("x remove"), "{text}");
    // Failed, it says why.
    w.serve_status_bar(vec![disk(StatusItemState::Failed {
        error: "exit 1".into(),
        stderr: None,
        again_ms: None,
    })]);
    assert!(w.screen(100, 24).contains("Failed: exit 1"));
    w.press(ch('x'));
    let acts = w.acts_with_ids();
    let [(id, action)] = acts.as_slice() else {
        panic!("{acts:?}");
    };
    assert_eq!(
        *action,
        Action::StatusItem {
            file: "disk.py".into(),
            act: rampant_protocol::StatusItemAct::Remove {},
        }
    );
    assert!(w.screen(100, 24).contains("Removing…"));
    w.ack(
        *id,
        rampant_protocol::ActResult::Done {
            created: None,
            draft_rev: None,
        },
    );
    w.serve_status_bar(Vec::new());
    let text = w.screen(100, 24);
    assert!(
        text.contains("Removed. The program is in the Trash."),
        "{text}"
    );
    assert!(!text.contains("x remove"), "{text}");
}

#[test]
fn a_wake_up_the_agent_set_shows_when_it_comes_and_x_cancels_it() {
    let add = crate::chat::tests::call(
        1,
        "rampant agent heartbeat add \"Check CI\" --in 20m",
        "wake-up abc123: at 14:20\n",
    );
    let mut l = running(live());
    let mut beat = heartbeat("abc123", "Check CI");
    beat.cadence = HeartbeatCadence::At { at_ms: 1 };
    l.heartbeats = vec![beat];
    let mut w = at_last(l.clone(), vec![add]);
    let text = w.screen(100, 24);
    assert!(text.contains("Wakes the agent at"), "{text}");
    assert!(text.contains("x cancel"), "{text}");
    w.press(ch('x'));
    assert_eq!(
        w.acts(),
        [Action::RemoveHeartbeat {
            session: sid(1),
            heartbeat: "abc123".into(),
        }]
    );
    // Once cancelled, the row says so and offers nothing.
    l.heartbeats[0].ended = Some((rampant_protocol::HeartbeatEnd::Removed {}, 2));
    w.serve(l);
    let text = w.screen(100, 24);
    assert!(text.contains("Cancelled at"), "{text}");
    w.press(ch('x'));
    assert_eq!(w.acts(), []);
}

#[test]
fn p_and_x_on_a_watch_card_pause_and_stop_it() {
    let mut l = running(live());
    l.watches = vec![watch("w1", WatchState::Active {})];
    let mut w = World::new(l, vec![crate::chat::tests::call(1, "ls", "ok")]);
    w.screen(100, 24);
    w.code(KeyCode::Tab);
    for _ in 0..6 {
        if w.chat.timeline.cursor
            == Some(rampant_view::chat::model::RowKey::Watch(WatchId(
                "w1".into(),
            )))
        {
            break;
        }
        w.code(KeyCode::Up);
    }
    let text = w.screen(100, 24);
    assert!(text.contains("p pause"), "{text}");
    w.press(ch('p'));
    w.press(ch('x'));
    let watch = WatchId("w1".into());
    assert_eq!(
        w.acts(),
        [
            Action::PauseWatch {
                session: sid(1),
                watch: watch.clone(),
            },
            Action::StopWatch {
                session: sid(1),
                watch,
            },
        ]
    );
}

// ---- The header and the goal's banner.

fn header(w: &World) -> String {
    w.screen(120, 24)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn the_header_marks_the_next_wake_up_and_the_heartbeats_that_repeat() {
    let mut l = live();
    let mut wake = heartbeat("w1", "Check CI");
    wake.cadence = HeartbeatCadence::At { at_ms: 1 };
    wake.next_ms = Some(1);
    let mut later = heartbeat("w2", "Check again");
    later.cadence = HeartbeatCadence::At { at_ms: 2 };
    later.next_ms = Some(2);
    let mut ended = heartbeat("h0", "Old");
    ended.ended = Some((rampant_protocol::HeartbeatEnd::Removed {}, 1));
    l.heartbeats = vec![wake, later, heartbeat("h1", "Build"), ended];
    let w = World::new(l, Vec::new());
    let line = header(&w);
    assert!(line.contains(" · ⏰ "), "{line}");
    assert!(line.contains(" +1"), "{line}");
    assert!(line.contains(" · ↻ 1"), "{line}");
    let w = World::new(live(), Vec::new());
    assert!(!header(&w).contains('⏰'));
}

#[test]
fn the_goal_shows_over_the_composer_until_it_is_met() {
    use rampant_model::{Goal, GoalStatus};
    let goal = |status| Goal {
        objective: "Ship the release\nwith notes".into(),
        status,
        tokens_used: 12_400,
        token_budget: Some(50_000),
        time_used_secs: 190,
    };
    let mut l = running(live());
    l.state.goal = Some(goal(GoalStatus::Active));
    let w = World::new(l.clone(), Vec::new());
    let text = w.screen(120, 24);
    assert!(
        text.contains("◎ Pursuing goal · Ship the release… · 3m 10s · 12k / 50k tokens"),
        "{text}"
    );
    assert!(text.contains("m pause, resume or clear"), "{text}");
    l.state.goal = Some(goal(GoalStatus::Complete));
    let w = World::new(l, Vec::new());
    assert!(!w.screen(120, 24).contains('◎'));
}

#[test]
fn a_prompt_sent_has_the_header_say_working_before_its_turn_is_told_of() {
    let mut w = World::new(live(), Vec::new());
    assert!(header(&w).contains("· idle"), "{}", header(&w));
    w.typed("hello");
    w.code(KeyCode::Enter);
    let line = header(&w);
    assert!(line.contains("· working"), "{line}");
}

#[test]
fn the_context_row_opens_its_figures_and_what_the_chat_used() {
    let mut l = live();
    l.state.context = Some(rampant_model::ContextUsage {
        tokens: Some(150_000),
        window: Some(200_000),
        system: Some(30_000),
        compacts_at: Some(160_000),
    });
    l.usage = Some(rampant_protocol::ChatUsage {
        input: 1_200_000,
        cached: 900_000,
        output: 40_000,
        cost_usd: Some(3.2),
        cost_partial: false,
        continued: false,
    });
    let (w, mut c, _) = opened(l.clone());
    let text = screen(&w, &c);
    assert!(text.contains("Context  75% · 150k / 200k"), "{text}");
    let out = key(&w, &mut c, code(KeyCode::Enter));
    let opened = (out.ui.iter()).find_map(|u| match u {
        Ui::Overlay(view) => Some(view.title(&w.ctx())),
        _ => None,
    });
    assert_eq!(opened.as_deref(), Some("Context"));
    let lines = crate::chat::context::lines(w.ctx().styles, &l, rampant_model::Harness::Claude, 50);
    let text: Vec<String> = (lines.iter())
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect();
    let text = text.join("\n");
    assert!(text.contains("150k / 200k"), "{text}");
    assert!(text.contains("75%"), "{text}");
    assert!(text.contains("Messages") && text.contains("120k"), "{text}");
    assert!(
        text.contains("Compacts automatically at about 160k"),
        "{text}"
    );
    assert!(text.contains("Used by this chat"), "{text}");
    assert!(
        text.contains("Tokens in") && text.contains("1.2M"),
        "{text}"
    );
    assert!(text.contains("about $3.20"), "{text}");
}
