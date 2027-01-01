//! The sidebar's model: what rampantd lists as projects, worktrees, agents
//! and shells ([`model`]), the focus view of it ([`focus`]) with the user's
//! folds and order ([`folds`]), the walk through sessions that need the
//! user ([`traversal`]), closing a project ([`close`]), typed snooze times
//! ([`snooze_time`]), usage limits ([`limit`]), how far a main checkout
//! is behind its remote ([`upstream`]) and merges in the background
//! ([`merge`]), and bringing back a former checkout ([`former`]).

pub mod clock;
pub mod close;
pub mod emoji;
pub mod focus;
pub mod folds;
pub mod former;
mod items;
pub mod limit;
pub mod merge;
pub mod model;
pub mod snooze_time;
pub mod traversal;
pub mod upstream;

use rampant_model::{InterruptReason, RunOutcome};
use rampant_protocol::{AttentionReason, SessionStatus};

pub use items::{
    Edge, Item, ItemKey, Part, RevealTarget, item_showing, items, items_after_heading,
};
pub use model::SidebarModel;

use model::{AgentRow, Setup};

/// What a shell did while it wasn't in view, the strongest last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    #[default]
    None,
    /// A command finished (OSC 133).
    Command,
    /// It rang its bell.
    Bell,
}

/// Now, by Rampant's clock, which a demo can hold still.
pub fn now_ms() -> i64 {
    rampant_core::clock::now_ms()
}

/// [`now_ms`] in the local time zone.
pub fn local_now() -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp_millis(now_ms())
        .map_or_else(chrono::Local::now, |t| t.with_timezone(&chrono::Local))
}

/// How long ago `ms` was, briefly: now, 5m, 3h, 2d.
pub fn ago(ms: i64, now_ms: i64) -> String {
    let minutes = (now_ms - ms).max(0) / 60_000;
    match minutes {
        0 => "now".to_owned(),
        m if m < 60 => format!("{m}m"),
        m if m < 1440 => format!("{}h", m / 60),
        m => format!("{}d", m / 1440),
    }
}

/// When a snooze of the coming week ends, briefly: wakes in 5m, wakes in
/// 3h, wakes in 2d.
pub fn wakes_in(at_ms: i64, now_ms: i64) -> String {
    if at_ms <= now_ms {
        return "waking".to_owned();
    }
    // Rounded up: "wakes in 1m" until it ends, never "now".
    let minutes = (at_ms - now_ms + 59_999) / 60_000;
    match minutes {
        m if m < 60 => format!("wakes in {m}m"),
        m if m < 1440 => format!("wakes in {}h", m / 60),
        m => format!("wakes in {}d", m / 1440),
    }
}

/// The glyph an agent's line shows for its state, which a front end draws
/// its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusGlyph {
    Idle,
    Running,
    Background,
    Failed,
    Stopped,
    Approval,
    Ask,
    Limited,
    Done,
}

/// The semantic colour role of a glyph, which a front end resolves from its
/// colour scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphTone {
    Faint,
    Muted,
    Soft,
    Accent,
    Run,
    Wait,
    Ask,
    Fail,
    Done,
}

