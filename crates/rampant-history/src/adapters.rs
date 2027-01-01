//! One [`Adapter`] per harness: where its transcripts are, how a line of
//! one reads into [`Parsed`], and how a session of it continues.
//!
//! Lines are decoded into structs naming only the fields used, so the
//! bulk of a transcript (tool output, request dumps) is skipped by the
//! JSON scanner without being built.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};

use memchr::memmem;
use serde::de::{self, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use rampant_model::{ContextCommand, Notice, ResetCause};

use crate::{Harness, Parsed, Role, SessionRef, Source, home};

/// What an adapter carries from one line of a file to the next, kept with
/// the file's cursor so an append is read on from where it was left.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineState {
    /// Claude: the last assistant text indexed, as its message ID and a
    /// hash of the text, so a streamed message repeating it is skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply: Option<(String, u64)>,
    /// Claude: the user named the session; generated titles no longer
    /// replace that name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    /// Claude: a title line was read, so a `summary` line, which ranks
    /// below every other title, no longer sets one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub titled: bool,
    /// Claude: the IDs of the latest tool calls indexed, so a streamed
    /// message repeating one is skipped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<String>,
}

/// Tool call IDs [`LineState::calls`] keeps.
const CALLS_KEPT: usize = 32;

/// A session's name and directory, kept by its harness outside its
/// transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub native_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// A directory watched for changes to what the history lists, and whether
/// what lies below it is watched too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watched {
    pub path: PathBuf,
    /// Whether subdirectories are watched; a directory holding a database
    /// file only needs its own entries.
    pub recursive: bool,
}

impl Watched {
    pub fn recursive(path: PathBuf) -> Self {
        Self {
            path,
            recursive: true,
        }
    }

    pub fn shallow(path: PathBuf) -> Self {
        Self {
            path,
            recursive: false,
        }
    }
}

pub trait Adapter: Send + Sync {
    fn harness(&self) -> Harness;

    /// Appends every transcript of the harness to `out`. A missing root
    /// is no transcripts.
    fn discover(&self, out: &mut Vec<Source>);

    /// The directories under which a change to what [`Adapter::discover`]
    /// lists happens, and whether what lies below each is watched too.
    fn watched(&self) -> Vec<Watched>;

    /// Notes in `changes` what a change at `path`, under one of
    /// [`Adapter::watched`], asks of the index: nothing for a file that
    /// isn't a transcript.
    fn changed(&self, path: &Path, changes: &mut Changes);

    /// Reads one line of `source`, without its newline, into `out`. A
    /// line that isn't JSON, or that says nothing indexed, leaves it as it
    /// was.
    fn line(&self, source: &Source, line: &[u8], state: &mut LineState, out: &mut Parsed);

    /// Sessions' names and directories the harness keeps outside its
    /// transcripts, read once per discovery.
    fn metadata(&self) -> Vec<Metadata> {
        Vec::new()
    }

    /// Whether the harness may change a transcript's earlier bytes in
    /// place, so an append is trusted only once every byte read before is
    /// checked.
    fn rewrites_in_place(&self) -> bool {
        false
    }

    /// Whether the session of a transcript indexed before is gone, so its
    /// entries are dropped. A transcript discovery didn't find (it may
    /// have failed to list a directory) is gone once its file is.
    fn gone(&self, path: &Path) -> bool {
        !path.exists()
    }

    /// The command that continues a session in a terminal, as its
    /// arguments.
    fn resume(&self, session: &SessionRef<'_>) -> Vec<String>;

    /// What deleting session `native_id`, indexed from `transcripts`,
    /// moves to the Trash: its transcripts, and what the harness keeps of
    /// that session alone beside them.
    fn deleted(&self, _native_id: &str, transcripts: &[PathBuf]) -> Vec<PathBuf> {
        transcripts.to_vec()
    }
}

/// What changes to the harnesses' files ask of the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Every transcript is to be listed again: a directory listing them
    /// changed, or changes may have been missed.
    pub rescan: bool,
    /// What a harness keeps outside its transcripts changed
    /// ([`Adapter::metadata`]).
    pub metadata: bool,
    /// Transcripts that may have been written, made or deleted.
    pub sources: BTreeMap<PathBuf, Source>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        !self.rescan && !self.metadata && self.sources.is_empty()
    }

    fn source(&mut self, source: Source) {
        self.sources.insert(source.path.clone(), source);
    }
}

