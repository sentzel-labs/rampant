//! What a server's workers did while this machine was away from it: once
//! a server it synced with before is back, the activity it logged since
//! the record's cursor is paged through (`FetchReq::ActivitySince`, with
//! [`RecoveryTracker`]) and summed up under the server's header until
//! dismissed.

use rampant_protocol::{FetchBody, FetchError, FetchReq, RemoteActivity, RemoteActivityKind};
use rampant_remote::reconnect::{ACTIVITY_PAGE_LIMIT, RecoveryTracker};

use super::hosts::Why;
use super::{Effect, Server};

/// What a server did while away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// In a few words: "2 workers finished · 1 merged".
    pub headline: String,
    /// A line per event, newest last.
    pub lines: Vec<String>,
    /// The server no longer keeps all of it.
    pub partial: bool,
}

impl Summary {
    pub fn of(rows: &[RemoteActivity], partial: bool) -> Option<Self> {
        if rows.is_empty() {
            return None;
        }
        let count =
            |kind: fn(&RemoteActivityKind) -> bool| rows.iter().filter(|r| kind(&r.kind)).count();
        let started = count(|k| matches!(k, RemoteActivityKind::WorkerStarted {}));
        let finished = count(|k| matches!(k, RemoteActivityKind::WorkerCompleted {}));
        let merged = count(|k| matches!(k, RemoteActivityKind::WorkerMerged {}));
        let plural = rampant_view::fmt::plural;
        let mut parts = Vec::new();
        if finished > 0 {
            parts.push(format!(
                "{} finished",
                plural(finished, "worker", "workers")
            ));
        }
        if merged > 0 {
            parts.push(format!("{merged} merged"));
        }
        if started > 0 {
            parts.push(format!("{started} started"));
        }
        let mut headline = parts.join(" · ");
        if partial {
            headline.push_str(" (and earlier, no longer kept)");
        }
        let lines = (rows.iter())
            .map(|r| {
                let what = match r.kind {
                    RemoteActivityKind::WorkerStarted {} => "started",
                    RemoteActivityKind::WorkerCompleted {} => "finished",
                    RemoteActivityKind::WorkerMerged {} => "merged",
                };
                let about = (r.summary.clone())
                    .or_else(|| r.worktree.clone())
                    .unwrap_or_else(|| r.session.to_string());
                format!("A worker {what}: {about}")
            })
            .collect();
        Some(Self {
            headline,
            lines,
            partial,
        })
    }
}

fn fetch(server: &Server, after_seq: u64, generation: u64, connection: u64) -> Effect {
    Effect::Fetch {
        server: server.id().clone(),
        req: FetchReq::ActivitySince {
            after_seq,
            limit: ACTIVITY_PAGE_LIMIT,
        },
        why: Why::Activity {
            generation,
            connection,
        },
    }
}

/// Starts catching up on `server`, which is back.
pub(super) fn begin(recovery: &mut RecoveryTracker, server: &Server) -> Vec<Effect> {
    let connection = server.sync.state().connection();
    let cursor = server.record.last_activity_seq;
    let (generation, after) = recovery.begin(server.id().clone(), connection, cursor);
    vec![fetch(server, after, generation, connection)]
}

/// Asks a server connected to for the first time how far its activity
/// goes, to catch up from there next time.
pub(super) fn mark(server: &Server) -> Vec<Effect> {
    vec![Effect::Fetch {
        server: server.id().clone(),
        req: FetchReq::ActivitySince {
            after_seq: server.record.last_activity_seq,
            limit: 1,
        },
        why: Why::ActivityMark,
    }]
}

/// The answer to [`mark`]: whether the cursor moved.
pub(super) fn marked(server: &mut Server, body: Result<FetchBody, FetchError>) -> bool {
    let Ok(FetchBody::ActivitySince { seq, .. }) = body else {
        return false;
    };
    let cursor = &mut server.record.last_activity_seq;
    let moved = seq > *cursor;
    *cursor = seq.max(*cursor);
    moved
}

/// A page of the catch-up: the fetch of the next, or the summary and what
/// to say of it once done.
pub(super) fn page(
    recovery: &mut RecoveryTracker,
    server: &mut Server,
    generation: u64,
    connection: u64,
    body: Result<FetchBody, FetchError>,
) -> (Vec<Effect>, Option<String>) {
    let id = server.id().clone();
    let Ok(FetchBody::ActivitySince {
        rows,
        seq,
        truncated,
    }) = body
    else {
        recovery.cancel(&id);
        return (Vec::new(), None);
    };
    let Some(pending) = recovery.pending_mut(&id, connection, generation) else {
        return (Vec::new(), None);
    };
    let (next, more) = pending.absorb_page(&rows, seq, truncated, ACTIVITY_PAGE_LIMIT);
    server.record.last_activity_seq = next;
    if more {
        return (vec![fetch(server, next, generation, connection)], None);
    }
    let Some(done) = recovery.finish(&id, generation) else {
        return (Vec::new(), None);
    };
    let Some(summary) = Summary::of(&done.rows, done.truncated) else {
        return (Vec::new(), None);
    };
    let said = format!("While {} was away: {}", server.name(), summary.headline);
    server.away = Some(summary);
    (Vec::new(), Some(said))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::sid;

    fn activity(seq: u64, kind: RemoteActivityKind) -> RemoteActivity {
        RemoteActivity {
            seq,
            kind,
            session: sid(seq as u8),
            parent: None,
            worktree: Some(format!("/w{seq}")),
            project: None,
            summary: None,
            at_ms: 0,
        }
    }

    #[test]
    fn a_summary_counts_what_the_workers_did() {
        let rows = [
            activity(1, RemoteActivityKind::WorkerStarted {}),
            activity(2, RemoteActivityKind::WorkerCompleted {}),
            activity(3, RemoteActivityKind::WorkerCompleted {}),
            activity(4, RemoteActivityKind::WorkerMerged {}),
        ];
        let s = Summary::of(&rows, false).unwrap();
        assert_eq!(s.headline, "2 workers finished · 1 merged · 1 started");
        assert_eq!(s.lines[3], "A worker merged: /w4");
        assert!(Summary::of(&[], false).is_none());
    }
}
