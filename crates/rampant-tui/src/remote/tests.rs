//! The registry, its sidebar rows and its views, against servers faked by
//! their client's events and a fake [`ServerRunner`].

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use rampant_client::TopicHandle;
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, LaunchAgent, LaunchStatus, ProjectId, SessionStatus,
    Topic, WorktreeRef,
};
use rampant_remote::hosts::local_display_name;
use rampant_remote::launch::{LaunchChoice, LaunchPlace, RemoteLaunchPhase};
use rampant_remote::servers::{
    CheckResult, InstallReceipt, InstallationStatus, Preflight, ServerRunner, SetupError,
    SetupPhase, SetupTarget, VerifiedServer, Versions,
};

use super::*;
use crate::app::tests::{connected, rows};
use crate::event::Event as AppEvent;
use crate::pickers::testing::{press, run, type_text};
use crate::testing::{connect_with, project, session, sid, worktree};

fn id() -> ServerId {
    ServerId::parse("server-1").unwrap()
}

pub(crate) fn record(name: &str) -> ServerRecord {
    ServerRecord::new(id(), name, "dev@build", "store-1", "stable")
}

pub(crate) fn server_rows() -> Vec<rampant_protocol::Row> {
    vec![
        project("q1", "beta"),
        worktree("q1", "/b", Some("main"), true),
        session(7, Some(("q1", "/b")), "remote work", SessionStatus::Idle {}),
    ]
}

/// The effects of `out` for servers.
fn remote(effects: &[crate::app::Effect]) -> Vec<Effect> {
    (effects.iter())
        .filter_map(|e| match e {
            crate::app::Effect::Remote(e) => Some(e.clone()),
            _ => None,
        })
        .collect()
}

/// Asks `request` of the registry as a view would; returns the effects
/// for servers.
fn ask(app: &mut App, request: Request) -> Vec<Effect> {
    let mut out = Out::default();
    super::request(app, request, Instant::now(), &mut out);
    for ui in &out.ui {
        if let Ui::Message(_, text) = ui {
            panic!("said {text}");
        }
    }
    // The sidebar is laid out again after what views asked for.
    app.update(AppEvent::Tick, Instant::now());
    remote(&out.effects)
}

/// Feeds the server's client's events: it connects and sends `rows`.
pub(crate) fn serve(app: &mut App, rows: Vec<rampant_protocol::Row>) {
    serve_with(app, rows, vec![]);
}

/// [`serve`], the server's workspace having `workspace` rows: its layouts.
pub(crate) fn serve_with(
    app: &mut App,
    rows: Vec<rampant_protocol::Row>,
    workspace: Vec<rampant_protocol::Row>,
) {
    let now = Instant::now();
    assert_eq!(
        app.hosts
            .subscribed(&id(), Topic::Index {}, TopicHandle(11)),
        None
    );
    assert_eq!(
        app.hosts
            .subscribed(&id(), Topic::Workspace {}, TopicHandle(12)),
        None
    );
    assert_eq!(
        app.hosts.subscribed(&id(), Topic::Jobs {}, TopicHandle(13)),
        None
    );
    for event in connect_with(
        TopicHandle(11),
        TopicHandle(12),
        rows,
        &["q1"],
        None,
        workspace,
    ) {
        app.update(AppEvent::Remote(Event::Sync(id(), event)), now);
    }
    app.flush(now);
}

fn with_server() -> App {
    with_server_on(rows())
}

/// The app connected to a rampantd listing `local`, with the server.
fn with_server_on(local: Vec<rampant_protocol::Row>) -> App {
    let mut app = connected(local);
    let effects = ask(&mut app, Request::Add(Box::new(record("build"))));
    assert!(matches!(&effects[0], Effect::Connect(r) if r.display_name == "build"));
    let subscribed: Vec<_> = (effects.iter())
        .filter_map(|e| match e {
            Effect::Subscribe(s, t) if *s == id() => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        subscribed,
        [Topic::Index {}, Topic::Workspace {}, Topic::Jobs {}]
    );
    assert!(matches!(effects.last(), Some(Effect::Save(r)) if r.len() == 1));
    app
}

fn screen(app: &App) -> String {
    crate::screen(app, 110, 24)
}

#[test]
fn without_servers_the_sidebar_is_this_machine_s_alone() {
    let app = connected(rows());
    let text = screen(&app);
    assert!(!text.contains(local_display_name()), "{text}");
    assert!(app.sidebar.hosts_above.is_empty());
}

#[test]
fn a_server_s_projects_and_agents_show_under_its_header() {
    let mut app = with_server();
    let text = screen(&app);
    assert!(
        text.contains(&format!("⌂ {}", local_display_name())),
        "{text}"
    );
    assert!(text.contains("⌂ build"), "{text}");
    // Not heard from yet, it says why its projects aren't listed.
    assert!(text.contains("build can't be reached"), "{text}");
    serve(&mut app, server_rows());
    let text = screen(&app);
    assert!(text.contains("Connected"), "{text}");
    assert!(text.contains("beta"), "{text}");
    assert!(text.contains("remote work"), "{text}");
    // This machine's rows come between the two headers.
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s}: {text}"));
    assert!(at("alpha") < at("⌂ build"), "{text}");
    assert!(at("⌂ build") < at("remote work"), "{text}");
}

