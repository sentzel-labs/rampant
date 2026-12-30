//! Other machines: the servers registered in the channel's `servers.json`,
//! each running a rampantd of its own that the TUI is a client of too.
//!
//! # How it fits together
//!
//! - [`Hosts`] (in the [`App`]) is the registry without I/O: each
//!   server's [`ServerRecord`], a [`Sync`](crate::sync::Sync) of its own
//!   holding its `Index` and `Workspace`, its sidebar model, its
//!   [`HostStatus`], its forwarded ports, its launches and what it did
//!   while this machine was away. It asks for I/O with [`Effect`]s, which
//!   the app's [`Effect::Remote`](crate::app::Effect::Remote) carries, and
//!   hears back through [`Event`]s, which
//!   [`Event::Remote`](crate::event::Event::Remote) carries.
//! - [`Clients`] (in the [`Driver`](crate::Driver)) carries those effects
//!   out: one [`Client`](rampant_client::Client) per server, connected
//!   over SSH by [`SshConnect`] (or whatever [`Connect`] a test gives), a
//!   thread per client passing its events on tagged with the server, the
//!   [`Forwards`](rampant_remote::ports::Forwards) of each server's ports,
//!   and the `servers.json` it saves.
//! - Views ask the registry for changes (add, disconnect, remove a
//!   server…) with [`Request`]s through [`Ui::Remote`], and read it through
//!   [`Listing`], a snapshot in [`Env`](crate::views::Env) republished
//!   whenever it changes.
//!
//! Effects for this machine's rampantd stay as they are: a host is only
//! named for a server's.
//!
//! # What is shown
//!
//! - [`sidebar`]: with one server or more, a header per host (this
//!   machine's above its own rows, each server's below with its projects
//!   and agents, its launches and what it did while away).
//! - [`menu`]: a host's menu: connect, disconnect, update, ports, rename,
//!   remove, uninstall, add a server.
//! - [`setup`]: adding a server, or updating one, through
//!   [`SetupMachine`](rampant_remote::servers::SetupMachine), and
//!   uninstalling Rampant from one.
//! - [`launch`]: agents launched on a server, for the new-agent flow to
//!   call, tracked until the server has decided on them.
//! - [`ports`]: a server's ports forwarded here.
//! - [`away`]: what a server's workers did while it was away.
//! - [`on_server`]: a server's agent, worktree or shell in this machine's
//!   chat, changes and terminal views, which read the server's and act on
//!   it; and the pages its agents ask to show, at the ports forwarded
//!   here.
//! - [`files`]: files that go to a server (a prompt's attachments, files
//!   pasted into its terminal) and copies here of its own.

mod away;
mod clients;
pub mod files;
mod hosts;
pub mod launch;
mod menu;
pub mod on_server;
pub mod ports;
pub mod setup;
pub mod sidebar;
mod status;
pub mod transfer;

#[cfg(test)]
pub(crate) mod tests;

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use rampant_client::TopicHandle;
use rampant_client::tunnel::{ForwardError, Forwarded};
use rampant_keymap::{Cmd, Pressed};
use rampant_model::ActionId;
use rampant_protocol::{Action, FetchReq, SubId, Topic};
use rampant_remote::servers::ServerRunner;

pub use clients::{Clients, Connect, SshConnect, Started};
pub use hosts::{Hosts, Server, Why};
pub use on_server::{News, OnServer};
pub use rampant_remote::ServerId;
pub use rampant_remote::hosts::{HostId, HostStatus, ServerRecord};
pub use status::{Health, health};

