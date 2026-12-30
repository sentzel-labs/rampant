use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_keymap::Cmd;
use rampant_protocol::WorktreeRef;

use super::render::tests::{row, screen};
use super::*;
use crate::app::{App, Focus};
use crate::event::Event;
use crate::sidebar::Item;
use crate::testing::{shell, tid};

fn rows() -> Vec<rampant_protocol::Row> {
    let mut rows = crate::app::tests::rows();
    rows.push(shell(9, "p1", "/a", "zsh"));
    rows
}

fn ctx(app: &App) -> Ctx<'_> {
    Ctx {
        env: &app.env,
        sync: &app.sync,
        sidebar: &app.sidebar.model,
        theme: &app.theme,
        keymap: &app.keymap,
        hosts: &app.hosts,
        focused: true,
        now: Instant::now(),
    }
}

fn press(view: &mut TerminalView, app: &App, code: KeyCode, m: KeyModifiers) -> (bool, Out) {
    let event = KeyEvent::new(code, m);
    let pressed = crate::keys::pressed(&event).unwrap();
    let mut out = Out::default();
    let took = view.key(
        &ctx(app),
        &Key {
            event: &event,
            pressed: &pressed,
        },
        &mut out,
    );
    (took, out)
}

fn draw(view: &TerminalView, app: &App, w: u16, h: u16) -> Vec<String> {
    let area = Rect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    view.render(&ctx(app), area, &mut buf);
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

fn copied(out: &Out) -> Vec<String> {
    (out.effects.iter())
        .filter_map(|e| match e {
            Effect::Copy(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_shell_in_the_sidebar_opens_a_terminal_pane_with_the_keyboard() {
    let mut app = crate::app::tests::connected(rows());
    let now = Instant::now();
    // Down from alpha to the shell's line in its worktree's card.
    for _ in 0..6 {
        if app.sidebar.selected() == Some(Item::Shell(tid(9))) {
            break;
        }
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            now,
        );
    }
    assert_eq!(app.sidebar.selected(), Some(Item::Shell(tid(9))));
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        now,
    );
    assert_eq!(app.opened, Some(Item::Shell(tid(9))));
    assert_eq!(app.focus, Focus::Main);
    let text = crate::screen(&app, 90, 8);
    assert!(text.contains("zsh"), "{text}");
    assert!(text.contains("Connecting to the shell"), "{text}");
    // `q` and Ctrl-C are the shell's now, not the TUI's.
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
        now,
    );
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        now,
    );
    assert_eq!(app.exit(), None);
    // The prefix still reaches the TUI: ⌃F h gives the sidebar the keyboard.
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
        now,
    );
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
        now,
    );
    assert_eq!(app.focus, Focus::Sidebar);
}

#[test]
fn new_shell_tab_starts_a_shell_in_the_selected_worktree() {
    let mut app = crate::app::tests::connected(rows());
    let now = Instant::now();
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        now,
    );
    app.update(
        Event::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
        now,
    );
    let effects = app.update(
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)),
        now,
    );
    let worktree = WorktreeRef {
        project: rampant_protocol::ProjectId("p1".into()),
        path: "/a".into(),
    };
    // Placed in a new tab of the worktree's layout, as the desktop app
    // does; the pane opens once rampantd lays it out.
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::Act {
                action: Action::Layout(rampant_protocol::layout::LayoutAction::Place {
                    target,
                    resource: rampant_protocol::layout::PlaceResource::Shell { .. },
                    at: rampant_protocol::layout::Placement::NewTab { .. },
                }),
                ..
            } if *target == rampant_view::workspace::target(&worktree)
        )),
        "{effects:?}"
    );
    assert_eq!(app.focus, Focus::Main);
}

#[test]
fn the_popup_shell_opens_over_everything_once_rampantd_names_it() {
    let app = crate::app::tests::connected(rows());
    let mut popup = NewShell::popup(None);
    let mut out = Out::default();
    popup.opened(&ctx(&app), &mut out);
    let [Effect::Act { id, action }] = &out.effects[..] else {
        panic!("{:?}", out.effects);
    };
    assert_eq!(*action, Action::EnsureGlobalPopup { profile: None });
    let mut out = Out::default();
    let done = ActResult::Done {
        created: Some(rampant_protocol::Created::Terminal { terminal: tid(9) }),
        draft_rev: None,
    };
    popup.acked(&ctx(&app), *id, &done, &mut out);
    assert!(matches!(out.ui[..], [Ui::Overlay(_)]));
    // ⌃F p again closes it.
    let mut shell = TerminalView::popup(tid(9));
    let mut out = Out::default();
    assert!(shell.command(&ctx(&app), Cmd::TogglePopup, &mut out));
    assert!(matches!(out.ui[..], [Ui::Close]));
}

#[test]
fn the_screen_is_drawn_and_the_cursor_shown_where_the_shell_has_it() {
    let app = crate::app::tests::connected(rows());
    let mut view = TerminalView::new(tid(9));
    let mut s = screen(6, vec![row("$ ls"), row("a.txt")]);
    s.cursor.col = 2;
    s.cursor.row = 0;
    view.screen = Some(s);
    assert_eq!(draw(&view, &app, 6, 3), ["$ ls  ", "a.txt ", "      "]);
    let area = Rect::new(10, 5, 6, 3);
    assert_eq!(view.cursor(&ctx(&app), area), Some((12, 5)));
    let unfocused = Ctx {
        focused: false,
        ..ctx(&app)
    };
    assert_eq!(view.cursor(&unfocused, area), None);
}