#[test]
fn the_cursor_goes_through_a_server_s_rows_and_enter_opens_its_agent() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let now = Instant::now();
    press(&mut app, KeyCode::End, KeyModifiers::NONE);
    assert!(
        matches!(app.sidebar.cursor(), Some(RowKey::Remote(sidebar::RowId::Item(_, k))) if **k == RowKey::Line(rampant_view::workspace::Selection::Agent(sid(7)))),
        "{:?}",
        app.sidebar.cursor()
    );
    let effects = app.update(
        AppEvent::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )),
        now,
    );
    let text = screen(&app);
    assert!(text.contains("remote work · build"), "{text}");
    // Its chat reads the server's: its topics are held there, not here.
    let live = Topic::Live { session: sid(7) };
    assert!(
        remote(&effects).contains(&Effect::Subscribe(id(), live.clone())),
        "{effects:?}"
    );
    assert!(
        !effects.contains(&crate::app::Effect::Subscribe(live)),
        "{effects:?}"
    );
    // The chat took the keyboard; back to the sidebar, up to the
    // server's header, which folds its rows away.
    app.focus = crate::app::Focus::Sidebar;
    while !matches!(
        app.sidebar.cursor(),
        Some(RowKey::Remote(sidebar::RowId::Host(HostId::Remote(_))))
    ) {
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
    }
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let text = screen(&app);
    assert!(text.contains("▸ ⌂ build"), "{text}");
    assert!(!text.contains("beta"), "{text}");
    let _ = now;
}

use crate::sidebar::RowKey;

#[test]
fn disconnecting_keeps_the_choice_and_reconnecting_resumes() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let effects = ask(&mut app, Request::Disconnect(id()));
    assert!(effects.contains(&Effect::Pause(id())), "{effects:?}");
    let Some(Effect::Save(saved)) = effects.iter().find(|e| matches!(e, Effect::Save(_))) else {
        panic!("{effects:?}");
    };
    assert!(saved[0].explicitly_disconnected);
    assert!(screen(&app).contains("Disconnected"));
    let effects = ask(&mut app, Request::Reconnect(id()));
    assert!(effects.contains(&Effect::Resume(id())), "{effects:?}");
    assert!(!app.hosts.get(&id()).unwrap().record.explicitly_disconnected);
}

#[test]
fn the_host_menu_offers_what_can_be_done_with_the_server() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    while !matches!(
        app.sidebar.cursor(),
        Some(RowKey::Remote(sidebar::RowId::Host(HostId::Remote(_))))
    ) {
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
    }
    press(&mut app, KeyCode::Char('m'), KeyModifiers::NONE);
    let text = crate::screen(&app, 120, 30);
    for entry in [
        "Disconnect",
        "Ports of build…",
        "Rename build…",
        "Remove build…",
        "Add a server…",
    ] {
        assert!(text.contains(entry), "{entry}: {text}");
    }
    // Renaming asks for the name.
    type_text(&mut app, "rename");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    for _ in 0.."build".len() {
        press(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
    }
    type_text(&mut app, "devbox");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.overlay.is_none());
    assert_eq!(app.hosts.get(&id()).unwrap().name(), "devbox");
    assert!(screen(&app).contains("⌂ devbox"));
}

#[test]
fn removing_a_server_forgets_it_once_confirmed() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    while !matches!(
        app.sidebar.cursor(),
        Some(RowKey::Remote(sidebar::RowId::Host(HostId::Remote(_))))
    ) {
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
    }
    press(&mut app, KeyCode::Char('m'), KeyModifiers::NONE);
    type_text(&mut app, "remove");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let text = crate::screen(&app, 120, 30);
    assert!(
        text.contains("Remove build? Its agents keep running there."),
        "{text}"
    );
    let effects = app.update(
        AppEvent::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )),
        Instant::now(),
    );
    let effects = remote(&effects);
    assert!(effects.contains(&Effect::Forget(id())), "{effects:?}");
    assert!(effects.contains(&Effect::Save(Vec::new())), "{effects:?}");
    assert!(app.hosts.is_empty());
    assert!(!screen(&app).contains("build"));
}

