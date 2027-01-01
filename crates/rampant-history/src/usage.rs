//! What each harness's logs say its model calls used.
//!
//! A log is any file of a session that tells of model calls: its
//! transcript, and those of its subagents, which the history doesn't list.
//! [`logs`] finds them, and [`line`] reads one line of one into a [`Call`]
//! if it tells of one. A call has a key that stays the same wherever it is
//! written: a fork's log repeats the calls of its source, and a transcript
//! repeats a call for each part of its reply, with its tokens so far.
//!
//! - **Claude**: a call's message carries its tokens, which of the cache
//!   writes last an hour among them, and no cost. Subagents' transcripts are
//!   in a directory named as the session, beside its transcript.
//! - **Pi**: a call's message carries its tokens and cost. So do the entries
//!   of compactions and summaries of branches, results of tools that called
//!   a model, and entries of type `usage`, of which only the last names its
//!   model. The cost is 0 for a model whose price Pi doesn't know.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use memchr::memmem;
use rampant_model::parse_time;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::adapters::{Adapter, Stores};
use crate::{Harness, Source};

/// The tokens of one model call, or of several together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Input neither read from the cache nor written to it.
    pub input: u64,
    pub cache_read: u64,
    /// Input written to the cache, `cache_write_1h` included.
    pub cache_write: u64,
    /// What was written to be kept for an hour rather than minutes.
    pub cache_write_1h: u64,
    pub output: u64,
}

impl Tokens {
    pub fn is_zero(&self) -> bool {
        self.input + self.cache_read + self.cache_write + self.output == 0
    }
}

/// One model call.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// The same wherever the call is written.
    pub key: i64,
    pub at_ms: i64,
    /// '' where the log doesn't name it.
    pub model: String,
    pub tokens: Tokens,
    /// Whether the provider served it faster, at a price of its own; `None`
    /// if at a speed whose price isn't known.
    pub fast: Option<bool>,
    /// What the harness says it cost.
    pub cost_usd: Option<f64>,
}

/// What a log's lines so far say of those after them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The harness's ID of the session that started this one as a subagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

/// Every log there is, of the harnesses that keep files, with the ID of the
/// session whose calls it tells of.
pub fn logs(adapters: &[Box<dyn Adapter>], stores: &Stores) -> Vec<Source> {
    let mut out = Vec::new();
    for adapter in adapters {
        adapter.discover(&mut out);
    }
    out.retain(|s| s.native_id.as_deref().is_some_and(crate::native_id_ok));
    for root in stores.roots(Harness::Claude) {
        for project in dirs(&root.join("projects")) {
            for session in dirs(&project) {
                let Some(id) = session.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if crate::native_id_ok(id) {
                    nested(&session.join("subagents"), id, 4, &mut out);
                }
            }
        }
    }
    out
}

fn dirs(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// The transcripts of the subagents of Claude session `id` in `dir`, up to
/// `depth` directories down.
fn nested(dir: &Path, id: &str, depth: u32, out: &mut Vec<Source>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 {
                nested(&path, id, depth - 1, out);
            }
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            out.push(Source {
                harness: Harness::Claude,
                path,
                compressed: false,
                native_id: Some(id.to_owned()),
            });
        }
    }
}

fn key(parts: &[&str]) -> i64 {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    let hash = hash.finalize();
    i64::from_le_bytes(hash[..8].try_into().expect("a hash is longer"))
}

/// The call that `line` of `source` tells of, if it tells of one.
pub fn line(source: &Source, line: &[u8], state: &mut State) -> Option<Call> {
    let call = match source.harness {
        Harness::Claude => claude(line, state),
        Harness::Pi => pi(line, state),
    };
    call.filter(|c| !c.tokens.is_zero())
}

fn has(line: &[u8], needle: &str) -> bool {
    memmem::find(line, needle.as_bytes()).is_some()
}