/// The directory a harness's variable `var` names, if set.
fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The directories Claude and Pi keep their transcripts in under
/// the user's home or where the harness's own variables name, each the
/// implicit profile's.
pub fn env_stores() -> Vec<Store> {
    let Some(home) = home() else {
        return Vec::new();
    };
    let profile = rampant_config::IMPLICIT_PROFILE;
    [Harness::Claude, Harness::Pi]
        .into_iter()
        .map(|harness| {
            let root = harness
                .config_env_var()
                .and_then(env_dir)
                .unwrap_or_else(|| harness.default_config_dir(&home));
            Store::new(harness, root, profile)
        })
        .collect()
}

/// The file Pi keeps session `id` in: `<time>_<id>.jsonl` in
/// `session_dir_override` (e.g. `PI_CODING_AGENT_SESSION_DIR`) if set, or in
/// one of the per-directory folders under `root/sessions`.
pub fn pi_session_file(
    root: &Path,
    session_dir_override: Option<&Path>,
    id: &str,
) -> Option<PathBuf> {
    let suffix = format!("_{id}.jsonl");
    let in_dir = |dir: &Path| -> Option<PathBuf> {
        std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(&suffix))
            })
    };
    if let Some(dir) = session_dir_override {
        return in_dir(dir);
    }
    let sessions = root.join("sessions");
    std::fs::read_dir(sessions)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .find_map(|dir| in_dir(&dir))
}

/// Every harness's adapter, its files found under the user's home or the
/// directories the harness's own variables name.
pub fn adapters() -> Vec<Box<dyn Adapter>> {
    adapters_with(Stores::new(env_stores()))
}

/// [`adapters`], Claude's and Pi's transcripts found in `stores`.
pub fn adapters_with(stores: Stores) -> Vec<Box<dyn Adapter>> {
    vec![
        Box::new(Claude {
            stores: stores.clone(),
        }),
        Box::new(Pi { stores }),
    ]
}

/// A directory a harness keeps transcripts in, and the profile whose
/// transcripts they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub harness: Harness,
    pub root: PathBuf,
    pub profile: String,
}

impl Store {
    pub fn new(harness: Harness, root: PathBuf, profile: &str) -> Self {
        Self {
            harness,
            root,
            profile: profile.to_owned(),
        }
    }

    /// Whether `path` is one of the transcripts of `harness` this store
    /// lists: in a subdirectory its adapter lists, as deep as it looks.
    pub fn holds(&self, harness: Harness, path: &Path) -> bool {
        self.depth(harness, path)
            .is_some_and(|(depth, deepest)| depth == deepest)
    }

    /// How deep `path` is in the subdirectory of this store of `harness`
    /// it is in, and how deep that one's transcripts are.
    fn depth(&self, harness: Harness, path: &Path) -> Option<(usize, usize)> {
        if self.harness != harness {
            return None;
        }
        layout(harness).iter().find_map(|(sub, deepest)| {
            let rest = path.strip_prefix(self.root.join(sub)).ok()?;
            Some((rest.components().count(), *deepest))
        })
    }
}

/// The subdirectories of a store `harness`'s adapter lists, and how deep
/// below each its transcripts are.
fn layout(harness: Harness) -> &'static [(&'static str, usize)] {
    match harness {
        Harness::Claude => &[("projects", 2)],
        Harness::Pi => &[("sessions", 2)],
    }
}

/// The directories Claude and Pi sessions are listed from. Shared,
/// so adapters follow a change of them. A session with transcripts in two
/// of them is one session, as one resumed in two directories is.
#[derive(Clone, Debug, Default)]
pub struct Stores(Arc<RwLock<Vec<Store>>>);

impl Stores {
    pub fn new(stores: Vec<Store>) -> Self {
        let this = Self::default();
        this.set(stores);
        this
    }

    /// Makes `stores` the directories, each once, as first named.
    pub fn set(&self, stores: Vec<Store>) {
        let mut seen = HashSet::new();
        let stores = stores
            .into_iter()
            .filter(|s| seen.insert((s.harness, s.root.clone())))
            .collect();
        *self.0.write().unwrap() = stores;
    }

    pub fn get(&self) -> Vec<Store> {
        self.0.read().unwrap().clone()
    }

    /// `harness`'s directories.
    pub fn roots(&self, harness: Harness) -> Vec<PathBuf> {
        let stores = self.0.read().unwrap();
        (stores.iter())
            .filter(|s| s.harness == harness)
            .map(|s| s.root.clone())
            .collect()
    }