#[test]
fn an_exited_shell_says_so_and_enter_starts_it_again() {
    let mut app = crate::app::tests::connected(rows());
    let mut view = TerminalView::new(tid(9));
    view.opened(&ctx(&app), &mut Out::default());
    view.screen = Some(screen(30, vec![row("bye"), row(""), row("")]));
    view.status = Status::Exited {
        status: Some(0),
        signal: None,
    };
    let text = draw(&view, &app, 50, 3);
    assert!(
        text[2].contains("The shell exited with status 0"),
        "{text:?}"
    );
    let (took, out) = press(&mut view, &app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(took);
    assert!(
        matches!(
            &out.effects[..],
            [Effect::Act {
                action: Action::ReopenTerminal { terminal, fallback_to_worktree: true, .. },
                ..
            }] if *terminal == tid(9)
        ),
        "{:?}",
        out.effects
    );
    // Other keys are the TUI's while no shell runs.
    let (took, _) = press(&mut view, &app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!took);
    app.update(Event::Tick, Instant::now());
}

#[test]
fn copy_mode_selects_with_the_keys_and_copies() {
    let app = crate::app::tests::connected(rows());
    let mut view = TerminalView::new(tid(9));
    view.screen = Some(screen(8, vec![row("one two"), row("three"), row("")]));
    // ⇧↑ opens copy mode at the cursor, top left here.
    let (took, _) = press(&mut view, &app, KeyCode::Up, KeyModifiers::SHIFT);
    assert!(took);
    assert!(view.copy.is_some());
    assert!(draw(&view, &app, 60, 3)[2].contains("copy mode"));
    press(&mut view, &app, KeyCode::Char('l'), KeyModifiers::NONE);
    press(&mut view, &app, KeyCode::Char('l'), KeyModifiers::NONE);
    press(&mut view, &app, KeyCode::Char('l'), KeyModifiers::NONE);
    press(&mut view, &app, KeyCode::Char('l'), KeyModifiers::NONE);
    press(&mut view, &app, KeyCode::Char('v'), KeyModifiers::NONE);
    press(&mut view, &app, KeyCode::Char('j'), KeyModifiers::NONE);
    press(&mut view, &app, KeyCode::Char('h'), KeyModifiers::NONE);
    let (_, out) = press(&mut view, &app, KeyCode::Char('y'), KeyModifiers::NONE);
    assert_eq!(copied(&out), ["two\nthre"]);
    assert!(view.copy.is_none());
    // Escape leaves without copying; another key goes to the shell.
    press(&mut view, &app, KeyCode::Up, KeyModifiers::SHIFT);
    let (took, out) = press(&mut view, &app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(took && out.effects.is_empty() && view.copy.is_none());
    press(&mut view, &app, KeyCode::Up, KeyModifiers::SHIFT);
    let (took, _) = press(&mut view, &app, KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(took);
    assert!(view.copy.is_none());
}

#[test]
fn select_all_copies_the_screen() {
    let app = crate::app::tests::connected(rows());
    let mut view = TerminalView::new(tid(9));
    view.screen = Some(screen(8, vec![row("one"), row("two"), row("")]));
    let mut out = Out::default();
    assert!(view.command(&ctx(&app), Cmd::TerminalSelectAll, &mut out));
    assert_eq!(copied(&out), ["one\ntwo"]);
}

#[test]
fn find_types_its_query_and_marks_the_matches() {
    let app = crate::app::tests::connected(rows());
    let mut view = TerminalView::new(tid(9));
    view.screen = Some(screen(8, vec![row("foo bar"), row("bar"), row("")]));
    assert!(view.command(&ctx(&app), Cmd::Find, &mut Out::default()));
    for c in "bar".chars() {
        press(&mut view, &app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    let find = view.find.as_mut().unwrap();
    assert_eq!(find.query, "bar");
    find.matches = vec![
        rampant_client::terminal::FindMatch {
            start_line: 0,
            start_col: 4,
            end_line: 0,
            end_col: 7,
        },
        rampant_client::terminal::FindMatch {
            start_line: 1,
            start_col: 0,
            end_line: 1,
            end_col: 3,
        },
    ];
    find.current = Some(1);
    let area = Rect::new(0, 0, 50, 3);
    let mut buf = Buffer::empty(area);
    view.render(&ctx(&app), area, &mut buf);
    let plain = buf[(0, 0)].bg;
    assert_ne!(buf[(4, 0)].bg, plain);
    assert_ne!(
        buf[(0, 1)].bg,
        buf[(4, 0)].bg,
        "the current match stands out"
    );
    let bar: String = (0..50).map(|x| buf[(x, 2)].symbol()).collect();
    assert!(bar.contains("bar") && bar.contains("1 of 2"), "{bar}");
    // Typing goes to the query; Escape closes the bar.
    let (took, _) = press(&mut view, &app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(took && view.find.is_none());
}

#[test]
fn a_waker_s_wake_reaches_the_views() {
    struct Counts(std::rc::Rc<std::cell::Cell<u32>>);
    impl View for Counts {
        fn title(&self, _: &Ctx) -> String {
            String::new()
        }
        fn render(&self, _: &Ctx, _: Rect, _: &mut Buffer) {}
        fn woken(&mut self, _: &Ctx, _: &mut Out) {
            self.0.set(self.0.get() + 1);
        }
    }
    let mut app = crate::app::tests::connected(rows());
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    app.main = Box::new(Counts(count.clone()));
    let waker = app.env.waker.clone();
    let now = Instant::now();
    app.flush(now);
    assert_eq!(count.get(), 0);
    // From another thread, twice before the loop looks: heard once.
    std::thread::spawn(move || {
        waker.wake();
        waker.wake();
    })
    .join()
    .unwrap();
    app.update(Event::Wake, now);
    app.flush(now);
    assert_eq!(count.get(), 1);
    app.flush(now);
    assert_eq!(count.get(), 1);
}
