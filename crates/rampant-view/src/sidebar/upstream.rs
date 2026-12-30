//! How far the main checkout's branch is behind its remote branch: a count
//! on its line, which a click brings up to date, and a line of its card.
//! The count comes after everything else on the line, so that nothing there
//! moves as it comes, changes or goes.

use rampant_protocol::UpstreamRow;

use super::ago;
use super::model::WorktreeGroup;
use crate::fmt::plural;

/// The remote branch `group`'s branch is behind, and by how many commits,
/// as far as rampantd knows now.
pub fn behind(group: &WorktreeGroup) -> Option<(&UpstreamRow, u64)> {
    let upstream = group.upstream.as_ref()?;
    let behind = upstream.behind.filter(|n| *n > 0)?;
    Some((upstream, behind))
}

/// What the count's tooltip says: what a click does, or why it won't.
pub fn tooltip(label: &str, upstream: &UpstreamRow, behind: u64) -> String {
    let commits = plural(behind as usize, "commit", "commits");
    let name = &upstream.name;
    match upstream.ahead {
        0 => format!("Update {label}: {commits} behind {name}"),
        ahead => format!("{label} and {name} have diverged: {ahead} ahead, {behind} behind"),
    }
}

/// The line `group`'s card has about its remote branch.
pub fn summary(group: &WorktreeGroup, now_ms: i64) -> Option<String> {
    let upstream = group.upstream.as_ref()?;
    let name = &upstream.name;
    if upstream.failed {
        let last = match upstream.checked_ms {
            Some(at) if now_ms - at < 60_000 => ", last checked just now".to_owned(),
            Some(at) => format!(", last checked {} ago", ago(at, now_ms)),
            None => String::new(),
        };
        return Some(format!("Couldn't check {name}{last}"));
    }
    let behind = upstream.behind?;
    Some(match (behind, upstream.ahead) {
        (0, 0) => format!("Up to date with {name}"),
        (0, ahead) => format!(
            "{} ahead of {name}",
            plural(ahead as usize, "commit", "commits")
        ),
        (behind, 0) => format!(
            "{} behind {name}",
            plural(behind as usize, "commit", "commits")
        ),
        (behind, ahead) => format!("{ahead} ahead of {name}, {behind} behind"),
    })
}

/// A character's width in the count, its arrow with the gap after it, and
/// the gap before, in design px.
pub const CHAR: f32 = 6.2;
pub const LEAD: f32 = 15.;
pub const GAP: f32 = 7.;

/// The count as `room` px have it: `3 behind`, else `3`.
pub fn text(behind: u64, room: f32) -> String {
    let full = format!("{behind} behind");
    match width_of(&full) <= room {
        true => full,
        false => behind.to_string(),
    }
}

pub fn width_of(text: &str) -> f32 {
    text.chars().count() as f32 * CHAR + LEAD
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream(behind: Option<u64>, ahead: u64) -> UpstreamRow {
        UpstreamRow {
            name: "origin/main".into(),
            behind,
            ahead,
            failed: false,
            checked_ms: None,
        }
    }

    #[test]
    fn the_count_gives_up_its_word_before_its_number() {
        assert_eq!(text(3, 200.), "3 behind");
        assert_eq!(text(3, 30.), "3");
        assert_eq!(text(120, -10.), "120");
    }

    #[test]
    fn the_tooltip_says_what_a_click_does() {
        let tip = |up: UpstreamRow| tooltip("main", &up, up.behind.unwrap());
        assert_eq!(
            tip(upstream(Some(1), 0)),
            "Update main: 1 commit behind origin/main"
        );
        assert_eq!(
            tip(upstream(Some(3), 2)),
            "main and origin/main have diverged: 2 ahead, 3 behind"
        );
    }
}
