//! The chat by itself, against a `Sync` holding a session's `Index` row,
//! its `Live` and its `Timeline`: what each kind of row draws, how the
//! transcript scrolls and pages, and the dock's answers as the actions
//! they send.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_client::{Event, TopicHandle};
use rampant_keymap::{Cmd, Pressed};
use rampant_model::{
    Item, ItemBody, ItemId, ItemStatus, LiveState, OpenRequest, Question, QuestionOption, Request,
    RequestId, RunSeq, ScopeId, ToolKind, ToolOutcome, ToolResult, TurnCause, TurnId, TurnState,
    WorkClock,
};
use rampant_protocol::{
    Action, Draft, DraftRev, ItemRev, LiveSnapshot, PageCursor, ServerMsg, SessionStatus, SubId,
    TimelinePos, TimelineRow, Topic, TopicSnapshot,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::json;

use super::*;
use crate::app::Effect;
use crate::chat::dock::SETTLE;
use crate::pickers::testing::Parts;
use crate::testing::{connect, project, session, sid, worktree};

/// A key as a view gets it.
pub struct Press {
    event: KeyEvent,
    pressed: Pressed,
}

impl Press {
    pub fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        let event = KeyEvent::new(code, modifiers);
        let pressed = crate::keys::pressed(&event).expect("a key the keymap names");
        Self { event, pressed }
    }

    pub fn char(c: char) -> Self {
        let shift = match c.is_uppercase() {
            true => KeyModifiers::SHIFT,
            false => KeyModifiers::NONE,
        };
        Self::new(KeyCode::Char(c), shift)
    }

    pub fn key(&self) -> Key<'_> {
        Key {
            event: &self.event,
            pressed: &self.pressed,
        }
    }
}

const SESSION: u8 = 1;
const LIVE: TopicHandle = TopicHandle(3);
const TIMELINE: TopicHandle = TopicHandle(4);

pub fn live() -> LiveSnapshot {
    LiveSnapshot {
        state: LiveState::default(),
        usage: None,
        draft: Draft {
            attachments: Vec::new(),
            rev: DraftRev(1),
            text: String::new(),
        },
        queued: Vec::new(),
        edit: None,
        stash: Vec::new(),
        outbox: Vec::new(),
        resume_blocked: None,
        heartbeats: Vec::new(),
        ci_notices: Vec::new(),
        watches: Vec::new(),
        findings: Vec::new(),
        findings_older: false,
        speed: Default::default(),
        secret: None,
        mcp: Vec::new(),
        catalog: None,
    }
}

pub fn turn() -> TurnId {
    TurnId {
        run: RunSeq(1),
        n: 1,
    }
}

pub fn running(mut live: LiveSnapshot) -> LiveSnapshot {
    live.state.turn = TurnState::Running {
        turn: turn(),
        cause: TurnCause::Prompt {
            action: None,
            message: None,
        },
        since_ms: 0,
        work: WorkClock::Running {
            since_ms: 0,
            prior_ms: 0,
        },
    };
    live
}

pub fn request(n: &str, req: Request) -> OpenRequest {
    OpenRequest {
        id: RequestId {
            run: RunSeq(1),
            provider: n.into(),
        },
        req,
        opened_ms: 0,
    }
}

pub fn bash(command: &str) -> Request {
    Request::Approval {
        tool: "Bash".into(),
        input: json!({ "command": command }),
        item: None,
        subagent: None,
        always: None,
        options: None,
        flagged: None,
    }
}

pub fn question(text: &str, options: &[&str], multi: bool) -> Question {
    Question {
        id: None,
        question: text.into(),
        header: None,
        options: (options.iter())
            .map(|l| QuestionOption {
                label: (*l).into(),
                description: None,
            })
            .collect(),
        multi_select: multi,
    }
}

/// A transcript row at `pos`.
pub fn row(pos: u64, id: &str, body: ItemBody) -> TimelineRow {
    TimelineRow {
        pos: TimelinePos(pos),
        rev: ItemRev { epoch: 1, n: 1 },
        item: Item {
            id: ItemId::user(id),
            scope: ScopeId::Main {},
            parent: None,
            turn: Some(turn()),
            status: ItemStatus::Complete,
            at_ms: pos as i64,
            body,
        },
        text_total: None,
    }
}

pub fn prompt(pos: u64, text: &str) -> TimelineRow {
    row(
        pos,
        &format!("p{pos}"),
        ItemBody::UserMessage {
            text: text.into(),
            action: None,
            attachments: Vec::new(),
            source: None,
            steers: None,
        },
    )
}

pub fn reply(pos: u64, text: &str) -> TimelineRow {
    row(
        pos,
        &format!("r{pos}"),
        ItemBody::AssistantText {
            text: text.into(),
            resume_at: None,
        },
    )
}

pub fn call(pos: u64, command: &str, output: &str) -> TimelineRow {
    row(
        pos,
        &format!("t{pos}"),
        ItemBody::ToolCall {
            tool: ToolKind::Bash,
            name: "Bash".into(),
            input: json!({ "command": command }),
            live_tail: None,
            result: Some(ToolResult {
                outcome: ToolOutcome::Success,
                preview: output.into(),
                full: None,
                exit_code: Some(0),
                patch: Vec::new(),
                images: Vec::new(),
            }),
            ended_ms: Some(pos as i64),
        },
    )
}

pub struct World {
    pub parts: Parts,
    pub chat: ChatView,
    seq: (u64, u64, u64),
    pub out: Out,
    pub now: Instant,
}

impl World {
    pub fn new(live: LiveSnapshot, rows: Vec<TimelineRow>) -> Self {
        let mut parts = Parts::default();
        let topics = [
            Topic::Index {},
            Topic::Workspace {},
            Topic::Live {
                session: sid(SESSION),
            },
            Timeline::topic(sid(SESSION)),
        ];
        for (n, topic) in topics.into_iter().enumerate() {
            parts.sync.hold(topic.clone());
            parts.sync.subscribed(topic, TopicHandle(n as u32 + 1));
        }
        let index = vec![
            project("p", "p"),
            worktree("p", "/p", Some("main"), true),
            session(SESSION, Some(("p", "/p")), "chat", SessionStatus::Idle {}),
        ];
        for event in connect(TopicHandle(1), TopicHandle(2), index, &["p"], None) {
            parts.sync.apply(event);
        }
        for (handle, sub) in [(LIVE, SubId(3)), (TIMELINE, SubId(4))] {
            parts.sync.apply(Event::Resubscribed { handle, sub });
        }
        let mut world = Self {
            parts,
            chat: ChatView::new(sid(SESSION)),
            seq: (0, 0, 0),
            out: Out::default(),
            now: Instant::now(),
        };
        world.serve_timeline(rows, None);
        world.serve(live);
        world
    }