#[test]
fn a_launch_is_kept_before_it_is_sent_and_shown_until_its_agent_is_listed() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let mut out = Out::default();
    let choice = LaunchChoice {
        project: ProjectId("q1".into()),
        project_name: "beta".into(),
        place: LaunchPlace::Existing {
            path: "/b".into(),
            branch: Some("main".into()),
        },
    };
    let launch = launch::Launch {
        choice,
        agent: LaunchAgent {
            harness: rampant_model::Harness::Claude,
            profile: None,
            model: None,
            effort: None,
            mode: None,
            approvals: None,
            tier: None,
            confirm_tier: false,
        },
        prompt: "fix it".into(),
        attachments: Vec::new(),
        label: "fix it".into(),
        origin: None,
    };
    let request = launch::start(&mut app, &id(), launch, &mut out)
        .unwrap()
        .unwrap();
    let effects = remote(&out.effects);
    let Some(Effect::Save(saved)) = effects.first() else {
        panic!("{effects:?}");
    };
    assert_eq!(saved[0].pending_launches[0].request_id, request);
    let Some(Effect::Act {
        id: sent,
        action: Action::LaunchRemote { launch },
        ..
    }) = effects.get(1)
    else {
        panic!("{effects:?}");
    };
    assert_eq!(launch.store_id, "store-1");
    app.flush(Instant::now());
    assert!(
        screen(&app).contains("fix it · Starting on build"),
        "{}",
        screen(&app)
    );
    // The server accepts it.
    let accepted = LaunchStatus::Accepted {
        session: sid(8),
        prompt: rampant_client::new_action_id(),
        worktree: WorktreeRef {
            project: ProjectId("q1".into()),
            path: "/b".into(),
        },
        branch: None,
    };
    let ack = rampant_client::Event::Ack {
        action_id: *sent,
        result: ActResult::Done {
            created: Some(Created::Launch {
                request_id: request,
                status: Box::new(accepted),
            }),
            draft_rev: None,
        },
    };
    app.update(AppEvent::Remote(Event::Sync(id(), ack)), Instant::now());
    let effects = remote(&app.flush(Instant::now()));
    assert!(
        matches!(effects.as_slice(), [Effect::Save(r)] if r[0].pending_launches.is_empty()),
        "{effects:?}"
    );
    assert!(
        screen(&app).contains("fix it · Accepted by build"),
        "{}",
        screen(&app)
    );
}

#[test]
fn a_server_that_is_back_is_asked_how_its_launches_went() {
    let mut app = connected(rows());
    let mut r = record("build");
    let request = rampant_protocol::LaunchRequestId(rampant_client::new_action_id());
    r.pending_launches
        .push(rampant_remote::hosts::PendingLaunch {
            request_id: request,
            project: "q1".into(),
            branch: None,
            created_at_ms: 0,
            label: Some("old".into()),
            origin_host: None,
            origin_session: None,
            cancel_requested: false,
            choice: None,
        });
    r.last_synced_ms = Some(1);
    r.last_activity_seq = 4;
    app.hosts.loaded(vec![r], None);
    app.flush(Instant::now());
    assert!(
        screen(&app).contains("old · Checking launch…"),
        "{}",
        screen(&app)
    );
    assert!(
        app.hosts
            .subscribed(&id(), Topic::Index {}, TopicHandle(11))
            .is_none()
    );
    assert!(
        app.hosts
            .subscribed(&id(), Topic::Workspace {}, TopicHandle(12))
            .is_none()
    );
    let mut effects = Vec::new();
    for event in connect_with(
        TopicHandle(11),
        TopicHandle(12),
        server_rows(),
        &["q1"],
        None,
        vec![],
    ) {
        effects.extend(app.update(AppEvent::Remote(Event::Sync(id(), event)), Instant::now()));
    }
    effects.extend(app.flush(Instant::now()));
    let effects = remote(&effects);
    let fetched: Vec<_> = (effects.iter())
        .filter_map(|e| match e {
            Effect::Fetch { req, .. } => Some(req.clone()),
            _ => None,
        })
        .collect();
    assert!(
        fetched.contains(&rampant_protocol::FetchReq::ActivitySince {
            after_seq: 4,
            limit: rampant_remote::reconnect::ACTIVITY_PAGE_LIMIT
        }),
        "{fetched:?}"
    );
    assert!(
        fetched.contains(&rampant_protocol::FetchReq::LaunchStatus {
            request_id: request
        }),
        "{fetched:?}"
    );
    // The server says it was refused.
    let Some(Effect::Fetch { why, .. }) = (effects.iter()).find(|e| {
        matches!(
            e,
            Effect::Fetch {
                req: rampant_protocol::FetchReq::LaunchStatus { .. },
                ..
            }
        )
    }) else {
        unreachable!()
    };
    app.hosts
        .fetch_sent(&id(), rampant_protocol::FetchId(5), why.clone());
    let body = FetchBody::LaunchStatus {
        request_id: request,
        status: LaunchStatus::Refused {
            reason: "no such project".into(),
            left: None,
        },
    };
    let event = rampant_client::Event::Fetched {
        req: rampant_protocol::FetchId(5),
        body: Ok(body),
    };
    app.update(AppEvent::Remote(Event::Sync(id(), event)), Instant::now());
    app.flush(Instant::now());
    let text = screen(&app);
    assert!(text.contains("old · Didn't start on build"), "{text}");
    assert!(
        app.hosts
            .get(&id())
            .unwrap()
            .record
            .pending_launches
            .is_empty()
    );
}