    /// Whether one of the directories lists `harness`'s transcript `path`
    /// ([`Store::holds`]).
    fn holds(&self, harness: Harness, path: &Path) -> bool {
        let stores = self.0.read().unwrap();
        stores.iter().any(|s| s.holds(harness, path))
    }

    /// The subdirectories `harness`'s transcripts are listed from.
    fn watched(&self, harness: Harness) -> Vec<Watched> {
        let roots = self.roots(harness);
        (roots.iter())
            .flat_map(|root| {
                layout(harness)
                    .iter()
                    .map(|(sub, _)| Watched::recursive(root.join(sub)))
            })
            .collect()
    }

    /// Notes what a change at `path` asks: `harness`'s transcript there,
    /// if `source` reads its name as one, or, above the transcripts,
    /// every transcript listed again.
    fn changed(
        &self,
        harness: Harness,
        path: &Path,
        changes: &mut Changes,
        source: impl Fn(PathBuf) -> Option<Source>,
    ) {
        let stores = self.0.read().unwrap();
        for (depth, deepest) in stores.iter().filter_map(|s| s.depth(harness, path)) {
            if depth < deepest {
                changes.rescan = true;
            } else if depth == deepest
                && let Some(s) = source(path.to_owned())
            {
                changes.source(s);
            }
        }
    }
}

/// The profile whose transcript `path` of `harness` is: that of the first
/// of `stores` that lists it, as [`Stores::set`] keeps the first of a
/// directory named twice.
pub fn owner<'a>(stores: &'a [Store], harness: Harness, path: &Path) -> Option<&'a str> {
    (stores.iter())
        .find(|s| s.holds(harness, path))
        .map(|s| s.profile.as_str())
}

/// The adapter of `harness` among [`adapters`].
pub fn adapter(harness: Harness) -> Option<Box<dyn Adapter>> {
    adapters().into_iter().find(|a| a.harness() == harness)
}

/// The entries of `dir`, or none if it can't be listed.
fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e == ext)
}

fn stem(path: &Path) -> Option<String> {
    path.file_stem()?.to_str().map(str::to_owned)
}

/// Message content: a string, or blocks of which the text blocks and
/// tool calls are kept, in order.
#[derive(Debug, Default)]
struct Content(Vec<Part>);

#[derive(Debug)]
enum Part {
    Text {
        kind: String,
        text: String,
    },
    /// A tool call: Claude's `tool_use` (`input`), Pi's `toolCall`
    /// (`arguments`).
    Call {
        id: Option<String>,
        name: String,
        input: Value,
    },
}

/// Whether a block `text` of a user's prompt is theirs: not the line rampant
/// sent before an attachment, naming its file ([`rampant_model::source_line`]).
fn typed(text: &str) -> bool {
    !rampant_model::is_source_line(text.trim())
}

impl Content {
    /// The text of blocks of a type in `kinds`, a string counting as text.
    fn text(&self, kinds: &[&str]) -> String {
        self.text_where(kinds, |t| Some(Cow::Borrowed(t)))
    }

    /// [`Self::text`], each block's text as `shown` gives it: a block it
    /// gives `None` is left out.
    fn text_where<'a>(
        &'a self,
        kinds: &[&str],
        shown: impl Fn(&'a str) -> Option<Cow<'a, str>>,
    ) -> String {
        let mut out = String::new();
        for part in &self.0 {
            if let Part::Text { kind, text } = part
                && kinds.contains(&kind.as_str())
                && let Some(text) = shown(text)
            {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(&text);
            }
        }
        out
    }

