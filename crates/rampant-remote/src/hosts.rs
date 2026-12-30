//! The hosts a frontend talks to and the servers it keeps registered.
//!
//! Every daemon a frontend talks to (the mandatory [`HostId::Local`] daemon
//! and zero or more [`HostId::Remote`] servers) is named by a [`HostId`].
//! Remote registrations persist in [`SERVERS_FILE`] inside the local
//! channel's data directory, written atomically, as [`ServerRecord`]s. Missing
//! files mean zero remotes and are not created during local-only startup.
//! Malformed or unsupported files leave local startup working and are never
//! overwritten automatically.
//!
//! What connects to each host (its sync hub, actions and subscriptions) is
//! the frontend's registry; this is what it keeps and decides without them.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

use rampant_client::ssh::{
    AliasOutcome, AliasRegistry, HostIdentity, SshConfig, SshOptions, SshTransport,
};
use rampant_client::sync::state::SyncState;
use rampant_client::{ConnState, IdentityMismatch, Incompatible};
use rampant_model::ActionId;
use rampant_protocol::{LaunchRequestId, Refusal, RemoteLaunch};
use serde_json::{Value, json};

use crate::ServerId;
use crate::launch::LaunchChoice;
use crate::reconnect::Causes;

/// File name in the local channel's data directory.
pub const SERVERS_FILE: &str = "servers.json";
/// On-disk schema version for [`SERVERS_FILE`].
const SERVERS_VERSION: u32 = 1;
/// Identifies the daemon owning a session, project, worktree, draft, or view.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HostId {
    Local,
    Remote(ServerId),
}

impl HostId {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local)
    }

    pub fn remote_id(&self) -> Option<&ServerId> {
        match self {
            Self::Local => None,
            Self::Remote(id) => Some(id),
        }
    }

    /// Qualifies a native daemon identifier with this host.
    pub fn bind<T>(&self, value: T) -> Hosted<T> {
        Hosted {
            host: self.clone(),
            value,
        }
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => f.write_str("local"),
            Self::Remote(id) => write!(f, "remote:{id}"),
        }
    }
}

/// A native daemon identifier qualified by its owning [`HostId`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hosted<T> {
    pub host: HostId,
    pub value: T,
}

impl<T> Hosted<T> {
    pub fn new(host: HostId, value: T) -> Self {
        Self { host, value }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Hosted<U> {
        Hosted {
            host: self.host,
            value: f(self.value),
        }
    }
}

/// Minimal persisted metadata for an uncertain or in-flight remote launch so
/// reconnects can query the original [`LaunchRequestId`] against the pinned
/// server store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLaunch {
    pub request_id: LaunchRequestId,
    pub project: String,
    pub branch: Option<String>,
    pub created_at_ms: i64,
    pub label: Option<String>,
    /// Optional originating draft session host/id so reconnect or restart can
    /// associate the outcome back with the draft without storing prompt text
    /// inside `servers.json`.
    pub origin_host: Option<HostId>,
    pub origin_session: Option<rampant_model::SessionId>,
    /// Durable intent flag when the user requested cancellation before the
    /// destination confirmed a terminal decision.
    pub cancel_requested: bool,
    /// Where the user chose to run it, so that it can be tried again.
    pub choice: Option<LaunchChoice>,
}

impl PendingLaunch {
    fn to_json(&self) -> Value {
        let mut obj = json!({
            "request_id": self.request_id.0.to_string(),
            "project": self.project,
            "created_at_ms": self.created_at_ms,
        });
        if let Some(branch) = &self.branch {
            obj["branch"] = json!(branch);
        }
        if let Some(label) = &self.label {
            obj["label"] = json!(label);
        }
        if let Some(origin_host) = &self.origin_host {
            obj["origin_host"] = json!(origin_host.to_string());
        }
        if let Some(origin_session) = self.origin_session {
            obj["origin_session"] = json!(origin_session.to_string());
        }
        if self.cancel_requested {
            obj["cancel_requested"] = json!(true);
        }
        if let Some(choice) = &self.choice {
            obj["choice"] = json!(choice);
        }
        obj
    }

