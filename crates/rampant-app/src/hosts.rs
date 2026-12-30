//! Multi-host registry and persistent remote server registrations.
//!
//! Every daemon the app talks to—the mandatory [`HostId::Local`] daemon and
//! zero or more [`HostId::Remote`] servers—owns its own [`SyncHub`],
//! [`Actions`], drafts, leases, connection/identity state, and workspace state.
//! Views capture a [`HostHandle`] when opened and keep routing through it even
//! after focus moves to another host.
//!
//! Remote registrations persist in [`SERVERS_FILE`] inside the local channel's
//! data directory, written atomically. Missing files mean zero remotes and are
//! not created during local-only startup. Malformed or unsupported files leave
//! local startup working and are never overwritten automatically.

use std::collections::BTreeMap;
#[cfg(test)]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Global, Subscription, Task, Window,
};
use rampant_client::Connector;
use rampant_client::ssh::{AliasRegistry, HostIdentity, SshConfig, SshConnector, SshHandle};
use rampant_client::tunnel::PortForwarder;
use rampant_core::channel::ChannelPaths;
use rampant_protocol::LaunchRequestId;

use crate::actions::Actions;
use crate::reconnect::Causes;
use crate::remote_ports::Forwards;
use crate::servers::{ServerRunner, SshServerRunner};
use crate::sync::SyncHub;

mod remote_update;
mod uninstall;

pub use rampant_remote::ServerId;
pub use rampant_remote::hosts::{
    FailedLaunch, HostId, HostStatus, Hosted, PendingLaunch, ServerRecord, ServersFile,
    in_use_text, local_display_name, local_name_in_text,
};
pub use remote_update::{RemoteUpdate, RemoteUpdatePhase, UpdateHint};
pub use uninstall::Uninstall;

/// Shared deadline when saving drafts across all hosts before closing.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Clonable capability binding a view or callback to exactly one host's
/// [`SyncHub`] and [`Actions`].
#[derive(Clone)]
pub struct HostHandle {
    id: HostId,
    hub: Entity<SyncHub>,
    actions: Entity<Actions>,
    revoked: Arc<AtomicBool>,
}

impl HostHandle {
    pub fn id(&self) -> &HostId {
        &self.id
    }

    pub fn hub(&self) -> &Entity<SyncHub> {
        &self.hub
    }

    pub fn actions(&self) -> &Entity<Actions> {
        &self.actions
    }

    /// Returns `true` after a remote host entry has been removed from the
    /// registry so stale async callbacks can drop without mutating anything.
    pub fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
}

/// One registered host daemon and all application-lifetime resources it owns.
pub struct HostEntry {
    handle: HostHandle,
    #[allow(dead_code)]
    channel: String,
    record: Option<ServerRecord>,
    ssh: Option<SshHandle>,
    config_error: Option<String>,
    last_connection: u64,
    last_status: HostStatus,
    /// Why connecting failed, as last told.
    last_error: Option<String>,
    /// The record's `known_causes` changed since they were written.
    causes_unsaved: bool,
    /// When its connection last ended in this run; Unix milliseconds.
    went_ms: Option<i64>,
    remote_update: RemoteUpdate,
    uninstall: Uninstall,
    /// Opens the server's ports on this machine; `None` for this one.
    forwards: Option<Arc<dyn Forwards>>,
    _subs: Vec<Subscription>,
}

impl HostEntry {
    /// Until when what the app shows of a server that is away was known to
    /// be so.
    pub fn known_until(&self) -> Option<i64> {
        self.went_ms
            .or_else(|| self.record.as_ref()?.last_synced_ms)
    }

    pub fn handle(&self) -> HostHandle {
        self.handle.clone()
    }

    #[allow(dead_code)]
    pub fn id(&self) -> &HostId {
        &self.handle.id
    }

    pub fn hub(&self) -> &Entity<SyncHub> {
        &self.handle.hub
    }

    #[allow(dead_code)]
    pub fn actions(&self) -> &Entity<Actions> {
        &self.handle.actions
    }

    #[allow(dead_code)]
    pub fn channel(&self) -> &str {
        &self.channel
    }

    pub fn record(&self) -> Option<&ServerRecord> {
        self.record.as_ref()
    }

    #[allow(dead_code)]
    pub fn ssh_handle(&self) -> Option<&SshHandle> {
        self.ssh.as_ref()
    }

    /// Why the server can't be connected to while its status is
    /// [`HostStatus::Unavailable`], if that is known.
    pub fn offline_reason(&self, cx: &App) -> Option<String> {
        if self.status(cx) != HostStatus::Unavailable {
            return None;
        }
        (self.config_error.as_deref())
            .or_else(|| self.handle.hub.read(cx).state().error())
            .map(str::to_owned)
    }

    pub fn status(&self, cx: &App) -> HostStatus {
        HostStatus::from_state(self.handle.hub.read(cx).state())
    }

    /// What opens the server's ports on this machine.
    pub fn forwards(&self) -> Option<Arc<dyn Forwards>> {
        self.forwards.clone()
    }

    /// What the registry is doing about the server's version.
    pub fn remote_update(&self) -> &RemoteUpdate {
        &self.remote_update
    }

    /// Where uninstalling Rampant from the server is.
    pub fn uninstall(&self) -> &Uninstall {
        &self.uninstall
    }

    fn end_forwards(&self) {
        if let Some(forwards) = &self.forwards {
            forwards.end();
        }
    }

    pub fn display_name(&self) -> &str {
        match &self.record {
            Some(record) => &record.display_name,
            None => local_display_name(),
        }
    }
}

/// Change events emitted by [`HostRegistry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostChange {
    Added(HostId),
    Removed(HostId),
    Updated(HostId),
    Replaced(HostId),
    Reconnected { host: HostId, connection: u64 },
}

impl EventEmitter<HostChange> for HostRegistry {}

struct GlobalHosts(Entity<HostRegistry>);

impl Global for GlobalHosts {}

/// Manages the mandatory [`HostId::Local`] entry and zero or more attached
/// [`HostId::Remote`] server entries.
pub struct HostRegistry {
    local: HostEntry,
    remotes: BTreeMap<ServerId, HostEntry>,
    store: Option<ServersFile>,
    /// Tracks pinned `(store_id, channel)` identities so aliases resolving to
    /// the same store are deduplicated.
    aliases: AliasRegistry,
    /// Reaches servers over SSH to update them; `None` updates nothing.
    server_runner: Option<Arc<dyn ServerRunner>>,
    /// The last remote update operation started, so a result of one the
    /// registry no longer awaits is dropped.
    next_update_op: u64,
    #[cfg(test)]
    offline: bool,
}

impl HostRegistry {
    /// Starts the local daemon connection, loads saved remote servers from
    /// `paths.data_dir/servers.json`, attaches each remote entry (paused if
    /// `explicitly_disconnected`), and installs the registry as a GPUI global.
    pub fn init(paths: ChannelPaths, cx: &mut App) -> Entity<Self> {
        let local_channel = paths.channel.to_string();
        let local_hub = SyncHub::start_local(paths.clone(), cx);
        let local_actions = Actions::start(HostId::Local, local_hub.clone(), cx);
        let mut store = ServersFile::new(&paths.data_dir);
        let saved = store.load();
        let registry = cx.new(|cx| {
            let local = build_entry(
                HostId::Local,
                local_channel,
                local_hub,
                local_actions,
                None,
                None,
                None,
                cx,
            );
            let mut this = Self {
                local,
                remotes: BTreeMap::new(),
                store: Some(store),
                aliases: AliasRegistry::new(),
                server_runner: Some(Arc::new(SshServerRunner::new(paths.data_dir.clone()))),
                next_update_op: 0,
                #[cfg(test)]
                offline: false,
            };
            for record in saved {
                this.attach_saved_remote(record, cx);
            }
            // When each server was last heard from is kept in memory only.
            cx.on_app_quit(|this: &mut Self, _| {
                let _ = this.persist();
                async {}
            })
            .detach();
            this
        });
        cx.set_global(GlobalHosts(registry.clone()));
        registry
    }

    /// Installs an offline local-only registry with no disk persistence, for
    /// deterministic GPUI tests.
    #[cfg(test)]
    pub fn init_offline(cx: &mut App) -> Entity<Self> {
        Self::init_offline_in(None, cx)
    }

    /// Installs an offline local-only registry backed by `store_dir`, for
    /// deterministic restart/recovery tests. Saved remotes stay offline with
    /// no background SSH threads.
    #[cfg(test)]
    pub fn init_offline_in_dir(store_dir: &Path, cx: &mut App) -> Entity<Self> {
        let hub = SyncHub::new_offline(HostId::Local, "test".to_owned(), cx);
        let actions = Actions::start(HostId::Local, hub.clone(), cx);
        let mut store = ServersFile::new(store_dir);
        let saved = store.load();
        let registry = cx.new(|cx| {
            let local = build_entry(
                HostId::Local,
                "test".to_owned(),
                hub,
                actions,
                None,
                None,
                None,
                cx,
            );
            let mut this = Self {
                local,
                remotes: BTreeMap::new(),
                store: Some(store),
                aliases: AliasRegistry::new(),
                server_runner: None,
                next_update_op: 0,
                offline: true,
            };
            for record in saved {
                let _ = this.attach_remote_offline(record, cx);
            }
            this
        });
        cx.set_global(GlobalHosts(registry.clone()));
        registry
    }

    /// Installs an offline local-only registry backed by `store_dir` with no
    /// background sync threads, for deterministic persistence tests.
    #[cfg(test)]
    pub(crate) fn init_offline_in(store_dir: Option<&Path>, cx: &mut App) -> Entity<Self> {
        let hub = SyncHub::new_offline(HostId::Local, "test".to_owned(), cx);
        let actions = Actions::start(HostId::Local, hub.clone(), cx);
        let mut store = store_dir.map(ServersFile::new);
        let saved = store.as_mut().map(ServersFile::load).unwrap_or_default();
        let registry = cx.new(|cx| {
            let local = build_entry(
                HostId::Local,
                "test".to_owned(),
                hub,
                actions,
                None,
                None,
                None,
                cx,
            );
            let mut this = Self {
                local,
                remotes: BTreeMap::new(),
                store,
                aliases: AliasRegistry::new(),
                server_runner: None,
                next_update_op: 0,
                offline: true,
            };
            for record in saved {
                let _ = this.attach_remote_offline(record, cx);
            }
            this
        });
        cx.set_global(GlobalHosts(registry.clone()));
        registry
    }