use crate::app::App;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// What the registry asks of the clients ([`Clients::apply`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Starts the server's client and its forwards, paused if the user
    /// disconnected it.
    Connect(Box<ServerRecord>),
    /// Ends the server's client and forwards: it was removed.
    Forget(ServerId),
    /// Stops connecting to the server, keeping what it holds.
    Pause(ServerId),
    Resume(ServerId),
    /// Connects again now, after a failure or while waiting to.
    Retry(ServerId),
    /// Subscribes the server's topic and hands its handle to
    /// [`Hosts::subscribed`].
    Subscribe(ServerId, Topic),
    Unsubscribe(ServerId, TopicHandle),
    Resync {
        server: ServerId,
        handle: TopicHandle,
        sub: SubId,
    },
    Act {
        server: ServerId,
        id: ActionId,
        action: Action,
    },
    /// Sends the fetch and hands its ID to [`Hosts::fetch_sent`] with
    /// `why`.
    Fetch {
        server: ServerId,
        req: FetchReq,
        why: hosts::Why,
    },
    /// Writes `servers.json`.
    Save(Vec<ServerRecord>),
    /// Forwards the server's `port` here, then does `then`.
    Forward {
        server: ServerId,
        port: u16,
        then: ports::Then,
    },
    StopForward {
        server: ServerId,
        port: u16,
    },
    /// Tells the server's forwards which ports its jobs listen on.
    Listening(ServerId, Vec<u16>),
    /// Asks the server for the page before its held timeline topic's
    /// first rows.
    LoadOlder(ServerId, Topic),
    /// Tells the server what of its is shown here.
    Showing(ServerId, rampant_client::Showing),
    /// Tells the server where the user is, for its status items.
    StatusFocus(ServerId, rampant_model::status_bar::Focus),
    /// Answers the server's agent's request to show a page.
    BrowserReply {
        server: ServerId,
        call: u64,
        result: Result<rampant_protocol::BrowserReply, String>,
    },
}

/// What the clients tell the registry.
#[derive(Debug)]
pub enum Event {
    /// The server's client's event.
    Sync(ServerId, rampant_client::Event),
    /// Its client couldn't be made (its SSH settings are wrong), or
    /// stopped.
    Failed(ServerId, String),
    /// A port was forwarded, or couldn't be.
    Forwarded {
        server: ServerId,
        port: u16,
        then: ports::Then,
        result: Result<Forwarded, ForwardError>,
    },
    /// The ports forwarded from the server now.
    Ports(ServerId, Vec<Forwarded>),
    /// Something to say in the footer: `servers.json` couldn't be
    /// written, a port stopped being forwarded.
    Say(Tone, String),
}

/// A change to the registry a view asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Registers the server and connects to it.
    Add(Box<ServerRecord>),
    /// Stops connecting to the server until the user reconnects, across
    /// restarts.
    Disconnect(ServerId),
    /// Clears a disconnect, or connects again now.
    Reconnect(ServerId),
    Rename(ServerId, String),
    /// Forgets the server; `force` abandons its pending launches.
    Remove {
        server: ServerId,
        force: bool,
    },
    /// Pins the server's new store after the user confirmed it is the
    /// same machine; `force` abandons its pending launches.
    RePair {
        server: ServerId,
        store_id: String,
        remote_bin: Option<String>,
        force: bool,
    },
    /// Folds a host's section of the sidebar, or unfolds it.
    Fold(HostId),
    Forward {
        server: ServerId,
        port: u16,
        then: ports::Then,
    },
    StopForward {
        server: ServerId,
        port: u16,
    },
    /// Holds a topic of the server while a view shows it, or lets go.
    Hold(ServerId, Topic),
    Release(ServerId, Topic),
    /// Cancels a launch on a server ([`launch`]).
    CancelLaunch(rampant_protocol::LaunchRequestId),
    /// Forgets a launch that ended without an agent.
    Dismiss(rampant_protocol::LaunchRequestId),
    /// Forgets what a server did while away, once read.
    DismissAway(ServerId),
    /// Opens a server's agent, worktree or shell in the main pane.
    Open(ServerId, crate::sidebar::Item),
    /// Sends a launch made whole elsewhere ([`launch::Submit`]).
    Submit(Box<launch::Submit>),
    /// Opens the server's menu, as `m` on its header does.
    Menu(ServerId),
    /// Opens the transfer sheet to start an agent on a server on this
    /// machine's worktree's files.
    UseFiles(Box<transfer::UseFiles>),
}