#[test]
fn a_forwarded_port_s_address_is_copied() {
    let mut app = with_server();
    let mut out = Out::default();
    let f = rampant_client::tunnel::Forwarded {
        remote: 3000,
        local: 3001,
    };
    ports::forwarded(&mut app, &id(), 3000, ports::Then::CopyUrl, Ok(f), &mut out);
    assert!(
        out.effects
            .contains(&crate::app::Effect::Copy("http://localhost:3001".into())),
        "{:?}",
        out.effects
    );
    let mut out = Out::default();
    let err = Err(rampant_client::tunnel::ForwardError::NothingListens);
    ports::forwarded(&mut app, &id(), 3000, ports::Then::Say, err, &mut out);
    assert!(matches!(out.ui.as_slice(), [Ui::Message(Tone::Bad, _)]));
}

/// A server setup that installs Rampant without SSH.
struct FakeRunner {
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl ServerRunner for FakeRunner {
    fn preflight(&self, target: &SetupTarget) -> Result<Preflight, SetupError> {
        self.calls.lock().unwrap().push("preflight");
        Ok(Preflight {
            destination: target.destination.clone(),
            channel: target.channel.clone(),
            account: "dev".into(),
            platform: Some("linux-x86_64".into()),
            remote_bin: None,
            installation: InstallationStatus::Missing,
            systemd_user: CheckResult::Ok,
            linger: CheckResult::Ok,
            git: CheckResult::Ok,
            versions: Versions {
                libc: "glibc 2.35".into(),
                python: "Python 3.10.12".into(),
                git: "git version 2.36.0".into(),
            },
            refused: None,
        })
    }

    fn copy_binaries(
        &self,
        target: &SetupTarget,
        is_update: bool,
    ) -> Result<InstallReceipt, SetupError> {
        self.calls.lock().unwrap().push("copy_binaries");
        Ok(InstallReceipt {
            target: target.clone(),
            staging_dir: "/tmp/stage".into(),
            is_update,
        })
    }

    fn start_service(&self, _: &InstallReceipt) -> Result<(), SetupError> {
        self.calls.lock().unwrap().push("start_service");
        Ok(())
    }

    fn verify_service(&self, receipt: &InstallReceipt) -> Result<VerifiedServer, SetupError> {
        self.calls.lock().unwrap().push("verify_service");
        Ok(VerifiedServer {
            destination: receipt.target.destination.clone(),
            channel: receipt.target.channel.clone(),
            store_id: "store-new".into(),
            remote_bin: Some("/home/dev/.local/bin/rampant".into()),
            display_name: "build".into(),
            hostname: Some("build".into()),
        })
    }

    fn rollback(&self, _: &InstallReceipt) -> Result<(), String> {
        Ok(())
    }

    fn uninstall(&self, _: &SetupTarget, store_id: &str) -> Result<(), SetupError> {
        self.calls.lock().unwrap().push("uninstall");
        assert_eq!(store_id, "store-1");
        Ok(())
    }
}

/// Flushes `app` until `done`, as the loop does when a thread wakes it.
fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(app) {
        assert!(Instant::now() < deadline, "{}", crate::screen(app, 120, 30));
        std::thread::sleep(Duration::from_millis(5));
        app.update(AppEvent::Tick, Instant::now());
        app.flush(Instant::now());
    }
}

fn setup_phase(app: &App) -> Option<String> {
    let overlay = app.overlay.as_ref()?;
    let ctx = app.ctx(true, Instant::now());
    Some(overlay.title(&ctx))
}

#[test]
fn adding_a_server_installs_rampant_there_and_registers_it() {
    let mut app = connected(rows());
    let calls = Arc::new(Mutex::new(Vec::new()));
    app.hosts.set_runner(Arc::new(FakeRunner {
        calls: calls.clone(),
    }));
    app.flush(Instant::now());
    run(&mut app, "add-server");
    assert_eq!(setup_phase(&app).as_deref(), Some("Add server"));
    type_text(&mut app, "dev@build");
    let text = crate::screen(&app, 120, 30);
    assert!(text.contains("ssh dev@build"), "{text}");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    settle(&mut app, |app| {
        crate::screen(app, 120, 30).contains("Install Rampant on build?")
    });
    press(&mut app, KeyCode::Char('d'), KeyModifiers::NONE);
    assert!(crate::screen(&app, 120, 30).contains("~/.local/lib/rampant/"));
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    settle(&mut app, |app| {
        crate::screen(app, 120, 30).contains("Rampant installed on build")
    });
    let text = crate::screen(&app, 120, 30);
    assert!(text.contains("✓ Copy headless binaries over SSH"), "{text}");
    assert!(text.contains("Enter: done"), "{text}");
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "preflight",
            "copy_binaries",
            "start_service",
            "verify_service"
        ]
    );
    let server = &app.hosts.servers()[0];
    assert_eq!(server.record.destination, "dev@build");
    assert_eq!(server.record.store_id, "store-new");
    // Escape doesn't close it: Done does.
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.overlay.is_some());
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.overlay.is_none());
    let message = app.messages.current().map(|m| m.text.clone());
    assert_eq!(message.as_deref(), Some("Connected to build"));
}