    /// Installs a registry using a caller-supplied local connector (no
    /// `servers.json` persistence unless backed by `store_dir`), for isolated
    /// multi-daemon tests.
    #[cfg(test)]
    pub fn init_with_connector(
        channel: String,
        connector: impl Connector,
        store_dir: Option<&Path>,
        cx: &mut App,
    ) -> Entity<Self> {
        let hub =
            SyncHub::start_with_connector(HostId::Local, channel.clone(), connector, false, cx);
        let actions = Actions::start(HostId::Local, hub.clone(), cx);
        let mut store = store_dir.map(ServersFile::new);
        let saved = store.as_mut().map(ServersFile::load).unwrap_or_default();
        let registry = cx.new(|cx| {
            let local = build_entry(HostId::Local, channel, hub, actions, None, None, None, cx);
            let mut this = Self {
                local,
                remotes: BTreeMap::new(),
                store,
                aliases: AliasRegistry::new(),
                server_runner: None,
                next_update_op: 0,
                offline: false,
            };
            for record in saved {
                this.attach_saved_remote(record, cx);
            }
            this
        });
        cx.set_global(GlobalHosts(registry.clone()));
        registry
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalHosts>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalHosts>().map(|g| g.0.clone())
    }

    pub fn local(&self) -> HostHandle {
        self.local.handle()
    }

    #[allow(dead_code)]
    pub fn local_entry(&self) -> &HostEntry {
        &self.local
    }

    pub fn get(&self, id: &HostId) -> Option<HostHandle> {
        self.entry(id).map(HostEntry::handle)
    }

    pub fn entry(&self, id: &HostId) -> Option<&HostEntry> {
        match id {
            HostId::Local => Some(&self.local),
            HostId::Remote(server_id) => self.remotes.get(server_id),
        }
    }

    /// Returns all host handles with [`HostId::Local`] first.
    pub fn handles(&self) -> Vec<HostHandle> {
        let mut out = Vec::with_capacity(1 + self.remotes.len());
        out.push(self.local.handle());
        out.extend(self.remotes.values().map(HostEntry::handle));
        out
    }

    /// Returns all host IDs with [`HostId::Local`] first.
    #[allow(dead_code)]
    pub fn host_ids(&self) -> Vec<HostId> {
        let mut out = Vec::with_capacity(1 + self.remotes.len());
        out.push(HostId::Local);
        out.extend(self.remotes.keys().cloned().map(HostId::Remote));
        out
    }

    #[allow(dead_code)]
    pub fn remotes(&self) -> impl Iterator<Item = (&ServerId, &HostEntry)> {
        self.remotes.iter()
    }

    #[allow(dead_code)]
    pub fn remote_count(&self) -> usize {
        self.remotes.len()
    }

    pub fn is_multi_host(&self) -> bool {
        !self.remotes.is_empty()
    }

    pub fn host_display_name<'a>(&'a self, id: &'a HostId) -> &'a str {
        if let Some(entry) = self.entry(id) {
            entry.display_name()
        } else {
            match id {
                HostId::Local => local_display_name(),
                HostId::Remote(srv) => srv.as_str(),
            }
        }
    }

    /// Updates the persisted `last_activity_seq` without emitting a
    /// `HostChange::Updated` redraw storm when only the cursor advanced.
    pub fn set_activity_cursor_quiet(&mut self, id: &ServerId, seq: u64) -> Result<(), String> {
        self.update_record(id, |rec| {
            rec.last_activity_seq = seq;
            Ok(true)
        })?;
        Ok(())
    }

    /// Records the latest fresh sync timestamp in memory without rewriting
    /// `servers.json` on every delta; persisted on reconnect and on quit.
    pub fn note_synced_in_memory(&mut self, id: &ServerId, timestamp_ms: i64) {
        if let Some(record) = self.remotes.get_mut(id).and_then(|e| e.record.as_mut()) {
            record.last_synced_ms = Some(timestamp_ms);
        }
    }

    /// Notes the causes for attention the app knows of now, in memory, and
    /// returns those it knew before.
    pub fn note_causes(&mut self, id: &ServerId, causes: Causes) -> Option<Causes> {
        let entry = self.remotes.get_mut(id)?;
        let known = &mut entry.record.as_mut()?.known_causes;
        let before = known.replace(causes);
        entry.causes_unsaved |= before != *known;
        before
    }

    /// Writes what the app knows of a server it is connected to: the causes
    /// noted, and its activity up to `seq`. An app that is killed has only
    /// what was written.
    pub fn save_known(&mut self, id: &ServerId, seq: Option<u64>) {
        let Some(entry) = self.remotes.get_mut(id) else {
            return;
        };
        let Some(record) = &mut entry.record else {
            return;
        };
        let seq = seq.unwrap_or(0).max(record.last_activity_seq);
        if !entry.causes_unsaved && seq == record.last_activity_seq {
            return;
        }
        record.last_activity_seq = seq;
        let failed = self.persist().is_err();
        if let Some(entry) = self.remotes.get_mut(id) {
            entry.causes_unsaved = failed;
        }
    }

    /// Returns `Some("on <host>")` when multi-host mode is active or `id` is
    /// remote, and `None` in local-only mode so zero-remote UI stays unchanged.
    #[allow(dead_code)]
    pub fn host_suffix(&self, id: &HostId) -> Option<String> {
        if self.is_multi_host() || !id.is_local() {
            Some(format!("on {}", self.host_display_name(id)))
        } else {
            None
        }
    }

    #[allow(dead_code)]
    pub fn pending_launches_for(&self, id: &ServerId) -> &[PendingLaunch] {
        self.remotes
            .get(id)
            .and_then(|e| e.record.as_ref())
            .map_or(&[], |r| r.pending_launches.as_slice())
    }

    #[allow(dead_code)]
    pub fn load_error(&self) -> Option<&str> {
        self.store.as_ref()?.corrupt_error()
    }

    /// Attaches a persisted remote server record using [`SshConnector`]. If
    /// the connector config is invalid, the entry stays dormant and reports
    /// `config_error` without blocking other hosts or discarding the record.
    fn attach_saved_remote(&mut self, record: ServerRecord, cx: &mut Context<Self>) {
        let id = record.id.clone();
        let host_id = HostId::Remote(id.clone());
        let channel = record.channel.clone();
        let paused = record.explicitly_disconnected;
        if let Some(identity) = record.identity() {
            let _ = self.aliases.register(record.destination.clone(), identity);
        }
        let (hub, ssh, config_error) = match SshConnector::new(record.ssh_config()) {
            Ok(connector) => {
                let ssh = connector.handle();
                let hub = SyncHub::start_with_connector(
                    host_id.clone(),
                    channel.clone(),
                    connector,
                    paused,
                    cx,
                );
                if paused {
                    hub.update(cx, |h, cx| h.set_explicitly_disconnected(true, cx));
                }
                (hub, Some(ssh), None)
            }
            Err(err) => {
                let hub = SyncHub::new_offline(host_id.clone(), channel.clone(), cx);
                if paused {
                    hub.update(cx, |h, cx| h.set_explicitly_disconnected(true, cx));
                }
                (hub, None, Some(err))
            }
        };
        let actions = Actions::start(host_id.clone(), hub.clone(), cx);
        let entry = build_entry(
            host_id,
            channel,
            hub,
            actions,
            Some(record),
            ssh,
            config_error,
            cx,
        );
        self.remotes.insert(id, entry);
    }

    /// Registers and attaches a new remote server via [`SshConnector`],
    /// rejecting duplicate IDs, unpinned identities, or duplicate pinned
    /// `(store_id, channel)` identities.
    #[allow(dead_code)]
    pub fn attach_remote_ssh(
        &mut self,
        record: ServerRecord,
        cx: &mut Context<Self>,
    ) -> Result<HostHandle, String> {
        rampant_client::bridge::validate_store_id(&record.store_id)
            .map_err(|e| format!("remote server requires a pinned store_id: {e}"))?;
        self.check_unique(&record)?;
        let connector = SshConnector::new(record.ssh_config())?;
        let ssh = connector.handle();
        self.insert_remote(record, Some(ssh), connector, cx)
    }

    /// Registers and attaches a remote server using a caller-supplied
    /// [`Connector`] (used by tests and custom transports).
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn attach_remote_with_connector(
        &mut self,
        record: ServerRecord,
        connector: impl Connector,
        cx: &mut Context<Self>,
    ) -> Result<HostHandle, String> {
        self.check_unique(&record)?;
        self.insert_remote(record, None, connector, cx)
    }

    /// Attaches an offline remote server entry with no background thread, for
    /// deterministic GPUI tests.
    #[cfg(test)]
    pub fn attach_remote_offline(
        &mut self,
        record: ServerRecord,
        cx: &mut Context<Self>,
    ) -> Result<HostHandle, String> {
        self.check_unique(&record)?;
        let id = record.id.clone();
        let host_id = HostId::Remote(id.clone());
        let channel = record.channel.clone();
        let paused = record.explicitly_disconnected;
        if let Some(identity) = record.identity() {
            let _ = self.aliases.register(record.destination.clone(), identity);
        }
        let hub = SyncHub::new_offline(host_id.clone(), channel.clone(), cx);
        if paused {
            hub.update(cx, |h, cx| h.set_explicitly_disconnected(true, cx));
        }
        let actions = Actions::start(host_id.clone(), hub.clone(), cx);
        let entry = build_entry(
            host_id.clone(),
            channel,
            hub,
            actions,
            Some(record),
            None,
            None,
            cx,
        );
        let handle = entry.handle();
        self.remotes.insert(id, entry);
        self.persist()?;
        cx.emit(HostChange::Added(host_id));
        cx.notify();
        Ok(handle)
    }

    fn check_unique(&self, record: &ServerRecord) -> Result<(), String> {
        if self.remotes.contains_key(&record.id) {
            return Err(format!("server {} is already registered", record.id));
        }
        if let Some(identity) = record.identity()
            && let Some(existing) = self.aliases.canonical_alias(&identity)
        {
            return Err(format!(
                "server identity ({}, {}) is already registered as {existing}",
                identity.store_id, identity.channel
            ));
        }
        Ok(())
    }

    fn insert_remote(
        &mut self,
        record: ServerRecord,
        ssh: Option<SshHandle>,
        connector: impl Connector,
        cx: &mut Context<Self>,
    ) -> Result<HostHandle, String> {
        let id = record.id.clone();
        let host_id = HostId::Remote(id.clone());
        let channel = record.channel.clone();
        let paused = record.explicitly_disconnected;
        let hub =
            SyncHub::start_with_connector(host_id.clone(), channel.clone(), connector, paused, cx);
        if paused {
            hub.update(cx, |h, cx| h.set_explicitly_disconnected(true, cx));
        }
        let actions = Actions::start(host_id.clone(), hub.clone(), cx);
        let entry = build_entry(
            host_id.clone(),
            channel,
            hub,
            actions,
            Some(record.clone()),
            ssh,
            None,
            cx,
        );
        let handle = entry.handle();
        if let Some(identity) = record.identity() {
            let _ = self.aliases.register(record.destination.clone(), identity);
        }
        self.remotes.insert(id.clone(), entry);
        if let Err(err) = self.persist() {
            self.remotes.remove(&id);
            self.rebuild_aliases();
            return Err(err);
        }
        cx.emit(HostChange::Added(host_id));
        cx.notify();
        Ok(handle)
    }

