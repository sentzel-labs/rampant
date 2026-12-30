//! How heartbeats read in the chat: the call that set a wake-up, the
//! parts of a prompt a heartbeat sent, and those to come.

use rampant_model::{ItemBody, ToolKind, ToolOutcome};
use rampant_protocol::Heartbeat;

/// The ID of the wake-up a finished `rampant agent heartbeat add` call set,
/// as its output says: such a call shows as the wake-up's row instead.
pub fn wake_up_set(body: &ItemBody) -> Option<&str> {
    let ItemBody::ToolCall {
        tool: ToolKind::Bash,
        input,
        result: Some(result),
        ..
    } = body
    else {
        return None;
    };
    let command = input.get("command").and_then(|c| c.as_str())?;
    if !(command.contains("heartbeat add") || command.contains("heartbeat create")) {
        return None;
    }
    // A command that failed, or that printed more than the one line an add
    // does, has more to show than the wake-up it set.
    if result.outcome != ToolOutcome::Success || result.preview.trim().lines().count() > 2 {
        return None;
    }
    result.preview.lines().find_map(|line| {
        let (id, _) = line.strip_prefix("wake-up ")?.split_once(':')?;
        (!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())).then_some(id)
    })
}

/// A prompt a heartbeat sent, in the parts it is drawn in: the line that
/// says which wake it is, the agent's own prompt, and the closing line that
/// says how to remove the heartbeat, if it has one.
pub fn wake_parts(text: &str) -> (&str, &str, Option<&str>) {
    let (head, rest) = text.split_once('\n').unwrap_or((text, ""));
    match rest.rsplit_once('\n') {
        Some((body, foot)) if foot.starts_with("(Remove it with ") => (head, body, Some(foot)),
        _ if rest.starts_with("(Remove it with ") => (head, "", Some(rest)),
        _ => (head, rest, None),
    }
}

/// When the heartbeat next wakes the agent: now if a wake is due.
pub fn next(beat: &Heartbeat) -> i64 {
    beat.pending_ms.or(beat.next_ms).unwrap_or(i64::MAX)
}

/// The live wake-ups, then the live repeating heartbeats, each by when
/// they wake next.
pub fn live(beats: &[Heartbeat]) -> (Vec<&Heartbeat>, Vec<&Heartbeat>) {
    let (mut wakes, mut repeats): (Vec<_>, Vec<_>) = (beats.iter())
        .filter(|b| b.ended.is_none())
        .partition(|b| b.cadence.once());
    wakes.sort_by_key(|b| next(b));
    repeats.sort_by_key(|b| next(b));
    (wakes, repeats)
}