#[test]
fn uninstalling_forgets_the_server_once_rampant_is_gone() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let calls = Arc::new(Mutex::new(Vec::new()));
    app.hosts.set_runner(Arc::new(FakeRunner {
        calls: calls.clone(),
    }));
    app.flush(Instant::now());
    while !matches!(
        app.sidebar.cursor(),
        Some(RowKey::Remote(sidebar::RowId::Host(HostId::Remote(_))))
    ) {
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
    }
    press(&mut app, KeyCode::Char('m'), KeyModifiers::NONE);
    type_text(&mut app, "uninstall");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    settle(&mut app, |app| app.hosts.is_empty());
    assert_eq!(*calls.lock().unwrap(), ["uninstall"]);
    assert!(app.overlay.is_none());
}

#[test]
fn the_setup_machine_s_phases_name_the_host() {
    // What the TUI shows comes from rampant-remote's machine.
    let phase = SetupPhase::Checking {
        target: SetupTarget::new("dev@build", "stable"),
    };
    assert_eq!(phase.heading(), "Add server");
}

#[test]
fn what_a_server_did_while_away_shows_under_its_header() {
    let mut app = connected(rows());
    let mut r = record("build");
    r.last_synced_ms = Some(1);
    r.last_activity_seq = 4;
    app.hosts.loaded(vec![r], None);
    app.hosts
        .subscribed(&id(), Topic::Index {}, TopicHandle(11));
    app.hosts
        .subscribed(&id(), Topic::Workspace {}, TopicHandle(12));
    let mut effects = Vec::new();
    for event in connect_with(
        TopicHandle(11),
        TopicHandle(12),
        server_rows(),
        &["q1"],
        None,
        vec![],
    ) {
        effects.extend(app.update(AppEvent::Remote(Event::Sync(id(), event)), Instant::now()));
    }
    effects.extend(app.flush(Instant::now()));
    let effects = remote(&effects);
    let Some(Effect::Fetch { why, .. }) = (effects.iter()).find(|e| {
        matches!(
            e,
            Effect::Fetch {
                req: rampant_protocol::FetchReq::ActivitySince { .. },
                ..
            }
        )
    }) else {
        panic!("{effects:?}");
    };
    app.hosts
        .fetch_sent(&id(), rampant_protocol::FetchId(9), why.clone());
    let row = |seq: u64, kind| rampant_protocol::RemoteActivity {
        seq,
        kind,
        session: sid(9),
        parent: None,
        worktree: Some("/b-feat".into()),
        project: None,
        summary: None,
        at_ms: 0,
    };
    let body = FetchBody::ActivitySince {
        rows: vec![
            row(5, rampant_protocol::RemoteActivityKind::WorkerCompleted {}),
            row(6, rampant_protocol::RemoteActivityKind::WorkerMerged {}),
        ],
        seq: 6,
        truncated: false,
    };
    let event = rampant_client::Event::Fetched {
        req: rampant_protocol::FetchId(9),
        body: Ok(body),
    };
    app.update(AppEvent::Remote(Event::Sync(id(), event)), Instant::now());
    let effects = remote(&app.flush(Instant::now()));
    assert!(
        matches!(effects.as_slice(), [Effect::Save(r)] if r[0].last_activity_seq == 6),
        "{effects:?}"
    );
    let text = screen(&app);
    assert!(text.contains("While away: 1 worker"), "{text}");
    let message = app.messages.current().map(|m| m.text.clone());
    assert_eq!(
        message.as_deref(),
        Some("While build was away: 1 worker finished · 1 merged")
    );
    // Its menu reads it out, and dismisses it.
    while !matches!(
        app.sidebar.cursor(),
        Some(RowKey::Remote(sidebar::RowId::Away(_)))
    ) {
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
    }
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let text = crate::screen(&app, 120, 30);
    assert!(text.contains("A worker merged: /b-feat"), "{text}");
    type_text(&mut app, "dismiss");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!screen(&app).contains("While away"));
}

/// The app with the server's agent's chat open in the main pane.
fn server_chat() -> App {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let mut out = Out::default();
    super::request(
        &mut app,
        Request::Open(id(), crate::sidebar::Item::Session(sid(7))),
        Instant::now(),
        &mut out,
    );
    app.apply(out);
    app
}

