//! An agent looks at and acts on its worktree's device, through rampantd and
//! a real shim that follows a script.

use std::fs;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use rampant_client::{TopicHandle, View};
use rampant_device_protocol::{
    Actor, Event, Features, Hello, InputEvent, Point, Request, Role, TouchPhase, read_msg, run,
    write_gated,
};
use rampant_model::SessionId;
use rampant_protocol::{
    Action, DeviceCall, DeviceCommand, DeviceExpect, DeviceInput, DeviceLink, DeviceOutcome,
    DevicePhase, DeviceReport, DeviceRow, DeviceSide, DeviceText, DeviceUse, DeviceVerb, Topic,
    ctl,
};
use serde_json::{Value, json};

use crate::devices::pretend;
use crate::moves::{session, story};
use crate::support::app::App;
use crate::support::wait_until;
use crate::worktrees::{Fixture, done};

fn node(id: u32, kind: &str, name: &str, label: &str, y: i32, traits: u32) -> Value {
    json!({
        "id": id, "class": "V", "kind": kind, "identifier": name, "label": label,
        "frame": {"x": 0.0, "y": f64::from(y), "width": 400.0, "height": 40.0}, "traits": traits,
    })
}

fn rule(when: Value, then: &[Value]) -> Value {
    json!({"when": when, "then": then})
}

/// A login, then a list of which the last row is further down.
fn app_script() -> Value {
    let show = |s: &str| json!({"what": {"Show": s}});
    let error = json!({"what": {"Log": {
        "level": "Error", "process": "App", "message": "token hunter2horse is\u{1b}[31m stale",
    }}});
    let list = |rows: &[&str], base: u32| {
        let mut nodes = vec![
            node(20, "Text", "title", "Inbox", 60, 0),
            node(21, "Table", "list", "", 100, 1 << 7),
        ];
        nodes[1]["frame"]["height"] = json!(600.0);
        for (i, row) in rows.iter().enumerate() {
            let i = i as u32;
            nodes.push(node(base + i, "Cell", row, row, 100 + 40 * i as i32, 0));
        }
        nodes
    };
    json!({
        "model": "iPhone 18", "system": "iOS 27.3", "start": "login",
        "screen": {"width": 400.0, "height": 800.0, "scale": 3.0},
        "screens": {
            "login": [
                node(1, "Text", "welcome", "Welcome to your Inbox", 60, 0),
                node(2, "TextField", "token", "Token", 100, 1 << 1),
                node(3, "Button", "signin", "Sign in", 160, 1),
                node(4, "Button", "help", "Help", 220, 1),
            ],
            "list": list(&["Ada", "Ben"], 30),
            "more": list(&["Cem", "Zoë"], 40),
        },
        "rules": [
            rule(json!({"Tap": "signin"}), &[error, show("list")]),
            rule(json!({"Drag": {"on": "list", "to": "Top"}}), &[show("more")]),
        ],
    })
}

struct World {
    pub fx: Fixture,
    pub app: App,
    devices: TopicHandle,
    pub agent: SessionId,
}

impl World {
    fn new() -> Self {
        Self::with(&["### respond"; 4])
    }

    fn with(scripts: &[&str]) -> Self {
        Self::showing(&app_script(), scripts)
    }

    fn showing(shown: &Value, scripts: &[&str]) -> Self {
        let mut fx = Fixture::with_scripts(30_000, scripts);
        (fx.live.os_vars).push(("RAMPANT_DEVICE_AWAY_MS", "300".into()));
        pretend(&mut fx.live, Some("enabled: true"), &shown.to_string());
        let mut app = App::new(&fx.live);
        let devices = app.subscribe(Topic::Devices {});
        let agent = session(&fx, &mut app);
        let mut world = Self {
            fx,
            app,
            devices,
            agent,
        };
        world.open();
        world
    }

    fn command(&mut self, from: Option<SessionId>, command: DeviceCommand) {
        let worktree = self.row().map(|r| r.worktree);
        done(&self.app.act(Action::Device(DeviceCall {
            worktree: worktree.filter(|_| from.is_none()),
            from,
            command,
        })));
    }

    fn open(&mut self) {
        self.command(Some(self.agent), DeviceCommand::Open { base: None });
        self.wait("the device", |r| {
            let link = r.run.as_ref().map(|r| &r.link);
            r.phase == DevicePhase::Ready {} && link == Some(&DeviceLink::Connected {})
        });
    }

    fn row(&self) -> Option<DeviceRow> {
        match &self.app.store.get(self.devices)?.view {
            View::Devices(devices) => devices.devices.first().cloned(),
            _ => None,
        }
    }

