//! The dev control socket, `rampant-tui --control <socket>`: agents and
//! tests drive the TUI through a Unix socket, reading its frame as text
//! and pressing keys, on a real terminal or headless (`--headless`, drawn
//! into ratatui's `TestBackend`, no tty needed).
//!
//! The protocol is a JSON object a line each way. A request names its
//! `op` ([`Request`]); every reply has `ok`, and `error` when it is
//! false. A connection may send any number of requests, one at a time:
//!
//! - `{"op":"screen","styles":false}` → `width`, `height`, `lines` (a
//!   string per row, trailing blanks trimmed), `cursor` (`[x, y]` or
//!   null), and with `styles` a list per row of runs of one style:
//!   `{"x", "text", "fg", "bg", "mods"}`.
//! - `{"op":"keys","keys":"C-f ?"}` presses each whitespace-separated key
//!   (see [`keys::parse_key`]); `{"op":"type","text":"…"}` types text, a
//!   key per character; `{"op":"paste","text":"…"}` pastes it.
//! - `{"op":"resize","width":100,"height":30}` (headless only).
//! - `{"op":"wait","appears":"…","disappears":"…","idle_ms":300,"timeout_ms":10000}`
//!   replies once every condition given holds (with none, once the
//!   screen has been the same for 300 ms), with `waited_ms` and `lines`;
//!   on timeout `ok` is false, and `lines` shows the screen as it was.
//! - `{"op":"state"}` → `connection` (`connected`, `text`), `focus`,
//!   `sidebar_shown`, `selected` and `opened` (sidebar items as `kind`
//!   and `id`; `opened` is the selected pane of the tab shown, or what
//!   is open outside a tab), `selected_row`, `view` (that pane's title), `overlay`
//!   (its title, or null), `prefix` (`armed`, `card`), `message`, `size`.
//!
//! The runtime's loop calls [`Control::serve`] after each turn
//! ([`crate::runtime::drive`]); the socket's threads only read lines and
//! write replies, so every request is handled on the loop, between events.

pub mod keys;
pub mod request;
mod server;

use std::io::Stdout;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use anyhow::Result;
use rampant_core::channel::ChannelPaths;
use ratatui::Terminal;
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use serde_json::{Value, json};

use crate::app::{App, Exit, Focus, Setup};
use crate::event::Event;
use crate::runtime::{self, Driver};
use crate::sidebar::Item;
use crate::views::Ctx;

pub use request::{Request, Until};
pub use server::Server;

/// The longest the loop sleeps while it serves the socket, so a request
/// waits at most this long to be handled.
const POLL: Duration = Duration::from_millis(20);

/// How `--control` runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub socket: PathBuf,
    /// Headless, on a screen this many columns and rows; else on this
    /// terminal.
    pub headless: Option<(u16, u16)>,
}

/// The size `--headless` draws at unless `--size` says.
pub const HEADLESS: (u16, u16) = (120, 40);

impl Options {
    /// The command line's options: `None` without `--control`.
    pub fn parse(args: &[String]) -> Result<Option<Self>, String> {
        let mut socket = None;
        let mut headless = false;
        let mut size = None;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--control" => socket = Some(PathBuf::from(value()?)),
                "--headless" => headless = true,
                "--size" => size = Some(parse_size(value()?)?),
                _ => return Err(format!("unexpected argument {arg:?}")),
            }
        }
        match (socket, headless, size) {
            (None, false, None) => Ok(None),
            (None, ..) => Err("--headless and --size need --control".into()),
            (Some(_), false, Some(_)) => Err("--size needs --headless".into()),
            (Some(socket), headless, size) => Ok(Some(Self {
                socket,
                headless: headless.then(|| size.unwrap_or(HEADLESS)),
            })),
        }
    }
}