    pub fn ctx(&self) -> Ctx<'_> {
        Ctx {
            now: self.now,
            ..self.parts.ctx()
        }
    }

    fn take(&mut self) {
        let (_, topics) = self.parts.sync.take_changes();
        let mut out = Out::default();
        let ctx = Ctx {
            now: self.now,
            ..self.parts.ctx()
        };
        self.chat.changed(&ctx, &topics, &mut out);
        self.absorb(out);
    }

    fn absorb(&mut self, out: Out) {
        self.out.effects.extend(out.effects);
        self.out.ui.extend(out.ui);
    }

    /// rampantd publishes `live` for the session.
    pub fn serve(&mut self, live: LiveSnapshot) {
        self.parts.sync.apply(Event::Topic {
            handle: LIVE,
            msg: ServerMsg::Snapshot {
                sub: SubId(3),
                seq: self.seq.0,
                body: TopicSnapshot::Live {
                    live: Box::new(live),
                },
            },
        });
        self.seq.0 += 1;
        self.take();
    }

    /// rampantd publishes the transcript's tail as `rows`, `older` the
    /// page before it.
    pub fn serve_timeline(&mut self, rows: Vec<TimelineRow>, older: Option<PageCursor>) {
        let len = rows.len() as u64;
        self.parts.sync.apply(Event::Topic {
            handle: TIMELINE,
            msg: ServerMsg::Snapshot {
                sub: SubId(4),
                seq: self.seq.1,
                body: TopicSnapshot::Timeline { rows, len, older },
            },
        });
        self.seq.1 += 1;
        self.take();
    }

    /// rampantd lists the user's status bar items as `rows`.
    pub fn serve_status_bar(&mut self, rows: Vec<rampant_protocol::StatusItemRow>) {
        const BAR: TopicHandle = TopicHandle(9);
        if self.parts.sync.view(&Topic::StatusBar {}).is_none() {
            self.parts.sync.hold(Topic::StatusBar {});
            self.parts.sync.subscribed(Topic::StatusBar {}, BAR);
            self.parts.sync.apply(Event::Resubscribed {
                handle: BAR,
                sub: SubId(9),
            });
        }
        let rows = (rows.into_iter())
            .map(|r| rampant_protocol::Row::StatusItem(Box::new(r)))
            .collect();
        self.parts.sync.apply(Event::Topic {
            handle: BAR,
            msg: ServerMsg::Snapshot {
                sub: SubId(9),
                seq: self.seq.2,
                body: TopicSnapshot::StatusBar { rows },
            },
        });
        self.seq.2 += 1;
        self.take();
    }

    /// rampantd answers action `id` with `result`.
    pub fn ack(&mut self, id: rampant_model::ActionId, result: rampant_protocol::ActResult) {
        let mut out = Out::default();
        let ctx = Ctx {
            now: self.now,
            ..self.parts.ctx()
        };
        self.chat.acked(&ctx, id, &result, &mut out);
        self.absorb(out);
    }

    /// The actions sent since the last call, with their IDs.
    pub fn acts_with_ids(&mut self) -> Vec<(rampant_model::ActionId, Action)> {
        let effects = std::mem::take(&mut self.out.effects);
        let (acts, rest): (Vec<_>, Vec<_>) =
            (effects.into_iter()).partition(|e| matches!(e, Effect::Act { .. }));
        self.out.effects = rest;
        (acts.into_iter())
            .filter_map(|e| match e {
                Effect::Act { id, action } => Some((id, action)),
                _ => None,
            })
            .filter(|(_, a)| !matches!(a, Action::MarkSeen { .. }))
            .collect()
    }

    /// Switches to another chat and back: the chat is made anew from
    /// what the topics hold, as the main pane does.
    pub fn reopen(&mut self) {
        let mut out = Out::default();
        let ctx = Ctx {
            now: self.now,
            ..self.parts.ctx()
        };
        self.chat.closed(&ctx, &mut out);
        self.chat = ChatView::new(sid(SESSION));
        let topics = self.chat.topics();
        self.chat.opened(&ctx, &mut out);
        self.chat.changed(&ctx, &topics, &mut out);
        self.absorb(out);
    }

    /// Lets `by` pass.
    pub fn wait(&mut self, by: Duration) {
        self.now += by;
    }

    pub fn press(&mut self, press: Press) -> bool {
        let mut out = Out::default();
        let ctx = Ctx {
            now: self.now,
            ..self.parts.ctx()
        };
        let took = self.chat.key(&ctx, &press.key(), &mut out);
        self.absorb(out);
        took
    }

    pub fn code(&mut self, code: KeyCode) -> bool {
        self.press(Press::new(code, KeyModifiers::NONE))
    }

    pub fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.press(Press::char(c));
        }
    }

    pub fn command(&mut self, cmd: Cmd) -> bool {
        let mut out = Out::default();
        let ctx = Ctx {
            now: self.now,
            ..self.parts.ctx()
        };
        let took = self.chat.command(&ctx, cmd, &mut out);
        self.absorb(out);
        took
    }

    /// The actions sent since the last call.
    pub fn acts(&mut self) -> Vec<Action> {
        let effects = std::mem::take(&mut self.out.effects);
        let (acts, rest): (Vec<_>, Vec<_>) =
            (effects.into_iter()).partition(|e| matches!(e, Effect::Act { .. }));
        self.out.effects = rest;
        (acts.into_iter())
            .filter_map(|e| match e {
                Effect::Act { action, .. } => Some(action),
                _ => None,
            })
            // Seen marks aren't what the tests look for.
            .filter(|a| !matches!(a, Action::MarkSeen { .. }))
            .collect()
    }

    /// The messages the footer would show since the last call.
    pub fn messages(&mut self) -> Vec<String> {
        (std::mem::take(&mut self.out.ui).into_iter())
            .filter_map(|u| match u {
                Ui::Message(_, text) => Some(text),
                _ => None,
            })
            .collect()
    }

    pub fn screen(&self, width: u16, height: u16) -> String {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        self.chat.render(&self.ctx(), area, &mut buf);
        let mut text = String::new();
        for y in 0..height {
            for x in 0..width {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }
}

pub fn id(n: &str) -> RequestId {
    RequestId {
        run: RunSeq(1),
        provider: n.into(),
    }
}

// ---- The transcript.

#[test]
fn a_prompt_its_reply_and_a_call_show_in_order() {
    let reply_text = "# Done\n\nI fixed **the bug** in `login.rs`:\n\n```rust\nfn ok() {}\n```";
    let rows = vec![
        prompt(1, "fix the login bug"),
        call(2, "cargo test", "test result: ok"),
        reply(3, reply_text),
    ];
    let w = World::new(live(), rows);
    let text = w.screen(60, 30);
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} not in\n{text}"));
    assert!(
        text.lines().next().unwrap().contains("Claude Code"),
        "{text}"
    );
    // A finished run of calls folds into what it did.
    assert!(at("› fix the login bug") < at("Ran 1 command"), "{text}");
    assert!(at("Ran 1 command") < at("Done"), "{text}");
    assert!(text.contains("I fixed the bug in login.rs:"), "{text}");
    assert!(text.contains("fn ok() {}"), "{text}");
}