    fn from_json(item: &Value) -> Result<Self, String> {
        let raw_id = item
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "pending launch missing request_id".to_owned())?;
        let action_id: ActionId = raw_id
            .parse()
            .map_err(|e| format!("invalid pending launch request_id {raw_id:?}: {e}"))?;
        let request_id = LaunchRequestId(action_id);
        let project = item
            .get("project")
            .and_then(Value::as_str)
            .ok_or_else(|| "pending launch missing project".to_owned())?
            .to_owned();
        let created_at_ms = match item.get("created_at_ms") {
            None | Some(Value::Null) => 0,
            Some(Value::Number(n)) => n
                .as_i64()
                .ok_or_else(|| "pending launch created_at_ms must be an integer".to_owned())?,
            Some(_) => {
                return Err("pending launch created_at_ms must be an integer".to_owned());
            }
        };
        let branch = match item.get("branch") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return Err("pending launch branch must be a string".to_owned()),
        };
        let label = match item.get("label") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return Err("pending launch label must be a string".to_owned()),
        };
        let origin_host = match item.get("origin_host") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s == "local" => Some(HostId::Local),
            Some(Value::String(s)) => {
                let raw = s
                    .strip_prefix("remote:")
                    .ok_or_else(|| format!("invalid pending launch origin_host {s:?}"))?;
                Some(HostId::Remote(ServerId::parse(raw)?))
            }
            Some(_) => {
                return Err("pending launch origin_host must be a string".to_owned());
            }
        };
        let origin_session = match item.get("origin_session") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(
                s.parse::<rampant_model::SessionId>()
                    .map_err(|e| format!("invalid pending launch origin_session {s:?}: {e}"))?,
            ),
            Some(_) => {
                return Err("pending launch origin_session must be a string".to_owned());
            }
        };
        let cancel_requested = match item.get("cancel_requested") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err("pending launch cancel_requested must be a boolean".to_owned());
            }
        };
        Ok(Self {
            request_id,
            project,
            branch,
            created_at_ms,
            label,
            origin_host,
            origin_session,
            cancel_requested,
            // Another build's choice may not be known here.
            choice: (item.get("choice"))
                .and_then(|choice| serde_json::from_value(choice.clone()).ok()),
        })
    }
}

/// A launch that ended without an agent, kept until its draft goes
/// somewhere: the draft's next Send tries it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedLaunch {
    pub launch: PendingLaunch,
    /// Why it failed; `None` when the user canceled it.
    pub reason: Option<String>,
    /// The worktree it left on the server.
    pub left: Option<rampant_protocol::LeftWorktree>,
}

impl FailedLaunch {
    fn to_json(&self) -> Value {
        let mut obj = self.launch.to_json();
        if let Some(reason) = &self.reason {
            obj["reason"] = json!(reason);
        }
        if let Some(left) = &self.left {
            obj["left"] = json!(left);
        }
        obj
    }

    fn from_json(item: &Value) -> Result<Self, String> {
        Ok(Self {
            launch: PendingLaunch::from_json(item)?,
            reason: (item.get("reason").and_then(Value::as_str)).map(str::to_owned),
            left: (item.get("left")).and_then(|left| serde_json::from_value(left.clone()).ok()),
        })
    }
}

/// Persistent desktop registration record for a remote server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerRecord {
    pub id: ServerId,
    pub display_name: String,
    pub destination: String,
    /// Pinned daemon database identity; replays are refused on mismatch.
    pub store_id: String,
    /// Pinned daemon channel name.
    pub channel: String,
    /// Optional absolute path to the remote `rampant` binary discovered during
    /// preflight when non-interactive SSH omits `~/.local/bin` from `PATH`.
    pub remote_bin: Option<String>,
    /// User explicitly chose Disconnect; stays offline across restarts until
    /// an explicit Reconnect.
    pub explicitly_disconnected: bool,
    /// Wall-clock unix milliseconds when the client last synced with this host.
    pub last_synced_ms: Option<i64>,
    /// Per-client cursor over durable remote activity events.
    pub last_activity_seq: u64,
    /// The causes for attention the app last knew of; `None` before it was
    /// ever connected.
    pub known_causes: Option<Causes>,
    /// Pending remote launches whose terminal outcomes are not yet confirmed.
    pub pending_launches: Vec<PendingLaunch>,
    /// The last launch of each draft that ended without an agent.
    pub failed_launches: Vec<FailedLaunch>,
}

impl ServerRecord {
    pub fn new(
        id: ServerId,
        display_name: impl Into<String>,
        destination: impl Into<String>,
        store_id: impl Into<String>,
        channel: impl Into<String>,
    ) -> Self {
        Self {
            id,
            display_name: display_name.into(),
            destination: destination.into(),
            store_id: store_id.into(),
            channel: channel.into(),
            remote_bin: None,
            explicitly_disconnected: false,
            last_synced_ms: None,
            last_activity_seq: 0,
            known_causes: None,
            pending_launches: Vec::new(),
            failed_launches: Vec::new(),
        }
    }