    /// The tool calls, in order: ID, name and input.
    fn calls(&self) -> impl Iterator<Item = (Option<&str>, &str, &Value)> {
        self.0.iter().filter_map(|part| match part {
            Part::Call { id, name, input } => Some((id.as_deref(), name.as_str(), input)),
            Part::Text { .. } => None,
        })
    }
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Content;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string or content blocks")
            }
            fn visit_str<E: de::Error>(self, s: &str) -> Result<Content, E> {
                Ok(Content(vec![Part::Text {
                    kind: "text".to_owned(),
                    text: s.to_owned(),
                }]))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Content, E> {
                Ok(Content::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Content, A::Error> {
                #[derive(Deserialize)]
                struct Block {
                    #[serde(rename = "type", default)]
                    kind: Option<String>,
                    #[serde(default)]
                    text: Option<String>,
                    #[serde(default)]
                    id: Option<String>,
                    #[serde(default)]
                    name: Option<String>,
                    #[serde(default, alias = "arguments")]
                    input: Option<Value>,
                }
                let mut out = Vec::new();
                while let Some(block) = seq.next_element::<Option<Block>>()? {
                    match block {
                        Some(Block {
                            kind: Some(kind),
                            text: Some(text),
                            ..
                        }) => out.push(Part::Text { kind, text }),
                        Some(Block {
                            kind: Some(kind),
                            id,
                            name: Some(name),
                            input,
                            ..
                        }) if kind == "tool_use" || kind == "toolCall" => out.push(Part::Call {
                            id,
                            name,
                            input: input.unwrap_or(Value::Null),
                        }),
                        _ => {}
                    }
                }
                Ok(Content(out))
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Content, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Content::default())
            }
        }
        d.deserialize_any(V)
    }
}

pub use rampant_model::parse_time;