#[test]
fn a_server_s_chat_sends_what_it_asks_to_the_server() {
    let mut app = server_chat();
    app.focus = crate::app::Focus::Main;
    type_text(&mut app, "hello there");
    let effects = app.update(
        AppEvent::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )),
        Instant::now(),
    );
    let to_server = remote(&effects)
        .into_iter()
        .any(|e| matches!(e, Effect::Act { server, .. } if server == id()));
    assert!(to_server, "{effects:?}");
    let here = (effects.iter()).any(|e| matches!(e, crate::app::Effect::Act { .. }));
    assert!(!here, "{effects:?}");
}

#[test]
fn closing_a_server_s_view_lets_go_of_its_topics_there() {
    let mut app = server_chat();
    let mut out = Out::default();
    app.set_main(Box::new(crate::views::Home), &mut out);
    let effects = app.apply(out);
    let live = Topic::Live { session: sid(7) };
    let held = (app.hosts.get(&id()).unwrap().sync).handle(&live);
    assert_eq!(held, None, "{effects:?}");
}

#[test]
fn a_server_s_page_opens_at_the_port_forwarded_here() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let now = Instant::now();
    let url =
        rampant_protocol::BrowserUrl::try_from("http://localhost:5173/app".to_owned()).unwrap();
    let open = rampant_protocol::OpenBrowser {
        session: sid(7),
        split: None,
        url: Some(url),
        call: Some(3),
    };
    let event = rampant_client::Event::OpenBrowser(open);
    let mut effects = app.update(AppEvent::Remote(Event::Sync(id(), event)), now);
    effects.extend(app.flush(now));
    let effects = remote(&effects);
    assert!(
        effects.contains(&Effect::BrowserReply {
            server: id(),
            call: 3,
            result: Ok(Default::default()),
        }),
        "{effects:?}"
    );
    let then = ports::Then::Open("http://localhost:5173/app".into());
    assert!(
        effects.contains(&Effect::Forward {
            server: id(),
            port: 5173,
            then: then.clone(),
        }),
        "{effects:?}"
    );
    let f = rampant_client::tunnel::Forwarded {
        remote: 5173,
        local: 6001,
    };
    let mut out = Out::default();
    ports::forwarded(&mut app, &id(), 5173, then, Ok(f), &mut out);
    assert!(
        out.effects.contains(&crate::app::Effect::OpenUrl(
            "http://localhost:6001/app".into()
        )),
        "{:?}",
        out.effects
    );
}

/// The menu of the sidebar's row `key` of the server's, as text.
fn menu_text(app: &mut App, key: sidebar::RowId) -> String {
    let menu = menu::Menu::for_row(app, &key);
    let mut out = Out::default();
    out.ui(Ui::Overlay(Box::new(menu)));
    app.apply(out);
    let text = screen(app);
    let mut out = Out::default();
    out.ui(Ui::Close);
    app.apply(out);
    text
}

#[test]
fn a_server_s_menu_offers_to_move_work_to_and_from_it() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let header = menu_text(&mut app, sidebar::RowId::Host(HostId::Remote(id())));
    assert!(
        header.contains("Copy a project of this machine's to build…"),
        "{header}"
    );
    let card = RowKey::Card(WorktreeRef {
        project: ProjectId("q1".into()),
        path: "/b".into(),
    });
    let row = menu_text(&mut app, sidebar::RowId::Item(id(), Box::new(card)));
    assert!(row.contains("Bring b back here…"), "{row}");
}

#[test]
fn copying_a_project_asks_the_server_where_projects_go() {
    use rampant_protocol::{FetchId, FetchReq, RepoRoot, RootStatus};
    // A project here is listed for copying once its folder is there.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let mut app = with_server_on(vec![
        project("p1", "alpha"),
        worktree("p1", path, Some("main"), true),
    ]);
    serve(&mut app, server_rows());
    let sheet = {
        let ctx = app.ctx(true, Instant::now());
        transfer::Sheet::copy_to(&ctx, &id()).unwrap()
    };
    let mut out = Out::default();
    out.ui(Ui::Overlay(Box::new(sheet)));
    app.apply(out);
    let text = screen(&app);
    assert!(
        text.contains("Which project of this machine's goes to build?"),
        "{text}"
    );
    assert!(text.contains("alpha"), "{text}");
    let effects = app.update(
        AppEvent::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )),
        Instant::now(),
    );
    let repos = Effect::Fetch {
        server: id(),
        req: FetchReq::Repos {},
        why: hosts::Why::View,
    };
    assert!(remote(&effects).contains(&repos), "{effects:?}");
    // The server's client sends it and the server answers.
    on_server::tell(
        &mut app,
        id(),
        on_server::What::Sent(FetchId(5), FetchReq::Repos {}),
    );
    let body = Ok(FetchBody::Repos {
        repos: Vec::new(),
        roots: vec![RepoRoot {
            path: "/srv/code".into(),
            profile: None,
            of_profile: None,
            status: RootStatus::Scanned { count: 1 },
        }],
        suggestions: Default::default(),
    });
    on_server::tell(&mut app, id(), on_server::What::Fetched(FetchId(5), body));
    let text = screen(&app);
    assert!(text.contains("alpha ("), "{text}");
    assert!(text.contains("Folder there: /srv/code/alpha"), "{text}");
    // Another project, after all: back to the list.
    let key = transfer::BACK_KEY;
    assert!(
        text.contains(&rampant_model::config::keys::display_key(key)),
        "{text}"
    );
    press(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let text = screen(&app);
    assert!(
        text.contains("Which project of this machine's goes to build?"),
        "{text}"
    );
}