    /// Removes a remote registration, revoking its handle and pausing its
    /// transport. Local entries cannot be removed. Refuses while unresolved
    /// `pending_launches` exist so uncertain remote launches can still be
    /// reconciled after reconnect. Persists before mutating live state so a
    /// failed write never desynchronizes memory from disk.
    pub fn remove_remote(
        &mut self,
        id: &ServerId,
        cx: &mut Context<Self>,
    ) -> Result<Option<ServerRecord>, String> {
        self.remove_remote_inner(id, false, cx)
    }

    /// Explicitly forgets a remote registration and abandons any unresolved
    /// `pending_launches` tied to its old store. Only call after deliberate
    /// user confirmation (e.g. a wiped or permanently decommissioned server).
    pub fn remove_remote_force(
        &mut self,
        id: &ServerId,
        cx: &mut Context<Self>,
    ) -> Result<Option<ServerRecord>, String> {
        self.remove_remote_inner(id, true, cx)
    }

    fn remove_remote_inner(
        &mut self,
        id: &ServerId,
        abandon_pending_launches: bool,
        cx: &mut Context<Self>,
    ) -> Result<Option<ServerRecord>, String> {
        let Some(entry) = self.remotes.get(id) else {
            return Ok(None);
        };
        if !abandon_pending_launches
            && let Some(record) = &entry.record
            && !record.pending_launches.is_empty()
        {
            let count = record.pending_launches.len();
            let noun = if count == 1 { "launch" } else { "launches" };
            return Err(format!(
                "Can't forget {}: {count} pending {noun} must be resolved first.",
                record.display_name
            ));
        }
        let candidate = self.candidate_records(|r| r.id != *id, |_, _| {});
        self.persist_records(&candidate)?;
        let entry = self.remotes.remove(id).expect("checked contains_key");
        entry.handle.revoke();
        entry.end_forwards();
        entry.hub().update(cx, |hub, cx| {
            hub.set_explicitly_disconnected(true, cx);
            hub.pause();
        });
        self.rebuild_aliases();
        cx.emit(HostChange::Removed(HostId::Remote(id.clone())));
        cx.notify();
        Ok(entry.record)
    }

    /// Looks up a registered remote server by its pinned `(store_id, channel)`.
    pub fn find_by_identity(&self, identity: &HostIdentity) -> Option<(&ServerId, &HostEntry)> {
        self.remotes.iter().find(|(_, entry)| {
            entry.record().and_then(ServerRecord::identity).as_ref() == Some(identity)
        })
    }

    /// Renames a registered remote server without changing its pinned identity
    /// or SSH destination.
    pub fn rename_remote(
        &mut self,
        id: &ServerId,
        display_name: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let trimmed = display_name.trim();
        if trimmed.is_empty() {
            return Err("Display name must not be empty.".to_owned());
        }
        if !self.remotes.contains_key(id) {
            return Err(format!("unknown server {id}"));
        }
        let candidate = self.candidate_records(
            |_| true,
            |rid, rec| {
                if rid == id {
                    rec.display_name = trimmed.to_owned();
                }
            },
        );
        self.persist_records(&candidate)?;
        if let Some(record) = self.remotes.get_mut(id).and_then(|e| e.record.as_mut()) {
            record.display_name = trimmed.to_owned();
        }
        cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
        cx.notify();
        Ok(())
    }

    /// Explicitly re-pairs an existing server registration to a newly
    /// verified `store_id` (and optional remote binary path), replacing its
    /// SSH connector and resuming connection. Refuses while unresolved
    /// `pending_launches` belong to the old store identity.
    pub fn re_pair_remote(
        &mut self,
        id: &ServerId,
        new_store_id: String,
        new_remote_bin: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.re_pair_remote_inner(id, new_store_id, new_remote_bin, false, cx)
    }

    /// Explicitly re-pairs an existing server registration to a newly
    /// verified `store_id`, abandoning unresolved `pending_launches` from the
    /// old store. Only call after deliberate user confirmation.
    pub fn re_pair_remote_force(
        &mut self,
        id: &ServerId,
        new_store_id: String,
        new_remote_bin: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.re_pair_remote_inner(id, new_store_id, new_remote_bin, true, cx)
    }

    fn re_pair_remote_inner(
        &mut self,
        id: &ServerId,
        new_store_id: String,
        new_remote_bin: Option<String>,
        abandon_pending_launches: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        rampant_client::bridge::validate_store_id(&new_store_id)
            .map_err(|e| format!("invalid store_id: {e}"))?;
        let Some(existing) = self.remotes.get(id).and_then(|e| e.record.clone()) else {
            return Err(format!("unknown server {id}"));
        };
        if !abandon_pending_launches && !existing.pending_launches.is_empty() {
            let count = existing.pending_launches.len();
            let launches = if count == 1 {
                "launch belongs"
            } else {
                "launches belong"
            };
            return Err(format!(
                "Can't re-pair {}: {count} pending {launches} to the previous store identity.",
                existing.display_name
            ));
        }
        let new_identity = HostIdentity {
            store_id: new_store_id.clone(),
            channel: existing.channel.clone(),
        };
        if let Some((other_id, other_entry)) = self.find_by_identity(&new_identity)
            && other_id != id
        {
            return Err(format!(
                "that server identity is already registered as {}",
                other_entry.display_name()
            ));
        }
        let mut updated = existing;
        if updated.store_id != new_store_id {
            updated.failed_launches.clear();
        }
        updated.store_id = new_store_id;
        if abandon_pending_launches {
            updated.pending_launches.clear();
        }
        if new_remote_bin.is_some() {
            updated.remote_bin = new_remote_bin;
        }
        updated.last_activity_seq = 0;
        updated.last_synced_ms = None;
        updated.known_causes = None;
        updated.explicitly_disconnected = false;
        let connector = SshConnector::new(updated.ssh_config())?;
        let ssh = connector.handle();
        let candidate = self.candidate_records(
            |_| true,
            |rid, rec| {
                if rid == id {
                    *rec = updated.clone();
                }
            },
        );
        self.persist_records(&candidate)?;
        let old = self.remotes.remove(id).expect("checked contains_key");
        old.handle.revoke();
        // Another store may be another machine.
        old.end_forwards();
        old.hub().update(cx, |h, cx| {
            h.set_explicitly_disconnected(true, cx);
            h.pause();
        });
        let host_id = HostId::Remote(id.clone());
        #[cfg(test)]
        let hub = if self.offline {
            SyncHub::new_offline(host_id.clone(), updated.channel.clone(), cx)
        } else {
            SyncHub::start_with_connector(
                host_id.clone(),
                updated.channel.clone(),
                connector,
                false,
                cx,
            )
        };
        #[cfg(not(test))]
        let hub = SyncHub::start_with_connector(
            host_id.clone(),
            updated.channel.clone(),
            connector,
            false,
            cx,
        );
        let actions = Actions::start(host_id.clone(), hub.clone(), cx);
        let entry = build_entry(
            host_id.clone(),
            updated.channel.clone(),
            hub,
            actions,
            Some(updated),
            Some(ssh),
            None,
            cx,
        );
        self.remotes.insert(id.clone(), entry);
        self.rebuild_aliases();
        cx.emit(HostChange::Replaced(host_id));
        cx.notify();
        Ok(())
    }

    /// Explicitly disconnects a remote server and persists the choice so it
    /// stays offline across sleep, network changes, and restarts.
    pub fn disconnect_remote(
        &mut self,
        id: &ServerId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.update_record(id, |rec| {
            rec.explicitly_disconnected = true;
            Ok(true)
        })?;
        let hub = self
            .remotes
            .get(id)
            .expect("checked by update_record")
            .hub()
            .clone();
        hub.update(cx, |h, cx| {
            h.set_explicitly_disconnected(true, cx);
            h.pause();
        });
        if let Some(forwards) = self.remotes.get(id).and_then(HostEntry::forwards) {
            forwards.suspend();
        }
        cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
        cx.notify();
        Ok(())
    }

    /// Clears an explicit disconnect on a remote server and resumes connecting,
    /// or interrupts reconnect backoff immediately when the host dropped
    /// unexpectedly.
    pub fn reconnect_remote(
        &mut self,
        id: &ServerId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let was_explicit = self.update_record(id, |rec| {
            if !rec.explicitly_disconnected {
                return Ok(false);
            }
            rec.explicitly_disconnected = false;
            Ok(true)
        })?;
        let hub = self
            .remotes
            .get(id)
            .expect("checked by update_record")
            .hub()
            .clone();
        hub.update(cx, |h, cx| {
            h.set_explicitly_disconnected(false, cx);
            if was_explicit {
                h.resume();
            } else {
                h.retry(cx);
            }
        });
        // Ports open again once the server is known to be the right one.
        if hub.read(cx).state().identity_mismatch().is_none()
            && let Some(forwards) = self.remotes.get(id).and_then(HostEntry::forwards)
        {
            forwards.resume();
        }
        cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
        cx.notify();
        Ok(())
    }

    /// Persists a pending remote launch ID before sending the launch request.
    pub fn record_pending_launch(
        &mut self,
        id: &ServerId,
        launch: PendingLaunch,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.update_record(id, |rec| rec.add_pending_launch(launch))?;
        cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
        cx.notify();
        Ok(())
    }

    /// Removes a resolved pending remote launch ID and persists the update.
    pub fn resolve_pending_launch(
        &mut self,
        id: &ServerId,
        request_id: LaunchRequestId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.update_record(id, |rec| Ok(rec.resolve_pending_launch(request_id)))? {
            cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
            cx.notify();
        }
        Ok(())
    }

    /// Keeps a pending launch that ended without an agent, `reason` saying
    /// why unless the user canceled it, in place of its draft's last one.
    pub fn fail_pending_launch(
        &mut self,
        id: &ServerId,
        request_id: LaunchRequestId,
        reason: Option<String>,
        left: Option<rampant_protocol::LeftWorktree>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.update_record(id, |rec| {
            Ok(rec.fail_pending_launch(request_id, reason, left))
        })? {
            cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
            cx.notify();
        }
        Ok(())
    }

    /// Drops a failed launch that is no longer to be tried again.
    pub fn forget_failed_launch(
        &mut self,
        id: &ServerId,
        request_id: LaunchRequestId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.update_record(id, |rec| Ok(rec.forget_failed_launch(request_id)))? {
            cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
            cx.notify();
        }
        Ok(())
    }

    /// Marks a persisted pending launch as having a pending user cancellation
    /// so reconnects dispatch `CancelLaunch` even across app restarts.
    pub fn mark_pending_launch_cancel(
        &mut self,
        id: &ServerId,
        request_id: LaunchRequestId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.update_record(id, |rec| Ok(rec.mark_pending_launch_cancel(request_id)))? {
            cx.emit(HostChange::Updated(HostId::Remote(id.clone())));
            cx.notify();
        }
        Ok(())
    }