/// The registry as views read it: a snapshot of each server, in the
/// order of `servers.json`, replaced whenever it changes.
#[derive(Clone, Default)]
pub struct Listing {
    servers: Rc<Vec<Info>>,
    /// What sets servers up in place of SSH, in tests.
    runner: Option<Arc<dyn ServerRunner>>,
}

impl std::fmt::Debug for Listing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.servers.iter()).finish()
    }
}

impl Listing {
    pub fn servers(&self) -> &[Info] {
        &self.servers
    }

    pub fn get(&self, id: &ServerId) -> Option<&Info> {
        self.servers.iter().find(|s| s.record.id == *id)
    }

    /// What sets servers up: SSH, keeping its files in the channel's data
    /// folder, unless a test said otherwise.
    pub fn runner(&self, env: &crate::views::Env) -> Arc<dyn ServerRunner> {
        hosts::runner(self.runner.as_ref(), env)
    }
}

/// A server as views read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub record: ServerRecord,
    pub status: HostStatus,
    /// The server's build, once it said: whether to offer an update.
    pub outdated: bool,
    /// Why its client couldn't be made, if it couldn't.
    pub failed: Option<String>,
    pub ports: Vec<Forwarded>,
    /// The ports its jobs listen on, while held.
    pub listening: Vec<u16>,
    /// The server's projects, as a launch can start in them: its id, its
    /// name and its worktrees' paths and branches.
    pub projects: Vec<launch::Project>,
    /// The channel on this machine whose shells stand for its, in tests.
    pub shims: Option<rampant_core::channel::ChannelPaths>,
}

impl Info {
    /// A viewer of run `run` of its shell `terminal`, over SSH unless a
    /// test stands a channel here in for it.
    pub fn viewer(
        &self,
        terminal: rampant_model::TerminalId,
        run: rampant_model::RunSeq,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<rampant_client::terminal::Viewer, String> {
        use rampant_client::terminal::{Target, Viewer};
        if let Some(paths) = &self.shims {
            return Ok(Viewer::open(paths.clone(), terminal, run, wake));
        }
        let connector =
            rampant_client::ssh::RemoteTerminalConnector::new(self.record.ssh_config())?;
        let target = Target::for_channel(self.record.channel.clone(), terminal, run);
        Ok(Viewer::attach(target, connector, wake))
    }
}

impl Info {
    pub fn id(&self) -> &ServerId {
        &self.record.id
    }