#[test]
fn a_streaming_reply_lays_out_only_its_last_block_again() {
    let first = "One paragraph.\n\nAnother one";
    let mut rows = vec![prompt(1, "write"), reply(2, first)];
    rows[1].item.status = ItemStatus::Streaming;
    let mut w = World::new(running(live()), rows.clone());
    w.screen(60, 20);
    let before = w.chat.timeline.laid_out.get();
    if let ItemBody::AssistantText { text, .. } = &mut rows[1].item.body {
        text.push_str(" that grows");
    }
    rows[1].rev.n += 1;
    w.serve_timeline(rows, None);
    let text = w.screen(60, 20);
    assert!(text.contains("Another one that grows"), "{text}");
    let again = w.chat.timeline.laid_out.get() - before;
    // The changed block, and the status row that counts the time.
    assert!(again <= 2, "{again} rows laid out again");
}

#[test]
fn scrolling_up_to_the_top_asks_for_the_page_before() {
    let rows: Vec<TimelineRow> = (1..=30)
        .map(|n| prompt(n, &format!("prompt {n}")))
        .collect();
    let older = PageCursor {
        epoch: 1,
        before: TimelinePos(1),
    };
    let mut w = World::new(live(), Vec::new());
    w.serve_timeline(rows, Some(older));
    w.screen(60, 20);
    w.out.effects.clear();
    let asked = |w: &World| (w.out.effects.iter()).any(|e| matches!(e, Effect::LoadOlder(_)));
    // At the end, the top is far off.
    assert!(!asked(&w));
    w.code(KeyCode::Tab);
    assert_eq!(w.chat.part, Part::Timeline);
    for _ in 0..10 {
        w.code(KeyCode::PageUp);
    }
    let text = w.screen(60, 20);
    assert!(text.contains("earlier messages"), "{text}");
    assert!(asked(&w), "{:?}", w.out.effects.len());
    // Scrolled up, a new row at the end leaves the view where it is.
    let mut rows: Vec<TimelineRow> = (1..=31)
        .map(|n| prompt(n, &format!("prompt {n}")))
        .collect();
    rows.rotate_left(0);
    w.serve_timeline(rows, Some(older));
    let text = w.screen(60, 20);
    assert!(!text.contains("prompt 31"), "{text}");
    w.code(KeyCode::End);
    let text = w.screen(60, 20);
    assert!(text.contains("prompt 31"), "{text}");
}

#[test]
fn find_goes_to_the_matches_and_y_copies_the_row() {
    let rows = vec![
        prompt(1, "alpha"),
        reply(2, "beta gamma"),
        prompt(3, "delta"),
    ];
    let mut w = World::new(live(), rows);
    w.screen(60, 20);
    assert!(w.command(Cmd::Find));
    w.typed("gamma");
    let text = w.screen(60, 20);
    assert!(text.contains("1 of 1"), "{text}");
    w.code(KeyCode::Esc);
    w.press(Press::char('y'));
    let copied: Vec<&String> = (w.out.effects.iter())
        .filter_map(|e| match e {
            Effect::Copy(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(copied, [&"beta gamma".to_owned()]);
}

#[test]
fn prompt_jumps_step_between_prompts() {
    let rows = vec![
        prompt(1, "first"),
        reply(2, "a"),
        prompt(3, "second"),
        reply(4, "b"),
    ];
    let mut w = World::new(live(), rows);
    w.screen(60, 20);
    w.command(Cmd::StepMessage { forward: false });
    let key = w.chat.timeline.cursor.clone();
    assert_eq!(
        key,
        Some(rampant_view::chat::model::RowKey::Item(
            ScopeId::Main {},
            ItemId::user("p3")
        ))
    );
    w.press(Press::char('['));
    assert_eq!(
        w.chat.timeline.cursor,
        Some(rampant_view::chat::model::RowKey::Item(
            ScopeId::Main {},
            ItemId::user("p1")
        ))
    );
}

#[test]
fn typing_in_the_transcript_writes_in_the_composer() {
    let mut w = World::new(live(), vec![prompt(1, "first")]);
    w.code(KeyCode::Tab);
    assert_eq!(w.chat.part, Part::Timeline);
    w.typed("hi");
    assert_eq!(w.chat.part, Part::Composer);
    assert_eq!(w.chat.composer.text(), "hi");
}

#[test]
fn a_sent_prompt_shows_until_the_transcript_has_it() {
    let mut w = World::new(live(), vec![prompt(1, "first")]);
    w.typed("second prompt");
    w.code(KeyCode::Enter);
    let acts = w.acts();
    assert!(
        acts.iter()
            .any(|a| matches!(a, Action::Send { text, .. } if text == "second prompt")),
        "{acts:?}"
    );
    let text = w.screen(60, 20);
    assert!(text.contains("› second prompt"), "{text}");
}

// ---- The dock.

#[test]
fn an_approval_waits_to_settle_then_y_allows_it() {
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("rm -rf target"))];
    let mut w = World::new(l, vec![prompt(1, "clean")]);
    assert_eq!(w.chat.part, Part::Composer);
    let text = w.screen(70, 24);
    assert!(text.contains("Allow Bash to run this command?"), "{text}");
    assert!(text.contains("$ rm -rf target"), "{text}");
    assert!(text.contains("Allow once"), "{text}");
    // From anywhere, the prefix's approve command.
    w.command(Cmd::ApproveRequest);
    assert!(w.acts().is_empty());
    assert_eq!(
        w.messages(),
        ["The request only just appeared. Read it, then press again."]
    );
    w.wait(SETTLE);
    w.command(Cmd::ApproveRequest);
    assert_eq!(
        w.acts(),
        [Action::Approve {
            session: sid(SESSION),
            request: id("a"),
            mode: None,
            from: None,
            chat: None,
        }]
    );
    let text = w.screen(70, 24);
    assert!(text.contains("Sending…"), "{text}");
}

#[test]
fn the_dock_keys_deny_with_feedback() {
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("ls"))];
    let mut w = World::new(l, Vec::new());
    w.screen(70, 24);
    w.wait(SETTLE);
    w.code(KeyCode::Esc);
    assert_eq!(w.chat.part, Part::Dock);
    w.press(Press::char('f'));
    w.typed("use git clean");
    let text = w.screen(70, 24);
    assert!(text.contains("Feedback: use git clean"), "{text}");
    w.code(KeyCode::Enter);
    assert_eq!(
        w.acts(),
        [Action::Deny {
            session: sid(SESSION),
            request: id("a"),
            message: Some("use git clean".into()),
            from: None,
            chat: None,
        }]
    );
}