    fn wait(&mut self, what: &str, ready: impl Fn(&DeviceRow) -> bool) -> DeviceRow {
        let devices = self.devices;
        self.app.wait(what, |app| {
            matches!(&app.store.get(devices).unwrap().view,
                View::Devices(d) if d.devices.first().is_some_and(&ready))
        });
        self.row().unwrap()
    }

    fn ask(&self, verb: DeviceVerb) -> DeviceReport {
        let request = ctl::Request::Device(Box::new(DeviceUse {
            worktree: None,
            from: Some(self.agent),
            verb,
        }));
        match self.fx.live.ctl(request) {
            ctl::Response::Device(report) => *report,
            other => panic!("{other:?}"),
        }
    }

    fn look(&self) -> DeviceReport {
        self.ask(DeviceVerb::Look {
            of: None,
            all: false,
            source: false,
        })
    }

    fn act(&self, input: DeviceInput, expect: Option<&str>) -> DeviceReport {
        self.ask(DeviceVerb::Act {
            input,
            expect: expect.map(|t| DeviceExpect::Appears(t.into())),
            limit_ms: Some(2000),
        })
    }

    fn tap(&self, on: &str, expect: Option<&str>) -> DeviceReport {
        let on = on.to_owned();
        self.act(DeviceInput::Tap { on, hold_ms: None }, expect)
    }

    fn run_dir(&self) -> PathBuf {
        let row = self.row().unwrap();
        run::run_dir(&self.fx.live.env.paths, &row.id, &row.run.unwrap().id).unwrap()
    }

    /// The app's connection, by which the user touches the device.
    fn user(&self) -> (UnixStream, BufReader<UnixStream>) {
        let row = self.row().unwrap();
        let run = row.run.unwrap().id;
        let paths = &self.fx.live.env.paths;
        let socket = run::socket_path(paths, &row.id, &run).unwrap();
        let mut stream = UnixStream::connect(socket).unwrap();
        let hello = Request::Hello(Hello {
            protocol: rampant_device_protocol::PROTOCOL,
            channel: paths.channel.to_string(),
            role: Role::Viewer,
            epoch: 0,
            device_id: row.id,
            run_id: run,
            features: Features::EMPTY,
        });
        write_gated(&mut stream, Features::EMPTY, &hello).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let welcome = read_msg::<Event>(&mut reader).unwrap();
        assert!(matches!(welcome, Some(Event::Welcome(_))), "{welcome:?}");
        let show = Request::Show { visible: true };
        write_gated(&mut stream, Features::EMPTY, &show).unwrap();
        (stream, reader)
    }
}

/// The user touches the device, away from any element.
fn touch(user: &mut UnixStream) {
    for phase in [TouchPhase::Down, TouchPhase::Up] {
        let event = InputEvent::Touch {
            finger: 0,
            phase,
            at: Point::new(1.0, 1.0),
            edge: None,
        };
        let actor = Actor::User;
        write_gated(user, Features::EMPTY, &Request::Input { actor, event }).unwrap();
    }
}

/// Whether the user has control.
fn in_control(r: &DeviceRow) -> bool {
    let control = r.run.as_ref().and_then(|r| r.control.clone());
    control == Some(rampant_protocol::DeviceControl::User {})
}

fn ids(report: &DeviceReport) -> Vec<&str> {
    let screen = report.screen.as_ref().expect("a screen");
    screen.elements.iter().map(|e| e.id.as_str()).collect()
}

fn files(dir: &Path) -> Vec<u8> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            all.extend(files(&entry.path()));
        } else if entry.file_type().unwrap().is_file() {
            all.extend(fs::read(entry.path()).unwrap());
        }
    }
    all
}

