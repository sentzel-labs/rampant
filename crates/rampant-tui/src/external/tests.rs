use std::time::Instant;

use rampant_keymap::Cmd;
use rampant_model::SessionMention;
use rampant_model::link::{self, Link};
use rampant_protocol::{
    BrowserUrl, DevicePhase, OpenBrowser, ProjectKind, SessionStatus, WorktreeRef,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::*;
use crate::app::tests::{connected, rows};
use crate::app::{Effect, Focus};
use crate::event::Event;
use crate::sidebar::Item;
use crate::testing::{project, session, sid, worktree};
use crate::views::{Out, Ui};

fn session_link(n: u8) -> String {
    link::session_link(
        link::STABLE_SCHEME,
        SessionMention {
            session: sid(n),
            turn: None,
        },
    )
}

fn message(app: &crate::app::App) -> Option<String> {
    app.messages.current().map(|m| m.text.clone())
}

fn opened(effects: &[Effect]) -> Vec<String> {
    (effects.iter())
        .filter_map(|e| match e {
            Effect::OpenUrl(url) => Some(url.clone()),
            _ => None,
        })
        .collect()
}

fn browser_request(app: &mut crate::app::App, open: OpenBrowser) -> Vec<Effect> {
    let now = Instant::now();
    let mut effects = app.update(Event::Sync(rampant_client::Event::OpenBrowser(open)), now);
    effects.extend(app.flush(now));
    effects
}

#[test]
fn an_agent_s_page_opens_in_the_browser_and_its_request_is_answered() {
    let mut app = connected(rows());
    let url = BrowserUrl::try_from("http://localhost:5173/".to_owned()).unwrap();
    let effects = browser_request(
        &mut app,
        OpenBrowser {
            session: sid(1),
            split: None,
            url: Some(url),
            call: Some(4),
        },
    );
    assert!(
        effects.contains(&Effect::BrowserReply {
            call: 4,
            result: Ok(Default::default())
        }),
        "{effects:?}"
    );
    assert_eq!(opened(&effects), ["http://localhost:5173/"]);
    assert_eq!(
        app.external.pages.get(sid(1)),
        Some("http://localhost:5173/")
    );
    // Asked again without a page, the agent's opens again.
    let effects = browser_request(
        &mut app,
        OpenBrowser {
            session: sid(1),
            split: None,
            url: None,
            call: None,
        },
    );
    assert_eq!(opened(&effects), ["http://localhost:5173/"]);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::BrowserReply { .. }))
    );
}

#[test]
fn a_chat_without_a_page_or_a_server_says_so() {
    let mut app = connected(rows());
    let mut out = Out::default();
    app.sidebar.select(Item::Session(sid(2)));
    app.command(Cmd::ToggleBrowser, Instant::now(), &mut out);
    let effects = app.apply(out);
    assert!(opened(&effects).is_empty());
    let said = message(&app).unwrap();
    assert!(said.starts_with("No page yet"), "{said}");
}

#[test]
fn a_pasted_session_link_selects_its_agent() {
    let mut app = connected(rows());
    assert_eq!(app.focus, Focus::Sidebar);
    app.update(Event::Paste(session_link(2)), Instant::now());
    assert_eq!(app.sidebar.selected(), Some(Item::Session(sid(2))));
    assert_eq!(app.opened, Some(Item::Session(sid(2))));
    assert_eq!(message(&app).as_deref(), Some("Opened write docs"));
}

#[test]
fn links_that_lead_nowhere_say_why() {
    let mut app = connected(rows());
    let now = Instant::now();
    app.update(Event::Paste(session_link(9)), now);
    assert_eq!(message(&app).as_deref(), Some("That session wasn't found."));
    app.update(Event::Paste("rampant-dev://session/x".into()), now);
    let said = message(&app).unwrap();
    assert!(said.contains("another Rampant installation"), "{said}");
    // Text that isn't a link goes nowhere.
    app.update(Event::Paste("hello".into()), now);
    assert!(app.overlay.is_none());
}