#[test]
fn a_plan_is_approved_on_its_card() {
    let plan = Request::Approval {
        tool: "ExitPlanMode".into(),
        input: json!({ "plan": "## Steps\n\n1. Fix it" }),
        item: None,
        subagent: None,
        always: None,
        options: None,
        flagged: None,
    };
    let mut l = running(live());
    l.state.open_requests = vec![request("p", plan)];
    let mut w = World::new(l, Vec::new());
    let text = w.screen(70, 24);
    assert!(text.contains("Proposed plan"), "{text}");
    assert!(text.contains("Steps"), "{text}");
    assert!(text.contains("Approve, auto-accept edits"), "{text}");
    w.wait(SETTLE);
    w.command(Cmd::ApproveRequest);
    assert_eq!(w.messages(), ["A plan is answered on its card."]);
    w.code(KeyCode::Esc);
    w.press(Press::char('y'));
    assert_eq!(
        w.acts(),
        [Action::Approve {
            session: sid(SESSION),
            request: id("p"),
            mode: Some(rampant_model::AgentMode::AcceptEdits),
            from: None,
            chat: None,
        }]
    );
}

#[test]
fn a_digit_answers_a_lone_question_at_once() {
    let mut l = running(live());
    let q = question("Which database?", &["Postgres", "SQLite"], false);
    l.state.open_requests = vec![request("q", Request::Question { questions: vec![q] })];
    let mut w = World::new(l, Vec::new());
    let text = w.screen(70, 24);
    assert!(text.contains("Which database?"), "{text}");
    assert!(text.contains("1 ○ Postgres"), "{text}");
    assert!(text.contains("Esc, then the digits pick"), "{text}");
    w.code(KeyCode::Esc);
    w.press(Press::char('2'));
    assert_eq!(
        w.acts(),
        [Action::Answer {
            session: sid(SESSION),
            request: id("q"),
            answers: vec![rampant_protocol::QuestionAnswer {
                question: "Which database?".into(),
                labels: vec!["SQLite".into()],
                text: None,
            }],
            from: None,
        }]
    );
}

#[test]
fn picks_of_several_questions_and_an_own_answer_go_together() {
    let mut l = running(live());
    let questions = vec![
        question("Which checks?", &["fmt", "clippy", "tests"], true),
        question("When?", &["now", "later"], false),
    ];
    l.state.open_requests = vec![request("q", Request::Question { questions })];
    let mut w = World::new(l, Vec::new());
    w.screen(70, 30);
    w.code(KeyCode::Esc);
    w.press(Press::char('1'));
    let text = w.screen(70, 30);
    assert!(text.contains("☑ fmt"), "{text}");
    assert!(text.contains("☐ clippy"), "{text}");
    // With a pick, the digits go on to the second question, as on the
    // desktop's card: past its options, its own answer.
    w.press(Press::char('3'));
    w.typed("tomorrow");
    w.code(KeyCode::Enter);
    assert_eq!(
        w.acts(),
        [Action::Answer {
            session: sid(SESSION),
            request: id("q"),
            answers: vec![
                rampant_protocol::QuestionAnswer {
                    question: "Which checks?".into(),
                    labels: vec!["fmt".into()],
                    text: None,
                },
                rampant_protocol::QuestionAnswer {
                    question: "When?".into(),
                    labels: Vec::new(),
                    text: Some("tomorrow".into()),
                },
            ],
            from: None,
        }]
    );
}

#[test]
fn a_request_rampant_cant_show_is_denied_or_the_turn_interrupted() {
    let mut l = running(live());
    l.state.open_requests = vec![
        request(
            "u",
            Request::Unsupported {
                subtype: "elicit".into(),
                raw: serde_json::from_str("{}").unwrap(),
            },
        ),
        request("a", bash("ls")),
    ];
    let mut w = World::new(l, Vec::new());
    let text = w.screen(70, 24);
    assert!(text.contains("(elicit)"), "{text}");
    w.wait(SETTLE);
    w.command(Cmd::ApproveRequest);
    assert_eq!(
        w.messages(),
        ["The agent also asked something Rampant can't show. Deny that first."]
    );
    w.code(KeyCode::Esc);
    w.press(Press::char('i'));
    assert_eq!(
        w.acts(),
        [Action::Interrupt {
            session: sid(SESSION),
            turn: turn(),
        }]
    );
    w.press(Press::char('n'));
    assert!(matches!(&w.acts()[..], [Action::Deny { request, .. }] if *request == id("u")));
}

#[test]
fn an_async_question_is_answered_by_a_prompt() {
    let q = rampant_model::AsyncQuestion {
        id: "q1".into(),
        title: "Ship it?".into(),
        options: vec!["Yes".into(), "No".into()],
    };
    let rows = vec![
        prompt(1, "go"),
        row(
            2,
            "a2",
            ItemBody::AsyncQuestions {
                context: "Done.".into(),
                questions: vec![q.clone()],
            },
        ),
    ];
    let mut w = World::new(live(), rows);
    let text = w.screen(70, 24);
    assert!(text.contains("Ship it?"), "{text}");
    w.code(KeyCode::Tab);
    w.press(Press::char('1'));
    assert_eq!(
        w.acts(),
        [Action::Send {
            session: sid(SESSION),
            text: rampant_model::async_questions::reply(&q, "Yes"),
            attachments: Vec::new(),
            mode: rampant_protocol::SendMode::Queue,
            consumes_draft_rev: None,
            from: None,
            no_report: false,
        }]
    );
}