fn fnv(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

// ---------------------------------------------------------------- Claude

/// Claude Code: `<config>/projects/<cwd slug>/<session uuid>.jsonl`, under
/// each of its configuration directories.
pub struct Claude {
    pub stores: Stores,
}

impl Claude {
    /// The transcript at `path`, by its name.
    fn source(path: PathBuf) -> Option<Source> {
        has_ext(&path, "jsonl").then(|| Source {
            harness: Harness::Claude,
            native_id: stem(&path),
            path,
            compressed: false,
        })
    }

    /// Claude's transcripts under configuration directory `root`.
    pub fn at(root: PathBuf) -> Self {
        Self {
            stores: Stores::new(vec![Store::new(
                Harness::Claude,
                root,
                rampant_config::IMPLICIT_PROFILE,
            )]),
        }
    }
}

/// Prompts Claude Code writes as user lines that the user didn't type. A
/// slash command's echo is shown as typed instead
/// ([`rampant_claude::command_prompt`]).
const CLAUDE_GENERATED: &[&str] = &[
    "<local-command",
    "<command-",
    "<system-reminder",
    "<bash-",
    "<user-prompt-submit-hook",
    "Caveat: ",
    "This session is being continued",
    "[Request interrupted",
];

impl Adapter for Claude {
    fn harness(&self) -> Harness {
        Harness::Claude
    }

    /// Each transcript, and the directory of the same name beside it,
    /// where Claude Code keeps the session's subagents' transcripts and
    /// its larger tool results. What it keeps elsewhere under its
    /// config directory (file history, todos, debug logs) it cleans up
    /// itself.
    fn deleted(&self, _native_id: &str, transcripts: &[PathBuf]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for t in transcripts {
            out.push(t.clone());
            let dir = t.with_extension("");
            if dir != *t && dir.is_dir() {
                out.push(dir);
            }
        }
        out
    }

    fn discover(&self, out: &mut Vec<Source>) {
        for root in self.stores.roots(Harness::Claude) {
            for dir in entries(&root.join("projects")) {
                out.extend(entries(&dir).filter_map(Self::source));
            }
        }
    }

    fn watched(&self) -> Vec<Watched> {
        self.stores.watched(Harness::Claude)
    }

    fn changed(&self, path: &Path, changes: &mut Changes) {
        (self.stores).changed(Harness::Claude, path, changes, Self::source);
    }

    /// A transcript is gone once its file is, or once its configuration
    /// directory is no longer one of [`Claude::stores`].
    fn gone(&self, path: &Path) -> bool {
        !path.exists() || !self.stores.holds(Harness::Claude, path)
    }

    fn line(&self, _source: &Source, line: &[u8], state: &mut LineState, out: &mut Parsed) {
        // Most bytes are tool output and tool calls; lines with no text
        // block are skipped before they are decoded.
        static TOOL_RESULT: LazyLock<memmem::Finder<'static>> =
            LazyLock::new(|| memmem::Finder::new(br#""tool_result""#));
        static TEXT_BLOCK: LazyLock<memmem::Finder<'static>> =
            LazyLock::new(|| memmem::Finder::new(br#""type":"text""#));
        if TOOL_RESULT.find(line).is_some() && TEXT_BLOCK.find(line).is_none() {
            return;
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Line<'a> {
            #[serde(rename = "type", borrow)]
            kind: Option<Cow<'a, str>>,
            #[serde(default)]
            is_sidechain: bool,
            #[serde(default)]
            is_meta: bool,
            #[serde(borrow)]
            origin: Option<Origin<'a>>,
            #[serde(borrow)]
            session_id: Option<Cow<'a, str>>,
            #[serde(borrow)]
            cwd: Option<Cow<'a, str>>,
            #[serde(borrow)]
            timestamp: Option<Cow<'a, str>>,
            #[serde(borrow)]
            subtype: Option<Cow<'a, str>>,
            compact_metadata: Option<CompactMetadata>,
            message: Option<Message>,
            ai_title: Option<String>,
            custom_title: Option<String>,
            summary: Option<String>,
        }
        #[derive(Deserialize)]
        struct Origin<'a> {
            #[serde(borrow)]
            kind: Option<Cow<'a, str>>,
        }
        #[derive(Deserialize)]
        struct Message {
            id: Option<String>,
            content: Option<Content>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CompactMetadata {
            pre_tokens: Option<u64>,
            post_tokens: Option<u64>,
        }
        let Ok(l) = serde_json::from_slice::<Line>(line) else {
            return;
        };
        if out.native_id.is_none() {
            out.native_id = l.session_id.map(Cow::into_owned);
        }
        if out.cwd.is_none() {
            out.cwd = l.cwd.map(Cow::into_owned);
        }
        let at = l.timestamp.as_deref().and_then(parse_time);
        match l.kind.as_deref() {
            Some("custom-title") => {
                if let Some(t) = l.custom_title.filter(|t| !t.trim().is_empty()) {
                    state.named = true;
                    state.titled = true;
                    out.title = Some(t);
                }
            }
            Some("ai-title") if !state.named => {
                if let Some(t) = l.ai_title.filter(|t| !t.trim().is_empty()) {
                    state.titled = true;
                    out.title = Some(t);
                }
            }
            Some("summary") if !state.titled => {
                out.title = l.summary.filter(|t| !t.trim().is_empty());
                state.titled = out.title.is_some();
            }
            Some("user")
                if !l.is_sidechain
                    && !l.is_meta
                    && l.origin.as_ref().and_then(|origin| origin.kind.as_deref())
                        != Some("task-notification") =>
            {
                let Some(content) = l.message.and_then(|m| m.content) else {
                    return;
                };
                let text = content.text_where(&["text"], |t| {
                    if let Some(typed) = rampant_claude::command_prompt(t) {
                        return Some(Cow::Owned(typed));
                    }
                    let trimmed = t.trim_start();
                    (!CLAUDE_GENERATED.iter().any(|p| trimmed.starts_with(p)) && typed(t))
                        .then_some(Cow::Borrowed(t))
                });
                // A context command is told by its notice: a clear by its
                // own, a compaction by its boundary.
                match Harness::Claude.context_command(&text) {
                    Some(ContextCommand::Clear) => out.push_notice(
                        at,
                        &Notice::ContextReset {
                            cause: ResetCause::Clear,
                        },
                    ),
                    Some(ContextCommand::Compact) => out.saw(at),
                    None => out.push(Role::User, at, &text),
                }
            }
            Some("system") if l.subtype.as_deref() == Some("compact_boundary") => {
                let meta = l.compact_metadata;
                out.push_notice(
                    at,
                    &Notice::Compacted {
                        pre_tokens: meta.as_ref().and_then(|m| m.pre_tokens),
                        post_tokens: meta.as_ref().and_then(|m| m.post_tokens),
                    },
                );
            }
            Some("assistant") if !l.is_sidechain => {
                out.saw(at);
                let Some(m) = l.message else { return };
                let content = m.content.unwrap_or_default();
                let text = content.text(&["text"]);
                let key = (m.id.unwrap_or_default(), fnv(&text));
                if !text.trim().is_empty() && state.last_reply.as_ref() != Some(&key) {
                    state.last_reply = Some(key);
                    out.push(Role::Assistant, at, &text);
                }
                for (id, name, input) in content.calls() {
                    if let Some(id) = id {
                        if state.calls.iter().any(|c| c == id) {
                            continue;
                        }
                        if state.calls.len() == CALLS_KEPT {
                            state.calls.remove(0);
                        }
                        state.calls.push(id.to_owned());
                    }
                    out.push_tool(at, rampant_claude::tool_kind(name), name, input);
                }
            }
            _ => out.saw(at),
        }
    }

    fn resume(&self, session: &SessionRef<'_>) -> Vec<String> {
        vec![
            "claude".to_owned(),
            "--resume".to_owned(),
            session.native_id.to_owned(),
        ]
    }
}

// ---------------------------------------------------------------- Pi

/// Pi: `<agent dir>/sessions/--<cwd slug>--/<time>_<session uuid>.jsonl`.
/// Pi may rewrite a file in place rather than append to it.
/// Pi's transcripts, under each of its agent directories.
pub struct Pi {
    pub stores: Stores,
}

impl Pi {
    /// The transcript at `path`, by its name.
    fn source(path: PathBuf) -> Option<Source> {
        has_ext(&path, "jsonl").then(|| Source {
            harness: Harness::Pi,
            native_id: stem(&path).and_then(|s| s.rsplit_once('_').map(|(_, id)| id.to_owned())),
            path,
            compressed: false,
        })
    }

    /// Pi's transcripts under agent directory `root`.
    pub fn at(root: PathBuf) -> Self {
        Self {
            stores: Stores::new(vec![Store::new(
                Harness::Pi,
                root,
                rampant_config::IMPLICIT_PROFILE,
            )]),
        }
    }
}

impl Adapter for Pi {
    fn harness(&self) -> Harness {
        Harness::Pi
    }

    fn discover(&self, out: &mut Vec<Source>) {
        for root in self.stores.roots(Harness::Pi) {
            for dir in entries(&root.join("sessions")) {
                out.extend(entries(&dir).filter_map(Self::source));
            }
        }
    }

    fn watched(&self) -> Vec<Watched> {
        self.stores.watched(Harness::Pi)
    }

    fn changed(&self, path: &Path, changes: &mut Changes) {
        (self.stores).changed(Harness::Pi, path, changes, Self::source);
    }

    /// A transcript is gone once its file is, or once its agent directory
    /// is no longer one of [`Pi::stores`].
    fn gone(&self, path: &Path) -> bool {
        !path.exists() || !self.stores.holds(Harness::Pi, path)
    }

    fn line(&self, _source: &Source, line: &[u8], _state: &mut LineState, out: &mut Parsed) {
        #[derive(Deserialize)]
        struct Line<'a> {
            #[serde(rename = "type", borrow)]
            kind: Option<Cow<'a, str>>,
            id: Option<String>,
            cwd: Option<String>,
            name: Option<String>,
            #[serde(borrow)]
            timestamp: Option<Cow<'a, str>>,
            message: Option<Message>,
        }
        #[derive(Deserialize)]
        struct Message {
            role: Option<String>,
            content: Option<Content>,
        }
        let Ok(l) = serde_json::from_slice::<Line>(line) else {
            return;
        };
        let at = l.timestamp.as_deref().and_then(parse_time);
        match l.kind.as_deref() {
            Some("session") => {
                out.native_id = l.id.or(out.native_id.take());
                out.cwd = l.cwd.or(out.cwd.take());
                out.saw(at);
            }
            Some("session_info") => {
                if let Some(name) = l.name.filter(|n| !n.trim().is_empty()) {
                    out.title = Some(name);
                }
            }
            Some("message") => {
                let Some(m) = l.message else { return };
                let role = match m.role.as_deref() {
                    Some("user") => Role::User,
                    Some("assistant") => Role::Assistant,
                    _ => return out.saw(at),
                };
                let content = m.content.unwrap_or_default();
                let text = content.text(&["text"]);
                let text = match role {
                    // Pi gets a prompt's texts as one, the lines naming
                    // its attachments' files first.
                    Role::User => rampant_model::without_leading_source_lines(&text),
                    _ => &text,
                };
                if text.trim().is_empty() {
                    out.saw(at);
                } else {
                    out.push(role, at, text);
                }
                if role == Role::Assistant {
                    for (_, name, input) in content.calls() {
                        let input = rampant_pi::normalise_input(name, input);
                        out.push_tool(at, rampant_pi::tool_kind(name), name, &input);
                    }
                }
            }
            _ => out.saw(at),
        }
    }

    fn rewrites_in_place(&self) -> bool {
        true
    }

    fn resume(&self, session: &SessionRef<'_>) -> Vec<String> {
        vec![
            "pi".to_owned(),
            "--session".to_owned(),
            session.path.to_string_lossy().into_owned(),
        ]
    }
}

#[cfg(test)]
mod tests;
