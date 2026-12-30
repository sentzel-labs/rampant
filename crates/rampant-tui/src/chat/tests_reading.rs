//! The transcript's ways around: the pill back to the end, the "New"
//! mark, the list of prompts, the mouse's selection and links, and where
//! links in replies go.

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use rampant_model::{ItemId, ScopeId};
use rampant_protocol::{PageCursor, TimelinePos, TimelineRow};
use rampant_view::chat::model::RowKey;

use super::tests::{Press, World, live, prompt, reply};
use crate::app::Effect;
use crate::testing::sid;
use crate::views::{Ctx, Out, Ui, View};

fn prompts(n: u64) -> Vec<TimelineRow> {
    (1..=n).map(|n| prompt(n, &format!("prompt {n}"))).collect()
}

fn mouse(w: &mut World, kind: MouseEventKind, x: u16, y: u16) -> bool {
    let event = MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    };
    let mut out = Out::default();
    let ctx = Ctx {
        now: w.now,
        ..w.parts.ctx()
    };
    let took = w.chat.mouse(&ctx, &event, &mut out);
    w.out.effects.extend(out.effects);
    w.out.ui.extend(out.ui);
    took
}

/// Where `text` is on `screen`: its column and line.
fn find(screen: &str, text: &str) -> Option<(u16, u16)> {
    screen.lines().enumerate().find_map(|(y, line)| {
        let at = line.find(text)?;
        Some((line[..at].chars().count() as u16, y as u16))
    })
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
fn scrolled_up_a_pill_counts_what_came_and_goes_back_to_the_end() {
    let mut w = World::new(live(), prompts(30));
    let text = w.screen(60, 20);
    assert!(!text.contains("Jump to bottom"), "{text}");
    w.code(KeyCode::Tab);
    w.code(KeyCode::PageUp);
    let text = w.screen(60, 20);
    assert!(text.contains("Jump to bottom"), "{text}");
    w.serve_timeline(prompts(32), None);
    let text = w.screen(60, 20);
    assert!(text.contains("2 new · Jump to bottom"), "{text}");
    let (x, y) = find(&text, "2 new").expect("the pill");
    assert!(mouse(&mut w, MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(w.chat.timeline.following());
    let text = w.screen(60, 20);
    assert!(text.contains("prompt 32"), "{text}");
    assert!(!text.contains("new ·"), "{text}");
}

#[test]
fn the_wheel_scrolls_the_transcript() {
    let mut w = World::new(live(), prompts(30));
    w.screen(60, 20);
    assert!(mouse(&mut w, MouseEventKind::ScrollUp, 10, 5));
    assert!(!w.chat.timeline.following());
}

#[test]
fn what_came_while_away_is_marked_new_until_a_prompt_is_sent() {
    let rows = vec![prompt(1, "first"), reply(2, "one")];
    let mut w = World::new(live(), rows.clone());
    w.screen(60, 20);
    // The chat goes, and the agent answers meanwhile.
    let mut out = Out::default();
    let ctx = Ctx {
        now: w.now,
        ..w.parts.ctx()
    };
    w.chat.closed(&ctx, &mut out);
    let mut more = rows;
    more.extend([prompt(3, "second"), reply(4, "two")]);
    w.serve_timeline(more, None);
    w.reopen();
    let text = w.screen(60, 20);
    let rule = find(&text, "─ New ─").expect("the New rule");
    let two = find(&text, "two").expect("the new reply");
    assert!(rule.1 < two.1, "{text}");
    assert!(
        find(&text, "second").expect("the prompt").1 < rule.1,
        "{text}"
    );
    w.typed("thanks");
    w.code(KeyCode::Enter);
    assert_eq!(w.chat.timeline.away_row(), None);
    let text = w.screen(60, 20);
    assert!(!text.contains("─ New ─"), "{text}");
}

#[test]
fn a_new_mark_above_the_view_has_a_pill_up_to_it() {
    let rows = prompts(2);
    let mut w = World::new(live(), rows.clone());
    w.screen(60, 12);
    let mut out = Out::default();
    let ctx = Ctx {
        now: w.now,
        ..w.parts.ctx()
    };
    w.chat.closed(&ctx, &mut out);
    let mut more = rows;
    more.push(reply(3, &"a long reply line\n\n".repeat(20)));
    w.serve_timeline(more, None);
    w.reopen();
    let text = w.screen(60, 12);
    assert!(text.contains("New messages"), "{text}");
    w.code(KeyCode::Tab);
    w.press(Press::char('n'));
    let text = w.screen(60, 12);
    assert!(text.contains("─ New ─"), "{text}");
    assert!(!text.contains("New messages"), "{text}");
}

#[test]
fn the_prompt_list_filters_and_goes_to_a_prompt() {
    let mut w = World::new(live(), prompts(30));
    w.screen(60, 20);
    w.code(KeyCode::Tab);
    w.press(Press::char('P'));
    assert!(w.chat.prompt_list.is_some());
    let text = w.screen(60, 20);
    assert!(text.contains("Prompts"), "{text}");
    assert!(
        text.contains("●"),
        "the prompts in view are marked:\n{text}"
    );
    w.typed("prompt 4");
    w.code(KeyCode::Enter);
    assert!(w.chat.prompt_list.is_none());
    assert_eq!(
        w.chat.timeline.cursor,
        Some(RowKey::Item(ScopeId::Main {}, ItemId::user("p4")))
    );
    let text = w.screen(60, 20);
    let top: Vec<&str> = text.lines().skip(1).take(3).collect();
    assert!(top.iter().any(|l| l.contains("prompt 4")), "{text}");
}

#[test]
fn a_prompt_on_a_page_not_loaded_loads_pages_until_it_comes() {
    let older = PageCursor {
        epoch: 1,
        before: TimelinePos(10),
    };
    let mut w = World::new(live(), Vec::new());
    w.serve_timeline(vec![prompt(10, "late")], Some(older));
    w.screen(60, 20);
    w.code(KeyCode::Tab);
    w.out.effects.clear();
    w.press(Press::char('P'));
    let req = (w.out.effects.iter()).find_map(|e| match e {
        Effect::Fetch(req @ rampant_protocol::FetchReq::SessionPrompts { .. }) => Some(req.clone()),
        _ => None,
    });
    let req = req.expect("asks for the earlier prompts");
    w.chat.fetch_sent(rampant_protocol::FetchId(3), &req);
    let body = Ok(rampant_protocol::FetchBody::SessionPrompts {
        prompts: vec![rampant_protocol::PromptSummary {
            id: ItemId::user("p2"),
            pos: TimelinePos(2),
            text: "early".into(),
            at_ms: 0,
            reply_ms: None,
            attachments: Vec::new(),
            rewindable: false,
        }],
    });
    let mut out = Out::default();
    let ctx = Ctx {
        now: w.now,
        ..w.parts.ctx()
    };
    w.chat
        .fetched(&ctx, rampant_protocol::FetchId(3), &body, &mut out);
    let text = w.screen(60, 20);
    assert!(text.contains("early"), "{text}");
    w.out.effects.clear();
    w.code(KeyCode::Up);
    w.code(KeyCode::Enter);
    assert!(
        (w.out.effects.iter()).any(|e| matches!(e, Effect::LoadOlder(_))),
        "{:?}",
        w.out.effects
    );
}

#[test]
fn a_drag_selects_text_by_the_character_and_copies_it() {
    let mut w = World::new(live(), vec![reply(1, "the quick brown fox")]);
    let text = w.screen(60, 20);
    let (x, y) = find(&text, "quick").expect("the reply");
    assert!(mouse(&mut w, MouseEventKind::Down(MouseButton::Left), x, y));
    mouse(&mut w, MouseEventKind::Drag(MouseButton::Left), x + 10, y);
    mouse(&mut w, MouseEventKind::Up(MouseButton::Left), x + 10, y);
    assert_eq!(copied(&w), ["quick brown"]);
    // `>` quotes it into the draft.
    w.press(Press::char('>'));
    let quoted = w.acts().into_iter().any(|a| {
        matches!(a, rampant_protocol::Action::SetDraft { text, .. } if text.contains("> quick brown"))
    });
    assert!(quoted);
}

#[test]
fn a_click_on_a_link_opens_it() {
    let mut w = World::new(live(), vec![reply(1, "see [the docs](https://d.test) now")]);
    let text = w.screen(60, 20);
    let (x, y) = find(&text, "the docs").expect("the link");
    mouse(&mut w, MouseEventKind::Down(MouseButton::Left), x + 2, y);
    mouse(&mut w, MouseEventKind::Up(MouseButton::Left), x + 2, y);
    let opened =
        (w.out.effects.iter()).any(|e| matches!(e, Effect::OpenUrl(u) if u == "https://d.test"));
    assert!(opened, "{:?}", w.out.effects);
}

#[test]
fn file_and_commit_links_open_the_changes_panel_or_the_file_viewer() {
    let w = World::new(live(), Vec::new());
    let ctx: Ctx = w.ctx();
    let at = super::links::Place {
        session: sid(1),
        worktree: Some(rampant_protocol::WorktreeRef {
            project: rampant_protocol::ProjectId("p".into()),
            path: "/p".into(),
        }),
        cwd: Some("/p".into()),
    };
    // A commit, in the chat's worktree's changes panel.
    let mut out = Out::default();
    super::links::open(&ctx, &at, "commit:abc1234".into(), &mut out);
    assert!(
        matches!(out.ui.as_slice(), [Ui::Open(_)]),
        "{:?}",
        out.ui.len()
    );
    // A file outside the worktree, in the file viewer at its line.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "a\nb\nc\n").unwrap();
    let path = file.to_string_lossy().into_owned();
    let link = super::timeline::cites::cite_link(&path, Some(2));
    let mut out = Out::default();
    super::links::open(&ctx, &at, link, &mut out);
    match out.ui.as_slice() {
        [Ui::Open(view)] => assert_eq!(view.title(&ctx), "notes.txt:2"),
        _ => panic!("{}", out.ui.len()),
    }
    // Another scheme's link goes to its app rather than being copied.
    let mut out = Out::default();
    super::links::open(&ctx, &at, "mailto:a@b.test".into(), &mut out);
    assert!(
        (out.effects.iter()).any(|e| matches!(e, Effect::OpenUrl(_))),
        "{:?}",
        out.effects.len()
    );
}