    pub fn host_id(&self) -> HostId {
        HostId::Remote(self.id.clone())
    }

    pub fn identity(&self) -> Option<HostIdentity> {
        (!self.store_id.is_empty() && !self.channel.is_empty()).then(|| HostIdentity {
            store_id: self.store_id.clone(),
            channel: self.channel.clone(),
        })
    }

    pub fn ssh_config(&self) -> SshConfig {
        let mut opts = SshOptions::new(self.destination.clone());
        if let Some(bin) = &self.remote_bin {
            opts.remote_bin = bin.clone();
        }
        let mut cfg = SshConfig::new(SshTransport::Ssh(opts), self.channel.clone());
        if !self.store_id.is_empty() {
            cfg = cfg.with_pinned_store_id(self.store_id.clone());
        }
        cfg
    }

    fn to_json(&self) -> Value {
        let launches: Vec<Value> = (self.pending_launches.iter())
            .map(PendingLaunch::to_json)
            .collect();
        let mut v = json!({
            "id": self.id.as_str(),
            "display_name": self.display_name,
            "destination": self.destination,
            "store_id": self.store_id,
            "channel": self.channel,
            "explicitly_disconnected": self.explicitly_disconnected,
            "last_activity_seq": self.last_activity_seq,
        });
        if let Some(ts) = self.last_synced_ms {
            v["last_synced_ms"] = json!(ts);
        }
        if let Some(causes) = &self.known_causes {
            v["known_causes"] = json!(causes);
        }
        if let Some(bin) = &self.remote_bin {
            v["remote_bin"] = json!(bin);
        }
        if !launches.is_empty() {
            v["pending_launches"] = json!(launches);
        }
        if !self.failed_launches.is_empty() {
            let failed: Vec<Value> = (self.failed_launches.iter())
                .map(FailedLaunch::to_json)
                .collect();
            v["failed_launches"] = json!(failed);
        }
        v
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let req_str = |key: &str| {
            v.get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("missing string field {key:?}"))
        };
        let id = ServerId::parse(req_str("id")?)?;
        let display_name = req_str("display_name")?;
        let destination = req_str("destination")?;
        let store_id = req_str("store_id")?;
        rampant_client::bridge::validate_store_id(&store_id)
            .map_err(|e| format!("invalid store_id: {e}"))?;
        let channel = req_str("channel")?;
        rampant_core::channel::Channel::parse(&channel)
            .map_err(|e| format!("invalid channel {channel:?}: {e}"))?;
        let remote_bin = match v.get("remote_bin") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                if s.is_empty() || s.chars().any(char::is_control) {
                    return Err("remote_bin must be a non-empty path".to_owned());
                }
                Some(s.clone())
            }
            Some(_) => return Err("remote_bin must be a string".to_owned()),
        };
        let explicitly_disconnected = match v.get("explicitly_disconnected") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("explicitly_disconnected must be a boolean".to_owned()),
        };
        let last_synced_ms = match v.get("last_synced_ms") {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => Some(
                n.as_i64()
                    .ok_or_else(|| "last_synced_ms must be an integer".to_owned())?,
            ),
            Some(_) => return Err("last_synced_ms must be an integer".to_owned()),
        };
        let last_activity_seq = match v.get("last_activity_seq") {
            None | Some(Value::Null) => 0,
            Some(Value::Number(n)) => n
                .as_u64()
                .ok_or_else(|| "last_activity_seq must be a non-negative integer".to_owned())?,
            Some(_) => return Err("last_activity_seq must be a non-negative integer".to_owned()),
        };
        let known_causes =
            (v.get("known_causes")).and_then(|causes| serde_json::from_value(causes.clone()).ok());
        let mut pending_launches = Vec::new();
        let mut seen_launches = HashSet::new();
        if let Some(items) = v.get("pending_launches") {
            let arr = items
                .as_array()
                .ok_or_else(|| "pending_launches must be an array".to_owned())?;
            for item in arr {
                let launch = PendingLaunch::from_json(item)?;
                if !seen_launches.insert(launch.request_id) {
                    return Err(format!(
                        "duplicate pending launch request_id {}",
                        launch.request_id.0
                    ));
                }
                pending_launches.push(launch);
            }
        }
        let failed_launches = (v.get("failed_launches").and_then(Value::as_array))
            .into_iter()
            .flatten()
            .filter_map(|item| FailedLaunch::from_json(item).ok())
            .collect();
        Ok(Self {
            id,
            display_name,
            destination,
            store_id,
            channel,
            remote_bin,
            explicitly_disconnected,
            last_synced_ms,
            last_activity_seq,
            known_causes,
            pending_launches,
            failed_launches,
        })
    }
}

