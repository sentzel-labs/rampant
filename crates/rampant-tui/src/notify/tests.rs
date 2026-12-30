//! The notifier against an app that heard rampantd: which edges become
//! banners (OSC sequences asked of the terminal) and bells.

use std::time::{Duration, Instant};

use rampant_client::{Event as ClientEvent, TopicHandle};
use rampant_model::config::{BannerScope, NotificationSound, SoundPlatform};
use rampant_protocol::{
    AttentionReason, EffectiveAttention, Excerpt, FetchBody, FetchId, FetchReq, PeekPreview, Row,
    SessionStatus, Topic,
};
use rampant_view::notify::policy::{COALESCE, SOUND_GAP};

use super::*;
use crate::app::{Effect, Setup};
use crate::event::Event;
use crate::sidebar::Item;
use crate::testing::{app_config, connect, project, session, shell, sid, tid, worktree};

fn sound() -> NotificationSound {
    NotificationSound::parse_for("Glass", SoundPlatform::MacOs).unwrap()
}

/// Session `n`, finished with its turn unread.
fn finished(n: u8, title: &str) -> Row {
    let mut row = session(n, Some(("p1", "/a")), title, SessionStatus::Idle {});
    if let Row::Session(s) = &mut row {
        s.unseen = true;
        s.completed = true;
        s.effective_attention = Some(EffectiveAttention {
            rank: rampant_protocol::AttentionRank::FinishedUnread,
            reason: AttentionReason::TurnCompleted {},
            cause_id: format!("turn-{n}"),
            cause_ms: 1,
        });
    }
    row
}

fn rows(muted: bool) -> Vec<Row> {
    let mut p = project("p1", "alpha");
    if let Row::Project(p) = &mut p {
        p.muted = muted;
    }
    vec![
        p,
        worktree("p1", "/a", Some("main"), true),
        finished(1, "fix the bug"),
        finished(2, "write docs"),
        shell(1, "p1", "/a", "cargo"),
    ]
}

/// An app connected to a rampantd listing `rows`, whose config rings for
/// every alert and shows banners for `scope`.
fn app_with(rows: Vec<Row>, scope: BannerScope) -> App {
    let (mut app, _) = App::new(Setup::default());
    app.subscribed(Topic::Index {}, TopicHandle(1));
    app.subscribed(Topic::Workspace {}, TopicHandle(2));
    let mut config = app_config();
    config.banners = scope;
    config.notification_sounds.needs_you = Some(sound());
    config.notification_sounds.finished = Some(sound());
    config.notification_sounds.shell = Some(sound());
    let now = Instant::now();
    for event in connect(TopicHandle(1), TopicHandle(2), rows, &["p1"], Some(config)) {
        app.update(Event::Sync(event), now);
    }
    app.flush(now);
    app
}

fn raise(app: &mut App, n: u8, now: Instant) -> Vec<Effect> {
    app.update(
        Event::Sync(ClientEvent::Attention {
            cause_id: format!("turn-{n}"),
            session: sid(n),
            at_ms: 1,
            reason: None,
        }),
        now,
    );
    app.flush(now)
}

fn peek_of(n: u8) -> FetchReq {
    FetchReq::Peek {
        session: sid(n),
        tail: 0,
        preview: true,
        before: None,
    }
}

fn bells(effects: &[Effect]) -> usize {
    effects.iter().filter(|e| **e == Effect::Bell).count()
}

