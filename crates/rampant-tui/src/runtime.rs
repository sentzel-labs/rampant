//! The I/O at the app's edges: the client that talks to rampantd, the
//! terminal, and the loop between them.
//!
//! [`Driver`] owns the [`App`] and the [`Client`] and carries out the
//! app's effects; [`run`] puts it on the terminal. Tests drive a
//! [`Driver`] headless against a real rampantd ([`Driver::pump`]).

use std::time::{Duration, Instant};

use anyhow::Result;
use rampant_client::{ChannelConnector, Client, Config, Connector};
use rampant_core::channel::ChannelPaths;
use rampant_protocol::ClientKind;
use ratatui::Terminal;
use ratatui::backend::Backend;

use crate::app::{App, Effect, Exit, Setup};
use crate::event::{Event, Events};
use crate::terminal::colors::Depth;

/// How many events one turn of the loop applies before it draws.
const BATCH: usize = 256;
/// How long the loop sleeps with nothing to do.
const IDLE: Duration = Duration::from_millis(500);

pub struct Driver {
    pub app: App,
    client: Client,
    /// The clients of the registered servers.
    remotes: crate::remote::Clients,
    events: Events,
    /// Whether the TUI is on the terminal, to which effects such as the
    /// clipboard go; a headless driver drops them.
    on_terminal: bool,
    /// Programs to run on the terminal, the TUI suspended, once the turn
    /// is over.
    external: Vec<crate::diagnostics::External>,
}

impl Driver {
    /// Connects to the channel's rampantd as its UI, starting rampantd if
    /// `spawn` and it isn't running.
    pub fn connect(paths: ChannelPaths, spawn: bool, setup: Setup) -> Self {
        let channel = paths.channel.to_string();
        let mut driver = Self::start(channel, ChannelConnector::new(paths.clone(), spawn), setup);
        driver.app.env.paths = Some(paths.clone());
        crate::kept::init(&paths.data_dir);
        driver.app.shell.crash = crate::shell::crash::Notice::scan(paths.crashes_dir());
        driver.app.shell.instructions = crate::shell::instructions::Instructions::load(
            paths
                .state_dir()
                .join(crate::shell::instructions::STATE_FILE),
        );
        driver.serve(&paths.data_dir, Box::new(crate::remote::SshConnect));
        driver.app.load_place(&paths.data_dir);
        driver
    }

    pub fn start(channel: String, connector: impl Connector, setup: Setup) -> Self {
        let config = Config {
            channel,
            kind: ClientKind::App,
            build_id: rampant_build::BUILD_ID.to_owned(),
            build_seq: rampant_build::BUILD_SEQ,
        };
        let (client, client_events) = Client::start(config, connector);
        let events = Events::default();
        events.follow(client_events);
        let (mut app, effects) = App::new(setup);
        app.env.waker = events.waker();
        let remotes = crate::remote::Clients::new(events.sender());
        let mut driver = Self {
            app,
            client,
            remotes,
            events,
            on_terminal: false,
            external: Vec::new(),
        };
        driver.apply(effects);
        driver
    }

    /// Carries out `effects`, and those that carrying them out brings.
    fn apply(&mut self, effects: Vec<Effect>) {
        let mut queue = effects;
        while let Some(effect) = (!queue.is_empty()).then(|| queue.remove(0)) {
            match effect {
                Effect::Subscribe(topic) => {
                    let handle = self.client.subscribe(topic.clone());
                    queue.extend(self.app.subscribed(topic, handle));
                }
                Effect::Unsubscribe(handle) => self.client.unsubscribe(handle),
                Effect::Resync { handle, sub } => self.client.resync(handle, sub),
                Effect::Act { id, action } => self.client.act_with_id(id, action),
                Effect::Fetch(req) => {
                    let id = self.client.fetch(req.clone());
                    self.app.fetch_sent(id, &req);
                }
                Effect::Retry => self.client.retry(),
                Effect::Copy(text) if self.on_terminal => crate::external::clipboard::copy(&text),
                Effect::Bell if self.on_terminal => crate::term::bell(),
                Effect::Copy(_) | Effect::Bell => {}
                Effect::Showing(showing) => self.client.showing(showing),
                Effect::StatusFocus(focus) => self.client.status_focus(focus),
                Effect::Focused => self.client.focused(),
                Effect::WatchJobs(watch) => self.client.watch_jobs(watch),
                Effect::Notify(note) if self.on_terminal => {
                    if let Some(seq) = self.app.notifier.osc.encode(&note) {
                        crate::term::write(&seq);
                    }
                }
                Effect::Notify(_) => {}
                Effect::Remote(effect) => queue.extend(self.remotes.apply(effect, &mut self.app)),
                Effect::Pause => self.client.pause(),
                Effect::Resume => self.client.resume(),
                // One that doesn't take the terminal starts now, beside it.
                Effect::Run(program) if self.on_terminal && !program.wait => {
                    if let Err(e) = program.run() {
                        let mut out = crate::views::Out::default();
                        out.message(crate::status::Tone::Bad, format!("{e:#}"));
                        queue.extend(self.app.apply(out));
                    }
                }
                Effect::Run(program) if self.on_terminal => self.external.push(program),
                Effect::Run(program) => {
                    let text = format!("{} needs the terminal", program.program);
                    let mut out = crate::views::Out::default();
                    out.message(crate::status::Tone::Plain, text);
                    let effects = self.app.apply(out);
                    queue.extend(effects);
                }
                Effect::LoadOlder(topic) => {
                    let sync = &mut self.app.sync;
                    if let Some(handle) = sync.handle(&topic)
                        && let Some((sub, cursor)) =
                            sync.state_mut().store_mut().begin_load_older(handle)
                    {
                        self.client.load_older(handle, sub, cursor, None);
                    }
                }
                Effect::OpenUrl(url) if self.on_terminal => crate::term::open_url(&url),
                Effect::OpenUrl(_) => {}
                Effect::BrowserReply { call, result } => self.client.browser_reply(call, result),
            }
        }
    }