/// Versioned disk format for [`SERVERS_FILE`].
pub struct ServersFile {
    path: PathBuf,
    /// When loading failed (malformed/unsupported JSON), writes are refused
    /// until resolved so the user's file is never clobbered.
    corrupt_error: Option<String>,
}

impl ServersFile {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(SERVERS_FILE),
            corrupt_error: None,
        }
    }

    pub fn load(&mut self) -> Vec<ServerRecord> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.corrupt_error = None;
                return Vec::new();
            }
            Err(err) => {
                let msg = format!("couldn't read {}: {err}", self.path.display());
                eprintln!("rampant-app: {msg}");
                self.corrupt_error = Some(msg);
                return Vec::new();
            }
        };
        match parse_servers_json(&text) {
            Ok(records) => {
                self.corrupt_error = None;
                records
            }
            Err(err) => {
                let msg = format!("couldn't parse {}: {err}", self.path.display());
                eprintln!("rampant-app: {msg}");
                self.corrupt_error = Some(msg);
                Vec::new()
            }
        }
    }

    /// Why the file couldn't be read, while writes to it are refused.
    pub fn corrupt_error(&self) -> Option<&str> {
        self.corrupt_error.as_deref()
    }

    pub fn save(&self, records: &[ServerRecord]) -> Result<(), String> {
        if let Some(err) = &self.corrupt_error {
            return Err(format!(
                "refusing to overwrite unreadable servers file: {err}"
            ));
        }
        let dir = self
            .path
            .parent()
            .ok_or_else(|| format!("invalid servers file path {}", self.path.display()))?;
        let text = format_servers_json(records);
        rampant_run::session_dir::write_atomic(dir, SERVERS_FILE, text.as_bytes())
            .map_err(|err| format!("couldn't save {}: {err}", self.path.display()))
    }
}

fn format_servers_json(records: &[ServerRecord]) -> String {
    let servers: Vec<Value> = records.iter().map(ServerRecord::to_json).collect();
    let doc = json!({
        "version": SERVERS_VERSION,
        "servers": servers,
    });
    format!("{doc:#}\n")
}

fn parse_servers_json(text: &str) -> Result<Vec<ServerRecord>, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let version = value
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing numeric version".to_owned())?;
    if version != u64::from(SERVERS_VERSION) {
        return Err(format!("unsupported version {version}"));
    }
    let items = value
        .get("servers")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing servers array".to_owned())?;
    let mut records = Vec::with_capacity(items.len());
    let mut seen_ids = HashSet::new();
    let mut aliases = AliasRegistry::new();
    for item in items {
        let record = ServerRecord::from_json(item)?;
        if !seen_ids.insert(record.id.clone()) {
            return Err(format!("duplicate server id {}", record.id));
        }
        if let Some(identity) = record.identity()
            && let AliasOutcome::Duplicate { existing_alias } =
                aliases.register(record.destination.clone(), identity.clone())
        {
            return Err(format!(
                "duplicate server identity ({}, {}) for {} (already registered as {existing_alias})",
                identity.store_id, identity.channel, record.destination
            ));
        }
        records.push(record);
    }
    Ok(records)
}

impl PendingLaunch {
    /// What is kept of `launch`, sent at `created_at_ms`, until the server
    /// has decided on it.
    pub fn of(
        launch: &RemoteLaunch,
        origin: Option<(HostId, rampant_model::SessionId)>,
        label: Option<String>,
        choice: Option<LaunchChoice>,
        created_at_ms: i64,
    ) -> Self {
        let (origin_host, origin_session) = origin.unzip();
        Self {
            request_id: launch.request_id,
            project: launch.project.0.clone(),
            branch: match &launch.target {
                rampant_protocol::LaunchTarget::NewWorktree { name, base, .. } => {
                    name.clone().or_else(|| base.clone())
                }
                rampant_protocol::LaunchTarget::Existing { path } => Some(path.clone()),
            },
            created_at_ms,
            label,
            origin_host,
            origin_session,
            cancel_requested: false,
            choice,
        }
    }
}

