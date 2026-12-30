//! The agents dock and the agent pane, against the scenes of subagents
//! the desktop's tests use ([`rampant_view::subagents::fixtures`]).

use crossterm::event::KeyCode;
use rampant_client::{Event, TopicHandle};
use rampant_model::ScopeId;
use rampant_protocol::{Action, ServerMsg, SubId, TimelineRow, TopicSnapshot};
use rampant_view::subagents::fixtures::{self, Scene, State, one, task_id, three};

use super::pane::AgentPane;
use crate::chat::Part;
use crate::chat::tests::{World, call, live};
use crate::testing::sid;
use crate::views::{Out, Ui, View};

fn world(scene: &Scene) -> World {
    let mut snapshot = live();
    snapshot.state = scene.live.clone();
    World::new(snapshot, scene.rows.clone())
}

/// The keys go round to the agents dock.
fn to_agents(w: &mut World) {
    for _ in 0..4 {
        if w.chat.part == Part::Agents {
            return;
        }
        w.code(KeyCode::Tab);
    }
    panic!("the agents dock never took the keys");
}

#[test]
fn a_row_shows_for_an_agent_at_work_and_goes_once_it_ends() {
    for state in [State::Starting, State::Working, State::NeedsApproval] {
        let w = world(&one(state));
        let text = w.screen(100, 24);
        assert!(text.contains("Agents"), "{state:?}\n{text}");
        assert!(
            text.contains("Implement redesigned question cards"),
            "{state:?}\n{text}"
        );
        let want = match state {
            State::NeedsApproval => "1 needs approval",
            _ => "1 working",
        };
        assert!(text.contains(want), "{state:?}\n{text}");
    }
    for state in [State::Finished, State::Failed, State::Stopped] {
        let w = world(&one(state));
        let text = w.screen(100, 24);
        assert!(!text.contains(" Agents"), "{state:?}\n{text}");
    }
}

#[test]
fn three_agents_are_counted_and_fold_under_the_header() {
    let mut w = world(&three());
    let text = w.screen(100, 30);
    assert!(text.contains("1 needs approval"), "{text}");
    assert!(text.contains("2 working"), "{text}");
    assert!(text.contains("Audit tooltip hotkeys"), "{text}");
    assert!(text.contains("Waiting for you to allow"), "{text}");
    to_agents(&mut w);
    w.code(KeyCode::Char(' '));
    let text = w.screen(100, 30);
    assert!(text.contains("2 working"), "{text}");
    assert!(!text.contains("Waiting for you to allow"), "{text}");
}

#[test]
fn x_on_a_row_stops_that_agent_once() {
    let mut w = world(&three());
    w.screen(100, 30);
    to_agents(&mut w);
    w.code(KeyCode::Down);
    w.press(crate::chat::tests::Press::char('x'));
    assert_eq!(
        w.acts(),
        [Action::StopTask {
            session: sid(1),
            run: fixtures::RUN,
            task: task_id("b"),
        }]
    );
    // Asked, it isn't asked again.
    w.press(crate::chat::tests::Press::char('x'));
    assert_eq!(w.acts(), []);
}

#[test]
fn enter_on_a_row_opens_its_agent_in_the_pane() {
    let mut w = world(&three());
    w.screen(100, 30);
    to_agents(&mut w);
    w.code(KeyCode::Down);
    w.code(KeyCode::Down);
    w.code(KeyCode::Enter);
    let opened = (w.out.ui.iter()).find_map(|u| match u {
        Ui::Overlay(view) => Some(view.title(&w.ctx())),
        _ => None,
    });
    assert_eq!(
        opened.as_deref(),
        Some("Agent · Profile the sidebar"),
        "the third agent, which names no model"
    );
}

/// The agent pane of subagent `a` of `scene`, its own transcript `rows`.
fn pane(scene: &Scene, rows: Vec<TimelineRow>) -> (World, AgentPane) {
    let mut w = world(scene);
    let mut pane = AgentPane::new(sid(1), task_id("a"));
    let topic = pane.topics().pop().unwrap();
    w.parts.sync.hold(topic.clone());
    w.parts.sync.subscribed(topic, TopicHandle(9));
    w.parts.sync.apply(Event::Resubscribed {
        handle: TopicHandle(9),
        sub: SubId(9),
    });
    let len = rows.len() as u64;
    w.parts.sync.apply(Event::Topic {
        handle: TopicHandle(9),
        msg: ServerMsg::Snapshot {
            sub: SubId(9),
            seq: 0,
            body: TopicSnapshot::Timeline {
                rows,
                len,
                older: None,
            },
        },
    });
    let mut out = Out::default();
    pane.opened(&w.ctx(), &mut out);
    (w, pane)
}

fn screen(w: &World, pane: &AgentPane) -> String {
    let area = ratatui::layout::Rect::new(0, 0, 90, 20);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    pane.render(&w.ctx(), area, &mut buf);
    let mut text = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            text.push_str(buf[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}

fn own(pos: u64, command: &str) -> TimelineRow {
    let mut row = call(pos, command, "ok");
    row.item.scope = ScopeId::Agent { task: task_id("a") };
    row
}

#[test]
fn the_pane_shows_the_agents_own_transcript_and_stops_it() {
    let (w, mut pane) = pane(&one(State::Working), vec![own(1, "cargo test -p dock")]);
    let text = screen(&w, &pane);
    assert!(text.contains("Sonnet"), "{text}");
    assert!(text.contains("Working"), "{text}");
    assert!(
        text.contains("Asked to: Implement redesigned question cards"),
        "{text}"
    );
    assert!(text.contains("cargo test -p dock"), "{text}");
    assert!(text.contains("x stop"), "{text}");
    let mut out = Out::default();
    let x = crate::chat::tests::Press::char('x');
    pane.key(&w.ctx(), &x.key(), &mut out);
    let stops: Vec<_> = (out.effects.iter())
        .filter(|e| {
            matches!(
                e,
                crate::app::Effect::Act {
                    action: Action::StopTask { .. },
                    ..
                }
            )
        })
        .collect();
    assert_eq!(stops.len(), 1);
    // Esc closes it.
    let mut out = Out::default();
    let esc = crate::chat::tests::Press::new(KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
    pane.key(&w.ctx(), &esc.key(), &mut out);
    assert!(out.ui.iter().any(|u| matches!(u, Ui::Close)));
}

#[test]
fn enter_on_a_handoff_in_the_transcript_opens_its_agent() {
    let mut w = world(&one(State::Working));
    w.screen(100, 24);
    w.code(KeyCode::Tab);
    assert_eq!(w.chat.part, Part::Timeline);
    // Up to the handoff, the transcript's last row.
    for _ in 0..3 {
        w.code(KeyCode::Up);
        let at_handoff =
            (w.chat.timeline.cursor_item()).is_some_and(|(_, id)| id == fixtures::launch_id("a"));
        if at_handoff {
            break;
        }
    }
    w.code(KeyCode::Enter);
    assert!(
        w.out.ui.iter().any(|u| matches!(u, Ui::Overlay(_))),
        "no pane opened"
    );
}

#[test]
fn the_header_says_who_works_with_the_subagents() {
    let w = world(&three());
    let header = w.screen(120, 24).lines().next().unwrap().to_owned();
    assert!(
        header.contains("needs approval, 2 more working"),
        "{header}"
    );
}