#[test]
fn the_server_is_told_what_of_its_is_shown() {
    let mut app = with_server();
    serve(&mut app, server_rows());
    let mut out = Out::default();
    let item = crate::sidebar::Item::Session(sid(7));
    super::request(
        &mut app,
        Request::Open(id(), item),
        Instant::now(),
        &mut out,
    );
    let effects = remote(&app.apply(out));
    let showing = (effects.iter()).find_map(|e| match e {
        Effect::Showing(s, showing) if *s == id() => Some(showing.clone()),
        _ => None,
    });
    let showing = showing.unwrap_or_else(|| panic!("{effects:?}"));
    assert_eq!(showing.sessions, [sid(7)]);
    assert_eq!(showing.worktrees.len(), 1, "{showing:?}");
    let mut out = Out::default();
    app.set_main(Box::new(crate::views::Home), &mut out);
    let effects = remote(&app.apply(out));
    assert!(
        effects.contains(&Effect::Showing(id(), Default::default())),
        "{effects:?}"
    );
}

#[test]
fn a_launch_s_attachments_go_to_the_server_before_it_does() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_server();
    serve(&mut app, server_rows());
    let paths = files::fake::channel(dir.path());
    app.env.paths = Some(paths.clone());
    let server = Arc::new(files::fake::FakeForwards::default());
    app.hosts.set_forwards(&id(), Some(server.clone()));
    let text = crate::chat::composer::intake::text(&paths, "the log").unwrap();
    let launch = launch::Launch {
        choice: LaunchChoice {
            project: ProjectId("q1".into()),
            project_name: "beta".into(),
            place: LaunchPlace::NewWorktree {
                start: None,
                base: None,
                name: None,
            },
        },
        agent: LaunchAgent {
            harness: rampant_model::Harness::Codex,
            profile: None,
            model: None,
            effort: None,
            mode: None,
            approvals: None,
            tier: None,
            confirm_tier: false,
        },
        prompt: "read it".into(),
        attachments: vec![text.clone()],
        label: "read it".into(),
        origin: None,
    };
    let mut out = Out::default();
    let request = launch::start(&mut app, &id(), launch, &mut out)
        .unwrap()
        .unwrap();
    // Nothing goes until the attachment is there.
    assert!(remote(&out.effects).is_empty(), "{:?}", out.effects);
    let phase = |app: &App| app.hosts.launches.get(request).map(|t| t.phase.clone());
    assert_eq!(phase(&app), Some(RemoteLaunchPhase::Attaching));
    let deadline = Instant::now() + Duration::from_secs(10);
    let sent = loop {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
        let effects = remote(&app.flush(Instant::now()));
        let launched = effects.into_iter().find_map(|e| match e {
            Effect::Act {
                action: Action::LaunchRemote { launch },
                ..
            } => Some(launch),
            _ => None,
        });
        if let Some(launch) = launched {
            break launch;
        }
    };
    assert_eq!(sent.attachments, [text]);
    assert_eq!(sent.agent.harness, rampant_model::Harness::Codex);
    assert_eq!(*server.attachments.lock().unwrap(), [b"the log".to_vec()]);
    assert_eq!(phase(&app), Some(RemoteLaunchPhase::Starting));
}

#[test]
fn a_server_s_chat_lists_its_worktree_there_for_mentions() {
    let mut app = server_chat();
    let server = Arc::new(files::fake::FakeForwards::default());
    (server.files.lock().unwrap()).insert("/b/src/main.rs".into(), Vec::new());
    app.hosts.set_forwards(&id(), Some(server.clone()));
    app.focus = crate::app::Focus::Main;
    type_text(&mut app, "@mai");
    settle(&mut app, |app| {
        crate::screen(app, 120, 30).contains("src/main.rs")
    });
    assert_eq!(*server.listed.lock().unwrap(), ["/b"]);
}