#[test]
fn handed_links_wait_for_the_sidebar() {
    let (mut app, _) = crate::app::App::new(Default::default());
    let now = Instant::now();
    app.update(Event::Links(vec![session_link(1)]), now);
    app.flush(now);
    assert_eq!(app.external.waiting, [session_link(1)]);
    let mut app2 = connected(rows());
    app2.update(Event::Links(vec![session_link(1)]), now);
    app2.flush(now);
    assert!(app2.external.waiting.is_empty());
    assert_eq!(app2.sidebar.selected(), Some(Item::Session(sid(1))));
}

#[test]
fn the_sidebar_s_o_asks_for_a_link() {
    let mut app = connected(rows());
    let now = Instant::now();
    app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('o'),
            crossterm::event::KeyModifiers::NONE,
        )),
        now,
    );
    assert!(app.overlay.is_some());
    // A paste goes into the prompt, Enter opens it.
    app.update(Event::Paste(session_link(1)), now);
    app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )),
        now,
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.sidebar.selected(), Some(Item::Session(sid(1))));
}

#[test]
fn a_folder_link_selects_the_checkout_holding_it_or_asks_first() {
    let tmp = tempfile::tempdir().unwrap();
    let root = rampant_core::os::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let repo_s = repo.to_str().unwrap();
    let mut app = connected(vec![
        project("p1", "alpha"),
        worktree("p1", repo_s, Some("main"), true),
        session(1, Some(("p1", repo_s)), "fix", SessionStatus::Idle {}),
    ]);
    let folder = |p: &std::path::Path| {
        Link::Open(p.to_owned())
            .format(link::STABLE_SCHEME)
            .unwrap()
    };
    let mut out = Out::default();
    links::go(
        &app.sidebar.model,
        None,
        &folder(&repo.join("src")),
        &mut out,
    );
    let wanted = WorktreeRef {
        project: rampant_protocol::ProjectId("p1".into()),
        path: repo_s.to_owned(),
    };
    assert!(matches!(&out.ui[..], [Ui::Select(Item::Worktree(w))] if *w == wanted));
    let mut out = Out::default();
    links::go(&app.sidebar.model, None, &folder(&other), &mut out);
    assert!(matches!(&out.ui[..], [Ui::Overlay(_)]));
    app.apply(out);
    // Enter registers it.
    let effects = app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )),
        Instant::now(),
    );
    let path = other.to_str().unwrap().to_owned();
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::Act { action: rampant_protocol::Action::OpenProject { path: p }, .. } if *p == path
        )),
        "{effects:?}"
    );
}

#[test]
fn a_folder_check_finds_what_holds_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = rampant_core::os::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("a/b")).unwrap();
    let known = vec![links::Known {
        worktree: WorktreeRef {
            project: rampant_protocol::ProjectId("p".into()),
            path: repo.to_str().unwrap().to_owned(),
        },
        kind: ProjectKind::Git,
    }];
    let checked = links::check_folder(&repo.join("a/b"), &known).unwrap();
    assert_eq!(checked.checkout.as_deref(), Some(repo.as_path()));
    assert_eq!(checked.known, Some(known[0].worktree.clone()));
    // A folder project holds only its own folder.
    let folder = vec![links::Known {
        kind: ProjectKind::Folder,
        ..known[0].clone()
    }];
    assert_eq!(
        links::check_folder(&repo.join("a"), &folder).unwrap().known,
        None
    );
    assert!(
        links::check_folder(&root.join("missing"), &known)
            .unwrap_err()
            .contains("doesn't exist")
    );
    assert!(
        links::check_folder(std::path::Path::new("rel"), &known)
            .unwrap_err()
            .contains("absolute")
    );
}

#[test]
fn links_are_told_from_other_text() {
    assert!(links::looks_like_link("rampant://session/x"));
    assert!(links::looks_like_link(" rampant-dev://open?path=%2Ftmp\n"));
    assert!(!links::looks_like_link("https://example.com"));
    assert!(!links::looks_like_link("rampant://a b"));
    assert!(!links::looks_like_link("rampant://"));
}