#[test]
fn a_secret_is_typed_masked_and_provided() {
    let mut l = running(live());
    l.secret = Some(rampant_protocol::secret::Pending {
        id: "s1".into(),
        deadline_ms: i64::MAX,
    });
    let mut w = World::new(l, Vec::new());
    let inspect = (w.out.effects.iter()).any(|e| {
        matches!(e, Effect::Fetch(FetchReq::Secret { request: rampant_protocol::secret::Request::Inspect { id }, .. }) if id == "s1")
    });
    assert!(inspect);
    let req = FetchReq::Secret {
        session: sid(SESSION),
        request: rampant_protocol::secret::Request::Inspect { id: "s1".into() },
    };
    w.chat.fetch_sent(FetchId(7), &req);
    let label = rampant_protocol::secret::Label {
        name: "GITHUB_TOKEN".into(),
        purpose: "To push".into(),
    };
    let mut out = Out::default();
    let body = Ok(FetchBody::Secret(
        rampant_protocol::secret::Reply::Metadata(label),
    ));
    w.chat.fetched(&w.parts.ctx(), FetchId(7), &body, &mut out);
    let text = w.screen(70, 24);
    assert!(text.contains("GITHUB_TOKEN"), "{text}");
    w.code(KeyCode::Esc);
    w.typed("hunter2");
    let text = w.screen(70, 24);
    assert!(text.contains("•••••••"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    w.out.effects.clear();
    w.code(KeyCode::Enter);
    let provided = (w.out.effects.iter()).any(|e| {
        matches!(e, Effect::Fetch(FetchReq::Secret { request: rampant_protocol::secret::Request::Provide { id, .. }, .. }) if id == "s1")
    });
    assert!(provided, "{:?}", w.out.effects.len());
}

#[test]
fn a_private_permissions_request_is_allowed_for_the_session() {
    use rampant_protocol::interaction::{Decision, Kind, Prompt};
    let mut l = running(live());
    l.state.open_requests = vec![request("i", Request::Interactive {})];
    let mut w = World::new(l, Vec::new());
    let decisions = |w: &World| -> Vec<Decision> {
        (w.out.effects.iter())
            .filter_map(|e| match e {
                Effect::Fetch(FetchReq::Interaction { decision, .. }) => Some(decision.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(decisions(&w), [Decision::Inspect]);
    let req = FetchReq::Interaction {
        session: sid(SESSION),
        request: id("i"),
        decision: Decision::Inspect,
    };
    w.chat.fetch_sent(FetchId(3), &req);
    let prompt = Prompt {
        title: "Network access".into(),
        message: "The agent wants the network.".into(),
        detail: serde_json::Value::Null,
        kind: Kind::Permissions,
    };
    let body = Ok(FetchBody::Interaction {
        prompt: Some(Box::new(prompt)),
        browser: None,
    });
    let mut out = Out::default();
    w.chat.fetched(&w.parts.ctx(), FetchId(3), &body, &mut out);
    let text = w.screen(70, 24);
    assert!(text.contains("Network access"), "{text}");
    assert!(text.contains("Allow for this turn"), "{text}");
    w.out.effects.clear();
    w.code(KeyCode::Esc);
    w.press(Press::char('a'));
    assert_eq!(decisions(&w), [Decision::AllowSession]);
}

#[test]
fn a_workers_approval_is_answered_from_the_lead() {
    let mut w = World::new(running(live()), Vec::new());
    let mut worker = match session(2, Some(("p", "/p")), "worker", SessionStatus::Idle {}) {
        rampant_protocol::Row::Session(s) => s,
        _ => unreachable!(),
    };
    worker.parent = Some(sid(SESSION));
    worker.open_request_ids = vec![id("w")];
    let rows = vec![
        project("p", "p"),
        worktree("p", "/p", Some("main"), true),
        session(SESSION, Some(("p", "/p")), "chat", SessionStatus::Idle {}),
        rampant_protocol::Row::Session(worker),
    ];

    w.parts.sync.apply(Event::Topic {
        handle: TopicHandle(1),
        msg: ServerMsg::Snapshot {
            sub: SubId(1),
            seq: 1,
            body: TopicSnapshot::Index { rows },
        },
    });
    w.take();
    let req = FetchReq::RequestOutcome {
        session: sid(2),
        request: id("w"),
        whole: true,
    };
    assert!((w.out.effects.iter()).any(|e| matches!(e, Effect::Fetch(r) if *r == req)));
    w.chat.fetch_sent(FetchId(9), &req);
    let body = Ok(FetchBody::RequestOutcome(Box::new(
        rampant_protocol::RequestOutcome {
            req: bash("make"),
            opened_ms: 0,
            resolution: None,
            by: None,
        },
    )));
    let mut out = Out::default();
    w.chat.fetched(&w.parts.ctx(), FetchId(9), &body, &mut out);
    let text = w.screen(70, 24);
    assert!(text.contains("wants to run a command"), "{text}");
    assert!(text.contains("$ make"), "{text}");
    w.wait(SETTLE);
    w.code(KeyCode::Esc);
    w.press(Press::char('y'));
    assert_eq!(
        w.acts(),
        [Action::Approve {
            session: sid(2),
            request: id("w"),
            mode: None,
            from: None,
            chat: Some(sid(SESSION)),
        }]
    );
}

#[test]
fn thinking_folds_and_a_task_list_counts_its_tasks() {
    use rampant_model::{Todo, TodoStatus};
    let todo = |content: &str, status| Todo {
        content: content.into(),
        status,
        active_form: None,
    };
    let rows = vec![
        prompt(1, "plan it"),
        row(
            2,
            "th",
            ItemBody::Reasoning {
                text: "Let me weigh the options first.".into(),
            },
        ),
        row(
            3,
            "td",
            ItemBody::TodoList {
                todos: vec![
                    todo("Read the code", TodoStatus::Completed),
                    todo("Write the fix", TodoStatus::InProgress),
                    todo("Run the tests", TodoStatus::Pending),
                ],
            },
        ),
        reply(4, "On it."),
    ];
    let mut w = World::new(live(), rows);
    let text = w.screen(70, 30);
    assert!(text.contains("Tasks 1/3"), "{text}");
    // Thinking shows folded, its gist on a line.
    assert!(
        text.contains("∴ Let me weigh the options first.  ▸"),
        "{text}"
    );
    // Up to the thought, and Enter opens it.
    w.code(KeyCode::Tab);
    let thought = (w.chat.timeline.rows.iter())
        .position(|r| matches!(&r.key, rampant_view::chat::model::RowKey::Item(_, id) if *id == ItemId::user("th")))
        .or_else(|| {
            (w.chat.timeline.rows.iter()).position(|r| r.members.contains(&ItemId::user("th")))
        })
        .expect("a row for the thought");
    w.chat.timeline.cursor = Some(w.chat.timeline.rows[thought].key.clone());
    w.code(KeyCode::Enter);
    let text = w.screen(70, 30);
    assert!(text.contains("▾"), "{text}");
}

fn copied(w: &World) -> Vec<String> {
    (w.out.effects.iter())
        .filter_map(|e| match e {
            Effect::Copy(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn copy_last_command_copies_the_last_shell_block_of_the_replies() {
    let rows = vec![
        prompt(1, "how do I test it?"),
        reply(2, "Run:\n\n```sh\ncargo test\n```\n"),
        prompt(3, "and the docs?"),
        reply(
            4,
            "They build with:\n\n```bash\nmdbook build\n```\n\n```rust\nfn x() {}\n```\n",
        ),
        prompt(5, "thanks"),
        reply(6, "You're welcome."),
    ];
    let mut w = World::new(live(), rows);
    assert!(w.command(Cmd::CopyLastCommand));
    assert_eq!(copied(&w), ["mdbook build"]);
    assert_eq!(w.messages(), ["Copied mdbook build"]);
}

#[test]
fn copy_last_command_says_when_there_is_none() {
    let mut w = World::new(live(), vec![prompt(1, "hi"), reply(2, "Run `ls`.")]);
    assert!(w.command(Cmd::CopyLastCommand));
    assert!(copied(&w).is_empty());
    assert_eq!(w.messages(), ["The agent gave no command in this chat"]);
    // With earlier pages not loaded, it says where the rest is.
    let older = Some(rampant_protocol::PageCursor {
        epoch: 1,
        before: rampant_protocol::TimelinePos(1),
    });
    w.serve_timeline(vec![prompt(1, "hi"), reply(2, "Run `ls`.")], older);
    w.command(Cmd::CopyLastCommand);
    let said = w.messages();
    assert!(said.iter().any(|m| m.contains("scroll up")), "{said:?}");
}

#[test]
fn find_next_and_previous_step_through_the_matches() {
    let rows = vec![
        prompt(1, "gamma one"),
        reply(2, "beta gamma"),
        prompt(3, "gamma three"),
    ];
    let mut w = World::new(live(), rows);
    w.screen(60, 20);
    // Without a find open, it says how to open one.
    w.command(Cmd::FindNext);
    assert_eq!(w.messages(), ["Nothing to find yet: find opens with /"]);
    w.command(Cmd::Find);
    w.typed("gamma");
    let first = w.chat.timeline.find.as_ref().and_then(|f| f.current());
    assert!(w.command(Cmd::FindNext));
    let next = w.chat.timeline.find.as_ref().and_then(|f| f.current());
    assert_ne!(first, next);
    assert!(w.command(Cmd::FindPrev));
    let back = w.chat.timeline.find.as_ref().and_then(|f| f.current());
    assert_eq!(first, back);
}

#[test]
fn focus_composer_gives_the_composer_the_keyboard() {
    let mut w = World::new(live(), vec![prompt(1, "first")]);
    w.command(Cmd::Find);
    assert_eq!(w.chat.part, Part::Timeline);
    assert!(w.command(Cmd::FocusComposer));
    assert_eq!(w.chat.part, Part::Composer);
}

#[test]
fn stacked_requests_are_answered_one_at_a_time_once_each_has_shown() {
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("ls")), request("b", bash("pwd"))];
    let mut w = World::new(l.clone(), Vec::new());
    w.screen(70, 24);
    w.wait(SETTLE);
    w.command(Cmd::ApproveRequest);
    let approved = |acts: Vec<Action>| -> Vec<RequestId> {
        (acts.into_iter())
            .filter_map(|a| match a {
                Action::Approve { request, .. } => Some(request),
                _ => None,
            })
            .collect()
    };
    assert_eq!(approved(w.acts()), [id("a")]);
    // The first answered, the second shows, and must settle in turn.
    l.state.open_requests = vec![request("b", bash("pwd"))];
    w.serve(l);
    w.screen(70, 24);
    w.command(Cmd::ApproveRequest);
    assert!(approved(w.acts()).is_empty());
    assert_eq!(
        w.messages(),
        ["The request only just appeared. Read it, then press again."]
    );
    w.wait(SETTLE);
    w.command(Cmd::ApproveRequest);
    assert_eq!(approved(w.acts()), [id("b")]);
}

#[test]
fn a_request_replaced_before_the_press_is_not_answered() {
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("ls"))];
    let mut w = World::new(l.clone(), Vec::new());
    w.screen(70, 24);
    w.wait(SETTLE);
    // Another takes its place before the key: it hasn't shown yet.
    l.state.open_requests = vec![request("c", bash("rm -rf /"))];
    w.serve(l);
    w.command(Cmd::ApproveRequest);
    assert!(w.acts().is_empty());
}

// ---- What a chat keeps as it goes.

#[test]
fn a_chat_switched_back_to_reads_where_it_was() {
    let rows: Vec<TimelineRow> = (1..=30)
        .map(|n| prompt(n, &format!("prompt {n}")))
        .collect();
    let mut w = World::new(live(), rows);
    w.screen(60, 20);
    w.code(KeyCode::Tab);
    w.code(KeyCode::PageUp);
    w.code(KeyCode::PageUp);
    let before = w.screen(60, 20);
    assert!(!before.contains("prompt 30"), "{before}");
    w.reopen();
    assert_eq!(w.chat.part, Part::Timeline);
    assert_eq!(w.screen(60, 20), before);
}

#[test]
fn feedback_being_written_survives_switching_chats() {
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("ls"))];
    let mut w = World::new(l, Vec::new());
    w.screen(70, 24);
    w.wait(SETTLE);
    w.code(KeyCode::Esc);
    w.press(Press::char('f'));
    w.typed("use git");
    w.reopen();
    let text = w.screen(70, 24);
    assert!(text.contains("Feedback: use git"), "{text}");
    assert_eq!(w.chat.part, Part::Dock);
    w.typed(" clean");
    w.code(KeyCode::Enter);
    assert_eq!(
        w.acts(),
        [Action::Deny {
            session: sid(SESSION),
            request: id("a"),
            message: Some("use git clean".into()),
            from: None,
            chat: None,
        }]
    );
}

#[test]
fn picks_of_a_closed_request_are_not_kept() {
    let mut l = live();
    let ask = Request::Question {
        questions: vec![
            question("Which?", &["a", "b"], false),
            question("And?", &["c", "d"], false),
        ],
    };
    l.state.open_requests = vec![request("q", ask)];
    let mut w = World::new(running(l), Vec::new());
    w.screen(70, 24);
    w.code(KeyCode::Esc);
    w.press(Press::char('1'));
    assert!(w.chat.dock.kept().is_some());
    w.reopen();
    assert!(w.chat.dock.kept().is_some(), "the pick came back");
    // Answered elsewhere, the request goes, and its picks with it.
    w.serve(running(live()));
    assert_eq!(w.chat.dock.kept(), None);
    w.reopen();
    assert_eq!(w.chat.dock.kept(), None);
}

// ---- The composer's follow-up to a request.

fn sent(acts: &[Action]) -> Vec<String> {
    (acts.iter())
        .filter_map(|a| match a {
            Action::Send { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_follow_up_denies_an_approval_with_its_text_as_the_reason() {
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("rm -rf target"))];
    let mut w = World::new(l, Vec::new());
    let text = w.screen(70, 24);
    // The composer says what its send does.
    assert!(text.contains("Deny and say what to do instead"), "{text}");
    assert!(text.contains(" deny"), "{text}");
    w.wait(SETTLE);
    w.typed("keep the cache");
    w.code(KeyCode::Enter);
    let acts = w.acts();
    assert!(sent(&acts).is_empty(), "{acts:?}");
    assert!(
        acts.contains(&Action::Deny {
            session: sid(SESSION),
            request: id("a"),
            message: Some("keep the cache".into()),
            from: None,
            chat: None,
        }),
        "{acts:?}"
    );
    assert_eq!(w.chat.composer.text(), "");
}

#[test]
fn a_follow_up_answers_a_lone_question_in_its_own_words() {
    let mut l = running(live());
    let ask = Request::Question {
        questions: vec![question("Which branch?", &[], false)],
    };
    l.state.open_requests = vec![request("q", ask)];
    let mut w = World::new(l, Vec::new());
    let text = w.screen(70, 24);
    assert!(text.contains("Type your answer"), "{text}");
    w.wait(SETTLE);
    w.typed("main");
    w.code(KeyCode::Enter);
    let acts = w.acts();
    assert!(sent(&acts).is_empty(), "{acts:?}");
    assert!(
        acts.iter().any(|a| matches!(a,
            Action::Answer { request, answers, .. }
                if *request == id("q") && answers[0].text.as_deref() == Some("main"))),
        "{acts:?}"
    );
}

#[test]
fn a_draft_begun_before_a_request_came_goes_as_a_prompt() {
    let mut w = World::new(running(live()), Vec::new());
    w.typed("also check the docs");
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("ls"))];
    w.serve(l);
    w.wait(SETTLE);
    w.code(KeyCode::Enter);
    let acts = w.acts();
    assert_eq!(sent(&acts), ["also check the docs"], "{acts:?}");
    assert!(
        !acts.iter().any(|a| matches!(a, Action::Deny { .. })),
        "{acts:?}"
    );
}

#[test]
fn a_follow_up_begun_before_the_request_settled_goes_as_a_prompt() {
    let mut w = World::new(running(live()), Vec::new());
    let mut l = running(live());
    l.state.open_requests = vec![request("a", bash("ls"))];
    w.serve(l);
    // Typed at once, before the card could be read.
    w.typed("x");
    w.wait(SETTLE);
    w.code(KeyCode::Enter);
    let acts = w.acts();
    assert_eq!(sent(&acts), ["x"], "{acts:?}");
}

// ---- The composer's footer and rule.

#[test]
fn a_usage_limit_is_said_above_the_composer() {
    let mut l = live();
    l.state.run = rampant_model::RunState::Running { run: RunSeq(1) };
    l.state.rate_limit_rejection = Some(rampant_model::RateLimitEpisode {
        run: RunSeq(1),
        offset: 0,
        since_ms: 0,
        resets_at_ms: None,
    });
    let w = World::new(l, Vec::new());
    let text = w.screen(80, 20);
    assert!(text.contains("Usage limit"), "{text}");
}

#[test]
fn the_footer_says_how_full_the_context_is() {
    let mut l = live();
    l.state.context = Some(rampant_model::ContextUsage {
        tokens: Some(150_000),
        window: Some(200_000),
        system: None,
        compacts_at: None,
    });
    let w = World::new(l, Vec::new());
    let text = w.screen(100, 20);
    assert!(text.contains("75% context"), "{text}");
}

#[test]
fn the_output_pager_numbers_its_lines() {
    use crate::chat::timeline::pager::Pager;
    let w = World::new(live(), Vec::new());
    let mut pager = Pager::new(sid(SESSION), ItemId::user("t1"), "Output".into());
    let mut out = Out::default();
    let text: String = (1..=12).map(|n| format!("line {n}\n")).collect();
    pager.fetch_sent(rampant_protocol::FetchId(1), &pager.req(0));
    let body = Ok(rampant_protocol::FetchBody::ItemContent {
        total: text.len() as u64,
        text,
        offset: 0,
    });
    pager.fetched(&w.ctx(), rampant_protocol::FetchId(1), &body, &mut out);
    let area = Rect::new(0, 0, 40, 8);
    let mut buf = Buffer::empty(area);
    pager.render(&w.ctx(), area, &mut buf);
    let first: String = (0..40).map(|x| buf[(x, 0)].symbol().to_owned()).collect();
    assert!(first.starts_with(" 1 line 1"), "{first}");
}

#[test]
fn a_plans_card_copies_the_plan() {
    let plan = Request::Approval {
        tool: "ExitPlanMode".into(),
        input: json!({ "plan": "## Steps\n\n1. Fix it" }),
        item: None,
        subagent: None,
        always: None,
        options: None,
        flagged: None,
    };
    let mut l = running(live());
    l.state.open_requests = vec![request("p", plan)];
    let mut w = World::new(l, Vec::new());
    let text = w.screen(160, 24);
    assert!(text.contains("Copy plan"), "{text}");
    w.code(KeyCode::Esc);
    w.press(Press::char('c'));
    assert_eq!(copied(&w), ["## Steps\n\n1. Fix it"]);
}

// ---- What notices offer.

/// The cursor on the transcript's last item.
fn to_last_item(w: &mut World) {
    w.screen(100, 24);
    w.code(KeyCode::Tab);
    for _ in 0..4 {
        w.code(KeyCode::Up);
        if let Some(rampant_view::chat::model::RowKey::Item(..)) = w.chat.timeline.cursor {
            break;
        }
    }
}

const OVERLOADED: &str =
    r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;

fn failed(message: &str) -> (LiveSnapshot, Vec<TimelineRow>) {
    let mut l = live();
    l.state.last_turn = Some(turn());
    l.state.last_turn_end = Some(rampant_model::TurnEnd {
        turn: turn(),
        outcome: rampant_model::TurnOutcome::Error {
            message: message.into(),
        },
        since_ms: 0,
        at_ms: 2,
    });
    let error = row(
        2,
        "e2",
        ItemBody::Notice {
            notice: rampant_model::Notice::Error {
                message: message.into(),
            },
        },
    );
    (l, vec![prompt(1, "fix the build"), error])
}

#[test]
fn a_harness_error_shows_its_short_label_and_y_copies_all_of_it() {
    let (l, rows) = failed(OVERLOADED);
    let mut w = World::new(l, rows);
    let text = w.screen(100, 24);
    assert!(text.contains("Error · API overloaded (529)"), "{text}");
    assert!(!text.contains("overloaded_error"), "{text}");
    to_last_item(&mut w);
    w.press(Press::char('y'));
    assert_eq!(copied(&w), [OVERLOADED]);
}

#[test]
fn the_error_that_ended_the_turn_offers_to_try_again() {
    let (l, rows) = failed("boom");
    let mut w = World::new(l.clone(), rows.clone());
    let text = w.screen(100, 24);
    assert!(text.contains("r try again"), "{text}");
    to_last_item(&mut w);
    w.press(Press::char('r'));
    assert_eq!(sent(&w.acts()), ["fix the build"]);
    // A draft being written, or a prompt after the error, offers nothing.
    let mut drafted = l.clone();
    drafted.draft.text = "something else".into();
    let w = World::new(drafted, rows.clone());
    assert!(!w.screen(100, 24).contains("r try again"));
    let mut more = rows;
    more.push(prompt(3, "next"));
    let w = World::new(l, more);
    assert!(!w.screen(100, 24).contains("r try again"));
}

#[test]
fn the_latest_rewind_s_notice_offers_its_undo() {
    let rewind: rampant_model::ActionId = "01JEB6Q8Z3M4N5P6Q7R8S9T501".parse().unwrap();
    let notice = row(
        2,
        "rw",
        ItemBody::Notice {
            notice: rampant_model::Notice::Rewound {
                rewind,
                prompt: "first".into(),
                files: rampant_model::RewoundFiles::Kept {},
                context: false,
            },
        },
    );
    let mut w = World::new(live(), vec![reply(1, "hi"), notice.clone()]);
    let text = w.screen(100, 24);
    assert!(text.contains("Rewound to before “first”"), "{text}");
    assert!(text.contains("u undo"), "{text}");
    to_last_item(&mut w);
    w.press(Press::char('u'));
    assert_eq!(
        w.acts(),
        [Action::UndoRewind {
            session: sid(SESSION),
            rewind,
        }]
    );
    // Once a prompt follows, it can't be undone here.
    let w = World::new(live(), vec![notice, prompt(3, "again")]);
    assert!(!w.screen(100, 24).contains("u undo"));
}

fn finding_item(n: usize) -> rampant_protocol::FindingItem {
    rampant_protocol::FindingItem {
        key: rampant_protocol::WatchKey {
            source: "gh".into(),
            id: n.to_string(),
        },
        summary: format!("Issue {n}"),
        reason: String::new(),
        link: None,
    }
}

#[test]
fn and_n_more_opens_the_finding_s_every_item() {
    let card = rampant_protocol::WatchFinding {
        id: rampant_protocol::FindingId(4),
        watch: rampant_protocol::WatchId("w1".into()),
        run: rampant_protocol::WatchRunId(1),
        at_ms: 5,
        title: "New issues".into(),
        items: (1..=4).map(finding_item).collect(),
        more: 2,
        changed: false,
        ended: false,
        paused: None,
    };
    let mut l = live();
    l.findings = vec![card.clone()];
    let mut w = World::new(l, vec![prompt(1, "watch the issues")]);
    let text = w.screen(100, 30);
    assert!(text.contains("New issues found 6"), "{text}");
    assert!(
        text.contains("Issue 3") && !text.contains("Issue 4"),
        "{text}"
    );
    assert!(text.contains("and 3 more  ↵ shows them"), "{text}");
    w.code(KeyCode::Tab);
    for _ in 0..6 {
        if let Some(rampant_view::chat::model::RowKey::Finding(_)) = w.chat.timeline.cursor {
            break;
        }
        w.code(KeyCode::Up);
    }
    w.code(KeyCode::Enter);
    let req = (w.out.effects.iter())
        .find_map(|e| match e {
            Effect::Fetch(req @ FetchReq::WatchFindings { .. }) => Some(req.clone()),
            _ => None,
        })
        .expect("the card's full copy asked");
    assert_eq!(
        req,
        FetchReq::WatchFindings {
            session: sid(SESSION),
            watch: Some(rampant_protocol::WatchId("w1".into())),
            before: Some(rampant_protocol::FindingId(5)),
            limit: 1,
        }
    );
    // What the snapshot holds shows at once, the rest once fetched.
    let text = w.screen(100, 30);
    assert!(text.contains("Issue 4"), "{text}");
    assert!(text.contains("and 2 more · loading…"), "{text}");
    w.chat.fetch_sent(FetchId(9), &req);
    let mut full = card;
    full.items = (1..=6).map(finding_item).collect();
    full.more = 0;
    let body = Ok(FetchBody::WatchFindings {
        findings: vec![full],
        more: false,
    });
    let mut out = Out::default();
    w.chat.fetched(&w.parts.ctx(), FetchId(9), &body, &mut out);
    let text = w.screen(100, 30);
    assert!(text.contains("Issue 6"), "{text}");
    assert!(!text.contains("more"), "{text}");
}