/// Edits of a record's launches. Each returns whether the record changed,
/// so that a registry persists only then.
impl ServerRecord {
    /// Keeps `launch` until its outcome is known; an error if one of its
    /// request is kept already.
    pub fn add_pending_launch(&mut self, launch: PendingLaunch) -> Result<bool, String> {
        if (self.pending_launches.iter()).any(|l| l.request_id == launch.request_id) {
            return Err(format!(
                "pending launch {} already recorded",
                launch.request_id.0
            ));
        }
        self.pending_launches.push(launch);
        Ok(true)
    }

    /// Drops the pending launch of `request_id`, whose outcome is known.
    pub fn resolve_pending_launch(&mut self, request_id: LaunchRequestId) -> bool {
        let before = self.pending_launches.len();
        self.pending_launches.retain(|l| l.request_id != request_id);
        self.pending_launches.len() != before
    }

    /// Keeps the pending launch of `request_id`, which ended without an
    /// agent, `reason` saying why unless the user canceled it, in place of
    /// its draft's last one.
    pub fn fail_pending_launch(
        &mut self,
        request_id: LaunchRequestId,
        reason: Option<String>,
        left: Option<rampant_protocol::LeftWorktree>,
    ) -> bool {
        let pending = &mut self.pending_launches;
        let Some(at) = pending.iter().position(|l| l.request_id == request_id) else {
            return false;
        };
        let launch = pending.remove(at);
        if launch.origin_session.is_some() {
            self.failed_launches.retain(|f| {
                f.launch.origin_session != launch.origin_session
                    || f.launch.origin_host != launch.origin_host
            });
            self.failed_launches.push(FailedLaunch {
                launch,
                reason,
                left,
            });
        }
        true
    }

    /// Drops a failed launch that is no longer to be tried again.
    pub fn forget_failed_launch(&mut self, request_id: LaunchRequestId) -> bool {
        let before = self.failed_launches.len();
        (self.failed_launches).retain(|f| f.launch.request_id != request_id);
        self.failed_launches.len() != before
    }

    /// Marks the pending launch of `request_id` as one the user asked to
    /// cancel, so that reconnects cancel it even after a restart.
    pub fn mark_pending_launch_cancel(&mut self, request_id: LaunchRequestId) -> bool {
        let Some(existing) =
            (self.pending_launches.iter_mut()).find(|l| l.request_id == request_id)
        else {
            return false;
        };
        if existing.cancel_requested {
            return false;
        }
        existing.cancel_requested = true;
        true
    }
}
/// Why the server `name` can't be used while its status is
/// [`HostStatus::InUse`], and what to do about it.
pub fn in_use_text(name: &str) -> String {
    format!(
        "Rampant on another computer or in another window is connected to {name}. Disconnect it \
         there, then reconnect."
    )
}

/// Effective connection and identity status for one host entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostStatus {
    ExplicitlyDisconnected,
    IdentityMismatch(IdentityMismatch),
    /// Another app, on this computer or another one, is connected to the
    /// host's rampantd, which takes one at a time.
    InUse,
    Incompatible(Incompatible),
    CrashLoop {
        detail: String,
    },
    Ready,
    Synchronizing,
    Connecting,
    Unavailable,
}

impl HostStatus {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }

    pub fn from_state(state: &SyncState) -> Self {
        if state.explicitly_disconnected() {
            return Self::ExplicitlyDisconnected;
        }
        if let Some(mismatch) = state.identity_mismatch() {
            return Self::IdentityMismatch(mismatch.clone());
        }
        match state.conn() {
            ConnState::Incompatible(Incompatible::Refused(Refusal::UiLocked {})) => Self::InUse,
            ConnState::Incompatible(reason) => Self::Incompatible(reason.clone()),
            ConnState::CrashLoop { detail } => Self::CrashLoop {
                detail: detail.clone(),
            },
            ConnState::Ready if state.daemon_ready() => Self::Ready,
            // Each automatic attempt would otherwise read as a change.
            ConnState::Connecting | ConnState::Negotiating if state.lost() => Self::Unavailable,
            ConnState::Ready | ConnState::Synchronizing | ConnState::Negotiating => {
                Self::Synchronizing
            }
            ConnState::Connecting => Self::Connecting,
            ConnState::Disconnected if state.locked() && !state.lost() => Self::Connecting,
            ConnState::Disconnected => Self::Unavailable,
        }
    }
}

/// The platform-appropriate display name for the local machine.
pub fn local_display_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This machine"
    }
}

