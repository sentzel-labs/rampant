//! A turn's clock on an agent's line, as the desktop app's sidebar shows it
//! (`rampant-app`'s `sidebar/clock.rs`), without a colour: what its time
//! slot says, the words for it, and when the slot next reads differently;
//! and what an armed session's clock mark says ([`armed_words`]).
//!
//! The clock counts work: it pauses while the turn waits on the user's
//! answer, and the slot then says how long it has waited instead.

use rampant_protocol::{Armed, AttentionReason, SessionStatus, TurnClock, lower_first};

use super::model::AgentRow;
use super::{GlyphTone, agent_status, ago};
use crate::fmt::duration;

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// A turn's work where room is short: `12s` in its first minute, then
/// `4m`, `1h 3m` and `1d 2h`, rounded down.
pub fn run_time(ms: i64) -> String {
    let secs = ms.max(0) / SECOND;
    let (m, h) = (secs / 60, secs / 3600);
    let (d, sub) = (h / 24, |n: i64, unit| {
        if n > 0 {
            format!(" {n}{unit}")
        } else {
            String::new()
        }
    });
    match () {
        _ if secs < 60 => format!("{secs}s"),
        _ if m < 60 => format!("{m}m"),
        _ if h < 24 => format!("{h}h{}", sub(m % 60, "m")),
        _ => format!("{d}d{}", sub(h % 24, "h")),
    }
}

/// Where an agent's turn is, as its line's time slot tells it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Working {
        worked_ms: i64,
    },
    Waiting {
        since_ms: i64,
        worked_ms: Option<i64>,
    },
    Quiet {
        ms: i64,
        worked_ms: Option<i64>,
    },
}

fn phase(row: &AgentRow, now_ms: i64) -> Option<Phase> {
    // A draft or a session setting up has no turn yet.
    if row.status == (SessionStatus::New {}) {
        return None;
    }
    let cause_ms = (row.effective.as_ref())
        .filter(|_| row.needs_attention())
        .map(|c| c.cause_ms);
    let phase = match (&row.status, row.clock) {
        (SessionStatus::Working {}, Some(clock @ TurnClock::Working { .. })) => Phase::Working {
            worked_ms: clock.worked_ms(now_ms).unwrap_or(0),
        },
        (
            SessionStatus::Blocked {},
            Some(TurnClock::Waiting {
                since_ms,
                worked_ms,
            }),
        ) => Phase::Waiting {
            since_ms,
            worked_ms,
        },
        (SessionStatus::Blocked {}, _) => Phase::Waiting {
            since_ms: cause_ms.unwrap_or(row.last_activity_ms),
            worked_ms: None,
        },
        (_, clock) => Phase::Quiet {
            ms: cause_ms.unwrap_or(row.last_activity_ms),
            worked_ms: match clock {
                Some(TurnClock::Ended { worked_ms }) => Some(worked_ms),
                _ => None,
            },
        },
    };
    match phase {
        Phase::Waiting { since_ms: ms, .. } | Phase::Quiet { ms, .. } if ms <= 0 => None,
        phase => Some(phase),
    }
}

/// What an agent line's time slot shows, and the words a hover gives.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub text: String,
    pub tone: GlyphTone,
    pub tip: Option<String>,
}

/// The time slot of `row`'s line at `now_ms`. Working, it is the turn's
/// clock in the run tone. Waiting on the user, it is how long it has
/// waited, in the glyph's tone. Otherwise, how long ago it last did
/// anything, faint.
pub fn slot(row: &AgentRow, now_ms: i64) -> Option<Slot> {
    Some(match phase(row, now_ms)? {
        Phase::Working { worked_ms } => Slot {
            text: run_time(worked_ms),
            tone: GlyphTone::Run,
            tip: Some("How long this turn has worked".to_owned()),
        },
        Phase::Waiting {
            since_ms,
            worked_ms,
        } => {
            let what = match row.effective.as_ref().map(|c| &c.reason) {
                Some(
                    AttentionReason::Secret {}
                    | AttentionReason::Question {}
                    | AttentionReason::UnsupportedRequest { .. },
                ) => "Waiting for your answer",
                _ => "Waiting for approval",
            };
            let before = worked_ms.map_or_else(String::new, |ms| {
                format!(" · worked {} before that", duration(ms / SECOND))
            });
            Slot {
                text: ago(since_ms, now_ms),
                tone: agent_status(Some(row)).1,
                tip: Some(format!("{what}{before}")),
            }
        }
        Phase::Quiet { ms, worked_ms } => Slot {
            text: ago(ms, now_ms),
            tone: GlyphTone::Faint,
            tip: worked_ms.map(|ms| format!("Its last turn worked for {}", duration(ms / SECOND))),
        },
    })
}

