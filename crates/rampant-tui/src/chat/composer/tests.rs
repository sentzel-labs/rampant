//! The composer by itself, against a `Sync` holding a session's `Index`
//! row and its `Live`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_client::{Event, TopicHandle};
use rampant_keymap::Pressed;
use rampant_model::{
    ActionId, AgentCommand, CommandKind, CommandSource, LiveState, RunSeq, TurnCause, TurnId,
    TurnState, WorkClock,
};
use rampant_protocol::{
    ActResult, Action, Draft, DraftRev, FetchBody, FetchId, FetchReq, LiveSnapshot, QueuedPrompt,
    SendMode, ServerMsg, SessionStatus, StashedDraft, SubId, Topic, TopicSnapshot,
};

use super::*;
use crate::pickers::testing::Parts;
use crate::testing::{connect, project, session, sid, worktree};

const SESSION: u8 = 1;

fn live(text: &str) -> LiveSnapshot {
    LiveSnapshot {
        state: LiveState::default(),
        usage: None,
        draft: Draft {
            attachments: Vec::new(),
            rev: DraftRev(1),
            text: text.into(),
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

fn turn() -> TurnId {
    TurnId {
        run: RunSeq(1),
        n: 1,
    }
}

fn running(mut live: LiveSnapshot) -> LiveSnapshot {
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

fn action_id(n: u8) -> ActionId {
    format!("01JEB6Q8Z3M4N5P6Q7R8S9T3{n:02}").parse().unwrap()
}

struct World {
    parts: Parts,
    composer: Composer,
    seq: u64,
}

impl World {
    fn new(live: LiveSnapshot) -> Self {
        let mut parts = Parts::default();
        let topics = [
            Topic::Index {},
            Topic::Workspace {},
            Topic::Live {
                session: sid(SESSION),
            },
        ];
        for (n, topic) in topics.into_iter().enumerate() {
            parts.sync.hold(topic.clone());
            parts.sync.subscribed(topic, TopicHandle(n as u32 + 1));
        }
        let rows = vec![
            project("p", "p"),
            worktree("p", "/p", Some("main"), true),
            session(SESSION, Some(("p", "/p")), "chat", SessionStatus::Idle {}),
        ];
        for event in connect(TopicHandle(1), TopicHandle(2), rows, &["p"], None) {
            parts.sync.apply(event);
        }
        parts.sync.apply(Event::Resubscribed {
            handle: TopicHandle(3),
            sub: SubId(3),
        });
        let mut world = Self {
            parts,
            composer: Composer::new(sid(SESSION)),
            seq: 0,
        };
        world.serve(live);
        world
    }

    /// rampantd publishes `live` for the session.
    fn serve(&mut self, live: LiveSnapshot) {
        self.parts.sync.apply(Event::Topic {
            handle: TopicHandle(3),
            msg: ServerMsg::Snapshot {
                sub: SubId(3),
                seq: self.seq,
                body: TopicSnapshot::Live {
                    live: Box::new(live),
                },
            },
        });
        self.seq += 1;
        let (_, topics) = self.parts.sync.take_changes();
        let mut out = Out::default();
        self.composer.changed(&self.parts.ctx(), &topics, &mut out);
    }

    /// Presses `key`, as the config spells it, and returns what it sent.
    fn press(&mut self, key: &str) -> Vec<Action> {
        let mut pressed = Pressed::parse(key).unwrap();
        let k = &pressed.key;
        if !k.ctrl && !k.cmd && !k.alt && k.key.chars().count() == 1 {
            let c = if k.shift {
                k.key.to_uppercase()
            } else {
                k.key.clone()
            };
            pressed.typed = Some(c);
        }
        self.key(&pressed).0
    }

    fn key(&mut self, pressed: &Pressed) -> (Vec<Action>, bool) {
        let event = KeyEvent::new(KeyCode::Null, KeyModifiers::NONE);
        let key = Key {
            event: &event,
            pressed,
        };
        let mut out = Out::default();
        let taken = self.composer.key(&self.parts.ctx(), &key, &mut out);
        (actions(&out), taken)
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let pressed = Pressed {
                typed: Some(c.to_string()),
                ..Pressed::parse("a").unwrap()
            };
            self.key(&pressed);
        }
    }

    fn out(&mut self, f: impl FnOnce(&mut Composer, &Ctx, &mut Out)) -> Out {
        let mut out = Out::default();
        f(&mut self.composer, &self.parts.ctx(), &mut out);
        out
    }

    fn screen(&self, width: u16) -> String {
        let height = self.composer.height(width) + 10;
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let ctx = self.parts.ctx();
        let above = Rect::new(0, 0, width, 10);
        let below = Rect::new(0, 10, width, height - 10);
        self.composer.render(&ctx, below, &mut buf);
        self.composer.popup(&ctx, above, &mut buf);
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

fn actions(out: &Out) -> Vec<Action> {
    (out.effects.iter())
        .filter_map(|e| match e {
            Effect::Act { action, .. } => Some(action.clone()),
            _ => None,
        })
        .collect()
}

fn sends(actions: &[Action]) -> Vec<(String, SendMode)> {
    (actions.iter())
        .filter_map(|a| match a {
            Action::Send { text, mode, .. } => Some((text.clone(), *mode)),
            _ => None,
        })
        .collect()
}

#[test]
fn enter_sends_the_draft_against_its_revision_and_clears_it() {
    let mut w = World::new(live(""));
    w.type_text("fix the build");
    let sent = w.press("enter");
    let [
        Action::Send {
            session,
            text,
            mode,
            consumes_draft_rev,
            ..
        },
    ] = &sent[..]
    else {
        panic!("{sent:?}");
    };
    assert_eq!(*session, sid(SESSION));
    assert_eq!(text, "fix the build");
    // With no turn running, a steer is a prompt.
    assert_eq!(*mode, SendMode::Queue);
    assert_eq!(*consumes_draft_rev, Some(DraftRev(1)));
    assert_eq!(w.composer.text(), "");
    assert_eq!(w.composer.take_sent().len(), 1);
    // Nothing to send.
    assert!(w.press("enter").is_empty());
}

#[test]
fn enter_steers_a_running_turn_and_alt_enter_queues() {
    let mut w = World::new(running(live("")));
    w.type_text("also this");
    assert_eq!(
        sends(&w.press("enter")),
        [("also this".to_owned(), SendMode::Steer)]
    );
    // One send at a time: the next goes once rampantd took this one.
    let id = w.composer.draft.in_flight().unwrap();
    let done = ActResult::Done {
        created: None,
        draft_rev: Some(DraftRev(2)),
    };
    w.out(|c, ctx, out| c.acked(ctx, id, &done, out));
    w.type_text("after");
    assert_eq!(
        sends(&w.press("alt-enter")),
        [("after".to_owned(), SendMode::Queue)]
    );
}

#[test]
fn shift_enter_and_ctrl_j_break_the_line() {
    let mut w = World::new(live(""));
    w.type_text("one");
    assert!(w.press("shift-enter").is_empty());
    w.type_text("two");
    w.press("ctrl-j");
    w.type_text("three");
    assert_eq!(w.composer.text(), "one\ntwo\nthree");
    let screen = w.screen(40);
    assert!(screen.contains("› one"), "{screen}");
    assert!(screen.contains("  three"), "{screen}");
}

#[test]
fn the_draft_is_saved_to_rampantd_once_typing_rests() {
    let mut w = World::new(live(""));
    w.type_text("hello");
    let out = w.out(|c, ctx, out| c.flush(ctx, out));
    let saved = actions(&out);
    assert!(
        matches!(&saved[..], [Action::SetDraft { text, base_rev: DraftRev(1), .. }] if text == "hello"),
        "{saved:?}"
    );
}

#[test]
fn a_draft_changed_elsewhere_shows_in_the_composer() {
    let mut w = World::new(live("from elsewhere"));
    assert_eq!(w.composer.text(), "from elsewhere");
    let mut newer = live("newer");
    newer.draft.rev = DraftRev(2);
    w.serve(newer);
    assert_eq!(w.composer.text(), "newer");
}

#[test]
fn a_slash_completes_the_agent_s_commands() {
    let mut l = live("");
    l.state.commands = vec![AgentCommand {
        kind: CommandKind::Command,
        name: "review".into(),
        description: Some("Review the changes".into()),
        argument_hint: None,
        source: Some(CommandSource::User),
    }];
    let mut w = World::new(l);
    w.type_text("/rev");
    let screen = w.screen(60);
    assert!(screen.contains("/review"), "{screen}");
    assert!(w.press("enter").is_empty(), "Enter chooses, not sends");
    assert_eq!(w.composer.text(), "/review ");
    // Typed in full, Enter sends it.
    w.press("backspace");
    let sent = sends(&w.press("enter"));
    assert_eq!(sent, [("/review".to_owned(), SendMode::Queue)]);
}

#[test]
fn esc_closes_the_menu_for_the_word_and_then_stops_nothing() {
    let mut w = World::new(live(""));
    w.type_text("/lo");
    assert!(w.composer.menu.showing());
    assert!(w.press("escape").is_empty());
    assert!(!w.composer.menu.showing());
    // With nothing to stop, Esc goes on to the host.
    let pressed = Pressed::parse("escape").unwrap();
    let (_, taken) = w.key(&pressed);
    assert!(!taken);
}

#[test]
fn a_mention_chosen_from_the_menu_becomes_a_chip() {
    let mut w = World::new(live(""));
    w.composer.listing = Some((
        PathBuf::from("/p"),
        Instant::now(),
        Listing::new(vec!["src/main.rs".into()], Vec::new()),
    ));
    w.type_text("see @mai");
    assert!(w.composer.menu.showing());
    w.press("tab");
    assert_eq!(w.composer.text(), "see @src/main.rs ");
    assert_eq!(
        w.composer.editor.chips(),
        &[std::ops::Range { start: 4, end: 16 }]
    );
    // Backspace after its space, then once more, takes the chip whole.
    w.press("backspace");
    w.press("backspace");
    assert_eq!(w.composer.text(), "see ");
}

#[test]
fn up_recalls_earlier_prompts_and_down_comes_back_to_the_draft() {
    let mut w = World::new(live(""));
    w.type_text("draft");
    let out = {
        let pressed = Pressed::parse("up").unwrap();
        let event = KeyEvent::new(KeyCode::Up, KeyModifiers::NONE);
        let mut out = Out::default();
        let key = Key {
            event: &event,
            pressed: &pressed,
        };
        w.composer.key(&w.parts.ctx(), &key, &mut out);
        out
    };
    let asked: Vec<_> = (out.effects.iter())
        .filter_map(|e| match e {
            Effect::Fetch(req) => Some(req.clone()),
            _ => None,
        })
        .collect();
    let [req @ FetchReq::PromptHistory { sessions, .. }] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert!(sessions.contains(&sid(SESSION)));
    let id = FetchId(7);
    w.composer.fetch_sent(id, req);
    let body = Ok(FetchBody::PromptHistory {
        prompts: vec!["newest".into(), "older".into()],
    });
    w.out(|c, ctx, out| c.fetched(ctx, id, &body, out));
    assert_eq!(w.composer.text(), "newest");
    w.press("up");
    assert_eq!(w.composer.text(), "older");
    w.press("down");
    w.press("ctrl-e");
    w.press("down");
    assert_eq!(w.composer.text(), "draft");
}

#[test]
fn the_tray_sends_moves_and_removes_queued_prompts() {
    let mut l = running(live(""));
    l.queued = [1, 2]
        .map(|n| QueuedPrompt {
            action: action_id(n),
            text: format!("queued {n}"),
            attachments: Vec::new(),
            mode: SendMode::Queue,
            queued_ms: 0,
            source: None,
            editable: true,
        })
        .to_vec();
    let mut w = World::new(l);
    let screen = w.screen(80);
    assert!(screen.contains("queued 1"), "{screen}");
    w.press(TRAY_KEY);
    let session = sid(SESSION);
    assert_eq!(
        w.press("n"),
        [Action::SendQueuedNow {
            session,
            prompt: action_id(1)
        }]
    );
    assert_eq!(
        w.press("shift-j"),
        [Action::MoveQueued {
            session,
            prompt: action_id(1),
            to: rampant_protocol::QueuePlace::After(action_id(2)),
        }]
    );
    assert_eq!(
        w.press("d"),
        [Action::RemoveQueued {
            session,
            prompt: action_id(2)
        }]
    );
    assert_eq!(
        w.press("u"),
        [Action::RestoreQueued {
            session,
            prompt: action_id(2)
        }]
    );
    assert_eq!(
        w.press("enter"),
        [Action::EditQueued {
            session,
            prompt: action_id(2)
        }]
    );
}

#[test]
fn an_edit_of_a_queued_prompt_shows_in_place_of_the_draft_and_saves_into_it() {
    let mut l = running(live("my draft"));
    l.queued = vec![QueuedPrompt {
        action: action_id(1),
        text: "queued".into(),
        attachments: Vec::new(),
        mode: SendMode::Queue,
        queued_ms: 0,
        source: None,
        editable: true,
    }];
    let mut w = World::new(l.clone());
    let edit_key = (w.parts.keymap.composer().iter())
        .find(|(_, name)| *name == Some("edit-queued"))
        .map(|(k, _)| k.clone())
        .unwrap();
    assert_eq!(
        w.press(&edit_key),
        [Action::EditQueued {
            session: sid(SESSION),
            prompt: action_id(1)
        }]
    );
    l.edit = Some(rampant_protocol::QueuedEdit {
        id: action_id(9),
        prompt: action_id(1),
        draft: Draft {
            rev: DraftRev(1),
            text: "queued".into(),
            attachments: Vec::new(),
        },
        holds: true,
    });
    w.serve(l);
    assert!(w.composer.editing_queued());
    assert_eq!(w.composer.text(), "queued");
    w.type_text("!");
    let saved = w.press("enter");
    assert!(
        matches!(&saved[..], [Action::SaveQueuedEdit { text, edit, .. }] if text == "queued!" && *edit == action_id(9)),
        "{saved:?}"
    );
}

#[test]
fn the_stash_key_stashes_and_the_tray_restores() {
    let mut l = live("");
    l.stash = vec![StashedDraft {
        id: action_id(4),
        text: "set aside".into(),
        attachments: Vec::new(),
        stashed_ms: 0,
    }];
    let mut w = World::new(l);
    let stash = (w.parts.keymap.composer().iter())
        .find(|(_, name)| *name == Some("stash-draft"))
        .map(|(k, _)| k.clone())
        .unwrap();
    // Nothing to stash says so.
    assert!(w.press(&stash).is_empty());
    assert!(w.composer.notice().is_some());
    w.type_text("keep this");
    let stashed = w.press(&stash);
    assert!(
        matches!(&stashed[..], [Action::StashDraft { text, .. }] if text == "keep this"),
        "{stashed:?}"
    );
    assert_eq!(w.composer.text(), "");
    // The send in flight is acked before the swap names the revision.
    let Some(id) = w.composer.draft.in_flight() else {
        panic!("a stash in flight")
    };
    let done = ActResult::Done {
        created: None,
        draft_rev: Some(DraftRev(2)),
    };
    w.out(|c, ctx, out| c.acked(ctx, id, &done, out));
    w.press(TRAY_KEY);
    assert_eq!(
        w.press("enter"),
        [Action::RestoreStashed {
            session: sid(SESSION),
            stash: action_id(4),
            base_rev: DraftRev(2),
        }]
    );
}

#[test]
fn esc_interrupts_the_running_turn() {
    let mut w = World::new(running(live("")));
    w.type_text("half written");
    assert_eq!(
        w.press("escape"),
        [Action::Interrupt {
            session: sid(SESSION),
            turn: turn()
        }]
    );
    assert_eq!(w.composer.text(), "half written", "the draft stays");
}

#[test]
fn side_questions_start_a_side_chat() {
    let mut w = World::new(live(""));
    w.type_text("/btw why is it slow?");
    w.composer.menu.close();
    assert_eq!(
        w.press("enter"),
        [Action::StartSideChat {
            session: sid(SESSION),
            question: Some("why is it slow?".into()),
        }]
    );
    assert_eq!(w.composer.text(), "");
}

#[test]
fn login_signs_in_in_a_terminal_tab() {
    let mut w = World::new(live(""));
    w.type_text("/login");
    w.composer.menu.close();
    let sent = w.press("enter");
    assert!(
        matches!(&sent[..], [Action::Layout(LayoutAction::Place { resource: PlaceResource::Command { command, .. }, .. })] if command.contains("claude")),
        "{sent:?}"
    );
    // rampantd checks the agents again after.
    assert_eq!(w.press("a"), [Action::RecheckHarnesses {}]);
}

#[test]
fn a_pasted_text_is_typed_and_a_refused_send_comes_back() {
    let mut w = World::new(live(""));
    let mut out = Out::default();
    w.composer.paste(&w.parts.ctx(), "pasted\ntext", &mut out);
    assert_eq!(w.composer.text(), "pasted\ntext");
    w.press("enter");
    let id = w.composer.draft.in_flight().unwrap();
    let refused = ActResult::Rejected {
        reason: rampant_protocol::Rejection::NotReady {},
    };
    w.out(|c, ctx, out| c.acked(ctx, id, &refused, out));
    assert_eq!(w.composer.text(), "pasted\ntext");
    assert!(
        w.composer
            .notice()
            .is_some_and(|n| n.starts_with("Not sent"))
    );
}

#[test]
fn shift_tab_steps_the_mode_and_alt_arrows_the_effort() {
    let mut w = World::new(live(""));
    let sent = w.press("shift-tab");
    assert!(matches!(&sent[..], [Action::SetMode { .. }]), "{sent:?}");
    let screen = w.screen(80);
    assert!(screen.contains("Claude"), "{screen}");
}

#[test]
fn reopen_side_chat_shows_this_chat_s_closed_side_chat_again() {
    let mut w = World::new(live(""));
    // Without a side chat it says so, rather than asking rampantd to
    // reopen this chat, which isn't one.
    let out = w.out(|c, ctx, out| {
        c.command(ctx, rampant_keymap::Cmd::ReopenSideChat, out);
    });
    assert!(actions(&out).is_empty());
    let said: Vec<_> = (out.ui.iter())
        .filter_map(|u| match u {
            crate::views::Ui::Message(_, text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["No closed side chat to reopen"]);
    // A side chat of it that no pane shows is the one reopened.
    let mut side = session(7, Some(("p", "/p")), "side", SessionStatus::Idle {});
    if let rampant_protocol::Row::Session(s) = &mut side {
        s.side_chat_of = Some(sid(SESSION));
    }
    let rows = [
        project("p", "p"),
        worktree("p", "/p", Some("main"), true),
        session(SESSION, Some(("p", "/p")), "chat", SessionStatus::Idle {}),
        side,
    ];
    w.parts.sidebar = crate::sidebar::SidebarModel::rebuild(rows.iter(), None);
    let out = w.out(|c, ctx, out| {
        c.command(ctx, rampant_keymap::Cmd::ReopenSideChat, out);
    });
    assert_eq!(actions(&out), [Action::ReopenSideChat { session: sid(7) }]);
}

#[test]
fn esc_before_the_turn_starts_stops_the_prompt_on_its_way() {
    let mut w = World::new(live(""));
    w.type_text("go");
    let sent = w.press("enter");
    assert!(matches!(&sent[..], [Action::Send { .. }]), "{sent:?}");
    let stopped = w.press("escape");
    assert!(
        matches!(&stopped[..], [Action::StopPrompt { session, .. }] if *session == sid(SESSION)),
        "{stopped:?}"
    );
    // Once it was stopped there is nothing more to stop.
    assert_eq!(w.press("escape"), []);
}

#[test]
fn editing_a_queued_prompt_says_when_there_is_none() {
    let mut w = World::new(live(""));
    w.out(|c, ctx, out| {
        c.command(ctx, rampant_keymap::Cmd::EditQueuedPrompt, out);
    });
    let text = w.screen(60);
    assert!(text.contains("No queued prompt of yours to edit"), "{text}");
}

#[test]
fn a_terminal_s_text_joins_the_draft_once_rampantd_s_is_known() {
    let mut world = World::new(live("look at this"));
    let text = rampant_model::Attachment::Text {
        blob: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            .parse()
            .unwrap(),
        bytes: 2,
        lines: 1,
        terminal: Some(rampant_model::TerminalSource::new("zsh", "/p")),
    };
    world.parts.env.handoffs.for_chat(
        crate::terminal::handoff::For::Session(sid(SESSION)),
        crate::terminal::handoff::ForChat::Attachment(text.clone()),
    );
    let mut took = false;
    let out = world.out(|c, ctx, out| took = c.take_terminal_texts(ctx, out));
    assert!(took);
    assert_eq!(world.composer.attachments(), std::slice::from_ref(&text));
    assert!(world.parts.env.handoffs.no_chat_waits());
    assert!(
        actions(&out).iter().any(|a| matches!(
            a,
            Action::SetDraft { attachments, text: t, .. } if *attachments == [text.clone()] && t == "look at this"
        )),
        "{:?}",
        actions(&out)
    );
}