#[test]
fn an_agent_logs_in_and_finds_a_row_without_its_secret_being_told() {
    let w = World::new();
    // A reference it was never shown touches nothing.
    let unseen = w.tap("e3", None);
    assert_eq!(unseen.outcome, DeviceOutcome::NotDone, "{unseen:?}");
    assert_eq!(ids(&unseen), ["e1", "e2", "e3", "e4"]);

    let secret = "hunter2horse";
    let typed = w.act(
        DeviceInput::Type {
            into: "token".into(),
            text: DeviceText(secret.into()),
            append: false,
            secret: true,
        },
        None,
    );
    assert_eq!(typed.outcome, DeviceOutcome::Done, "{typed:?}");
    let changed = &typed.changes.as_ref().unwrap().changed;
    assert_eq!(changed[0].id, "e2");

    // "Inbox" is on the screen before; the title that comes is news.
    let tapped = w.tap("sign in", Some("inbox"));
    assert_eq!(tapped.outcome, DeviceOutcome::Done, "{tapped:?}");
    assert_eq!(tapped.expected.as_ref().unwrap().held, Some(true));
    assert_eq!(ids(&tapped), ["e20", "e21", "e30", "e31"]);
    assert_eq!(tapped.errors.len(), 1);
    assert!(tapped.errors[0].contains("stale"), "{:?}", tapped.errors);
    assert!(!tapped.errors[0].contains('\u{1b}'));

    let logs = w.ask(DeviceVerb::Logs {
        since: None,
        find: Some("TOKEN".into()),
        lines: 10,
    });
    assert_eq!(logs.logs.as_ref().unwrap().lines.len(), 1, "{logs:?}");

    let scrolled = w.act(
        DeviceInput::Scroll {
            to: DeviceSide::Down,
            on: None,
            until: Some("zoë".into()),
        },
        None,
    );
    assert_eq!(scrolled.outcome, DeviceOutcome::Done, "{scrolled:?}");

    // What scrolled away isn't tapped where it was.
    let gone = w.tap("e30", None);
    assert_eq!(gone.outcome, DeviceOutcome::NotDone, "{gone:?}");
    // Nothing answers this one, and nothing new says so either.
    let nothing = w.tap("Zoë", Some("zoë"));
    assert_eq!(nothing.outcome, DeviceOutcome::Unmet, "{nothing:?}");
    let nothing = w.tap("Zoë", None);
    assert_eq!(nothing.outcome, DeviceOutcome::Unsure, "{nothing:?}");

    for told in [&typed, &tapped, &logs, &scrolled] {
        assert!(!format!("{told:?}").contains(secret), "{told:?}");
    }
    let kept = files(&w.run_dir());
    let has = |text: &str| kept.windows(text.len()).any(|k| k == text.as_bytes());
    assert!(has("Sign in"));
    assert!(!has(secret));
    assert!(has(&w.agent.to_string()), "who acted is recorded");
}

#[test]
fn while_the_user_has_control_an_agent_asks_and_is_told_their_answer() {
    let mut w = World::new();
    w.look();
    let (mut user, reader) = w.user();
    touch(&mut user);
    w.wait("the user to have control", in_control);
    let refused = w.tap("e3", None);
    assert_eq!(refused.outcome, DeviceOutcome::NotInControl, "{refused:?}");
    assert!(refused.next.contains("rampant device ask"));
    assert_eq!(w.look().outcome, DeviceOutcome::Done, "it may still look");

    let ask = || DeviceVerb::Ask {
        why: "one\nmore tap".into(),
    };
    assert_eq!(w.ask(ask()).outcome, DeviceOutcome::Done);
    let asked = w.wait("the request", |r| {
        r.run.as_ref().is_some_and(|r| r.ask.is_some())
    });
    let shown = asked.run.unwrap().ask.unwrap();
    assert_eq!(
        (shown.session, shown.why.as_str()),
        (w.agent, "one more tap")
    );

    let told = |w: &World, text: &str| {
        let session = w.agent;
        wait_until("the answer", || {
            story(&w.fx, session).iter().any(|s| s.contains(text))
        });
    };
    w.command(None, DeviceCommand::DeclineAsk {});
    told(&w, "keeps control");
    let asking = |r: &DeviceRow| r.run.as_ref().is_some_and(|r| r.ask.is_some());
    w.wait("the request to go", |r| !asking(r));

    // The next one outlives rampantd, and the user hands control over.
    assert_eq!(w.ask(ask()).outcome, DeviceOutcome::Done);
    w.fx.live.kill9();
    w.fx.live.start();
    w.app = App::new(&w.fx.live);
    w.devices = w.app.subscribe(Topic::Devices {});
    w.wait("the request again", |r| asking(r) && in_control(r));
    w.wait("it to be ready", |r| r.phase == DevicePhase::Ready {});
    let actor = Actor::User;
    write_gated(&mut user, Features::EMPTY, &Request::Release { actor }).unwrap();
    told(&w, "handed you control");
    w.wait("the request to go", |r| !asking(r));
    // This rampantd has shown the agent nothing yet.
    assert!(w.look().message.is_empty());

    // They come back, and quit the app without a word.
    touch(&mut user);
    w.wait("the user to have control", in_control);
    assert_eq!(w.ask(ask()).outcome, DeviceOutcome::Done);
    w.wait("the request", asking);
    drop((user, reader));
    told(&w, "no longer at the device");
    let blind = w.tap("e3", None);
    assert_eq!(blind.outcome, DeviceOutcome::NotDone, "{blind:?}");
    assert!(blind.message.contains("user used the device"));
    assert!(w.look().message.is_empty(), "it is told once");
    assert_eq!(w.tap("e3", None).outcome, DeviceOutcome::Done);
}