/// `row`'s times in words, with room for exact ones: `working 4m 12s`,
/// `waiting 3m · worked 2m 14s`. `None` while no turn runs.
pub fn words(row: &AgentRow, now_ms: i64) -> Option<String> {
    match phase(row, now_ms)? {
        Phase::Working { worked_ms } => Some(format!("working {}", duration(worked_ms / SECOND))),
        Phase::Waiting {
            since_ms,
            worked_ms,
        } => {
            let waited = match ago(since_ms, now_ms) {
                now if now == "now" => "waiting since just now".to_owned(),
                ago => format!("waiting {ago}"),
            };
            Some(match worked_ms {
                Some(ms) => format!("{waited} · worked {}", duration(ms / SECOND)),
                None => waited,
            })
        }
        Phase::Quiet { .. } => None,
    }
}

/// When `row`'s time slot, or the time of a subagent at work under it,
/// next reads differently after `now_ms`.
pub fn next_change(row: &AgentRow, now_ms: i64) -> Option<i64> {
    let at = |elapsed: i64, step: i64| now_ms + step - elapsed % step;
    let running = |elapsed| match elapsed {
        t if t < MINUTE => at(t, SECOND),
        t if t < DAY => at(t, MINUTE),
        t => at(t, HOUR),
    };
    let lead = phase(row, now_ms).map(|phase| match phase {
        Phase::Working { worked_ms } => running(worked_ms),
        Phase::Waiting { since_ms: ms, .. } | Phase::Quiet { ms, .. } => {
            match (now_ms - ms).max(0) {
                t if t < HOUR => at(t, MINUTE),
                t if t < DAY => at(t, HOUR),
                t => at(t, DAY),
            }
        }
    });
    let subagents = (row.subagents.iter())
        .filter(|s| !s.needs_approval)
        .filter_map(|s| Some(running((now_ms - s.started_ms?).max(0))));
    lead.into_iter().chain(subagents).min()
}

/// What is armed to wake an agent without the user, a line each: "Wakes
/// at 14:30", "Heartbeat every 30 minutes", "Watching CI", "2 watches
/// running".
pub fn armed_words(armed: &Armed, now_ms: i64) -> Vec<String> {
    let mut lines = Vec::new();
    if let (1.., Some(at)) = (armed.wake_ups, armed.wake_at_ms) {
        let time = crate::fmt::clock(at, now_ms);
        // One with its date reads "Wakes Dec 27 00:21".
        let on = if time.contains(' ') { "" } else { "at " };
        lines.push(match armed.wake_ups {
            _ if at <= now_ms => "Wake-up due".to_owned(),
            1 => format!("Wakes {on}{time}"),
            n => format!("{n} wake-ups, first {on}{time}"),
        });
    }
    match (
        armed.heartbeats,
        armed.repeat.as_ref().and_then(|r| r.repeat()),
    ) {
        (0, _) => {}
        (1, Some(repeat)) => lines.push(format!("Heartbeat {}", lower_first(&repeat.words()))),
        (1, None) => lines.push("1 heartbeat".to_owned()),
        (n, _) => lines.push(format!("{n} heartbeats")),
    }
    if armed.ci {
        lines.push("Watching CI".to_owned());
    }
    match armed.watches {
        0 => {}
        1 => lines.push("1 watch running".to_owned()),
        n => lines.push(format!("{n} watches running")),
    }
    lines
}

#[cfg(test)]
mod tests {
    use chrono::{Local, TimeZone};
    use rampant_protocol::{AttentionRank, EffectiveAttention, HeartbeatCadence};

    use super::*;

    fn row(status: SessionStatus) -> AgentRow {
        AgentRow {
            id: "01JEB6Q8Z3M4N5P6Q7R8S9T001".parse().unwrap(),
            harness: rampant_model::Harness::Claude,
            approvals: Default::default(),
            title: "agent".into(),
            titled: true,
            cwd: "/a".into(),
            profile: String::new(),
            elsewhere: None,
            status,
            clock: None,
            open_request: None,
            open_request_ids: Vec::new(),
            unseen: false,
            completed: false,
            last_turn_failed: false,
            needs_you: false,
            effective: None,
            usage_limit: None,
            disposition: None,
            stop: None,
            draft: false,
            queued: 0,
            underway: false,
            armed: None,
            unprompted: false,
            setup: None,
            background: None,
            project: None,
            worktree: None,
            created_ms: 0,
            last_activity_ms: 0,
            side_chat_of: None,
            parent: None,
            model: None,
            subagents: Vec::new(),
        }
    }

    fn working(since_ms: i64, prior_ms: i64) -> AgentRow {
        AgentRow {
            clock: Some(TurnClock::Working { since_ms, prior_ms }),
            ..row(SessionStatus::Working {})
        }
    }