#[test]
fn a_script_runs_on_the_server_s_pane_shown() {
    use rampant_protocol::{FetchError, FetchId, FetchReq};
    let mut app = with_server();
    serve_with(
        &mut app,
        server_rows(),
        crate::testing::layout_rows("q1", "/b", 1, Some(7)),
    );
    let mut out = Out::default();
    let item = crate::sidebar::Item::Session(sid(7));
    super::request(
        &mut app,
        Request::Open(id(), item),
        Instant::now(),
        &mut out,
    );
    app.apply(out);
    app.focus = crate::app::Focus::Main;
    let script = rampant_model::config::Script {
        title: "Format".into(),
        command: "cargo fmt".into(),
    };
    app.keymap.scripts = vec![("fmt".into(), script)];
    let mut out = Out::default();
    app.command(rampant_keymap::Cmd::Script(0), Instant::now(), &mut out);
    let effects = remote(&app.apply(out));
    let req = (effects.iter())
        .find_map(|e| match e {
            Effect::Fetch { server, req, .. } if *server == id() => Some(req.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{effects:?}"));
    let FetchReq::RunScript { call } = &req else {
        panic!("{req:?}");
    };
    assert_eq!(call.name, "fmt");
    assert_eq!(call.worktree.path, "/b");
    // Only its failure says anything.
    on_server::tell(&mut app, id(), on_server::What::Sent(FetchId(3), req));
    let failed = Err(FetchError::Internal {
        message: "no such pane".into(),
    });
    on_server::tell(&mut app, id(), on_server::What::Fetched(FetchId(3), failed));
    let text = screen(&app);
    assert!(text.contains("Script fmt"), "{text}");
}

#[test]
fn the_palette_offers_open_file_in_a_server_s_worktree() {
    use crate::palette::available::blocked;
    use rampant_keymap::Cmd;
    // This machine lists no worktree to open a file from.
    let mut app = with_server_on(vec![]);
    serve(&mut app, server_rows());
    assert!(blocked(&app, Cmd::OpenFile).is_some());
    let mut out = Out::default();
    let item = crate::sidebar::Item::Session(sid(7));
    super::request(
        &mut app,
        Request::Open(id(), item),
        Instant::now(),
        &mut out,
    );
    app.apply(out);
    assert_eq!(blocked(&app, Cmd::OpenFile), None);
}

#[test]
fn history_merges_the_server_s_sessions_and_continues_them_there() {
    use crate::history::HistoryView;
    use crate::history::tests::hit;
    use crate::views::View;
    use rampant_protocol::{FetchId, FetchReq, HistoryOrder};
    let mut app = with_server();
    serve(&mut app, server_rows());
    let now = Instant::now();
    let mut view = HistoryView::new(None);
    let mut out = Out::default();
    view.opened(&app.ctx(true, now), &mut out);
    // Both machines are asked the same.
    let here = (out.effects.iter())
        .find_map(|e| match e {
            crate::app::Effect::Fetch(req @ FetchReq::BrowseHistory { .. }) => Some(req.clone()),
            _ => None,
        })
        .expect("this machine asked");
    let there = (remote(&out.effects).into_iter())
        .find_map(|e| match e {
            Effect::Fetch {
                server,
                req: req @ FetchReq::BrowseHistory { .. },
                ..
            } if server == id() => Some(req),
            _ => None,
        })
        .expect("the server asked");
    assert!(matches!(
        &there,
        FetchReq::BrowseHistory {
            order: HistoryOrder::Newest,
            ..
        }
    ));
    let ctx = app.ctx(true, now);
    let browsed = |hits| {
        Ok(FetchBody::BrowseHistory {
            hits,
            next: None,
            indexing: false,
        })
    };
    let mut out = Out::default();
    view.fetch_sent(FetchId(1), &here);
    view.fetched(
        &ctx,
        FetchId(1),
        &browsed(vec![hit(1, 1_000), hit(3, 3_000)]),
        &mut out,
    );
    // The server's fetch has an ID of its own client's: the same number.
    let mut far = hit(2, 2_000);
    far.cwd = Some("/b".into());
    far.session = Some(sid(7));
    let news = |what| News { server: id(), what };
    view.server_news(
        &ctx,
        &news(on_server::What::Sent(FetchId(1), there)),
        &mut out,
    );
    view.server_news(
        &ctx,
        &news(on_server::What::Fetched(FetchId(1), browsed(vec![far]))),
        &mut out,
    );
    let ids: Vec<&str> = view.hits.iter().map(|h| h.native_id.as_str()).collect();
    assert_eq!(ids, ["s1", "s2", "s3"]);
    let server_row = (view.list.entries().iter())
        .find(|e| view.hits[e.value].native_id == "s2")
        .unwrap();
    assert!(
        server_row.detail.contains("on build"),
        "{}",
        server_row.detail
    );
    // Continuing the server's open session shows it there.
    let value = server_row.value;
    view.list.select_where(|at| *at == value);
    let mut out = Out::default();
    let enter = crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let pressed = crate::keys::pressed(&enter).unwrap();
    view.key(
        &ctx,
        &crate::views::Key {
            event: &enter,
            pressed: &pressed,
        },
        &mut out,
    );
    let opens = (out.ui.iter()).any(|ui| {
        matches!(ui, Ui::Remote(Request::Open(s, crate::sidebar::Item::Session(x))) if *s == id() && *x == sid(7))
    });
    assert!(opens, "{:?}", out.ui.len());
}
