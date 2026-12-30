//! [`Hosts`]: the registered servers and what each one's rampantd sent,
//! without I/O. Each change returns the [`Effect`]s that carry it out;
//! each change of a record saves `servers.json` ([`Effect::Save`]).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use rampant_client::tunnel::Forwarded;
use rampant_client::{Desync, TopicHandle, View};
use rampant_model::ActionId;
use rampant_protocol::{ActResult, FetchBody, FetchError, FetchId, LaunchRequestId, Topic};
use rampant_remote::hosts::{HostId, HostStatus, ServerRecord};
use rampant_remote::reconnect::RecoveryTracker;
use rampant_remote::servers::{ServerRunner, SshServerRunner, is_outdated};
use rampant_view::sidebar::folds::Folds;
use rampant_view::sidebar::model::SidebarModel;

use super::{Effect, Info, ServerId, away, launch};
use crate::status::Tone;
use crate::sync::{APP_TOPICS, Sync};
use crate::views::Env;

/// Why a fetch went to a server, which its result goes back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// A launch's state, after a reconnect.
    LaunchStatus(LaunchRequestId),
    /// A page of what the server did while away, for the catch-up of
    /// `generation`.
    Activity { generation: u64, connection: u64 },
    /// The server's latest activity, on the first connection to it: what
    /// it did before counts as seen.
    ActivityMark,
    /// A view shown of the server asked it ([`super::OnServer`]).
    View,
}

/// One registered server.
pub struct Server {
    pub record: ServerRecord,
    pub sync: Sync,
    /// Its projects and agents, as the sidebar lists them.
    pub model: SidebarModel,
    /// Its projects folded in the sidebar; kept for as long as the TUI
    /// runs.
    pub folds: Folds,
    /// Its whole section folded to its header.
    pub folded: bool,
    pub status: HostStatus,
    /// Why its client couldn't be made, if it couldn't.
    pub failed: Option<String>,
    pub ports: Vec<Forwarded>,
    /// The ports its jobs listen on, while its `Jobs` topic is held.
    pub listening: Vec<u16>,
    fetches: HashMap<FetchId, Why>,
    /// What it did while away, until dismissed.
    pub away: Option<away::Summary>,
    /// The connection it was last ready on, so that a reconnect catches up
    /// once.
    ready_on: Option<u64>,
    /// The page each of its agents last asked to show, as the server has
    /// it.
    pub pages: HashMap<rampant_model::SessionId, String>,
    /// The channel on this machine whose shells stand for its, in tests.
    pub shims: Option<rampant_core::channel::ChannelPaths>,
    /// What takes files to it and brings its own here, once its client
    /// was made ([`super::files`]).
    forwards: Option<Arc<dyn rampant_remote::ports::Forwards>>,
    /// The copies here of its files.
    copies: Arc<std::sync::Mutex<rampant_remote::files::Copies>>,
}

impl Server {
    /// Its files, as views of its reach them; `local` is this machine's
    /// channel, whose store a prompt's files go there from.
    pub fn files(
        &self,
        local: Option<rampant_core::channel::ChannelPaths>,
    ) -> super::files::ServerFiles {
        let forwards = (self.forwards.clone()).filter(|_| !self.record.explicitly_disconnected);
        super::files::ServerFiles::new(
            self.record.id.clone(),
            self.name(),
            forwards,
            self.copies.clone(),
            local,
        )
    }

    fn new(record: ServerRecord) -> (Self, Vec<Effect>) {
        let mut sync = Sync::default();
        let id = record.id.clone();
        if record.explicitly_disconnected {
            sync.state_mut().set_explicitly_disconnected(true);
        }
        let mut effects = vec![Effect::Connect(Box::new(record.clone()))];
        // The sidebar's, and the jobs, whose ports may be forwarded.
        for topic in APP_TOPICS.into_iter().chain([Topic::Jobs {}]) {
            effects.extend(sync.hold(topic).map(|e| on(&id, e)));
        }
        let status = HostStatus::from_state(sync.state());
        let server = Self {
            record,
            sync,
            model: SidebarModel::default(),
            folds: Folds::default(),
            folded: false,
            status,
            failed: None,
            ports: Vec::new(),
            listening: Vec::new(),
            fetches: HashMap::new(),
            away: None,
            ready_on: None,
            pages: HashMap::new(),
            shims: None,
            forwards: None,
            copies: Arc::default(),
        };
        (server, effects)
    }

    pub fn id(&self) -> &ServerId {
        &self.record.id
    }

    pub fn host(&self) -> HostId {
        HostId::Remote(self.record.id.clone())
    }

