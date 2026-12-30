//! [`Clients`]: the I/O of the registered servers, in the runtime: a
//! [`Client`] of each one's rampantd, the [`Forwards`] of its ports, and
//! `servers.json`.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;

use rampant_client::ssh::SshConnector;
use rampant_client::tunnel::PortForwarder;
use rampant_client::{Client, Config};
use rampant_protocol::ClientKind;
use rampant_remote::hosts::{ServerRecord, ServersFile};
use rampant_remote::ports::Forwards;

use super::{Effect, Event, ServerId, effect};
use crate::app::App;
use crate::status::Tone;

/// A server's client as [`Connect`] starts it.
pub struct Started {
    pub client: Client,
    pub events: rampant_client::Events,
    /// What forwards its ports here; `None` where there are none, as for
    /// a server on this machine in tests.
    pub forwards: Option<Arc<dyn Forwards>>,
    /// The channel whose shells on this machine stand for the server's,
    /// in tests; `None` attaches to the server's over SSH.
    pub shims: Option<rampant_core::channel::ChannelPaths>,
}

/// What connects to a server's rampantd: over SSH ([`SshConnect`]), or
/// otherwise in tests.
pub trait Connect {
    /// Starts a client of `record`'s rampantd with `config`, not yet
    /// connecting if `paused`. An error if its settings can't connect.
    fn start(&self, record: &ServerRecord, config: Config, paused: bool)
    -> Result<Started, String>;
}

/// Connects to servers over SSH, as the desktop app does.
pub struct SshConnect;

impl Connect for SshConnect {
    fn start(
        &self,
        record: &ServerRecord,
        config: Config,
        paused: bool,
    ) -> Result<Started, String> {
        let connector = SshConnector::new(record.ssh_config())?;
        let (client, events) = match paused {
            true => Client::start_paused(config, connector),
            false => Client::start(config, connector),
        };
        let forwards = PortForwarder::new(record.ssh_config());
        if paused {
            forwards.suspend();
        }
        Ok(Started {
            client,
            events,
            forwards: Some(Arc::new(forwards)),
            shims: None,
        })
    }
}

struct Remote {
    client: Client,
    forwards: Option<Arc<dyn Forwards>>,
}

pub struct Clients {
    tx: SyncSender<crate::event::Event>,
    file: Option<ServersFile>,
    connect: Option<Box<dyn Connect>>,
    servers: HashMap<ServerId, Remote>,
}

impl Clients {
    pub fn new(tx: SyncSender<crate::event::Event>) -> Self {
        Self {
            tx,
            file: None,
            connect: None,
            servers: HashMap::new(),
        }
    }

    /// Reads `data_dir`'s `servers.json` and hands its servers to the app;
    /// returns the effects that connect to them, through `connect`.
    pub fn load(
        &mut self,
        data_dir: &Path,
        connect: Box<dyn Connect>,
        app: &mut App,
    ) -> Vec<crate::app::Effect> {
        let mut file = ServersFile::new(data_dir);
        let records = file.load();
        let error = file.corrupt_error().map(str::to_owned);
        self.file = Some(file);
        self.connect = Some(connect);
        app.hosts
            .loaded(records, error)
            .into_iter()
            .map(effect)
            .collect()
    }

    fn send(&self, event: Event) {
        let _ = self.tx.send(crate::event::Event::Remote(event));
    }

