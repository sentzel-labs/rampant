//! Reconnect catch-up for remote hosts: paging through the activity a
//! server logged while this machine was away from it.
//!
//! Activity cursors advance strictly to the last processed event sequence
//! (`rows.last().seq`), or to the server's high-water watermark `seq` only
//! when `rows` is empty and `truncated` is true.

use std::collections::{BTreeMap, BTreeSet};

use rampant_model::SessionId;
use rampant_protocol::RemoteActivity;

use crate::ServerId;

/// The causes for attention of a server's agents, as a frontend last knew
/// them: what is new after a reconnect is what isn't among them.
pub type Causes = BTreeSet<(SessionId, String)>;

/// Maximum number of pages fetched in one reconnect catch-up pass so a
/// misbehaving or rapidly growing log cannot spin forever.
pub const MAX_ACTIVITY_PAGES: u8 = 8;

/// Page size requested from `FetchReq::ActivitySince`.
pub const ACTIVITY_PAGE_LIMIT: u32 = 200;

/// Computes the next persisted activity cursor for one `ActivitySince` page.
///
/// Per `rampant_protocol::FetchBody::ActivitySince`, `high_water_seq` may exceed
/// the last returned row when the page is capped by `limit`, so advancing to
/// `high_water_seq` after a non-empty page would silently skip events.
pub fn next_activity_cursor(
    prev_cursor: u64,
    rows: &[RemoteActivity],
    high_water_seq: u64,
    truncated: bool,
) -> u64 {
    match rows.last() {
        Some(last) => last.seq.max(prev_cursor),
        None if truncated => high_water_seq.max(prev_cursor),
        None => prev_cursor,
    }
}

/// Returns whether a request with an optional unix-millisecond deadline has
/// already expired at `now_ms`.
pub fn is_request_expired(deadline_ms: Option<i64>, now_ms: i64) -> bool {
    deadline_ms.is_some_and(|d| d <= now_ms)
}

/// Accumulates paginated `ActivitySince` results for one `(ServerId, connection)`.
#[derive(Clone, Debug)]
pub struct PendingRecovery {
    pub connection: u64,
    pub generation: u64,
    pub cursor: u64,
    pub pages_fetched: u8,
    pub rows: Vec<RemoteActivity>,
    pub seen_seqs: BTreeSet<u64>,
    pub truncated: bool,
}

impl PendingRecovery {
    pub fn new(connection: u64, generation: u64, initial_cursor: u64) -> Self {
        Self {
            connection,
            generation,
            cursor: initial_cursor,
            pages_fetched: 0,
            rows: Vec::new(),
            seen_seqs: BTreeSet::new(),
            truncated: false,
        }
    }

    /// Merges one page and returns `(next_cursor, should_fetch_more)`.
    pub fn absorb_page(
        &mut self,
        page: &[RemoteActivity],
        high_water_seq: u64,
        truncated: bool,
        page_limit: u32,
    ) -> (u64, bool) {
        self.pages_fetched = self.pages_fetched.saturating_add(1);
        self.truncated |= truncated;
        let prev = self.cursor;
        for row in page {
            if row.seq > prev && self.seen_seqs.insert(row.seq) {
                self.rows.push(row.clone());
            }
        }
        let next = next_activity_cursor(prev, page, high_water_seq, truncated);
        self.cursor = next;
        let more = !page.is_empty()
            && page.len() >= page_limit as usize
            && next > prev
            && next < high_water_seq
            && self.pages_fetched < MAX_ACTIVITY_PAGES;
        (next, more)
    }
}

/// Tracks active reconnect catch-up operations per remote server.
#[derive(Default)]
pub struct RecoveryTracker {
    next_gen: u64,
    pending: BTreeMap<ServerId, PendingRecovery>,
}

impl RecoveryTracker {
    pub fn begin(
        &mut self,
        server_id: ServerId,
        connection: u64,
        initial_cursor: u64,
    ) -> (u64, u64) {
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        let generation = self.next_gen;
        self.pending.insert(
            server_id,
            PendingRecovery::new(connection, generation, initial_cursor),
        );
        (generation, initial_cursor)
    }

    pub fn is_current(&self, server_id: &ServerId, connection: u64, generation: u64) -> bool {
        self.pending
            .get(server_id)
            .is_some_and(|p| p.connection == connection && p.generation == generation)
    }

    pub fn pending_mut(
        &mut self,
        server_id: &ServerId,
        connection: u64,
        generation: u64,
    ) -> Option<&mut PendingRecovery> {
        let p = self.pending.get_mut(server_id)?;
        (p.connection == connection && p.generation == generation).then_some(p)
    }

    pub fn finish(&mut self, server_id: &ServerId, generation: u64) -> Option<PendingRecovery> {
        if self
            .pending
            .get(server_id)
            .is_some_and(|p| p.generation == generation)
        {
            self.pending.remove(server_id)
        } else {
            None
        }
    }

    pub fn cancel(&mut self, server_id: &ServerId) {
        self.pending.remove(server_id);
    }
}

#[cfg(test)]
mod tests {
    use rampant_protocol::{RemoteActivityKind, SessionId};

    use super::*;

    fn sid(n: u16) -> SessionId {
        format!("01JEB6Q8Z3M4N5P6Q7R8S9T{n:03}").parse().unwrap()
    }

    fn srv() -> ServerId {
        ServerId::parse("srv-build").unwrap()
    }

    fn activity(
        seq: u64,
        kind: RemoteActivityKind,
        session: u16,
        parent: Option<u16>,
    ) -> RemoteActivity {
        RemoteActivity {
            seq,
            kind,
            session: sid(session),
            parent: parent.map(sid),
            worktree: Some("/w/worker".into()),
            project: None,
            summary: None,
            at_ms: 1_700_000_000_000 + seq as i64 * 1000,
        }
    }

    #[test]
    fn activity_cursor_advances_to_last_row_not_high_water_watermark() {
        let page = vec![
            activity(11, RemoteActivityKind::WorkerMerged {}, 2, Some(1)),
            activity(12, RemoteActivityKind::WorkerMerged {}, 3, Some(1)),
        ];
        // Non-empty page capped below high-water watermark 50 must advance to 12.
        assert_eq!(next_activity_cursor(10, &page, 50, true), 12);
        // Empty truncated page advances to high-water retention watermark.
        assert_eq!(next_activity_cursor(10, &[], 50, true), 50);
        // Empty non-truncated page keeps previous cursor.
        assert_eq!(next_activity_cursor(10, &[], 50, false), 10);
    }

    #[test]
    fn recovery_tracker_rejects_stale_or_cancelled_generations() {
        let mut tracker = RecoveryTracker::default();
        let s = srv();
        let (g1, _) = tracker.begin(s.clone(), 1, 0);
        let (g2, _) = tracker.begin(s.clone(), 2, 5);
        assert!(!tracker.is_current(&s, 1, g1));
        assert!(tracker.is_current(&s, 2, g2));
        tracker.cancel(&s);
        assert!(!tracker.is_current(&s, 2, g2));
    }
}