/// The glyph and semantic colour role of an agent's state: what it waits on,
/// else what it or a subagent of its does. A subagent at work shows its
/// session at work, or waiting for approval, even once its lead's turn has
/// finished.
pub fn agent_status(row: Option<&AgentRow>) -> (StatusGlyph, GlyphTone) {
    let Some(row) = row else {
        return (StatusGlyph::Idle, GlyphTone::Faint);
    };
    let works = row.works_on_prompt();
    let cause = (row.effective.as_ref()).filter(|_| row.needs_attention() && !works);
    let finished = cause.is_some_and(|c| matches!(c.reason, AttentionReason::TurnCompleted {}));
    // A finished turn gives way to what follows it: subagents at work, or
    // a prompt rampantd holds.
    let follows =
        !row.subagents.is_empty() || (row.status == SessionStatus::Idle {} && row.queued > 0);
    // Nothing runs in a session whose worktree is still being set up.
    match row.setup {
        Some(Setup::Running) => return (StatusGlyph::Running, GlyphTone::Run),
        Some(Setup::Failed) => return (StatusGlyph::Failed, GlyphTone::Fail),
        Some(Setup::Interrupted) => return (StatusGlyph::Stopped, GlyphTone::Wait),
        None => {}
    }
    if let Some(cause) = cause.filter(|_| !(finished && follows)) {
        return match cause.reason {
            AttentionReason::Approval { .. } => (StatusGlyph::Approval, GlyphTone::Wait),
            AttentionReason::Secret {}
            | AttentionReason::Question {}
            | AttentionReason::UnsupportedRequest { .. } => (StatusGlyph::Ask, GlyphTone::Ask),
            AttentionReason::RateLimited { .. } => (StatusGlyph::Limited, GlyphTone::Wait),
            AttentionReason::TurnFailed { .. }
            | AttentionReason::SignedOut {}
            | AttentionReason::SpawnFailed { .. }
            | AttentionReason::RunLost { .. }
            | AttentionReason::ChecksNeedYou { .. }
            | AttentionReason::SetupStopped { message: Some(_) } => {
                (StatusGlyph::Failed, GlyphTone::Fail)
            }
            AttentionReason::SetupStopped { message: None } => {
                (StatusGlyph::Stopped, GlyphTone::Wait)
            }
            AttentionReason::TurnCompleted {} => (StatusGlyph::Done, GlyphTone::Done),
        };
    }
    if !works && row.waited_limit().is_some() {
        return (StatusGlyph::Limited, GlyphTone::Soft);
    }
    if !works && row.last_turn_failed {
        return (StatusGlyph::Failed, GlyphTone::Fail);
    }
    if row.subagents.iter().any(|s| s.needs_approval) {
        return (StatusGlyph::Approval, GlyphTone::Wait);
    }
    if works || !row.subagents.is_empty() {
        return (StatusGlyph::Running, GlyphTone::Run);
    }
    match row.status {
        SessionStatus::Working {} => (StatusGlyph::Running, GlyphTone::Run),
        SessionStatus::Failed { .. } => (StatusGlyph::Failed, GlyphTone::Fail),
        // A prompt sent to it starts its process again.
        SessionStatus::Ended { starting: true, .. } => (StatusGlyph::Running, GlyphTone::Run),
        // A dashed ring has no process, and is red when it died badly; a
        // solid one has.
        SessionStatus::Ended {
            ref outcome,
            stopped,
            ..
        } => match abnormal_exit(outcome, stopped) {
            Some(_) => (StatusGlyph::Stopped, GlyphTone::Fail),
            None => (StatusGlyph::Stopped, GlyphTone::Faint),
        },
        SessionStatus::New {} => (StatusGlyph::Idle, GlyphTone::Faint),
        // rampantd holds the prompt, as while a merge rewrites its checkout;
        // the chat shows it sent.
        SessionStatus::Idle {} if row.queued > 0 => (StatusGlyph::Running, GlyphTone::Soft),
        SessionStatus::Idle {} if row.background.is_some() => {
            (StatusGlyph::Background, GlyphTone::Muted)
        }
        // The mark of a finished turn, without the colour that asks the
        // user to look.
        SessionStatus::Idle {} if row.finished_for_agents() => {
            (StatusGlyph::Done, GlyphTone::Muted)
        }
        SessionStatus::Idle {} | SessionStatus::Blocked {} => (StatusGlyph::Idle, GlyphTone::Muted),
    }
}

/// How an agent's process died when that wasn't calm, as a few words: a
/// non-zero status, a signal or a crashed shim. A process the user stopped,
/// that Rampant stopped, or that a restart took, died calmly.
pub fn abnormal_exit(outcome: &RunOutcome, stopped: bool) -> Option<String> {
    if stopped {
        return None;
    }
    match outcome {
        RunOutcome::Exited {
            signal: Some(signal),
            ..
        } => Some(format!("signal {signal}")),
        RunOutcome::Exited {
            status: Some(status),
            ..
        } if *status != 0 => Some(format!("code {status}")),
        RunOutcome::Interrupted {
            reason: InterruptReason::ShimCrash,
        } => Some("crashed".to_owned()),
        _ => None,
    }
}

/// Whether `row`'s agent has a process, or is about to.
pub fn has_process(row: &AgentRow) -> bool {
    match row.status {
        SessionStatus::Ended { starting, .. } => starting,
        SessionStatus::New {} | SessionStatus::Failed { .. } => false,
        _ => true,
    }
}