    fn waiting(reason: AttentionReason, since_ms: i64, worked_ms: Option<i64>) -> AgentRow {
        AgentRow {
            clock: Some(TurnClock::Waiting {
                since_ms,
                worked_ms,
            }),
            needs_you: true,
            effective: Some(EffectiveAttention {
                rank: AttentionRank::NeedsYou,
                reason,
                cause_id: "c".into(),
                cause_ms: since_ms,
            }),
            ..row(SessionStatus::Blocked {})
        }
    }

    fn slot_text(row: &AgentRow, now: i64) -> String {
        slot(row, now).unwrap().text
    }

    #[test]
    fn a_working_line_shows_its_turns_work_in_the_run_tone() {
        // 75s of work before a wait, then 4m 12s since it resumed.
        let now = 1_000_000;
        let row = working(now - 252 * SECOND, 75 * SECOND);
        let shown = slot(&row, now).unwrap();
        assert_eq!((shown.text.as_str(), shown.tone), ("5m", GlyphTone::Run));
        assert_eq!(words(&row, now).as_deref(), Some("working 5m 27s"));
        assert_eq!(next_change(&row, now), Some(now + 33 * SECOND));
        let fresh = working(now - 12_400, 0);
        assert_eq!(slot_text(&fresh, now), "12s");
        assert_eq!(next_change(&fresh, now), Some(now + 600));
    }

    #[test]
    fn older_clocks_wake_at_the_next_visible_change() {
        let now = 10 * DAY;
        let check = |agent: AgentRow, delay| {
            let due = now + delay;
            assert_eq!(next_change(&agent, now), Some(due));
            assert_eq!(slot_text(&agent, now), slot_text(&agent, due - 1));
            assert_ne!(slot_text(&agent, now), slot_text(&agent, due));
        };
        for (age, delay) in [
            (HOUR - 1, 1),
            (HOUR, HOUR),
            (DAY - MINUTE, MINUTE),
            (DAY + HOUR, DAY - HOUR),
        ] {
            let mut idle = row(SessionStatus::Idle {});
            idle.last_activity_ms = now - age;
            check(idle, delay);
            check(
                waiting(AttentionReason::Question {}, now - age, None),
                delay,
            );
        }
        check(working(now - HOUR, 0), MINUTE);
        check(working(now - DAY, MINUTE), HOUR - MINUTE);
    }

    #[test]
    fn a_waiting_line_shows_how_long_it_waited_in_the_glyphs_tone() {
        let now = 10_000_000;
        let approval = waiting(
            AttentionReason::Approval {
                tool: "Bash".into(),
            },
            now - 3 * MINUTE - 5 * SECOND,
            Some(134 * SECOND),
        );
        let shown = slot(&approval, now).unwrap();
        assert_eq!((shown.text.as_str(), shown.tone), ("3m", GlyphTone::Wait));
        assert_eq!(
            shown.tip.as_deref(),
            Some("Waiting for approval · worked 2m 14s before that")
        );
        assert_eq!(
            words(&approval, now).as_deref(),
            Some("waiting 3m · worked 2m 14s")
        );
        let question = waiting(AttentionReason::Question {}, now - 20 * SECOND, None);
        let shown = slot(&question, now).unwrap();
        assert_eq!((shown.text.as_str(), shown.tone), ("now", GlyphTone::Ask));
        assert_eq!(shown.tip.as_deref(), Some("Waiting for your answer"));
        assert_eq!(
            words(&question, now).as_deref(),
            Some("waiting since just now")
        );
    }

    #[test]
    fn a_new_session_has_no_clock() {
        assert_eq!(slot(&row(SessionStatus::New {}), 5 * DAY), None);
    }

    #[test]
    fn the_armed_words_say_what_is_armed() {
        let at = |day, hour, min| {
            let time = Local.with_ymd_and_hms(2026, 1, day, hour, min, 0);
            time.unwrap().timestamp_millis()
        };
        let now = at(5, 12, 0);
        let wake = |wake_ups, ms| Armed {
            wake_ups,
            wake_at_ms: Some(ms),
            ..Armed::default()
        };
        assert_eq!(
            armed_words(&wake(1, at(5, 14, 30)), now),
            ["Wakes at 14:30"]
        );
        assert_eq!(
            armed_words(&wake(1, at(6, 0, 21)), now),
            ["Wakes Jan 6 00:21"]
        );
        assert_eq!(
            armed_words(&wake(3, at(5, 14, 30)), now),
            ["3 wake-ups, first at 14:30"]
        );
        assert_eq!(armed_words(&wake(1, now), now), ["Wake-up due"]);
        let all = Armed {
            heartbeats: 1,
            repeat: Some(HeartbeatCadence::Every {
                every_ms: 30 * 60_000,
            }),
            ci: true,
            watches: 2,
            ..wake(1, at(5, 14, 30))
        };
        assert_eq!(
            armed_words(&all, now),
            [
                "Wakes at 14:30",
                "Heartbeat every 30 minutes",
                "Watching CI",
                "2 watches running"
            ]
        );
    }
}