#[test]
fn the_clipboard_program_follows_the_desktop() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    };
    assert_eq!(
        clipboard::program(env(&[("SSH_CONNECTION", "1 2 3 4")])),
        None
    );
    if cfg!(target_os = "macos") {
        assert_eq!(clipboard::program(env(&[])), Some(("pbcopy", vec![])));
    } else {
        assert_eq!(clipboard::program(env(&[])), None);
        assert_eq!(
            clipboard::program(env(&[("WAYLAND_DISPLAY", "wayland-0")])).map(|p| p.0),
            Some("wl-copy")
        );
        assert_eq!(
            clipboard::program(env(&[("DISPLAY", ":0")])).map(|p| p.0),
            Some("xclip")
        );
    }
}

#[test]
fn simulator_opens_rampant_s_device_set_on_its_device() {
    let program = device::simulator(Some("UDID-1"), Some("/devices"));
    if cfg!(target_os = "macos") {
        let program = program.unwrap();
        assert_eq!(program.program, "open");
        assert_eq!(
            program.args,
            [
                "-a",
                "Simulator",
                "--args",
                "-DeviceSetPath",
                "/devices",
                "-CurrentDeviceUDID",
                "UDID-1"
            ]
        );
        assert!(!program.wait);
        assert_eq!(
            device::simulator(None, None).unwrap().args,
            ["-a", "Simulator"]
        );
    } else {
        assert!(program.is_none());
    }
}

#[test]
fn device_commands_need_a_worktree_and_close_sends_close() {
    let mut app = connected(rows());
    let now = Instant::now();
    // The worktree's card.
    app.sidebar.step(1);
    let mut out = Out::default();
    app.command(Cmd::CloseDevice, now, &mut out);
    assert!(
        out.effects.iter().any(|e| matches!(
            e,
            Effect::Act {
                action: rampant_protocol::Action::Device(rampant_protocol::DeviceCall {
                    command: rampant_protocol::DeviceCommand::Close { delete: false },
                    ..
                }),
                ..
            }
        )),
        "{:?}",
        out.effects
    );
    let mut out = Out::default();
    app.command(Cmd::ToggleDevice, now, &mut out);
    assert!(matches!(&out.ui[..], [Ui::Overlay(_)]));
    let effects = app.apply(out);
    assert!(
        effects.contains(&Effect::Subscribe(rampant_protocol::Topic::Devices {})),
        "{effects:?}"
    );
    let screen = crate::screen(&app, 100, 20);
    assert!(
        screen.contains("Asking rampantd for its devices"),
        "{screen}"
    );
}

#[test]
fn a_device_s_phase_reads_as_a_line() {
    let row: rampant_protocol::DeviceRow = serde_json::from_value(serde_json::json!({
        "id": "d1",
        "worktree": {"project": "p1", "path": "/a"},
        "model": "iPhone 17",
        "system": "iOS 27.3",
        "phase": {"Queued": {"position": 2, "wait": {"Slot": {}}}},
    }))
    .unwrap();
    assert_eq!(device::phase_text(&row), "Waiting for a place (2 in line)");
    let off = rampant_protocol::DeviceRow {
        phase: DevicePhase::Off {},
        unused: true,
        ..row
    };
    assert_eq!(device::phase_text(&off), "Off: nobody used it for a while");
}

fn png(path: &std::path::Path, w: u32, h: u32) {
    let image =
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 8) as u8, (y * 8) as u8, 128]));
    image.save(path).unwrap();
}

#[test]
fn a_picture_draws_in_half_blocks_without_graphics() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("shot.png");
    png(&path, 32, 32);
    let pictures = picture::Pictures::default();
    assert_eq!(pictures.graphics(), "half blocks");
    let picture = pictures.load(&path);
    assert_eq!(picture.size(), Some((32, 32)));
    assert_eq!(picture.error(), None);
    let area = Rect::new(0, 0, 20, 10);
    let mut buf = Buffer::empty(area);
    picture.render(area, &mut buf, Default::default());
    let blocks = (0..10)
        .flat_map(|y| (0..20).map(move |x| (x, y)))
        .filter(|&(x, y)| matches!(buf[(x, y)].symbol(), "▀" | "▄"))
        .count();
    assert!(blocks > 0);
}