/// [`local_display_name`] within a sentence.
pub fn local_name_in_text() -> &'static str {
    if cfg!(target_os = "macos") {
        "this Mac"
    } else {
        "this machine"
    }
}

/// What a frontend says when it won't close because drafts on `hosts`
/// aren't saved: `unsaved` of them, some on a host that can't be reached
/// if `unreachable`.
pub fn unsaved_drafts_text(unsaved: usize, unreachable: bool, hosts: &[String]) -> String {
    let drafts = match unsaved {
        1 => "A draft isn't".to_owned(),
        n => format!("{n} drafts aren't"),
    };
    let why = if unreachable {
        "saved: unreachable"
    } else {
        "saved yet"
    };
    let hosts = hosts.join(", ");
    format!("{drafts} {why} ({hosts}). Close again to discard, or wait.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_record(id: &str, name: &str, dest: &str, store: &str, channel: &str) -> ServerRecord {
        ServerRecord::new(ServerId::parse(id).unwrap(), name, dest, store, channel)
    }

    #[test]
    fn servers_file_missing_returns_empty_without_creating_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ServersFile::new(dir.path());
        assert!(store.load().is_empty());
        assert!(store.corrupt_error.is_none());
        assert!(!dir.path().join(SERVERS_FILE).exists());
    }

    #[test]
    fn servers_file_round_trips_records_and_pending_launches() {
        let dir = tempfile::tempdir().unwrap();
        let store = ServersFile::new(dir.path());
        let launch_id = LaunchRequestId(rampant_client::new_action_id());
        let mut rec = make_record("srv-1", "Build", "build.local", "store-a", "stable");
        rec.explicitly_disconnected = true;
        rec.last_synced_ms = Some(1_700_000_000_000);
        rec.last_activity_seq = 42;
        rec.known_causes = Some([(format!("{:026}", 8).parse().unwrap(), "turn".into())].into());
        rec.pending_launches.push(PendingLaunch {
            request_id: launch_id,
            project: "proj-1".into(),
            branch: Some("feat/remote".into()),
            created_at_ms: 1_700_000_000_123,
            label: Some("Fix CSV".into()),
            origin_host: Some(HostId::Local),
            origin_session: Some(format!("{:026}", 7).parse().unwrap()),
            cancel_requested: true,
            choice: None,
        });
        store.save(std::slice::from_ref(&rec)).unwrap();

        let mut reloaded = ServersFile::new(dir.path());
        let loaded = reloaded.load();
        assert_eq!(loaded, vec![rec]);
        assert!(reloaded.corrupt_error.is_none());
    }

    #[test]
    fn servers_file_corrupt_json_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SERVERS_FILE);
        let garbage = "{not valid json";
        std::fs::write(&path, garbage).unwrap();

        let mut store = ServersFile::new(dir.path());
        assert!(store.load().is_empty());
        assert!(store.corrupt_error.is_some());
        assert!(store.save(&[]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), garbage);
    }

    #[test]
    fn servers_file_rejects_duplicate_ids_and_deduplicates_identities() {
        let dup_id = json!({
            "version": 1,
            "servers": [
                { "id": "a", "display_name": "One", "destination": "one", "store_id": "s1", "channel": "stable" },
                { "id": "a", "display_name": "Two", "destination": "two", "store_id": "s2", "channel": "stable" }
            ]
        })
        .to_string();
        assert!(parse_servers_json(&dup_id).is_err());

        let dup_identity = json!({
            "version": 1,
            "servers": [
                { "id": "a", "display_name": "Alias1", "destination": "build-1", "store_id": "same", "channel": "stable" },
                { "id": "b", "display_name": "Alias2", "destination": "build-2", "store_id": "same", "channel": "stable" }
            ]
        })
        .to_string();
        assert!(parse_servers_json(&dup_identity).is_err());

        let missing_store = json!({
            "version": 1,
            "servers": [
                { "id": "a", "display_name": "NoStore", "destination": "build-1", "channel": "stable" }
            ]
        })
        .to_string();
        assert!(parse_servers_json(&missing_store).is_err());

        let bad_disconnect = json!({
            "version": 1,
            "servers": [
                { "id": "a", "display_name": "BadFlag", "destination": "build-1", "store_id": "s1", "channel": "stable", "explicitly_disconnected": "yes" }
            ]
        })
        .to_string();
        assert!(parse_servers_json(&bad_disconnect).is_err());
    }

    #[test]
    fn local_display_name_matches_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!(local_display_name(), "This Mac");
        } else {
            assert_eq!(local_display_name(), "This machine");
        }
    }
}