    pub fn name(&self) -> &str {
        &self.record.display_name
    }

    /// Whether it can be acted on now.
    pub fn can_act(&self) -> bool {
        self.sync.state().can_act()
    }

    /// The `Workspace` of the server, once it came.
    pub fn workspace(&self) -> Option<&rampant_client::WorkspaceView> {
        self.sync.workspace()
    }

    fn rebuild(&mut self) {
        let Some(index) = self.sync.index() else {
            return;
        };
        let all = SidebarModel::rebuild(index.values(), None);
        let profile = self.sync.workspace().and_then(|w| w.profile.as_deref());
        self.model = match profile {
            Some(p) => all.scoped_with(p, None),
            None => all,
        };
        let jobs = self.sync.view(&Topic::Jobs {});
        self.listening = match jobs {
            Some((View::Jobs(snapshot), _)) => {
                let ports: BTreeSet<u16> = (snapshot.jobs.iter())
                    .flat_map(|j| j.ports.iter().map(|p| p.port))
                    .collect();
                ports.into_iter().collect()
            }
            _ => Vec::new(),
        };
    }
}

/// A server's effect from what [`Sync`] asks, which it asks of this
/// machine's.
fn on(server: &ServerId, effect: crate::app::Effect) -> Effect {
    match effect {
        crate::app::Effect::Subscribe(topic) => Effect::Subscribe(server.clone(), topic),
        crate::app::Effect::Unsubscribe(handle) => Effect::Unsubscribe(server.clone(), handle),
        other => unreachable!("Sync asks only to subscribe: {other:?}"),
    }
}

/// What the servers' events changed, for the app to take in.
#[derive(Default)]
pub struct Flushed {
    pub effects: Vec<(ServerId, Vec<Effect>)>,
    pub messages: Vec<(Tone, String)>,
    /// The servers' results of actions no launch sent, for the views that
    /// sent them.
    pub acks: Vec<(ActionId, ActResult)>,
    /// What the views shown of the servers hear: topics changed, fetches
    /// answered.
    pub news: Vec<super::News>,
    /// The pages the servers' agents asked to show.
    pub browsers: Vec<(ServerId, Vec<rampant_protocol::OpenBrowser>)>,
}

#[derive(Default)]
pub struct Hosts {
    servers: Vec<Server>,
    /// Why `servers.json` couldn't be read, while it is left alone.
    pub load_error: Option<String>,
    pub launches: launch::Launches,
    recovery: RecoveryTracker,
    /// What sets servers up, in place of SSH: for tests.
    runner: Option<Arc<dyn ServerRunner>>,
    dirty: bool,
}