    /// Returns a verified [`SshConfig`] for opening a separate remote terminal
    /// stream to `id`. Returns `None` when revoked, explicitly disconnected,
    /// identity-mismatched, or missing a pinned `store_id`.
    pub fn remote_terminal_config(&self, id: &ServerId, cx: &App) -> Option<SshConfig> {
        let entry = self.remotes.get(id)?;
        if entry.handle.is_revoked() {
            return None;
        }
        let record = entry.record.as_ref()?;
        if record.explicitly_disconnected {
            return None;
        }
        let hub = entry.handle.hub.read(cx);
        if hub.state().explicitly_disconnected() || hub.state().identity_mismatch().is_some() {
            return None;
        }
        if record.store_id.is_empty() || record.channel.is_empty() {
            return None;
        }
        Some(record.ssh_config())
    }

    /// Puts `forwards` in place of what opens the server's ports.
    #[cfg(test)]
    pub fn set_forwards(&mut self, id: &ServerId, forwards: Arc<dyn Forwards>) {
        self.remotes.get_mut(id).expect("a server").forwards = Some(forwards);
    }

    /// Sends bridge-level wake probes on all connected remote SSH handles.
    pub fn probe_wake_all(&self) {
        for entry in self.remotes.values() {
            if entry
                .record
                .as_ref()
                .is_some_and(|r| r.explicitly_disconnected)
            {
                continue;
            }
            if let Some(ssh) = &entry.ssh {
                ssh.probe_wake();
            }
            if let Some(forwards) = &entry.forwards {
                forwards.probe();
            }
        }
    }

    /// Flushes and waits for drafts across every registered host.
    #[allow(dead_code)]
    pub fn save_all_drafts(cx: &mut App) -> Task<usize> {
        let Some(registry) = Self::try_global(cx) else {
            return Task::ready(0);
        };
        let handles = registry.read(cx).handles();
        let tasks: Vec<Task<usize>> = handles
            .into_iter()
            .map(|h| h.actions.update(cx, |a, cx| a.save_own_drafts(cx)))
            .collect();
        cx.spawn(async move |_| {
            let mut total = 0;
            for task in tasks {
                total += task.await;
            }
            total
        })
    }

    /// Flushes unsaved drafts on every remote host and returns whether any
    /// remote host still has unsaved edits or in-flight attachment imports.
    /// Used by self-restart, since [`crate::kept`] only persists local drafts.
    pub fn save_remote_drafts(cx: &mut App) -> bool {
        let Some(registry) = Self::try_global(cx) else {
            return false;
        };
        let handles = registry.read(cx).handles();
        let mut pending = false;
        for host in handles.iter().filter(|h| !h.id().is_local()) {
            pending |= host.actions.update(cx, |a, cx| {
                let unsaved = a.unsaved_count() > 0 || a.any_importing();
                if unsaved {
                    a.flush_all_drafts(cx);
                }
                unsaved
            });
        }
        pending
    }

    /// Coordinates window close across all registered hosts in two phases:
    /// 1. Flush drafts on every host concurrently and wait until all connected
    ///    hosts settle (or `CLOSE_WAIT` expires) without discarding blank tabs.
    /// 2. Check aggregate unsaved counts across every host. If any host holds
    ///    close, surface one visible warning and return without discarding any
    ///    host's untouched tabs. Only when closing is approved dispatch
    ///    `DiscardUntouched` to connected non-revoked hosts.
    pub fn window_should_close(window: &mut Window, cx: &mut App) -> bool {
        let Some(registry) = Self::try_global(cx) else {
            return true;
        };
        let mut entries: Vec<(HostHandle, String)> = {
            let r = registry.read(cx);
            r.handles()
                .into_iter()
                .map(|h| {
                    let name = r
                        .entry(h.id())
                        .map_or_else(|| h.id().to_string(), |e| e.display_name().to_owned());
                    (h, name)
                })
                .collect()
        };
        let all_handles: Vec<HostHandle> = entries.iter().map(|(h, _)| h.clone()).collect();
        // A local rampantd that refused the app takes no drafts: save local
        // drafts and typed content to disk for the next process, leaving only
        // remote hosts (if any) to flush or hold.
        let superseded = SyncHub::try_global(cx).is_some_and(|h| h.read(cx).state().superseded());
        if superseded {
            let views = crate::shell::typed_in(window, cx);
            match crate::kept::save_closing(views, cx) {
                Ok(()) => entries.retain(|(h, _)| !h.id().is_local()),
                Err(err) => eprintln!("rampant-app: keep unsaved drafts: {err}"),
            }
        }
        if entries.is_empty() {
            return true;
        }
        if entries.len() == 1 && entries[0].0.id().is_local() {
            return Actions::window_should_close_for(&entries[0].0.actions, window, cx);
        }
        let mut any_connected = false;
        let mut any_closing = false;
        for (h, _) in &entries {
            h.actions.update(cx, |a, cx| {
                if a.is_closing() {
                    any_closing = true;
                } else {
                    a.flush_all_drafts(cx);
                    if a.is_connected(cx) {
                        any_connected = true;
                    }
                }
            });
        }
        if any_closing {
            return false;
        }
        if !any_connected {
            return Self::decide_close(&entries, &all_handles, cx);
        }
        let handle = window.window_handle();
        for (h, _) in &entries {
            h.actions.update(cx, |a, _| a.set_closing(true));
        }
        cx.spawn(async move |cx| {
            let deadline = Instant::now() + CLOSE_WAIT;
            // Phase 1: wait for drafts/imports to settle without discarding tabs.
            while Instant::now() < deadline {
                let all_settled = cx.update(|cx| {
                    entries.iter().all(|(h, _)| {
                        h.is_revoked()
                            || h.actions
                                .read_with(cx, |a, cx| !a.is_connected(cx) || a.is_settled())
                    })
                });
                if all_settled {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
            }
            // Phase 2: decide across all hosts before any host discards tabs.
            let approved = cx.update(|cx| Self::decide_close(&entries, &all_handles, cx));
            if approved {
                // Phase 3: dispatch DiscardUntouched to connected non-revoked hosts.
                while Instant::now() < deadline {
                    let all_discarded = cx.update(|cx| {
                        let mut done = true;
                        for (h, _) in &entries {
                            if !h.is_revoked() {
                                done &= h.actions.update(cx, |a, cx| a.send_discard_untouched(cx));
                            }
                        }
                        done
                    });
                    if all_discarded {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                }
            }
            cx.update(|cx| {
                for (h, _) in &entries {
                    h.actions.update(cx, |a, cx| {
                        a.finish_closing();
                        cx.notify();
                    });
                }
            });
            if approved {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        })
        .detach();
        false
    }

    fn decide_close(
        entries: &[(HostHandle, String)],
        notify_handles: &[HostHandle],
        cx: &mut App,
    ) -> bool {
        let mut total_unsaved = 0usize;
        let mut affected = Vec::new();
        let mut any_held = false;
        let mut any_unreachable = false;
        for (h, name) in entries {
            if h.is_revoked() {
                continue;
            }
            let (unsaved, held, connected) = h.actions.read_with(cx, |a, cx| {
                (a.unsaved_count(), a.has_close_hold(), a.is_connected(cx))
            });
            if unsaved > 0 {
                total_unsaved += unsaved;
                affected.push(name.clone());
                if !connected {
                    any_unreachable = true;
                }
            }
            any_held |= held;
        }
        if total_unsaved == 0 || any_held {
            return true;
        }
        let msg =
            rampant_remote::hosts::unsaved_drafts_text(total_unsaved, any_unreachable, &affected);
        for h in notify_handles {
            if !h.is_revoked() {
                h.actions
                    .update(cx, |a, cx| a.set_close_hold(Some(msg.clone()), cx));
            }
        }
        false
    }

    /// Transactionally edits one remote server's persisted record: clones once,
    /// applies `edit`, persists the resulting candidate set if `edit` returns
    /// `Ok(true)`, and commits that exact persisted record into `self.remotes`.
    /// Leaves live state untouched if persistence fails or `edit` returns
    /// `Ok(false)` / `Err(_)`.
    fn update_record(
        &mut self,
        id: &ServerId,
        edit: impl FnOnce(&mut ServerRecord) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let Some(entry) = self.remotes.get(id) else {
            return Err(format!("unknown server {id}"));
        };
        let Some(mut updated) = entry.record.clone() else {
            return Err(format!("missing registration record for {id}"));
        };
        if !edit(&mut updated)? {
            return Ok(false);
        }
        let candidate: Vec<ServerRecord> = self
            .remotes
            .iter()
            .filter_map(|(rid, e)| {
                if rid == id {
                    Some(updated.clone())
                } else {
                    e.record.clone()
                }
            })
            .collect();
        self.persist_records(&candidate)?;
        if let Some(entry) = self.remotes.get_mut(id) {
            entry.record = Some(updated);
        }
        Ok(true)
    }

    fn candidate_records(
        &self,
        keep: impl Fn(&ServerRecord) -> bool,
        mut edit: impl FnMut(&ServerId, &mut ServerRecord),
    ) -> Vec<ServerRecord> {
        self.remotes
            .iter()
            .filter_map(|(id, entry)| {
                let mut rec = entry.record.clone()?;
                if !keep(&rec) {
                    return None;
                }
                edit(id, &mut rec);
                Some(rec)
            })
            .collect()
    }

    fn persist_records(&self, records: &[ServerRecord]) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        store.save(records)
    }

    fn persist(&self) -> Result<(), String> {
        let records: Vec<ServerRecord> = self
            .remotes
            .values()
            .filter_map(|e| e.record.clone())
            .collect();
        self.persist_records(&records)
    }

    fn rebuild_aliases(&mut self) {
        self.aliases = AliasRegistry::new();
        for entry in self.remotes.values() {
            if let Some(record) = &entry.record
                && let Some(identity) = record.identity()
            {
                let _ = self.aliases.register(record.destination.clone(), identity);
            }
        }
    }

    fn hub_observed(&mut self, host: &HostId, cx: &mut Context<Self>) {
        let Some(entry) = (match host {
            HostId::Local => Some(&mut self.local),
            HostId::Remote(id) => self.remotes.get_mut(id),
        }) else {
            return;
        };
        let explicit = entry
            .record
            .as_ref()
            .is_some_and(|r| r.explicitly_disconnected);
        let (status, connection, error) = {
            let hub = entry.hub().read(cx);
            let state = hub.state();
            let error = state.error().map(str::to_owned);
            (
                HostStatus::from_state(hub.state()),
                state.connection(),
                error,
            )
        };
        let error_changed = error != entry.last_error;
        entry.last_error = error;
        let reconnected =
            !explicit && connection != entry.last_connection && connection > 0 && status.is_ready();
        let status_changed = status != entry.last_status;
        let previous = std::mem::replace(&mut entry.last_status, status.clone());
        if previous.is_ready() && !status.is_ready() {
            entry.went_ms = Some(crate::sidebar::now_ms());
        }
        if status_changed && let Some(forwards) = &entry.forwards {
            let mismatch = |status: &HostStatus| matches!(status, HostStatus::IdentityMismatch(_));
            if mismatch(&status) {
                forwards.suspend();
            } else if mismatch(&previous) && !explicit {
                forwards.resume();
            }
        }
        if reconnected {
            entry.last_connection = connection;
            // The server is back: its ports needn't wait their turn.
            if let Some(forwards) = &entry.forwards {
                forwards.retry();
            }
            if let Some(record) = &mut entry.record {
                record.last_synced_ms = Some(chrono::Utc::now().timestamp_millis());
                let _ = self.persist();
            }
            cx.emit(HostChange::Reconnected {
                host: host.clone(),
                connection,
            });
            cx.notify();
        } else if status_changed || error_changed {
            cx.emit(HostChange::Updated(host.clone()));
            cx.notify();
        }
        // A connection replaced at once leaves the status as it was.
        if (status_changed || reconnected)
            && let HostId::Remote(id) = host
        {
            self.remote_status_changed(id, &previous, &status, cx);
        }
    }
}

/// The servers whose ports are forwarded to this machine.
#[derive(Default)]
struct Forwarding(rampant_client::tunnel::Servers);

impl Global for Forwarding {}

#[allow(clippy::too_many_arguments)]
fn build_entry(
    host_id: HostId,
    channel: String,
    hub: Entity<SyncHub>,
    actions: Entity<Actions>,
    record: Option<ServerRecord>,
    ssh: Option<SshHandle>,
    config_error: Option<String>,
    cx: &mut Context<HostRegistry>,
) -> HostEntry {
    let last_status = HostStatus::from_state(hub.read(cx).state());
    let last_connection = hub.read(cx).state().connection();
    let forwards = record.as_ref().map(|record| {
        let servers = &cx.default_global::<Forwarding>().0;
        let forwards = PortForwarder::among(record.ssh_config(), servers);
        if record.explicitly_disconnected {
            forwards.suspend();
        }
        Arc::new(forwards) as Arc<dyn Forwards>
    });
    let observe_id = host_id.clone();
    let sub = cx.observe(&hub, move |this, _, cx| {
        this.hub_observed(&observe_id, cx);
    });
    HostEntry {
        handle: HostHandle {
            id: host_id,
            hub,
            actions,
            revoked: Arc::new(AtomicBool::new(false)),
        },
        channel,
        record,
        ssh,
        config_error,
        last_connection,
        last_status,
        last_error: None,
        causes_unsaved: false,
        went_ms: None,
        remote_update: RemoteUpdate::default(),
        uninstall: Uninstall::default(),
        forwards,
        _subs: vec![sub],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    use rampant_client::{ConnState, IdentityMismatch};
    use rampant_model::ActionId;
    use rampant_remote::hosts::SERVERS_FILE;

    fn make_record(id: &str, name: &str, dest: &str, store: &str, channel: &str) -> ServerRecord {
        ServerRecord::new(ServerId::parse(id).unwrap(), name, dest, store, channel)
    }

    #[gpui::test]
    fn transactional_persistence_leaves_memory_intact_on_corrupt_file(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SERVERS_FILE);
        let reg = cx.update(|cx| {
            let hub = SyncHub::new_offline(HostId::Local, "test".into(), cx);
            let actions = Actions::start(HostId::Local, hub.clone(), cx);
            let mut store = ServersFile::new(dir.path());
            let _ = store.load();
            cx.new(|cx| {
                let local = build_entry(
                    HostId::Local,
                    "test".into(),
                    hub,
                    actions,
                    None,
                    None,
                    None,
                    cx,
                );
                HostRegistry {
                    local,
                    remotes: BTreeMap::new(),
                    store: Some(store),
                    aliases: AliasRegistry::new(),
                    server_runner: None,
                    next_update_op: 0,
                    offline: true,
                }
            })
        });
        let rec = make_record("srv-tx", "Build", "build", "store-tx", "stable");
        let srv_id = rec.id.clone();
        let handle = reg.update(cx, |r, cx| r.attach_remote_offline(rec, cx).unwrap());

        // Corrupt the on-disk file and reload the store's error state.
        let garbage = "{corrupt";
        std::fs::write(&path, garbage).unwrap();
        reg.update(cx, |r, _| {
            if let Some(store) = &mut r.store {
                let _ = store.load();
            }
        });

        reg.update(cx, |r, cx| {
            assert!(r.disconnect_remote(&srv_id, cx).is_err());
            assert!(r.set_activity_cursor_quiet(&srv_id, 99).is_err());
            assert!(r.remove_remote(&srv_id, cx).is_err());
        });
        assert!(!handle.is_revoked());
        assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 1);
        assert!(!reg.read_with(cx, |r, _| {
            r.entry(&HostId::Remote(srv_id.clone()))
                .unwrap()
                .record()
                .unwrap()
                .explicitly_disconnected
        }));
        assert_eq!(
            reg.read_with(cx, |r, _| {
                r.entry(&HostId::Remote(srv_id))
                    .unwrap()
                    .record()
                    .unwrap()
                    .last_activity_seq
            }),
            0
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), garbage);
    }