/// `WxH`, as `120x40`.
fn parse_size(text: &str) -> Result<(u16, u16), String> {
    let bad = || format!("--size {text:?}: expected WIDTHxHEIGHT, as 120x40");
    let (w, h) = text.split_once('x').ok_or_else(bad)?;
    let (w, h) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
    if w < 2 || h < 2 {
        return Err(bad());
    }
    Ok((w, h))
}

/// Runs the TUI serving the control socket until it quits.
pub fn run(paths: ChannelPaths, options: Options) -> Result<Exit> {
    let mut control = Control::new(Server::bind(&options.socket)?);
    match options.headless {
        Some((width, height)) => {
            paths.ensure_runtime_dir()?;
            let mut driver = Driver::connect(paths, true, Setup::default());
            let mut terminal = Terminal::new(TestBackend::new(width, height))?;
            runtime::drive(
                &mut driver,
                &mut terminal,
                POLL,
                |driver, terminal, drew| {
                    control.serve(driver, &mut Headless(terminal), drew);
                    Ok(())
                },
            )
        }
        None => runtime::run_tty(paths, POLL, |driver, terminal, drew| {
            control.serve(driver, &mut Tty(terminal), drew);
            Ok(())
        }),
    }
}

/// The screen the TUI draws on, as the socket sees it.
pub trait Screen {
    fn size(&self) -> (u16, u16);
    fn resize(&mut self, width: u16, height: u16) -> Result<(), String>;
}

struct Headless<'a>(&'a mut Terminal<TestBackend>);

impl Screen for Headless<'_> {
    fn size(&self) -> (u16, u16) {
        let area = self.0.backend().buffer().area;
        (area.width, area.height)
    }

    fn resize(&mut self, width: u16, height: u16) -> Result<(), String> {
        self.0.backend_mut().resize(width, height);
        Ok(())
    }
}

struct Tty<'a>(&'a mut Terminal<CrosstermBackend<Stdout>>);

impl Screen for Tty<'_> {
    fn size(&self) -> (u16, u16) {
        self.0.size().map_or((80, 24), |s| (s.width, s.height))
    }

    fn resize(&mut self, _: u16, _: u16) -> Result<(), String> {
        Err("a real terminal's size is the terminal's: resize it there".into())
    }
}

/// A `wait` not yet met.
struct Waiting {
    until: Until,
    started: Instant,
    reply: Sender<Value>,
}

/// The socket's side of the loop: its requests, the `wait`s pending, and
/// when the screen last changed.
pub struct Control {
    server: Server,
    waiting: Vec<Waiting>,
    /// The screen's text when last drawn, and since when it has been so.
    last: Option<(String, Instant)>,
}

impl Control {
    pub fn new(server: Server) -> Self {
        Self {
            server,
            waiting: Vec::new(),
            last: None,
        }
    }

    /// Handles the requests that came and answers the `wait`s now met;
    /// `drew` says the app drew since the last call.
    pub fn serve(&mut self, driver: &mut Driver, screen: &mut dyn Screen, drew: bool) {
        let now = Instant::now();
        let mut stale = drew || self.last.is_none();
        while let Some((request, reply)) = self.server.next() {
            if stale {
                self.look(&driver.app, screen.size(), now);
                stale = false;
            }
            match handle(driver, screen, &request) {
                Handled::Reply(value) => {
                    let _ = reply.send(value);
                }
                Handled::Changed(value) => {
                    let _ = reply.send(value);
                    stale = true;
                }
                Handled::Screen(styles) => {
                    let _ = reply.send(screen_json(&driver.app, screen.size(), styles));
                }
                Handled::Wait(until) => self.waiting.push(Waiting {
                    until,
                    started: now,
                    reply,
                }),
            }
        }
        if stale || !self.waiting.is_empty() {
            self.look(&driver.app, screen.size(), now);
        }
        self.answer_waits(now);
    }

    /// Draws the screen to see whether it changed.
    fn look(&mut self, app: &App, size: (u16, u16), now: Instant) {
        let text = Frame::draw(app, size).text();
        if self.last.as_ref().is_none_or(|(last, _)| *last != text) {
            self.last = Some((text, now));
        }
    }