    /// Carries out `effect`; returns those that carrying it out brings.
    pub fn apply(&mut self, effect: Effect, app: &mut App) -> Vec<crate::app::Effect> {
        let mut more = Vec::new();
        match effect {
            Effect::Connect(record) => self.connect(&record, app),
            Effect::Forget(id) => {
                if let Some(remote) = self.servers.remove(&id)
                    && let Some(forwards) = remote.forwards
                {
                    forwards.end();
                }
            }
            Effect::Pause(id) => {
                if let Some(remote) = self.servers.get(&id) {
                    remote.client.pause();
                    remote.forwards.iter().for_each(|f| f.suspend());
                }
            }
            Effect::Resume(id) => {
                if let Some(remote) = self.servers.get(&id) {
                    remote.client.resume();
                    remote.forwards.iter().for_each(|f| f.resume());
                }
            }
            Effect::Retry(id) => match self.servers.get(&id) {
                Some(remote) => {
                    remote.client.retry();
                    remote.forwards.iter().for_each(|f| f.retry());
                }
                // Its settings were wrong before: they may not be now.
                None => {
                    let record = app.hosts.get(&id).map(|s| s.record.clone());
                    if let Some(record) = record {
                        self.connect(&record, app);
                    }
                }
            },
            Effect::Subscribe(id, topic) => {
                if let Some(remote) = self.servers.get(&id) {
                    let handle = remote.client.subscribe(topic.clone());
                    more.extend(app.hosts.subscribed(&id, topic, handle).map(super::effect));
                }
            }
            Effect::Unsubscribe(id, handle) => {
                if let Some(remote) = self.servers.get(&id) {
                    remote.client.unsubscribe(handle);
                }
            }
            Effect::Resync {
                server,
                handle,
                sub,
            } => {
                if let Some(remote) = self.servers.get(&server) {
                    remote.client.resync(handle, sub);
                }
            }
            Effect::Act { server, id, action } => match self.servers.get(&server) {
                Some(remote) => remote.client.act_with_id(id, action),
                None => say(&self.tx, Tone::Bad, "That server isn't connected"),
            },
            Effect::Fetch { server, req, why } => {
                if let Some(remote) = self.servers.get(&server) {
                    let fetch = remote.client.fetch(req.clone());
                    let view = why == super::hosts::Why::View;
                    app.hosts.fetch_sent(&server, fetch, why);
                    if view {
                        let what = super::on_server::What::Sent(fetch, req);
                        more.extend(super::on_server::tell(app, server, what));
                    }
                }
            }
            Effect::LoadOlder(server, topic) => {
                if let Some(remote) = self.servers.get(&server)
                    && let Some(s) = app.hosts.get_mut(&server)
                    && let Some(handle) = s.sync.handle(&topic)
                    && let Some((sub, cursor)) =
                        s.sync.state_mut().store_mut().begin_load_older(handle)
                {
                    remote.client.load_older(handle, sub, cursor, None);
                }
            }
            Effect::Showing(server, showing) => {
                if let Some(remote) = self.servers.get(&server) {
                    remote.client.showing(showing);
                }
            }
            Effect::StatusFocus(server, focus) => {
                if let Some(remote) = self.servers.get(&server) {
                    remote.client.status_focus(focus);
                }
            }
            Effect::BrowserReply {
                server,
                call,
                result,
            } => {
                if let Some(remote) = self.servers.get(&server) {
                    remote.client.browser_reply(call, result);
                }
            }
            Effect::Save(records) => {
                if let Some(file) = &self.file
                    && let Err(why) = file.save(&records)
                {
                    say(&self.tx, Tone::Bad, why);
                }
            }
            Effect::Forward { server, port, then } => self.forward(server, port, then),
            Effect::StopForward { server, port } => {
                let forwards = self.servers.get(&server).and_then(|r| r.forwards.clone());
                if let Some(forwards) = forwards {
                    let name = (app.hosts.get(&server))
                        .map_or_else(|| server.to_string(), |s| s.name().to_owned());
                    if forwards.stop(port) {
                        say(
                            &self.tx,
                            Tone::Plain,
                            format!("Stopped forwarding port {port} of {name}"),
                        );
                    }
                    app.hosts.set_ports(&server, forwards.list());
                }
            }
            Effect::Listening(server, ports) => {
                if let Some(forwards) = self.servers.get(&server).and_then(|r| r.forwards.as_ref())
                {
                    forwards.set_listening(ports.into_iter().collect::<BTreeSet<_>>());
                }
            }
        }
        more
    }

    fn connect(&mut self, record: &ServerRecord, app: &mut App) {
        let Some(connect) = &self.connect else {
            return;
        };
        let config = Config {
            channel: record.channel.clone(),
            kind: ClientKind::App,
            build_id: rampant_build::BUILD_ID.to_owned(),
            build_seq: rampant_build::BUILD_SEQ,
        };
        let id = record.id.clone();
        match connect.start(record, config, record.explicitly_disconnected) {
            Ok(started) => {
                let tx = self.tx.clone();
                let events = started.events;
                let tag = id.clone();
                std::thread::Builder::new()
                    .name("rampant-tui-server".into())
                    .spawn(move || {
                        while let Some(event) = events.recv() {
                            let event = Event::Sync(tag.clone(), event);
                            if tx.send(crate::event::Event::Remote(event)).is_err() {
                                return;
                            }
                        }
                    })
                    .expect("spawn a server's event thread");
                app.hosts.set_shims(&id, started.shims);
                app.hosts.set_forwards(&id, started.forwards.clone());
                let remote = Remote {
                    client: started.client,
                    forwards: started.forwards,
                };
                if let Some(old) = self.servers.insert(id, remote)
                    && let Some(forwards) = old.forwards
                {
                    forwards.end();
                }
            }
            Err(why) => app.hosts.failed(&id, why),
        }
    }

    /// Forwards the server's `port` on a thread of its own, as it blocks
    /// while it connects.
    fn forward(&self, server: ServerId, port: u16, then: super::ports::Then) {
        let Some(forwards) = self.servers.get(&server).and_then(|r| r.forwards.clone()) else {
            self.send(Event::Forwarded {
                server,
                port,
                then,
                result: Err(rampant_client::tunnel::ForwardError::Disconnected),
            });
            return;
        };
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("rampant-tui-forward".into())
            .spawn(move || {
                let result = forwards.open(port);
                let ports = forwards.list();
                let send = |e| {
                    let _ = tx.send(crate::event::Event::Remote(e));
                };
                send(Event::Forwarded {
                    server: server.clone(),
                    port,
                    then,
                    result,
                });
                send(Event::Ports(server, ports));
            })
            .expect("spawn a forward's thread");
    }
}

impl Drop for Clients {
    fn drop(&mut self) {
        for remote in self.servers.values() {
            if let Some(forwards) = &remote.forwards {
                forwards.end();
            }
        }
    }
}

/// Says `text` in the footer, through the loop, as views' messages are.
fn say(tx: &SyncSender<crate::event::Event>, tone: Tone, text: impl Into<String>) {
    let _ = tx.send(crate::event::Event::Remote(Event::Say(tone, text.into())));
}