#[test]
fn a_picture_the_tui_can_t_draw_says_so_and_opens_outside() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("logo.svg");
    std::fs::write(&path, "<svg/>").unwrap();
    let picture = picture::Pictures::default().load(&path);
    let why = picture.error().unwrap();
    assert!(why.contains("can't draw pictures like logo.svg"), "{why}");
    let mut app = connected(rows());
    let mut out = Out::default();
    out.ui(Ui::Overlay(Box::new(picture::Viewer::new(picture))));
    app.apply(out);
    let screen = crate::screen(&app, 100, 20);
    assert!(
        screen.contains("can't draw pictures like logo.svg"),
        "{screen}"
    );
    assert!(screen.contains("o opens it"), "{screen}");
    let effects = app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('o'),
            crossterm::event::KeyModifiers::NONE,
        )),
        Instant::now(),
    );
    assert_eq!(opened(&effects), [path.to_string_lossy().into_owned()]);
}

#[test]
fn pictures_are_told_by_their_extension() {
    assert!(picture::is_picture("a/b.PNG"));
    assert!(picture::is_picture("logo.svg"));
    assert!(!picture::is_picture("main.rs"));
}

#[test]
fn a_chat_s_picture_link_names_a_file_here() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("shot.png");
    png(&path, 4, 4);
    let text = path.to_str().unwrap();
    assert_eq!(picture::local(text, None), Some(path.clone()));
    assert_eq!(
        picture::local(&format!("file://{text}"), None),
        Some(path.clone())
    );
    assert_eq!(picture::local("shot.png", None), None);
    assert_eq!(picture::local("https://example.com/a.png", None), None);
    assert_eq!(picture::local(&picture::attachment_link("abc"), None), None);
}

#[test]
fn a_waiting_device_says_why_and_closes_the_one_in_its_way() {
    use rampant_client::{Event as SyncEvent, TopicHandle};
    use rampant_protocol::{ServerMsg, SubId, Topic, TopicSnapshot};
    let mut rows = rows();
    rows.push(worktree("p1", "/b", Some("other"), false));
    let mut app = connected(rows);
    let now = Instant::now();
    app.sidebar.step(1);
    let mut out = Out::default();
    app.command(Cmd::ToggleDevice, now, &mut out);
    app.apply(out);
    let handle = TopicHandle(40);
    app.subscribed(Topic::Devices {}, handle);
    let sub = SubId(40);
    let snapshot: rampant_protocol::DevicesSnapshot = serde_json::from_value(serde_json::json!({
        "enabled": true,
        "pool": {"limit": 1, "total": 2, "booted": 1, "elsewhere": 0},
        "devices": [
            {"id": "a", "worktree": {"project": "p1", "path": "/a"}, "model": "iPhone 17",
             "system": "iOS 27.3", "phase": {"Queued": {"position": 1, "wait": {"Slot": {}}}}},
            {"id": "b", "worktree": {"project": "p1", "path": "/b"}, "model": "iPad",
             "system": "iOS 27.3", "phase": {"Ready": {}}},
        ],
    }))
    .unwrap();
    for event in [
        SyncEvent::Resubscribed { handle, sub },
        SyncEvent::Topic {
            handle,
            msg: ServerMsg::Snapshot {
                sub,
                seq: 0,
                body: TopicSnapshot::Devices {
                    snapshot: Box::new(snapshot),
                },
            },
        },
    ] {
        app.update(Event::Sync(event), now);
    }
    app.flush(now);
    let screen = crate::screen(&app, 120, 24);
    for want in [
        "Waiting for another device to close",
        "Rampant runs one device at a time, and the one for other is running.",
        "Close that device",
    ] {
        assert!(screen.contains(want), "{want}:\n{screen}");
    }
    let effects = app.update(
        Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('1'),
            crossterm::event::KeyModifiers::NONE,
        )),
        now,
    );
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::Act {
                action: rampant_protocol::Action::Device(rampant_protocol::DeviceCall {
                    worktree: Some(w),
                    command: rampant_protocol::DeviceCommand::Close { delete: false },
                    ..
                }),
                ..
            } if w.path == "/b"
        )),
        "{effects:?}"
    );
}