    fn answer_waits(&mut self, now: Instant) {
        let Some((text, since)) = &self.last else {
            return;
        };
        let still = now.saturating_duration_since(*since);
        self.waiting.retain(|w| {
            let waited = now.saturating_duration_since(w.started);
            let lines: Vec<&str> = text.lines().collect();
            let reply = if w.until.met(text, still) {
                json!({"ok": true, "waited_ms": waited.as_millis() as u64, "lines": lines})
            } else if waited >= w.until.timeout {
                json!({
                    "ok": false,
                    "error": format!("timed out after {} ms waiting for {}", waited.as_millis(), describe(&w.until)),
                    "lines": lines,
                })
            } else {
                return true;
            };
            let _ = w.reply.send(reply);
            false
        });
    }
}

/// What a wait waited for, in words.
fn describe(until: &Until) -> String {
    let mut parts = Vec::new();
    if let Some(t) = &until.appears {
        parts.push(format!("{t:?} to appear"));
    }
    if let Some(t) = &until.disappears {
        parts.push(format!("{t:?} to disappear"));
    }
    if let Some(idle) = until.idle {
        parts.push(format!(
            "the screen to stay the same for {} ms",
            idle.as_millis()
        ));
    }
    parts.join(" and ")
}

/// What handling a request came to.
enum Handled {
    Reply(Value),
    /// A reply, and the app may have changed.
    Changed(Value),
    /// The screen, with styles or not.
    Screen(bool),
    Wait(Until),
}

fn ok() -> Value {
    json!({"ok": true})
}

pub fn error(text: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": text.to_string()})
}

fn handle(driver: &mut Driver, screen: &mut dyn Screen, request: &Request) -> Handled {
    let alive = |driver: &Driver| driver.app.exit().is_none();
    match request {
        Request::Screen { styles } => Handled::Screen(*styles),
        Request::State {} => Handled::Reply(state_json(&driver.app, screen.size())),
        Request::Keys { keys } => match keys::parse_keys(keys) {
            Ok(events) => {
                for key in events {
                    if alive(driver) {
                        driver.update(Event::Key(key));
                    }
                }
                Handled::Changed(ok())
            }
            Err(e) => Handled::Reply(error(e)),
        },
        Request::Type { text } => {
            for key in keys::typed(text) {
                if alive(driver) {
                    driver.update(Event::Key(key));
                }
            }
            Handled::Changed(ok())
        }
        Request::Paste { text } => {
            driver.update(Event::Paste(text.clone()));
            Handled::Changed(ok())
        }
        Request::Resize { width, height } => match screen.resize(*width, *height) {
            Ok(()) => {
                driver.update(Event::Resize(*width, *height));
                Handled::Changed(ok())
            }
            Err(e) => Handled::Reply(error(e)),
        },
        Request::Wait { .. } => Handled::Wait(request.until().expect("a wait")),
    }
}

/// A frame of the app, drawn off screen.
struct Frame {
    buf: Buffer,
    cursor: Option<(u16, u16)>,
}

impl Frame {
    fn draw(app: &App, (width, height): (u16, u16)) -> Self {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let cursor = crate::ui::draw(app, area, &mut buf);
        Self { buf, cursor }
    }

    fn lines(&self) -> Vec<String> {
        let area = self.buf.area;
        (0..area.height)
            .map(|y| {
                let mut line = String::new();
                for x in 0..area.width {
                    line.push_str(self.buf[(x, y)].symbol());
                }
                line.trim_end().to_owned()
            })
            .collect()
    }

    fn text(&self) -> String {
        self.lines().join("\n")
    }