    #[gpui::test]
    fn registry_persists_disconnect_pending_launches_and_identity_mismatch(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let reg = cx.update(|cx| {
            let hub = SyncHub::new_offline(HostId::Local, "test".into(), cx);
            let actions = Actions::start(HostId::Local, hub.clone(), cx);
            let mut store = ServersFile::new(dir.path());
            let _ = store.load();
            cx.new(|cx| {
                let local = build_entry(
                    HostId::Local,
                    "test".into(),
                    hub,
                    actions,
                    None,
                    None,
                    None,
                    cx,
                );
                HostRegistry {
                    local,
                    remotes: BTreeMap::new(),
                    store: Some(store),
                    aliases: AliasRegistry::new(),
                    server_runner: None,
                    next_update_op: 0,
                    offline: true,
                }
            })
        });

        let rec = make_record("srv-build", "Build", "build", "store-build", "stable");
        let srv_id = rec.id.clone();
        let handle = reg.update(cx, |reg, cx| reg.attach_remote_offline(rec, cx).unwrap());
        assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 1);

        // Duplicate pinned identity is rejected.
        let dup = make_record("srv-other", "Other", "build-alias", "store-build", "stable");
        reg.update(cx, |reg, cx| {
            assert!(reg.attach_remote_offline(dup, cx).is_err());
        });

        // Explicit disconnect flips hub state immediately and persists.
        reg.update(cx, |reg, cx| reg.disconnect_remote(&srv_id, cx).unwrap());
        cx.run_until_parked();
        assert_eq!(
            reg.read_with(cx, |r, cx| r
                .entry(&HostId::Remote(srv_id.clone()))
                .unwrap()
                .status(cx)),
            HostStatus::ExplicitlyDisconnected
        );
        let reloaded = ServersFile::new(dir.path()).load();
        assert!(reloaded[0].explicitly_disconnected);

        // Pending launch persists and resolves cleanly.
        let launch_id = LaunchRequestId(rampant_client::new_action_id());
        reg.update(cx, |reg, cx| {
            reg.record_pending_launch(
                &srv_id,
                PendingLaunch {
                    request_id: launch_id,
                    project: "p1".into(),
                    branch: Some("fix".into()),
                    created_at_ms: 100,
                    label: None,
                    origin_host: None,
                    origin_session: None,
                    cancel_requested: false,
                    choice: None,
                },
                cx,
            )
            .unwrap();
        });
        assert_eq!(
            ServersFile::new(dir.path()).load()[0]
                .pending_launches
                .len(),
            1
        );
        reg.update(cx, |reg, cx| {
            reg.resolve_pending_launch(&srv_id, launch_id, cx).unwrap();
        });
        assert!(
            ServersFile::new(dir.path()).load()[0]
                .pending_launches
                .is_empty()
        );

        // Identity mismatch surfaces as HostStatus::IdentityMismatch.
        reg.update(cx, |reg, cx| reg.reconnect_remote(&srv_id, cx).unwrap());
        handle.hub().update(cx, |hub, cx| {
            hub.apply_events(
                vec![rampant_client::Event::IdentityChanged(
                    IdentityMismatch::StoreChanged {
                        expected: "store-build".into(),
                        actual: "store-evil".into(),
                    },
                )],
                cx,
            );
        });
        cx.run_until_parked();
        assert!(matches!(
            reg.read_with(cx, |r, cx| r
                .entry(&HostId::Remote(srv_id.clone()))
                .unwrap()
                .status(cx)),
            HostStatus::IdentityMismatch(_)
        ));
        assert!(!handle.hub().read_with(cx, |h, _| h.state().can_act()));

