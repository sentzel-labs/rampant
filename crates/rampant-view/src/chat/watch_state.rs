//! A watch's state in words, as the desktop app's palette and popover say
//! it: in brief for a row, in full for its details, and whether it warns.

use rampant_protocol::{Repeat, WatchEnd, WatchPause, WatchState, WatchSummary};

/// Why a watch is paused, short enough for a row.
pub fn pause_brief(reason: &WatchPause) -> String {
    match reason {
        WatchPause::Failures { count, .. } => format!("Paused after {count} failed checks"),
        WatchPause::Blocked { .. } => "Paused: a source is blocked".into(),
        WatchPause::ModelUnavailable { .. } => "Paused: the checking model isn't available".into(),
        WatchPause::Other { detail } => format!("Paused: {}", crate::paths::tilde_in(detail)),
        WatchPause::User {} | WatchPause::Inconclusive { .. } => reason.text(),
    }
}

/// Whether a pause is a problem to look at, rather than one made by hand.
pub fn pause_warns(reason: &WatchPause) -> bool {
    !matches!(reason, WatchPause::User {})
}

/// How a watch ended.
pub fn end_text(reason: &WatchEnd) -> &'static str {
    match reason {
        WatchEnd::Stopped {} => "Stopped",
        WatchEnd::Matched { .. } => "Ended with its finding",
        WatchEnd::Expired {} => "Expired",
        WatchEnd::MaxRuns {} => "Ran all its checks",
        WatchEnd::Archived {} => "Stopped when its chat was archived",
        WatchEnd::FolderGone {} => "Ended: the chat's folder is gone",
        WatchEnd::Replaced { .. } => "Replaced by a new watch",
        WatchEnd::Other { .. } => "Ended",
    }
}

/// What a list of watches says of `watch`: its state in brief, in full
/// for its details, and whether it warns. An active one says how often it
/// checks, and a scheduled one when next, by `clock`.
pub fn summary(watch: &WatchSummary, clock: impl Fn(i64) -> String) -> (String, String, bool) {
    match &watch.state {
        WatchState::Active {} => {
            let every = watch.repeat.words();
            let mut detail = format!("Active, {}", rampant_protocol::lower_first(&every));
            if let Some(next) =
                (watch.next_ms).filter(|_| matches!(watch.repeat, Repeat::Cron { .. }))
            {
                detail += &format!(", next {}", clock(next));
            }
            (every, detail, false)
        }
        WatchState::Paused { reason, .. } => {
            (pause_brief(reason), reason.text(), pause_warns(reason))
        }
        WatchState::Ended { reason, .. } => {
            (end_text(reason).into(), end_text(reason).into(), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::fixtures::summary as watch;

    #[test]
    fn a_watch_says_how_it_is_doing() {
        let active = summary(&watch("a", WatchState::Active {}), |_| String::new());
        assert_eq!(active.1, "Active, every 15 minutes");
        assert!(!active.2);
        let failing = WatchState::Paused {
            reason: WatchPause::Failures {
                count: 3,
                last: "timeout".into(),
            },
            since_ms: 0,
        };
        let paused = summary(&watch("b", failing), |_| String::new());
        assert_eq!(paused.0, "Paused after 3 failed checks");
        assert_eq!(paused.1, "Paused after 3 failed checks: timeout");
        assert!(paused.2);
        let by_hand = WatchState::Paused {
            reason: WatchPause::User {},
            since_ms: 0,
        };
        assert!(!summary(&watch("c", by_hand), |_| String::new()).2);
    }
}