impl Hosts {
    /// No servers, for a view's context outside the app, as in tests.
    pub fn none() -> &'static Hosts {
        thread_local! {
            static NONE: &'static Hosts = Box::leak(Box::default());
        }
        NONE.with(|h| *h)
    }

    pub fn servers(&self) -> &[Server] {
        &self.servers
    }

    pub fn get(&self, id: &ServerId) -> Option<&Server> {
        self.servers.iter().find(|s| s.record.id == *id)
    }

    pub fn get_mut(&mut self, id: &ServerId) -> Option<&mut Server> {
        self.servers.iter_mut().find(|s| s.record.id == *id)
    }

    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    /// Something shown changed: republish.
    pub fn touch(&mut self) {
        self.dirty = true;
    }

    /// Whether something views or the sidebar show changed since the
    /// last call; clears it.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Sets servers up with `runner` in place of SSH.
    pub fn set_runner(&mut self, runner: Arc<dyn ServerRunner>) {
        self.runner = Some(runner);
        self.dirty = true;
    }

    /// What sets servers up: SSH, keeping its files in the channel's data
    /// folder.
    pub fn runner(&self, env: &Env) -> Arc<dyn ServerRunner> {
        runner(self.runner.as_ref(), env)
    }

    pub(super) fn runner_override(&self) -> Option<Arc<dyn ServerRunner>> {
        self.runner.clone()
    }

    /// The servers `servers.json` lists, and the effects that connect to
    /// them.
    pub fn loaded(&mut self, records: Vec<ServerRecord>, error: Option<String>) -> Vec<Effect> {
        self.load_error = error;
        self.dirty = true;
        let mut effects = Vec::new();
        for record in records {
            launch::restore(&mut self.launches, &record);
            let (server, started) = Server::new(record);
            self.servers.push(server);
            effects.extend(started);
        }
        effects
    }

    fn save(&self) -> Effect {
        Effect::Save(self.servers.iter().map(|s| s.record.clone()).collect())
    }

    /// Changes the record of `id` with `f`, which says whether it changed,
    /// and saves it if it did.
    pub(super) fn update_record(
        &mut self,
        id: &ServerId,
        f: impl FnOnce(&mut ServerRecord) -> bool,
    ) -> Result<Vec<Effect>, String> {
        let server = self.get_mut(id).ok_or_else(|| unknown(id))?;
        if !f(&mut server.record) {
            return Ok(Vec::new());
        }
        self.dirty = true;
        Ok(vec![self.save()])
    }

    pub fn add(&mut self, record: ServerRecord) -> Result<Vec<Effect>, String> {
        if self.get(&record.id).is_some() {
            return Err(format!("{} is added already", record.display_name));
        }
        if let Some(identity) = record.identity()
            && let Some(other) =
                (self.servers.iter()).find(|s| s.record.identity() == Some(identity.clone()))
        {
            return Err(format!(
                "{} is the same server as {}, added already",
                record.destination,
                other.name()
            ));
        }
        if let Some(why) = &self.load_error {
            return Err(format!("Couldn't add the server: {why}"));
        }
        let (server, mut effects) = Server::new(record);
        self.servers.push(server);
        self.dirty = true;
        effects.push(self.save());
        Ok(effects)
    }

    pub fn disconnect(&mut self, id: &ServerId) -> Result<Vec<Effect>, String> {
        let mut effects = self.update_record(id, |r| {
            !std::mem::replace(&mut r.explicitly_disconnected, true)
        })?;
        let server = self.get_mut(id).expect("checked");
        server.sync.state_mut().set_explicitly_disconnected(true);
        server.status = HostStatus::from_state(server.sync.state());
        self.recovery.cancel(id);
        effects.push(Effect::Pause(id.clone()));
        Ok(effects)
    }

    pub fn reconnect(&mut self, id: &ServerId) -> Result<Vec<Effect>, String> {
        let was = self
            .get(id)
            .ok_or_else(|| unknown(id))?
            .record
            .explicitly_disconnected;
        let mut effects = self.update_record(id, |r| {
            std::mem::replace(&mut r.explicitly_disconnected, false)
        })?;
        let server = self.get_mut(id).expect("checked");
        server.sync.state_mut().set_explicitly_disconnected(false);
        server.failed = None;
        server.status = HostStatus::from_state(server.sync.state());
        effects.push(match was {
            true => Effect::Resume(id.clone()),
            false => Effect::Retry(id.clone()),
        });
        Ok(effects)
    }

    pub fn rename(&mut self, id: &ServerId, name: String) -> Result<Vec<Effect>, String> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err("A server needs a name".into());
        }
        if (self.servers.iter()).any(|s| s.record.id != *id && s.record.display_name == name) {
            return Err(format!("Another server is named {name}"));
        }
        self.update_record(id, |r| {
            std::mem::replace(&mut r.display_name, name.clone()) != name
        })
    }

    /// Forgets the server; refused while it has launches it hasn't decided
    /// on, unless `force`.
    pub fn remove(&mut self, id: &ServerId, force: bool) -> Result<Vec<Effect>, String> {
        let server = self.get(id).ok_or_else(|| unknown(id))?;
        let pending = server.record.pending_launches.len();
        if pending > 0 && !force {
            return Err(format!(
                "{} hasn't decided on {} yet",
                server.name(),
                rampant_view::fmt::plural(pending, "launch", "launches")
            ));
        }
        if let Some(why) = &self.load_error {
            return Err(format!("Couldn't remove the server: {why}"));
        }
        self.servers.retain(|s| s.record.id != *id);
        self.launches.forget_server(id);
        self.recovery.cancel(id);
        self.dirty = true;
        Ok(vec![Effect::Forget(id.clone()), self.save()])
    }

    /// Pins the server's new store and connects to it anew.
    pub fn re_pair(
        &mut self,
        id: &ServerId,
        store_id: String,
        remote_bin: Option<String>,
        force: bool,
    ) -> Result<Vec<Effect>, String> {
        let server = self.get(id).ok_or_else(|| unknown(id))?;
        let pending = server.record.pending_launches.len();
        if pending > 0 && !force {
            return Err(format!(
                "{} has {} its old store hasn't decided on",
                server.name(),
                rampant_view::fmt::plural(pending, "launch", "launches")
            ));
        }
        let at = (self.servers.iter())
            .position(|s| s.record.id == *id)
            .expect("checked");
        let mut record = self.servers[at].record.clone();
        record.store_id = store_id;
        if remote_bin.is_some() {
            record.remote_bin = remote_bin;
        }
        if force {
            record.pending_launches.clear();
        }
        record.explicitly_disconnected = false;
        record.last_activity_seq = 0;
        record.known_causes = None;
        self.launches.forget_server(id);
        self.recovery.cancel(id);
        let (server, started) = Server::new(record);
        self.servers[at] = server;
        self.dirty = true;
        let mut effects = vec![Effect::Forget(id.clone())];
        effects.extend(started);
        effects.push(self.save());
        Ok(effects)
    }

    pub fn toggle_fold(&mut self, host: &HostId) {
        // This machine's rows aren't folded away: they are the sidebar's.
        if let HostId::Remote(id) = host
            && let Some(server) = self.get_mut(id)
        {
            server.folded = !server.folded;
            self.dirty = true;
        }
    }

    /// Folds a project of a server's, or unfolds it.
    pub fn toggle_project(&mut self, id: &ServerId, project: &rampant_protocol::ProjectId) {
        if let Some(server) = self.get_mut(id) {
            server.folds.toggle_fold(project);
            self.dirty = true;
        }
    }

    pub fn hold(&mut self, id: &ServerId, topic: Topic) -> Vec<Effect> {
        let Some(server) = self.get_mut(id) else {
            return Vec::new();
        };
        server
            .sync
            .hold(topic)
            .map(|e| on(id, e))
            .into_iter()
            .collect()
    }

    pub fn release(&mut self, id: &ServerId, topic: &Topic) -> Vec<Effect> {
        let Some(server) = self.get_mut(id) else {
            return Vec::new();
        };
        let effects = server
            .sync
            .release(topic)
            .map(|e| on(id, e))
            .into_iter()
            .collect();
        server.rebuild();
        self.dirty = true;
        effects
    }

    /// The client subscribed the server's `topic` under `handle`.
    pub fn subscribed(
        &mut self,
        id: &ServerId,
        topic: Topic,
        handle: TopicHandle,
    ) -> Option<Effect> {
        match self.get_mut(id) {
            Some(server) => server.sync.subscribed(topic, handle).map(|e| on(id, e)),
            None => Some(Effect::Unsubscribe(id.clone(), handle)),
        }
    }

    /// The client sent a fetch of the server's as `fetch`.
    pub fn fetch_sent(&mut self, id: &ServerId, fetch: FetchId, why: Why) {
        if let Some(server) = self.get_mut(id) {
            server.fetches.insert(fetch, why);
        }
    }

    /// Applies one of the server's client's events; a desync resubscribes.
    pub fn apply(&mut self, id: &ServerId, event: rampant_client::Event) -> Option<Effect> {
        let server = self.get_mut(id)?;
        let Desync { handle, sub, .. } = server.sync.apply(event)?;
        Some(Effect::Resync {
            server: id.clone(),
            handle,
            sub,
        })
    }

    pub fn failed(&mut self, id: &ServerId, why: String) {
        if let Some(server) = self.get_mut(id) {
            server.failed = Some(why);
            self.dirty = true;
        }
    }

    /// Takes files to the server and brings its own here through
    /// `forwards`, its client's.
    pub fn set_forwards(
        &mut self,
        id: &ServerId,
        forwards: Option<Arc<dyn rampant_remote::ports::Forwards>>,
    ) {
        if let Some(server) = self.get_mut(id) {
            server.forwards = forwards;
        }
    }

    /// Attaches to the server's shells through `shims`' sockets here, in
    /// place of SSH.
    pub fn set_shims(&mut self, id: &ServerId, shims: Option<rampant_core::channel::ChannelPaths>) {
        if let Some(server) = self.get_mut(id) {
            server.shims = shims;
            self.dirty = true;
        }
    }

    pub fn set_ports(&mut self, id: &ServerId, ports: Vec<Forwarded>) {
        if let Some(server) = self.get_mut(id)
            && server.ports != ports
        {
            server.ports = ports;
            self.dirty = true;
        }
    }

    pub fn dismiss_away(&mut self, id: &ServerId) {
        if let Some(server) = self.get_mut(id) {
            server.away = None;
            self.dirty = true;
        }
    }

    /// Takes in what the servers' events changed since the last call.
    pub fn flush(&mut self, now: Instant) -> Flushed {
        let _ = now;
        let mut flushed = Flushed::default();
        for at in 0..self.servers.len() {
            let mut effects = Vec::new();
            let server = &mut self.servers[at];
            let id = server.record.id.clone();
            let (changes, topics) = server.sync.take_changes();
            if !topics.is_empty() {
                server.rebuild();
                self.dirty = true;
                flushed.news.push(super::News {
                    server: id.clone(),
                    what: super::on_server::What::Changed(topics.clone()),
                });
            }
            if !changes.browsers.is_empty() {
                flushed
                    .browsers
                    .push((id.clone(), changes.browsers.clone()));
            }
            if !server.listening.is_empty() && topics.contains(&Topic::Jobs {}) {
                effects.push(Effect::Listening(id.clone(), server.listening.clone()));
            }
            let status = HostStatus::from_state(server.sync.state());
            if status != server.status || changes.status {
                self.dirty = true;
            }
            let became_ready = status.is_ready() && !server.status.is_ready();
            server.status = status;
            let connection = server.sync.state().connection();
            if became_ready && server.ready_on != Some(connection) {
                server.ready_on = Some(connection);
                effects.extend(match server.record.last_synced_ms {
                    Some(_) => away::begin(&mut self.recovery, server),
                    None => away::mark(server),
                });
                effects.extend(launch::reconcile(&mut self.launches, server));
                let synced = rampant_view::sidebar::now_ms();
                server.record.last_synced_ms = Some(synced);
            }
            let mut save = became_ready;
            for (fetch, body) in changes.fetches {
                let server = &mut self.servers[at];
                let Some(why) = server.fetches.remove(&fetch) else {
                    continue;
                };
                let (more, changed) = self.fetched(at, fetch, why, body, &mut flushed);
                effects.extend(more);
                save |= changed;
            }
            for (action, result) in changes.acks {
                let server = &mut self.servers[at];
                match launch::acked(&mut self.launches, server, action, &result) {
                    Some(changed) => {
                        self.dirty = true;
                        save |= changed;
                    }
                    None => flushed.acks.push((action, result)),
                }
            }
            self.dirty |= launch::settle(&mut self.launches, &self.servers[at]);
            if save {
                effects.push(self.save());
            }
            if !effects.is_empty() {
                flushed.effects.push((id, effects));
            }
        }
        flushed
    }

    /// A fetch's result: what it brings, and whether the server's record
    /// changed.
    fn fetched(
        &mut self,
        at: usize,
        fetch: FetchId,
        why: Why,
        body: Result<FetchBody, FetchError>,
        flushed: &mut Flushed,
    ) -> (Vec<Effect>, bool) {
        self.dirty = true;
        let server = &mut self.servers[at];
        match why {
            Why::LaunchStatus(request) => (
                Vec::new(),
                launch::status(&mut self.launches, server, request, body),
            ),
            Why::Activity {
                generation,
                connection,
            } => {
                let (effects, said) =
                    away::page(&mut self.recovery, server, generation, connection, body);
                let changed = said.is_some() || effects.is_empty();
                flushed.messages.extend(said.map(|s| (Tone::Plain, s)));
                (effects, changed)
            }
            Why::ActivityMark => (Vec::new(), away::marked(server, body)),
            Why::View => {
                flushed.news.push(super::News {
                    server: server.record.id.clone(),
                    what: super::on_server::What::Fetched(fetch, body),
                });
                (Vec::new(), false)
            }
        }
    }

    /// The servers as views read them.
    pub fn listing(&self) -> Vec<Info> {
        // The release this build could install on a server.
        let ours = match &self.runner {
            Some(runner) => runner.release(),
            None => SshServerRunner::new(std::env::temp_dir()).release(),
        };
        (self.servers.iter())
            .map(|s| Info {
                record: s.record.clone(),
                status: s.status.clone(),
                outdated: (s.sync.state().daemon_build())
                    .is_some_and(|(id, seq)| is_outdated(id, seq, ours.as_ref())),
                failed: s.failed.clone(),
                ports: s.ports.clone(),
                listening: s.listening.clone(),
                shims: s.shims.clone(),
                projects: launch::projects(&s.model),
            })
            .collect()
    }
}

/// `chosen`, else SSH keeping its files in `env`'s channel's data folder.
pub(super) fn runner(chosen: Option<&Arc<dyn ServerRunner>>, env: &Env) -> Arc<dyn ServerRunner> {
    if let Some(runner) = chosen {
        return runner.clone();
    }
    let dir = (env.paths.as_ref()).map_or_else(std::env::temp_dir, |p| p.data_dir.clone());
    Arc::new(SshServerRunner::new(dir))
}

fn unknown(id: &ServerId) -> String {
    format!("No server {id} is registered")
}