        // Removing revokes handle.
        reg.update(cx, |reg, cx| reg.remove_remote(&srv_id, cx).unwrap());
        assert!(handle.is_revoked());
        assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 0);
    }

    mod multi_daemon {
        use super::*;
        use std::io::BufReader;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use std::thread;

        use rampant_core::channel::{Channel, ChannelPaths};
        use rampant_core::ipc::IpcStream;
        use rampant_model::{InstanceId, RequestId, SessionId};
        use rampant_protocol::layout::{
            Binding, LayoutRev, Node, Window as LayoutWindow, WorkspaceSelection, WorktreeLayout,
        };
        use rampant_protocol::{
            ActResult, Action, ClientMsg, DaemonPhase, DraftRev, FetchError, ProjectId, Row,
            ServerMsg, SessionStatus, Topic, TopicSnapshot, WorktreeRef, wire,
        };

        struct FakeDaemonState {
            store_id: String,
            session_id: SessionId,
            project_id: ProjectId,
            worktree_path: String,
            title: String,
            actions: Vec<(ActionId, Action)>,
            drop_next_send: bool,
            dropped_once: bool,
            connections: usize,
        }

        struct FakeDaemon {
            state: Arc<Mutex<FakeDaemonState>>,
            online: Arc<AtomicBool>,
            stop: Arc<AtomicBool>,
            attempts: Arc<AtomicUsize>,
        }

        impl FakeDaemon {
            fn new(
                store_id: &str,
                session_id: SessionId,
                project_id: ProjectId,
                worktree_path: &str,
                title: &str,
                online: bool,
            ) -> Self {
                Self {
                    state: Arc::new(Mutex::new(FakeDaemonState {
                        store_id: store_id.to_owned(),
                        session_id,
                        project_id,
                        worktree_path: worktree_path.to_owned(),
                        title: title.to_owned(),
                        actions: Vec::new(),
                        drop_next_send: false,
                        dropped_once: false,
                        connections: 0,
                    })),
                    online: Arc::new(AtomicBool::new(online)),
                    stop: Arc::new(AtomicBool::new(false)),
                    attempts: Arc::new(AtomicUsize::new(0)),
                }
            }

            fn connector(&self) -> impl Connector {
                let state = self.state.clone();
                let online = self.online.clone();
                let stop = self.stop.clone();
                let attempts = self.attempts.clone();
                move || {
                    attempts.fetch_add(1, Ordering::Relaxed);
                    if !online.load(Ordering::Acquire) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionRefused,
                            "daemon unavailable",
                        ));
                    }
                    let (client, server) = IpcStream::pair()?;
                    let state = state.clone();
                    let stop = stop.clone();
                    thread::spawn(move || serve_fake_daemon(server, state, stop));
                    Ok(client)
                }
            }

            fn actions(&self) -> Vec<(ActionId, Action)> {
                self.state.lock().unwrap().actions.clone()
            }

            fn set_drop_next_send(&self, drop: bool) {
                self.state.lock().unwrap().drop_next_send = drop;
            }
        }

        impl Drop for FakeDaemon {
            fn drop(&mut self) {
                self.stop.store(true, Ordering::Release);
            }
        }

        fn seed_index_rows(state: &FakeDaemonState) -> Vec<Row> {
            use crate::sidebar::model::tests as st;
            let project_row = st::project(&state.project_id.0, "Shared", &state.worktree_path);
            let worktree_row = st::worktree(
                &state.project_id.0,
                &state.worktree_path,
                Some("main"),
                true,
            );
            let mut session_row = st::session(
                1,
                &state.worktree_path,
                Some(&state.project_id.0),
                SessionStatus::Idle {},
            );
            if let Row::Session(ref mut s) = session_row {
                s.id = state.session_id;
                s.title = Some(state.title.clone());
            }
            vec![project_row, worktree_row, session_row]
        }

        fn serve_fake_daemon(
            stream: IpcStream,
            state: Arc<Mutex<FakeDaemonState>>,
            stop: Arc<AtomicBool>,
        ) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let mut reader = BufReader::new(stream);
            let mut welcomed = false;
            while !stop.load(Ordering::Acquire) {
                let msg = match wire::read::<ClientMsg>(&mut reader) {
                    Ok(Some(m)) => m,
                    Ok(None) => return,
                    Err(wire::Error::Io(ref e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => return,
                };
                match msg {
                    ClientMsg::Hello { .. } if !welcomed => {
                        welcomed = true;
                        let store_id = {
                            let mut st = state.lock().unwrap();
                            st.connections += 1;
                            st.store_id.clone()
                        };
                        let welcome = ServerMsg::Welcome {
                            protocol: rampant_protocol::PROTOCOL,
                            instance: InstanceId(rampant_client::new_action_id().0),
                            build_id: rampant_build::BUILD_ID.to_owned(),
                            build_seq: rampant_build::BUILD_SEQ,
                            projection_epoch: 1,
                            phase: DaemonPhase::Ready {},
                            store_id,
                        };
                        if wire::write(&mut writer, &welcome).is_err() {
                            return;
                        }
                        if wire::write(&mut writer, &ServerMsg::DaemonReady {}).is_err() {
                            return;
                        }
                    }
                    ClientMsg::Subscribe { sub, topic } => {
                        let body = {
                            let st = state.lock().unwrap();
                            match topic {
                                Topic::Index {} => TopicSnapshot::Index {
                                    rows: seed_index_rows(&st),
                                },
                                Topic::Workspace {} => {
                                    let wt_ref = WorktreeRef {
                                        project: st.project_id.clone(),
                                        path: st.worktree_path.clone(),
                                    };
                                    let mut layout =
                                        WorktreeLayout::new(wt_ref.clone(), LayoutRev(1));
                                    let win_id =
                                        rampant_model::WindowId(rampant_client::new_action_id().0);
                                    let pane_id =
                                        rampant_model::PaneId(rampant_client::new_action_id().0);
                                    layout.windows.push(LayoutWindow {
                                        id: win_id,
                                        name: None,
                                        root: Node::leaf(
                                            pane_id,
                                            Binding::Agent {
                                                session: st.session_id,
                                            },
                                        ),
                                        selected: pane_id,
                                        zoomed: false,
                                    });
                                    layout.active = Some(win_id);
                                    TopicSnapshot::Workspace {
                                        sidebar_projects: vec![st.project_id.clone()],
                                        rows: vec![
                                            Row::WorkspaceSelection(WorkspaceSelection {
                                                worktree: Some(wt_ref),
                                                rev: LayoutRev(1),
                                            }),
                                            Row::WorktreeLayout(layout),
                                        ],
                                        ui_state: None,
                                        display: None,
                                        profile: None,
                                        config: None,
                                    }
                                }
                                Topic::Jobs {} => TopicSnapshot::Jobs {
                                    snapshot: Box::new(rampant_protocol::JobsSnapshot {
                                        sampled_at_ms: 0,
                                        host: rampant_protocol::Host::default(),
                                        daemon_footprint: None,
                                        jobs: Vec::new(),
                                        removed: Vec::new(),
                                    }),
                                },
                                _ => continue,
                            }
                        };
                        if wire::write(&mut writer, &ServerMsg::Snapshot { sub, seq: 0, body })
                            .is_err()
                        {
                            return;
                        }
                    }
                    ClientMsg::Fetch { req, .. } => {
                        let _ = wire::write(
                            &mut writer,
                            &ServerMsg::FetchResult {
                                req,
                                body: Err(FetchError::NotFound {}),
                            },
                        );
                    }
                    ClientMsg::Act { action_id, action } => {
                        let (should_drop, draft_rev) = {
                            let mut st = state.lock().unwrap();
                            st.actions.push((action_id, action.clone()));
                            let drop_now = if matches!(action, Action::Send { .. })
                                && st.drop_next_send
                                && !st.dropped_once
                            {
                                st.drop_next_send = false;
                                st.dropped_once = true;
                                true
                            } else {
                                false
                            };
                            let rev =
                                matches!(action, Action::SetDraft { .. }).then_some(DraftRev(2));
                            (drop_now, rev)
                        };
                        if should_drop {
                            // Simulate lost response after server accepted the send.
                            return;
                        }
                        let _ = wire::write(
                            &mut writer,
                            &ServerMsg::Ack {
                                action_id,
                                result: ActResult::Done {
                                    created: None,
                                    draft_rev,
                                },
                            },
                        );
                    }
                    ClientMsg::Hello { .. }
                    | ClientMsg::Unsubscribe { .. }
                    | ClientMsg::LoadOlder { .. }
                    | ClientMsg::ShutdownForUpgrade { .. }
                    | ClientMsg::Ctl { .. }
                    | ClientMsg::Focused {}
                    | ClientMsg::StatusFocus { .. }
                    | ClientMsg::WatchJobs { .. }
                    | ClientMsg::Showing { .. }
                    | ClientMsg::BrowserReply { .. } => {}
                }
            }
        }

        fn shared_ids() -> (SessionId, ProjectId, &'static str, &'static str) {
            (
                "01JEB6Q8Z3M4N5P6Q7R8S9T001".parse().unwrap(),
                ProjectId("shared-project".into()),
                "/shared/worktree",
                "Shared task",
            )
        }

        #[test]
        fn real_wire_lost_send_replays_once_on_original_daemon_only() {
            let (session_id, project_id, path, title) = shared_ids();
            let daemon_a =
                FakeDaemon::new("store-a", session_id, project_id.clone(), path, title, true);
            let daemon_b = FakeDaemon::new("store-b", session_id, project_id, path, title, true);
            let cfg = |ch: &str| rampant_client::Config {
                channel: ch.to_owned(),
                kind: rampant_protocol::ClientKind::App,
                build_id: rampant_build::BUILD_ID.to_owned(),
                build_seq: rampant_build::BUILD_SEQ,
            };
            let (client_a, events_a) =
                rampant_client::Client::start(cfg("test-a"), daemon_a.connector());
            let (_client_b, events_b) =
                rampant_client::Client::start(cfg("test-b"), daemon_b.connector());

            let wait_ready = |events: &rampant_client::Events| {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if let Ok(rampant_client::Event::State(ConnState::Ready)) =
                        events.recv_timeout(Duration::from_millis(50))
                    {
                        return;
                    }
                }
                panic!("daemon did not reach Ready");
            };
            wait_ready(&events_a);
            wait_ready(&events_b);

            // Drop socket after accepting Send before writing Ack.
            daemon_a.set_drop_next_send(true);
            let send_id = client_a.act(Action::Send {
                session: session_id,
                text: "hello host A".into(),
                attachments: Vec::new(),
                mode: rampant_protocol::SendMode::Queue,
                consumes_draft_rev: None,
                from: None,
                no_report: false,
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut acked = false;
            while Instant::now() < deadline {
                if let Ok(rampant_client::Event::Ack { action_id, .. }) =
                    events_a.recv_timeout(Duration::from_millis(50))
                    && action_id == send_id
                {
                    acked = true;
                    break;
                }
            }
            assert!(acked, "replayed send was never acknowledged by daemon A");
            let sends_a: Vec<_> = daemon_a
                .actions()
                .into_iter()
                .filter(|(_, a)| matches!(a, Action::Send { .. }))
                .collect();
            assert!(sends_a.len() >= 2, "expected initial attempt plus replay");
            let unique_a: HashSet<_> = sends_a.into_iter().map(|(id, _)| id).collect();
            assert_eq!(unique_a.len(), 1, "send must keep one logical ActionId");
            assert!(unique_a.contains(&send_id));
            assert!(
                daemon_b.actions().is_empty(),
                "daemon B must never receive daemon A's replayed send"
            );
        }

        #[test]
        fn real_wire_unavailable_daemon_does_not_block_other_host() {
            let (session_id, project_id, path, title) = shared_ids();
            let cfg = |ch: &str| rampant_client::Config {
                channel: ch.to_owned(),
                kind: rampant_protocol::ClientKind::App,
                build_id: rampant_build::BUILD_ID.to_owned(),
                build_seq: rampant_build::BUILD_SEQ,
            };
            // Case 1: daemon A down, daemon B up.
            let a_down = FakeDaemon::new(
                "store-a",
                session_id,
                project_id.clone(),
                path,
                title,
                false,
            );
            let b_up =
                FakeDaemon::new("store-b", session_id, project_id.clone(), path, title, true);
            let (_ca, ea) = rampant_client::Client::start(cfg("test-a"), a_down.connector());
            let (cb, eb) = rampant_client::Client::start(cfg("test-b"), b_up.connector());
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut b_ready = false;
            while Instant::now() < deadline {
                if let Ok(rampant_client::Event::State(ConnState::Ready)) =
                    eb.recv_timeout(Duration::from_millis(50))
                {
                    b_ready = true;
                    break;
                }
            }
            assert!(b_ready, "daemon B must reach Ready while daemon A is down");
            let _ = ea.recv_timeout(Duration::from_millis(50));
            let b_act = cb.act(Action::SetUiState {
                ui_state: "{}".into(),
                profile: None,
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(rampant_client::Event::Ack { action_id, .. }) =
                    eb.recv_timeout(Duration::from_millis(50))
                    && action_id == b_act
                {
                    break;
                }
            }
            assert!(a_down.actions().is_empty());
            assert!(b_up.actions().iter().any(|(id, _)| *id == b_act));

            // Case 2: daemon A up, daemon B down.
            let a_up =
                FakeDaemon::new("store-a", session_id, project_id.clone(), path, title, true);
            let b_down = FakeDaemon::new("store-b", session_id, project_id, path, title, false);
            let (ca2, ea2) = rampant_client::Client::start(cfg("test-a"), a_up.connector());
            let (_cb2, _eb2) = rampant_client::Client::start(cfg("test-b"), b_down.connector());
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut a_ready = false;
            while Instant::now() < deadline {
                if let Ok(rampant_client::Event::State(ConnState::Ready)) =
                    ea2.recv_timeout(Duration::from_millis(50))
                {
                    a_ready = true;
                    break;
                }
            }
            assert!(a_ready, "daemon A must reach Ready while daemon B is down");
            let a_act = ca2.act(Action::SetUiState {
                ui_state: "{}".into(),
                profile: None,
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(rampant_client::Event::Ack { action_id, .. }) =
                    ea2.recv_timeout(Duration::from_millis(50))
                    && action_id == a_act
                {
                    break;
                }
            }
            assert!(b_down.actions().is_empty());
            assert!(a_up.actions().iter().any(|(id, _)| *id == a_act));
        }

        #[gpui::test]
        fn two_hosts_with_identical_ids_isolate_approval_draft_and_readiness(
            cx: &mut gpui::TestAppContext,
        ) {
            let (session_id, project_id, path, title) = shared_ids();
            let dir = tempfile::tempdir().unwrap();
            let channel = Channel::parse("test").unwrap();
            let paths = ChannelPaths::new(channel, dir.path(), 0);

            let registry = cx.update(|cx| {
                rampant_editor::init(cx);
                crate::chat::composer::init(cx);
                HostRegistry::init_offline(cx)
            });
            let remote_rec = make_record("srv-b", "Build B", "build-b", "store-b", "test");
            let remote_id = remote_rec.host_id();
            let handle_b = registry.update(cx, |reg, cx| {
                reg.attach_remote_offline(remote_rec, cx).unwrap()
            });
            let handle_a = registry.read_with(cx, |r, _| r.local());

            let (root, vcx) =
                cx.add_window_view(|window, cx| crate::shell::Root::new(paths, window, cx));

            let make_ready = |hub: &Entity<SyncHub>,
                              store_id: &str,
                              vcx: &mut gpui::VisualTestContext| {
                hub.update(vcx, |hub, cx| {
                    hub.apply_events(
                        vec![
                            rampant_client::Event::Welcome {
                                instance: InstanceId(rampant_client::new_action_id().0),
                                build_id: rampant_build::BUILD_ID.to_owned(),
                                build_seq: rampant_build::BUILD_SEQ,
                                projection_epoch: 1,
                                phase: DaemonPhase::Ready {},
                                store_id: store_id.to_owned(),
                            },
                            rampant_client::Event::State(ConnState::Ready),
                            rampant_client::Event::DaemonReady,
                        ],
                        cx,
                    );
                });
                for round in 0..3 {
                    let stale = hub.update(vcx, |hub, _| hub.stale());
                    if stale.is_empty() {
                        break;
                    }
                    let mut events = Vec::new();
                    for (i, (handle, topic)) in stale.into_iter().enumerate() {
                        let sub = rampant_protocol::SubId((round * 16 + i + 1) as u32);
                        let st = FakeDaemonState {
                            store_id: store_id.to_owned(),
                            session_id,
                            project_id: project_id.clone(),
                            worktree_path: path.to_owned(),
                            title: title.to_owned(),
                            actions: Vec::new(),
                            drop_next_send: false,
                            dropped_once: false,
                            connections: 1,
                        };
                        let wt_ref = WorktreeRef {
                            project: project_id.clone(),
                            path: path.to_owned(),
                        };
                        let body = match topic {
                            Topic::Index {} => TopicSnapshot::Index {
                                rows: seed_index_rows(&st),
                            },
                            Topic::Workspace {} => {
                                let mut layout = WorktreeLayout::new(wt_ref.clone(), LayoutRev(1));
                                let win_id =
                                    rampant_model::WindowId(rampant_client::new_action_id().0);
                                let pane_id =
                                    rampant_model::PaneId(rampant_client::new_action_id().0);
                                layout.windows.push(LayoutWindow {
                                    id: win_id,
                                    name: None,
                                    root: Node::leaf(
                                        pane_id,
                                        Binding::Agent {
                                            session: session_id,
                                        },
                                    ),
                                    selected: pane_id,
                                    zoomed: false,
                                });
                                layout.active = Some(win_id);
                                TopicSnapshot::Workspace {
                                    sidebar_projects: vec![project_id.clone()],
                                    rows: vec![
                                        Row::WorkspaceSelection(WorkspaceSelection {
                                            worktree: Some(wt_ref),
                                            rev: LayoutRev(1),
                                        }),
                                        Row::WorktreeLayout(layout),
                                    ],
                                    ui_state: None,
                                    display: None,
                                    profile: None,
                                    config: None,
                                }
                            }
                            Topic::Jobs {} => TopicSnapshot::Jobs {
                                snapshot: Box::new(rampant_protocol::JobsSnapshot {
                                    sampled_at_ms: 0,
                                    host: rampant_protocol::Host::default(),
                                    daemon_footprint: None,
                                    jobs: Vec::new(),
                                    removed: Vec::new(),
                                }),
                            },
                            Topic::Live { .. } => TopicSnapshot::Live {
                                live: Box::new(crate::chat::tests::live(1, "")),
                            },
                            Topic::Timeline { .. } => TopicSnapshot::Timeline {
                                rows: Vec::new(),
                                len: 0,
                                older: None,
                            },
                            Topic::StatusBar {} => TopicSnapshot::StatusBar { rows: Vec::new() },
                            Topic::Devices {} => TopicSnapshot::Devices {
                                snapshot: Default::default(),
                            },
                        };
                        events.push(rampant_client::Event::Resubscribed { handle, sub });
                        events.push(rampant_client::Event::Topic {
                            handle,
                            msg: ServerMsg::Snapshot { sub, seq: 0, body },
                        });
                    }
                    hub.update(vcx, |hub, cx| hub.apply_events(events, cx));
                    vcx.run_until_parked();
                }
            };

            // Bring B up while A is still offline: B works independently.
            make_ready(handle_b.hub(), "store-b", vcx);
            assert!(!handle_a.hub().read_with(vcx, |h, _| h.state().can_act()));
            assert!(handle_b.hub().read_with(vcx, |h, _| h.state().can_act()));

            // Now bring A up too with identical native IDs, path, and title.
            make_ready(handle_a.hub(), "store-a", vcx);
            assert!(handle_a.hub().read_with(vcx, |h, _| h.state().can_act()));

            // 1. Approval on Host A while switching focus to Host B.
            let req_id = RequestId {
                run: rampant_model::RunSeq(1),
                provider: "req-1".into(),
            };
            let approve_id = vcx.update(|window, cx| {
                let id = handle_a.actions().update(cx, |a, cx| {
                    a.act(
                        crate::actions::Busy::Request(session_id, req_id.clone()),
                        Action::Approve {
                            session: session_id,
                            request: req_id,
                            mode: None,
                            from: None,
                            chat: None,
                        },
                        cx,
                    )
                    .unwrap()
                });
                root.update(cx, |r, cx| {
                    assert!(r.activate_host(remote_id.clone(), window, cx));
                });
                id
            });
            vcx.run_until_parked();
            assert_eq!(
                handle_a.hub().read_with(vcx, |h, _| h
                    .acted()
                    .iter()
                    .filter(|(id, _)| *id == approve_id)
                    .count()),
                1
            );
            let leaked_approves_b: Vec<_> = handle_b.hub().read_with(vcx, |h, _| {
                h.acted()
                    .iter()
                    .filter(|(id, a)| *id == approve_id || matches!(a, Action::Approve { .. }))
                    .cloned()
                    .collect()
            });
            assert!(
                leaked_approves_b.is_empty(),
                "Host B must never receive Host A's approval: {leaked_approves_b:?}"
            );

            // 2. Delayed draft save on Host A fires while focus is on Host B.
            vcx.update(|window, cx| {
                root.update(cx, |r, cx| {
                    assert!(r.activate_host(HostId::Local, window, cx));
                });
                handle_a.actions().update(cx, |a, cx| {
                    a.live_draft(
                        session_id,
                        &rampant_protocol::Draft {
                            text: String::new(),
                            attachments: Vec::new(),
                            rev: DraftRev(1),
                        },
                        cx,
                    );
                    a.edited(session_id, "draft only for host A", cx);
                });
                root.update(cx, |r, cx| {
                    assert!(r.activate_host(remote_id.clone(), window, cx));
                });
            });
            thread::sleep(crate::actions::draft::SAVE_DELAY + Duration::from_millis(25));
            vcx.executor()
                .advance_clock(crate::actions::draft::SAVE_DELAY + Duration::from_millis(50));
            vcx.run_until_parked();
            let draft_saves_a = handle_a.hub().read_with(vcx, |h, _| {
                h.acted()
                    .iter()
                    .filter(|(_, a)| {
                        matches!(a, Action::SetDraft { text, .. } if text == "draft only for host A")
                    })
                    .count()
            });
            assert_eq!(draft_saves_a, 1);
            let leaked_drafts_b: Vec<_> = handle_b.hub().read_with(vcx, |h, _| {
                h.acted()
                    .iter()
                    .filter(|(_, a)| matches!(a, Action::SetDraft { .. }))
                    .cloned()
                    .collect()
            });
            assert!(
                leaked_drafts_b.is_empty(),
                "Host B must never receive Host A's delayed draft save: {leaked_drafts_b:?}"
            );

            // 2b. Reverse direction: delayed draft save on Host B fires while focus is on Host A.
            vcx.update(|window, cx| {
                handle_b.actions().update(cx, |a, cx| {
                    a.live_draft(
                        session_id,
                        &rampant_protocol::Draft {
                            text: String::new(),
                            attachments: Vec::new(),
                            rev: DraftRev(1),
                        },
                        cx,
                    );
                    a.edited(session_id, "draft only for host B", cx);
                });
                root.update(cx, |r, cx| {
                    assert!(r.activate_host(HostId::Local, window, cx));
                });
            });
            thread::sleep(crate::actions::draft::SAVE_DELAY + Duration::from_millis(25));
            vcx.executor()
                .advance_clock(crate::actions::draft::SAVE_DELAY + Duration::from_millis(50));
            vcx.run_until_parked();
            let draft_saves_b = handle_b.hub().read_with(vcx, |h, _| {
                h.acted()
                    .iter()
                    .filter(|(_, a)| {
                        matches!(a, Action::SetDraft { text, .. } if text == "draft only for host B")
                    })
                    .count()
            });
            assert_eq!(draft_saves_b, 1);
            let leaked_to_a: Vec<_> = handle_a.hub().read_with(vcx, |h, _| {
                h.acted()
                    .iter()
                    .filter(|(_, a)| {
                        matches!(a, Action::SetDraft { text, .. } if text == "draft only for host B")
                    })
                    .cloned()
                    .collect()
            });
            assert!(
                leaked_to_a.is_empty(),
                "Host A must never receive Host B's delayed draft save: {leaked_to_a:?}"
            );

            // 2c. Window close holds when unreachable hosts have unsaved
            // edits, surfacing a visible notice on the local host without
            // discarding local tabs.
            vcx.update(|window, cx| {
                for hub in [handle_a.hub(), handle_b.hub()] {
                    hub.update(cx, |h, cx| {
                        h.apply_events(
                            vec![rampant_client::Event::State(ConnState::Disconnected)],
                            cx,
                        );
                    });
                }
                let allowed = HostRegistry::window_should_close(window, cx);
                assert!(!allowed, "unsaved remote draft must hold close once");
                let held = handle_a
                    .actions()
                    .read(cx)
                    .close_held()
                    .expect("hold notice must be visible on local host");
                assert!(
                    held.contains("Build B"),
                    "hold notice must name remote host: {held}"
                );
            });
            // Switch back to Host B for step 3.
            vcx.update(|window, cx| {
                root.update(cx, |r, cx| {
                    assert!(r.activate_host(remote_id.clone(), window, cx));
                });
            });

            // 3. Disconnecting Host A leaves Host B fully usable (including its
            // newly mounted ChatView once its Live/Timeline snapshots arrive).
            make_ready(handle_b.hub(), "store-b", vcx);
            registry.update(vcx, |reg, cx| {
                reg.local().hub().update(cx, |h, cx| {
                    h.set_explicitly_disconnected(true, cx);
                });
                cx.notify();
            });
            assert!(!handle_a.hub().read_with(vcx, |h, _| h.state().can_act()));
            assert!(handle_b.hub().read_with(vcx, |h, _| h.state().can_act()));
        }

        #[gpui::test]
        fn local_only_mode_keeps_workspace_and_creates_no_servers_file(
            cx: &mut gpui::TestAppContext,
        ) {
            let dir = tempfile::tempdir().unwrap();
            let channel = Channel::parse("test").unwrap();
            let paths = ChannelPaths::new(channel, dir.path(), 0);
            let reg = cx.update(|cx| {
                rampant_editor::init(cx);
                crate::chat::composer::init(cx);
                HostRegistry::init_with_connector(
                    "test".into(),
                    || Err(std::io::Error::other("offline")),
                    Some(dir.path()),
                    cx,
                )
            });
            assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 0);
            assert!(!dir.path().join(SERVERS_FILE).exists());
            let (root, vcx) =
                cx.add_window_view(|window, cx| crate::shell::Root::new(paths, window, cx));
            vcx.update(|_, cx| {
                let r = root.read(cx);
                assert_eq!(r.active_host(), &HostId::Local);
                assert_eq!(r.shell().entity_id(), r.active_shell().entity_id());
            });
        }
    }

    #[gpui::test]
    fn remove_remote_refuses_while_pending_launches_exist_and_succeeds_after_resolution(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let reg = cx.update(|cx| HostRegistry::init_offline_in(Some(dir.path()), cx));
        let srv_id = ServerId::parse("srv-guard").unwrap();
        let mut rec = make_record("srv-guard", "Build", "build.local", "store-g", "stable");
        let launch_id = LaunchRequestId(rampant_client::new_action_id());
        rec.pending_launches.push(PendingLaunch {
            request_id: launch_id,
            project: "proj".into(),
            branch: Some("feat/x".into()),
            created_at_ms: 1000,
            label: Some("CSV import".into()),
            origin_host: None,
            origin_session: None,
            cancel_requested: false,
            choice: None,
        });
        reg.update(cx, |r, cx| {
            r.attach_remote_offline(rec, cx).unwrap();
        });
        let err = reg
            .update(cx, |r, cx| r.remove_remote(&srv_id, cx))
            .unwrap_err();
        assert!(err.contains("pending launch"), "unexpected err: {err}");
        assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 1);

        reg.update(cx, |r, cx| {
            r.resolve_pending_launch(&srv_id, launch_id, cx).unwrap();
            assert!(r.remove_remote(&srv_id, cx).unwrap().is_some());
        });
        assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 0);
    }

    #[gpui::test]
    fn remove_remote_force_and_re_pair_remote_force_abandon_pending_launches(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let reg = cx.update(|cx| HostRegistry::init_offline_in(Some(dir.path()), cx));
        let srv_a = ServerId::parse("srv-force-a").unwrap();
        let srv_b = ServerId::parse("srv-force-b").unwrap();
        let launch_a = LaunchRequestId(rampant_client::new_action_id());
        let launch_b = LaunchRequestId(rampant_client::new_action_id());

        let mut rec_a = make_record("srv-force-a", "Wiped A", "a.local", "store-a", "stable");
        rec_a.pending_launches.push(PendingLaunch {
            request_id: launch_a,
            project: "proj".into(),
            branch: Some("feat/a".into()),
            created_at_ms: 1000,
            label: None,
            origin_host: None,
            origin_session: None,
            cancel_requested: false,
            choice: None,
        });
        let mut rec_b = make_record("srv-force-b", "Wiped B", "b.local", "store-b", "stable");
        rec_b.pending_launches.push(PendingLaunch {
            request_id: launch_b,
            project: "proj".into(),
            branch: Some("feat/b".into()),
            created_at_ms: 1000,
            label: None,
            origin_host: None,
            origin_session: None,
            cancel_requested: false,
            choice: None,
        });
        reg.update(cx, |r, cx| {
            r.attach_remote_offline(rec_a, cx).unwrap();
            r.attach_remote_offline(rec_b, cx).unwrap();
        });

        // Default forget refuses; force forget removes.
        assert!(reg.update(cx, |r, cx| r.remove_remote(&srv_a, cx)).is_err());
        assert!(
            reg.update(cx, |r, cx| r.remove_remote_force(&srv_a, cx))
                .unwrap()
                .is_some()
        );
        assert!(reg.read_with(cx, |r, _| r.entry(&HostId::Remote(srv_a.clone())).is_none()));

        // Default re-pair refuses; force re-pair replaces store_id and clears pending launches.
        assert!(
            reg.update(cx, |r, cx| {
                r.re_pair_remote(&srv_b, "store-b-new".into(), None, cx)
            })
            .is_err()
        );
        reg.update(cx, |r, cx| {
            r.re_pair_remote_force(&srv_b, "store-b-new".into(), None, cx)
                .unwrap();
        });
        let updated = reg.read_with(cx, |r, _| {
            r.entry(&HostId::Remote(srv_b.clone()))
                .and_then(|e| e.record().cloned())
                .unwrap()
        });
        assert_eq!(updated.store_id, "store-b-new");
        assert!(updated.pending_launches.is_empty());
    }

    #[test]
    fn explicit_disconnect_ignores_late_welcome_and_state_events() {
        use crate::sync::state::SyncState;
        use rampant_client::Event;
        use rampant_protocol::DaemonPhase;

        let mut state = SyncState::default();
        assert!(state.set_explicitly_disconnected(true));
        let conn_before = state.connection();
        state.apply(Event::State(ConnState::Ready));
        state.apply(crate::sync::state::tests::welcome(DaemonPhase::Ready {}));
        state.apply(Event::DaemonReady);
        assert_eq!(state.connection(), conn_before);
        assert!(!state.connected());
        assert!(!state.can_act());
        assert!(state.explicitly_disconnected());
    }

    #[gpui::test]
    fn unknown_remote_host_display_name_never_falls_back_to_local(cx: &mut gpui::TestAppContext) {
        let reg = cx.update(HostRegistry::init_offline);
        let unknown = HostId::Remote(ServerId::parse("srv-missing").unwrap());
        let name = reg.read_with(cx, |r, _| r.host_display_name(&unknown).to_owned());
        assert_eq!(name, "srv-missing");
    }

    #[gpui::test]
    fn closing_superseded_window_with_remote_server_keeps_local_drafts(
        cx: &mut gpui::TestAppContext,
    ) {
        use rampant_client::{ConnState, Event, Incompatible};
        use rampant_core::channel::Channel;
        use rampant_protocol::{Draft, DraftRev, Refusal};

        let dir = tempfile::tempdir().unwrap();
        let paths = ChannelPaths::new(Channel::parse("test").unwrap(), dir.path(), 0);
        let (reg, remote) = cx.update(|cx| {
            rampant_editor::init(cx);
            crate::chat::composer::init(cx);
            crate::shell::init(cx);
            let reg = HostRegistry::init_offline(cx);
            let rec = make_record("srv-close", "Build", "build.lan", "store-b", "stable");
            let remote = reg.update(cx, |r, cx| r.attach_remote_offline(rec, cx).unwrap());
            crate::kept::init(dir.path(), cx);
            (reg, remote)
        });
        let (_root, vcx) =
            cx.add_window_view(|window, cx| crate::shell::Root::new(paths, window, cx));
        vcx.run_until_parked();

        let local = reg.read_with(vcx, |r, _| r.local());
        let local_session: rampant_model::SessionId = "01JEB6Q8Z3M4N5P6Q7R8S9T010".parse().unwrap();
        let remote_session: rampant_model::SessionId =
            "01JEB6Q8Z3M4N5P6Q7R8S9T011".parse().unwrap();
        let empty = Draft {
            text: String::new(),
            attachments: Vec::new(),
            rev: DraftRev(1),
        };
        let superseded = ConnState::Incompatible(Incompatible::Refused(Refusal::Protocol {
            min: rampant_protocol::PROTOCOL + 1,
            max: rampant_protocol::PROTOCOL + 1,
            build_id: "new".into(),
            build_seq: rampant_build::BUILD_SEQ + 1,
        }));

        // Local daemon is superseded with an unsaved draft; remote has no
        // unsaved drafts. Closing saves local drafts to disk and closes.
        vcx.update(|window, cx| {
            local.hub().update(cx, |h, cx| {
                h.apply_events(vec![Event::State(superseded.clone())], cx);
            });
            local.actions().update(cx, |a, cx| {
                a.live_draft(local_session, &empty, cx);
                a.edited(local_session, "keep me on disk", cx);
            });
            assert!(HostRegistry::window_should_close(window, cx));
        });
        assert!(
            dir.path().join(crate::kept::FILE).is_file(),
            "local drafts must be written to kept file when closing with a remote configured"
        );

        // If the remote server ALSO has an unsaved draft (while unreachable),
        // closing saves local drafts to disk and holds with a notice visible
        // on BOTH local and remote shells.
        vcx.update(|window, cx| {
            remote.actions().update(cx, |a, cx| {
                a.live_draft(remote_session, &empty, cx);
                a.edited(remote_session, "unsaved remote edit", cx);
            });
            assert!(!HostRegistry::window_should_close(window, cx));
            let local_hold = local
                .actions()
                .read(cx)
                .close_held()
                .expect("hold notice must also be visible on local shell");
            let remote_hold = remote
                .actions()
                .read(cx)
                .close_held()
                .expect("hold notice must be visible on remote shell");
            assert!(local_hold.contains("Build"), "{local_hold}");
            assert_eq!(local_hold, remote_hold);
        });
    }
}