    /// Connects to the servers registered in `data_dir`'s `servers.json`
    /// through `connect`, and keeps the file from now on.
    pub fn serve(&mut self, data_dir: &std::path::Path, connect: Box<dyn crate::remote::Connect>) {
        let effects = self.remotes.load(data_dir, connect, &mut self.app);
        self.apply(effects);
    }

    /// Sends `action` to rampantd as the UI, outside the app: for tests
    /// that set rampantd up as a user would have.
    pub fn act(&mut self, action: rampant_protocol::Action) {
        let id = rampant_client::new_action_id();
        self.apply(vec![Effect::Act { id, action }]);
    }

    /// Hands `event` to the app.
    pub fn update(&mut self, event: Event) {
        let effects = self.app.update(event, Instant::now());
        self.apply(effects);
    }

    /// Waits up to `timeout` for events and applies those that came, a
    /// batch at a time. Returns whether any came.
    fn turn(&mut self, timeout: Duration) -> bool {
        let Some(first) = self.events.next(timeout) else {
            return false;
        };
        let any = !matches!(first, Event::Tick);
        self.update(first);
        for _ in 1..BATCH {
            match self.events.try_next() {
                Some(event) => self.update(event),
                None => break,
            }
        }
        let effects = self.app.flush(Instant::now());
        self.apply(effects);
        any
    }

    /// Applies rampantd's events until `done` says so or `timeout` passes.
    /// Returns whether `done` did.
    pub fn pump(&mut self, timeout: Duration, mut done: impl FnMut(&App) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while !done(&self.app) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            self.turn(left.min(Duration::from_millis(50)));
        }
        true
    }
}

/// Runs the TUI on this terminal against the channel's rampantd, starting
/// it if need be, until the user quits or rampantd refuses it.
pub fn run(paths: ChannelPaths) -> Result<Exit> {
    run_tty(paths, IDLE, |_, _, _| Ok(()))
}

/// [`run`], opening `links` once the TUI is up, as `rampant-tui <link>`
/// does when no Rampant UI was running to hand them to.
pub fn run_opening(paths: ChannelPaths, links: Vec<String>) -> Result<Exit> {
    let mut links = Some(links).filter(|l| !l.is_empty());
    run_tty(paths, IDLE, move |driver, _, _| {
        if let Some(links) = links.take() {
            driver.update(Event::Links(links));
        }
        Ok(())
    })
}

/// [`run`], with `hook` called after each turn of the loop ([`drive`]).
pub(crate) fn run_tty(
    paths: ChannelPaths,
    cap: Duration,
    hook: impl FnMut(&mut Driver, &mut crate::term::Tty, bool) -> Result<()>,
) -> Result<Exit> {
    paths.ensure_runtime_dir()?;
    let var = |name: &str| std::env::var(name).ok();
    let mut guard = crate::term::Guard::enter()?;
    // Asked before the input thread reads the terminal, which would take
    // the answer for keys.
    let light = crate::terminal::background::query()
        .unwrap_or_else(|| crate::terminal::background::light_background(var));
    let setup = Setup {
        depth: Depth::detect(var),
        light,
    };
    let data_dir = paths.data_dir.clone();
    // Asked before the input thread too.
    let pictures = crate::external::picture::Pictures::query();
    let mut driver = Driver::connect(paths.clone(), true, setup);
    driver.app.env.pictures = pictures;
    // Held while the TUI runs: `rampant open` hands it links.
    let _instance = crate::external::links::listen(&paths, driver.events.sender());
    driver.on_terminal = true;
    driver.app.notifier.osc = crate::notify::Osc::detect(var);
    let waker = driver.events.waker();
    (driver.app.env.updates).start(crate::updates::Setup::for_process(&data_dir), waker);
    crate::updates::relaunch::watch_for_dev_builds(&driver.app.env.updates);
    driver.events.read_terminal();
    drive(&mut driver, &mut guard.terminal, cap, hook)
}

/// The loop: draws what changed, calls `hook` (with whether it drew),
/// and waits for events, at most `cap` at a time, until the app exits.
/// The control socket ([`crate::control`]) is such a hook.
pub(crate) fn drive<B: Backend>(
    driver: &mut Driver,
    terminal: &mut Terminal<B>,
    cap: Duration,
    mut hook: impl FnMut(&mut Driver, &mut Terminal<B>, bool) -> Result<()>,
) -> Result<Exit>
where
    B::Error: Send + Sync + 'static,
{
    loop {
        let drew = driver.app.take_dirty();
        if drew {
            terminal.draw(|frame| crate::ui::render(&driver.app, frame))?;
        }
        hook(driver, terminal, drew)?;
        if let Some(exit) = driver.app.exit() {
            return Ok(exit.clone());
        }
        for program in std::mem::take(&mut driver.external) {
            let ran = crate::term::suspend(|| program.run());
            terminal.clear()?;
            driver.app.redraw();
            let said = match ran {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(e) => Some(format!("Couldn't set the terminal up again: {e}")),
            };
            if let Some(text) = said {
                let mut out = crate::views::Out::default();
                out.message(crate::status::Tone::Bad, text);
                let effects = driver.app.apply(out);
                driver.apply(effects);
            }
        }
        let wait = (driver.app.deadline())
            .map_or(IDLE, |at| at.saturating_duration_since(Instant::now()))
            .min(IDLE)
            .min(cap);
        driver.turn(wait);
    }
}