fn notes(effects: &[Effect]) -> Vec<Note> {
    (effects.iter())
        .filter_map(|e| match e {
            Effect::Notify(note) => Some(note.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_finished_turn_out_of_view_rings_and_posts_what_it_replied() {
    let mut app = app_with(rows(false), BannerScope::Everything);
    app.notifier.enabled = true;
    let now = Instant::now();
    // The edge gathers for a moment first.
    let effects = raise(&mut app, 1, now);
    assert_eq!(bells(&effects), 0, "{effects:?}");
    assert!(app.deadline().is_some_and(|d| d <= now + COALESCE));
    let effects = app.update(Event::Tick, now + COALESCE);
    assert_eq!(bells(&effects), 1, "{effects:?}");
    assert!(effects.contains(&Effect::Fetch(peek_of(1))), "{effects:?}");
    // The banner says what the peek tells.
    app.fetch_sent(FetchId(7), &peek_of(1));
    app.update(
        Event::Sync(ClientEvent::Fetched {
            req: FetchId(7),
            body: Ok(FetchBody::Peek {
                rows: Vec::new(),
                preview: Some(PeekPreview {
                    prompt: None,
                    assistant: Some(Excerpt {
                        text: "Fixed it.".into(),
                        truncated: false,
                        at_ms: 1,
                        source: None,
                    }),
                    reason: None,
                }),
            }),
        }),
        now,
    );
    let effects = app.flush(now + COALESCE);
    let note = Note {
        title: "fix the bug".into(),
        body: "alpha · main · Fixed it.".into(),
    };
    assert_eq!(notes(&effects), std::slice::from_ref(&note));
    // As the terminal gets it.
    assert_eq!(
        Osc::default().encode(&note).as_deref(),
        Some("\x1b]9;fix the bug: alpha · main · Fixed it.\x07")
    );
    // Told once: a reconnect bringing the cause back isn't news.
    let effects = raise(&mut app, 1, now + Duration::from_secs(5));
    let effects = [
        effects,
        app.update(Event::Tick, now + Duration::from_secs(6)),
    ]
    .concat();
    assert_eq!(bells(&effects), 0, "{effects:?}");
}

#[test]
fn banners_off_still_ring() {
    let mut app = app_with(rows(false), BannerScope::Everything);
    let now = Instant::now();
    raise(&mut app, 1, now);
    let effects = app.update(Event::Tick, now + COALESCE);
    assert_eq!(bells(&effects), 1, "{effects:?}");
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Fetch(_))),
        "{effects:?}"
    );
}

#[test]
fn a_muted_project_raises_nothing() {
    let mut app = app_with(rows(true), BannerScope::Everything);
    app.notifier.enabled = true;
    let now = Instant::now();
    raise(&mut app, 1, now);
    let effects = app.update(Event::Tick, now + COALESCE);
    assert_eq!(effects, []);
    assert_eq!(app.notifier.next_due(), None);
    // A shell's notification in it neither.
    app.update(
        Event::Sync(ClientEvent::TerminalNotice {
            terminal: tid(1),
            title: String::new(),
            body: "done".into(),
        }),
        now,
    );
    assert_eq!(app.flush(now), []);
}

#[test]
fn an_agent_in_view_gets_no_banner_and_rings_only_while_the_terminal_is_away() {
    let mut app = app_with(rows(false), BannerScope::Everything);
    app.notifier.enabled = true;
    app.shell.loose = true;
    app.opened = Some(Item::Session(sid(1)));
    let now = Instant::now();
    raise(&mut app, 1, now);
    let effects = app.update(Event::Tick, now + COALESCE);
    assert_eq!(effects, []);
    // The terminal lost the focus: the user isn't looking.
    app.update(Event::Focus(false), now);
    let later = now + SOUND_GAP * 2;
    raise(&mut app, 2, later);
    app.opened = Some(Item::Session(sid(2)));
    let effects = app.update(Event::Tick, later + COALESCE);
    assert_eq!(bells(&effects), 1, "{effects:?}");
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Fetch(_))),
        "{effects:?}"
    );
}

#[test]
fn alerts_due_together_ring_once_and_bells_keep_apart() {
    let mut app = app_with(rows(false), BannerScope::Everything);
    let now = Instant::now();
    raise(&mut app, 1, now);
    raise(&mut app, 2, now);
    let effects = app.update(Event::Tick, now + COALESCE);
    assert_eq!(bells(&effects), 1, "{effects:?}");
    // A shell's soon after stays silent.
    app.update(
        Event::Sync(ClientEvent::TerminalNotice {
            terminal: tid(1),
            title: "build".into(),
            body: "done".into(),
        }),
        now + COALESCE,
    );
    let effects = app.flush(now + COALESCE);
    assert_eq!(bells(&effects), 0, "{effects:?}");
}

#[test]
fn a_shell_s_notification_posts_at_once_with_its_title_or_the_shell_s() {
    let mut app = app_with(rows(false), BannerScope::Everything);
    app.notifier.enabled = true;
    let now = Instant::now();
    app.update(
        Event::Sync(ClientEvent::TerminalNotice {
            terminal: tid(1),
            title: String::new(),
            body: "build done".into(),
        }),
        now,
    );
    let effects = app.flush(now);
    assert_eq!(bells(&effects), 1, "{effects:?}");
    assert_eq!(
        notes(&effects),
        [Note {
            title: "cargo".into(),
            body: "build done".into()
        }]
    );
    // Shown, it posts nothing; while the terminal has the focus it doesn't
    // ring either.
    app.shell.loose = true;
    app.opened = Some(Item::Shell(tid(1)));
    let later = now + SOUND_GAP * 2;
    app.update(
        Event::Sync(ClientEvent::TerminalNotice {
            terminal: tid(1),
            title: "again".into(),
            body: "x".into(),
        }),
        later,
    );
    assert_eq!(app.flush(later), []);
}

#[test]
fn needs_you_only_leaves_out_shells_and_finished_turns() {
    let mut app = app_with(rows(false), BannerScope::NeedsYou);
    app.notifier.enabled = true;
    let now = Instant::now();
    raise(&mut app, 1, now);
    let effects = app.update(Event::Tick, now + COALESCE);
    // It rings by `notifications.sound`, but posts no banner.
    assert_eq!(bells(&effects), 1, "{effects:?}");
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Fetch(_))),
        "{effects:?}"
    );
    app.update(
        Event::Sync(ClientEvent::TerminalNotice {
            terminal: tid(1),
            title: "t".into(),
            body: "b".into(),
        }),
        now,
    );
    assert_eq!(notes(&app.flush(now)), []);
}

#[test]
fn the_choice_is_kept_in_the_desktop_app_s_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut notifier = Notifier {
        file: Some(dir.path().join("data").join(ENABLED_FILE)),
        ..Notifier::default()
    };
    notifier.set_enabled(true).unwrap();
    assert!(dir.path().join("data").join(ENABLED_FILE).exists());
    let mut again = Notifier::default();
    let channel = rampant_core::channel::Channel::parse("dev").unwrap();
    let mut paths = rampant_core::channel::ChannelPaths::new(channel, dir.path(), 1);
    paths.data_dir = dir.path().join("data");
    again.load(&paths);
    assert!(again.enabled);
    again.set_enabled(false).unwrap();
    assert!(!dir.path().join("data").join(ENABLED_FILE).exists());
}