    /// Each row's runs of one style.
    fn styles(&self) -> Vec<Vec<Value>> {
        let area = self.buf.area;
        (0..area.height)
            .map(|y| {
                let mut runs: Vec<(u16, String, Style)> = Vec::new();
                for x in 0..area.width {
                    let cell = &self.buf[(x, y)];
                    let style = Style::new()
                        .fg(cell.fg)
                        .bg(cell.bg)
                        .add_modifier(cell.modifier);
                    match runs.last_mut() {
                        Some((_, text, s)) if *s == style => text.push_str(cell.symbol()),
                        _ => runs.push((x, cell.symbol().to_owned(), style)),
                    }
                }
                runs.into_iter()
                    .map(|(x, text, s)| run_json(x, &text, s))
                    .collect()
            })
            .collect()
    }
}

fn run_json(x: u16, text: &str, style: Style) -> Value {
    let mut run = json!({
        "x": x,
        "text": text,
        "fg": style.fg.and_then(color),
        "bg": style.bg.and_then(color),
    });
    let mods: Vec<String> = (style.add_modifier.iter_names())
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    if !mods.is_empty() {
        run["mods"] = json!(mods);
    }
    run
}

/// A colour as `#rrggbb`, a palette index, or a basic colour's name;
/// `None` for the terminal's own.
fn color(color: Color) -> Option<String> {
    Some(match color {
        Color::Reset => return None,
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Indexed(i) => i.to_string(),
        other => format!("{other:?}").to_ascii_lowercase(),
    })
}

fn screen_json(app: &App, size: (u16, u16), styles: bool) -> Value {
    let frame = Frame::draw(app, size);
    let mut reply = json!({
        "ok": true,
        "width": size.0,
        "height": size.1,
        "lines": frame.lines(),
        "cursor": frame.cursor.map(|(x, y)| [x, y]),
    });
    if styles {
        reply["styles"] = json!(frame.styles());
    }
    reply
}

fn item_json(item: &Item) -> Value {
    match item {
        Item::Project(id) => json!({"kind": "project", "id": id}),
        Item::Worktree(at) => json!({"kind": "worktree", "id": at}),
        Item::Session(id) => json!({"kind": "session", "id": id}),
        Item::Shell(id) => json!({"kind": "shell", "id": id}),
        Item::Other => json!({"kind": "other"}),
    }
}