    pub fn name(&self) -> &str {
        &self.record.display_name
    }
}

/// A host effect as the app's.
fn effect(effect: Effect) -> crate::app::Effect {
    crate::app::Effect::Remote(effect)
}

/// Takes in one of the clients' events.
pub fn on_event(app: &mut App, event: Event, now: Instant, out: &mut Out) {
    let _ = now;
    match event {
        Event::Sync(server, event) => {
            out.effects
                .extend(app.hosts.apply(&server, event).map(effect));
        }
        Event::Failed(server, why) => app.hosts.failed(&server, why),
        Event::Forwarded {
            server,
            port,
            then,
            result,
        } => ports::forwarded(app, &server, port, then, result, out),
        Event::Ports(server, forwarded) => app.hosts.set_ports(&server, forwarded),
        Event::Say(tone, text) => out.message(tone, text),
    }
}

/// Takes in what the servers' last events changed, after the app took in
/// its own, and lays the sidebar's host rows out again. Returns whether
/// anything shown changed.
pub fn flush(app: &mut App, now: Instant, out: &mut Out) -> bool {
    let flushed = app.hosts.flush(now);
    for (server, effects) in flushed.effects {
        let _ = server;
        out.effects.extend(effects.into_iter().map(effect));
    }
    for message in flushed.messages {
        out.message(message.0, message.1);
    }
    for (id, result) in &flushed.acks {
        app.each_view(now, out, |view, ctx, out| view.acked(ctx, *id, result, out));
    }
    for news in &flushed.news {
        app.each_view(now, out, |view, ctx, out| view.server_news(ctx, news, out));
    }
    let landed = std::mem::take(&mut app.hosts.launches.landed);
    if let Some(paths) = app.env.paths.as_ref().filter(|_| !landed.is_empty()) {
        let mut store =
            rampant_remote::transfer::origin::TransferOriginStore::in_dir(&paths.data_dir);
        for (request, host, worktree) in &landed {
            store.settle_launch(*request, host, worktree);
        }
    }
    for (server, opens) in &flushed.browsers {
        on_server::requested(app, server, opens, out);
    }
    launch::attached(app, out);
    publish(app)
}

/// Republishes the registry for views and the sidebar, if it changed;
/// returns whether it did.
fn publish(app: &mut App) -> bool {
    if !app.hosts.take_dirty() {
        return false;
    }
    app.env.hosts = Listing {
        servers: Rc::new(app.hosts.listing()),
        runner: app.hosts.runner_override(),
    };
    let local = app.sync.state();
    let (above, below) = sidebar::rows(&app.hosts, local, rampant_view::sidebar::now_ms());
    app.sidebar.hosts_above = above;
    app.sidebar.hosts_below = below;
    true
}

/// Does what a view asked of the registry.
pub fn request(app: &mut App, request: Request, now: Instant, out: &mut Out) {
    let effects = match request {
        Request::Add(record) => app.hosts.add(*record),
        Request::Disconnect(id) => app.hosts.disconnect(&id),
        Request::Reconnect(id) => app.hosts.reconnect(&id),
        Request::Rename(id, name) => app.hosts.rename(&id, name),
        Request::Remove { server, force } => app.hosts.remove(&server, force),
        Request::RePair {
            server,
            store_id,
            remote_bin,
            force,
        } => app.hosts.re_pair(&server, store_id, remote_bin, force),
        Request::Fold(host) => {
            app.hosts.toggle_fold(&host);
            Ok(Vec::new())
        }
        Request::Forward { server, port, then } => Ok(vec![Effect::Forward { server, port, then }]),
        Request::StopForward { server, port } => Ok(vec![Effect::StopForward { server, port }]),
        Request::Hold(id, topic) => Ok(app.hosts.hold(&id, topic)),
        Request::Release(id, topic) => Ok(app.hosts.release(&id, &topic)),
        Request::CancelLaunch(request) => launch::cancel(&mut app.hosts, request),
        Request::Dismiss(request) => launch::dismiss(&mut app.hosts, request),
        Request::DismissAway(id) => {
            app.hosts.dismiss_away(&id);
            Ok(Vec::new())
        }
        Request::Menu(id) => {
            let row = sidebar::RowId::Host(HostId::Remote(id));
            out.ui(Ui::Overlay(Box::new(menu::Menu::for_row(app, &row))));
            Ok(Vec::new())
        }
        Request::Submit(submit) => launch::submit(app, *submit, out).map(|_| Vec::new()),
        Request::UseFiles(with) => {
            let sheet = transfer::Sheet::start_on_files(&app.ctx(false, now), *with);
            sheet.map(|sheet| {
                out.ui(Ui::Overlay(Box::new(sheet)));
                Vec::new()
            })
        }
        Request::Open(server, item) => {
            on_server::show(app, server, &item, out);
            Ok(Vec::new())
        }
    };
    match effects {
        Ok(effects) => out.effects.extend(effects.into_iter().map(effect)),
        Err(why) => out.message(Tone::Bad, why),
    }
    publish(app);
}

/// Runs the commands that are of servers. Returns whether it did.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    match cmd {
        Cmd::AddServer => {
            let view = setup::Setup::add(app.hosts.runner(&app.env), channel(app));
            out.ui(Ui::Overlay(Box::new(view)));
            true
        }
        _ => false,
    }
}

/// The channel this machine runs on, which a server is set up on too.
fn channel(app: &App) -> String {
    (app.env.paths.as_ref())
        .map(|p| p.channel.to_string())
        .unwrap_or_else(|| "stable".to_owned())
}

/// A key while the sidebar has the keyboard, on a host's row. Returns
/// whether it took it.
pub fn sidebar_key(app: &mut App, pressed: &Pressed, now: Instant, out: &mut Out) -> bool {
    sidebar::key(app, pressed, now, out)
}