fn claude(line: &[u8], state: &mut State) -> Option<Call> {
    #[derive(Deserialize)]
    struct Line<'a> {
        #[serde(rename = "type", borrow)]
        kind: Cow<'a, str>,
        #[serde(borrow, default)]
        timestamp: Cow<'a, str>,
        #[serde(borrow, default)]
        cwd: Option<Cow<'a, str>>,
        #[serde(borrow)]
        message: Message<'a>,
    }
    #[derive(Deserialize)]
    struct Message<'a> {
        #[serde(borrow, default)]
        id: Cow<'a, str>,
        #[serde(borrow, default)]
        model: Cow<'a, str>,
        #[serde(default)]
        usage: Usage,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Usage {
        input_tokens: u64,
        cache_read_input_tokens: u64,
        cache_creation_input_tokens: u64,
        output_tokens: u64,
        cache_creation: Option<Writes>,
        speed: Option<String>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Writes {
        ephemeral_1h_input_tokens: u64,
    }
    if !has(line, "\"assistant\"") || !has(line, "\"usage\"") {
        return None;
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    let message = line.message;
    // Claude's own words, such as an error's, call no model.
    if line.kind != "assistant" || message.id.is_empty() || message.model == "<synthetic>" {
        return None;
    }
    if state.cwd.is_none() {
        state.cwd = line.cwd.map(Cow::into_owned);
    }
    let usage = message.usage;
    let fast = Some(usage.speed.as_deref() == Some("fast"));
    Some(Call {
        key: key(&["claude", &message.id]),
        at_ms: parse_time(&line.timestamp)?,
        model: message.model.into_owned(),
        tokens: Tokens {
            input: usage.input_tokens,
            cache_read: usage.cache_read_input_tokens,
            cache_write: usage.cache_creation_input_tokens,
            cache_write_1h: (usage
                .cache_creation
                .unwrap_or_default()
                .ephemeral_1h_input_tokens)
                .min(usage.cache_creation_input_tokens),
            output: usage.output_tokens,
        },
        fast,
        cost_usd: None,
    })
}

fn pi(line: &[u8], state: &mut State) -> Option<Call> {
    #[derive(Deserialize)]
    struct Line<'a> {
        #[serde(rename = "type", borrow, default)]
        kind: Cow<'a, str>,
        #[serde(borrow, default)]
        id: Cow<'a, str>,
        #[serde(borrow, default)]
        timestamp: Cow<'a, str>,
        #[serde(borrow, default)]
        cwd: Option<Cow<'a, str>>,
        #[serde(borrow, default)]
        message: Option<Message<'a>>,
        #[serde(borrow, default)]
        provider: Option<Cow<'a, str>>,
        #[serde(borrow, default)]
        model: Option<Cow<'a, str>>,
        #[serde(default)]
        usage: Option<Usage>,
    }
    #[derive(Deserialize)]
    struct Message<'a> {
        #[serde(borrow, default)]
        role: Cow<'a, str>,
        #[serde(borrow, default)]
        provider: Option<Cow<'a, str>>,
        #[serde(borrow, default)]
        model: Option<Cow<'a, str>>,
        #[serde(default)]
        usage: Option<Usage>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Usage {
        input: u64,
        cache_read: u64,
        cache_write: u64,
        output: u64,
        cost: Option<Cost>,
    }
    #[derive(Deserialize)]
    struct Cost {
        total: f64,
    }
    let first = state.cwd.is_none() && has(line, "\"session\"");
    if !first && !has(line, "\"usage\"") {
        return None;
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    if line.kind == "session" {
        state.cwd = line.cwd.map(Cow::into_owned);
        return None;
    }
    let (provider, model, usage) = match &*line.kind {
        "message" => (line.message)
            .filter(|m| matches!(&*m.role, "assistant" | "toolResult"))
            .map(|m| (m.provider, m.model, m.usage))?,
        "compaction" | "branch_summary" | "usage" => (line.provider, line.model, line.usage),
        _ => return None,
    };
    let usage = usage?;
    Some(Call {
        key: key(&["pi", &line.id, &line.timestamp]),
        at_ms: parse_time(&line.timestamp)?,
        model: match (provider, model) {
            (Some(provider), Some(model)) => format!("{provider}/{model}"),
            _ => String::new(),
        },
        tokens: Tokens {
            input: usage.input,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            cache_write_1h: 0,
            output: usage.output,
        },
        fast: Some(false),
        cost_usd: usage.cost.map(|c| c.total).filter(|c| *c > 0.),
    })
}