fn state_json(app: &App, size: (u16, u16)) -> Value {
    let ctx = Ctx {
        sync: &app.sync,
        sidebar: &app.sidebar.model,
        styles: &app.styles,
        keymap: &app.keymap,
        env: &app.env,
        hosts: &app.hosts,
        focused: app.overlay.is_none() && app.focus == Focus::Main,
        now: Instant::now(),
    };
    let connection = crate::status::connection(app.sync.state());
    // The pane of the tab shown, once rampantd placed what was opened.
    let shown = app.focused_pane();
    json!({
        "ok": true,
        "connection": {
            "connected": app.sync.state().connected(),
            "text": connection.text,
        },
        "focus": match app.focus {
            Focus::Sidebar => "sidebar",
            Focus::Main => "main",
        },
        "sidebar_shown": app.sidebar_shown,
        "selected": app.sidebar.selected().as_ref().map(item_json),
        "selected_row": app.sidebar.cursor_index(),
        "opened": shown.map(Item::from).or_else(|| app.opened.clone()).as_ref().map(item_json),
        "view": match shown.and_then(|s| app.panes.get(s)) {
            Some(pane) => pane.title(&ctx),
            None => app.main.title(&ctx),
        },
        "overlay": app.overlay.as_ref().map(|o| o.title(&Ctx { focused: true, ..ctx })),
        "prefix": {
            "armed": app.prefix.is_armed(),
            "card": app.prefix.card_open(),
        },
        "message": app.messages.current().map(|m| m.text.clone()),
        "exit": app.exit().map(|e| format!("{e:?}")),
        "size": [size.0, size.1],
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    use super::*;

    struct Fake((u16, u16));

    impl Screen for Fake {
        fn size(&self) -> (u16, u16) {
            self.0
        }

        fn resize(&mut self, width: u16, height: u16) -> Result<(), String> {
            self.0 = (width, height);
            Ok(())
        }
    }

    /// Never reaches a rampantd: the app is given its state instead.
    struct Nowhere;

    impl rampant_client::Connector for Nowhere {
        fn connect(&mut self) -> std::io::Result<rampant_core::ipc::IpcStream> {
            Err(std::io::ErrorKind::ConnectionRefused.into())
        }
    }

    /// Sends `requests` down the socket at `path`, one at a time, while
    /// `control` serves them, and returns the replies.
    fn exchange(control: &mut Control, driver: &mut Driver, requests: &[&str]) -> Vec<Value> {
        let path = control.server.path().to_owned();
        let requests: Vec<String> = requests.iter().map(|r| (*r).to_owned()).collect();
        let client = std::thread::spawn(move || {
            let mut stream = UnixStream::connect(path).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            requests
                .iter()
                .map(|request| {
                    writeln!(stream, "{request}").unwrap();
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    serde_json::from_str::<Value>(&line).unwrap()
                })
                .collect::<Vec<_>>()
        });
        let mut screen = Fake((100, 24));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !client.is_finished() {
            assert!(Instant::now() < deadline, "the client didn't finish");
            let drew = driver.app.take_dirty();
            control.serve(driver, &mut screen, drew);
            std::thread::sleep(Duration::from_millis(5));
        }
        client.join().unwrap()
    }

    fn served() -> (tempfile::TempDir, Control, Driver) {
        let dir = tempfile::tempdir().unwrap();
        let control = Control::new(Server::bind(&dir.path().join("c.sock")).unwrap());
        let mut driver = Driver::start("test-control".into(), Nowhere, Setup::default());
        driver.app = crate::app::tests::connected(crate::app::tests::rows());
        (dir, control, driver)
    }

    fn text(reply: &Value) -> String {
        let lines = reply["lines"].as_array().unwrap();
        let lines: Vec<&str> = lines.iter().map(|l| l.as_str().unwrap()).collect();
        lines.join("\n")
    }

    #[test]
    fn it_tells_the_state_and_shows_the_screen() {
        let (_dir, mut control, mut driver) = served();
        let replies = exchange(
            &mut control,
            &mut driver,
            &[r#"{"op":"state"}"#, r#"{"op":"screen","styles":true}"#],
        );
        let state = &replies[0];
        assert_eq!(state["ok"], true, "{state}");
        assert_eq!(state["connection"]["connected"], true, "{state}");
        assert_eq!(state["connection"]["text"], "Connected", "{state}");
        assert_eq!(state["focus"], "sidebar", "{state}");
        assert_eq!(state["overlay"], Value::Null, "{state}");
        assert_eq!(state["size"], json!([100, 24]), "{state}");
        let screen = &replies[1];
        assert_eq!(screen["width"], 100, "{screen}");
        assert_eq!(screen["lines"].as_array().unwrap().len(), 24);
        assert!(text(screen).contains("▾ alpha"), "{screen}");
        let styles = screen["styles"].as_array().unwrap();
        assert_eq!(styles.len(), 24);
        let first = &styles[0][0];
        assert_eq!(first["x"], 0, "{first}");
        // The terminal's own colours, which have no name.
        assert_eq!(first["fg"], Value::Null, "{first}");
    }

    #[test]
    fn keys_drive_the_app() {
        let (_dir, mut control, mut driver) = served();
        let replies = exchange(
            &mut control,
            &mut driver,
            &[
                r#"{"op":"keys","keys":"Down Down Enter"}"#,
                r#"{"op":"state"}"#,
                r#"{"op":"keys","keys":"C-f ?"}"#,
                r#"{"op":"wait","appears":"Esc closes","timeout_ms":5000}"#,
                r#"{"op":"state"}"#,
                r#"{"op":"keys","keys":"Esc"}"#,
                r#"{"op":"wait","disappears":"Esc closes","idle_ms":50}"#,
            ],
        );
        assert_eq!(replies[0], json!({"ok": true}));
        let state = &replies[1];
        assert_eq!(state["opened"]["kind"], "session", "{state}");
        assert_eq!(state["selected"], state["opened"], "{state}");
        assert_eq!(state["view"], "fix the bug", "{state}");
        assert_eq!(replies[3]["ok"], true, "{}", replies[3]);
        assert!(text(&replies[3]).contains("Esc closes"));
        assert_eq!(replies[4]["prefix"], json!({"armed": true, "card": true}));
        assert_eq!(replies[6]["ok"], true, "{}", replies[6]);
        assert!(!text(&replies[6]).contains("Esc closes"));
    }

    #[test]
    fn a_wait_times_out_with_the_screen() {
        let (_dir, mut control, mut driver) = served();
        let replies = exchange(
            &mut control,
            &mut driver,
            &[r#"{"op":"wait","appears":"nowhere to be seen","timeout_ms":100}"#],
        );
        let reply = &replies[0];
        assert_eq!(reply["ok"], false, "{reply}");
        let why = reply["error"].as_str().unwrap();
        assert!(
            why.contains("timed out") && why.contains("nowhere to be seen"),
            "{why}"
        );
        assert!(text(reply).contains("alpha"), "{reply}");
    }

    #[test]
    fn bad_requests_are_answered_and_the_connection_goes_on() {
        let (_dir, mut control, mut driver) = served();
        let replies = exchange(
            &mut control,
            &mut driver,
            &[
                "{",
                r#"{"op":"keys","keys":"hyper-x"}"#,
                r#"{"op":"resize","width":60,"height":20}"#,
                r#"{"op":"screen"}"#,
                r#"{"op":"type","text":"j"}"#,
                r#"{"op":"paste","text":"hello"}"#,
            ],
        );
        assert_eq!(replies[0]["ok"], false);
        assert!(
            replies[0]["error"]
                .as_str()
                .unwrap()
                .starts_with("bad request")
        );
        assert_eq!(replies[1]["ok"], false);
        assert_eq!(replies[2]["ok"], true);
        assert_eq!(replies[3]["width"], 60, "{}", replies[3]);
        assert_eq!(replies[3]["lines"].as_array().unwrap().len(), 20);
        assert_eq!(replies[4]["ok"], true);
        assert_eq!(replies[5]["ok"], true);
        // The project's main worktree's card, under its heading.
        assert!(matches!(
            driver.app.sidebar.selected(),
            Some(Item::Worktree(_))
        ));
    }

    #[test]
    fn the_socket_goes_with_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sock");
        let server = Server::bind(&path).unwrap();
        assert!(Server::bind(&path).is_err(), "bound twice");
        drop(server);
        assert!(!path.exists());
    }

    #[test]
    fn options_come_from_the_command_line() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(Options::parse(&args(&[])), Ok(None));
        assert_eq!(
            Options::parse(&args(&["--control", "/s"])),
            Ok(Some(Options {
                socket: "/s".into(),
                headless: None
            }))
        );
        assert_eq!(
            Options::parse(&args(&["--control", "/s", "--headless"])),
            Ok(Some(Options {
                socket: "/s".into(),
                headless: Some(HEADLESS)
            }))
        );
        assert_eq!(
            Options::parse(&args(&["--headless", "--size", "80x24", "--control", "/s"])),
            Ok(Some(Options {
                socket: "/s".into(),
                headless: Some((80, 24))
            }))
        );
        assert!(Options::parse(&args(&["--headless"])).is_err());
        assert!(Options::parse(&args(&["--control"])).is_err());
        assert!(Options::parse(&args(&["--control", "/s", "--size", "80x24"])).is_err());
        assert!(Options::parse(&args(&["--control", "/s", "--headless", "--size", "80"])).is_err());
        assert!(Options::parse(&args(&["--frobnicate"])).is_err());
    }
}
