//! Another worktree's changes coming in, as the panel beside the main
//! area follows the worktree in view ([`super::side`]). Its commits, its
//! files and their first diffs are read apart and answered in any order,
//! yet show together: until then one line says they are being read. A
//! part much slower than the others isn't waited for: from the first part
//! read on, they are held at most [`TOGETHER`]. A port of the GUI's
//! `changes/arrival.rs`.

use std::time::{Duration, Instant};

use super::{ChangesView, Listing};
use crate::views::{Ctx, Out};

/// How long the parts read are held for the rest, from the first of them
/// on.
pub(super) const TOGETHER: Duration = Duration::from_millis(500);

/// The changes of a worktree, not shown yet.
#[derive(Debug, Default)]
pub(super) struct Arrival {
    /// When the first part was read.
    first: Option<Instant>,
}

impl ChangesView {
    /// The panel is at another worktree: nothing shows until its parts are
    /// read.
    pub(super) fn arriving(&mut self) {
        self.arrival = Some(Arrival::default());
    }

    /// Takes what the panel left shows as, from the panel on the worktree
    /// before: which areas are open and have the keys.
    pub(super) fn carry(&mut self, from: &ChangesView) {
        self.timeline_open = from.timeline_open;
        self.tree_open = from.tree_open;
        self.area = from.area;
    }

    /// Nothing of the worktree shows yet.
    pub(super) fn held_back(&self) -> bool {
        self.arrival.is_some()
    }

    /// Something was read: shows the worktree once all that shows first
    /// is, or [`TOGETHER`] after the first part without the rest.
    pub(super) fn arrived(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(arrival) = &self.arrival else {
            return;
        };
        if arrival.first.is_some_and(|t| ctx.now >= t + TOGETHER) {
            self.arrival = None;
            return;
        }
        let history = self.history.is_some() || self.history_error.is_some();
        let listed = !matches!(self.listing, Listing::Loading);
        if !history && !listed {
            return;
        }
        // Drawing the files would ask for their patches.
        let first: Vec<usize> = (self.listed_order().into_iter())
            .take(super::reading::FETCHES)
            .collect();
        for index in &first {
            self.want(*index, out);
        }
        let read = |index: &usize| {
            (self.files().get(*index)).is_none_or(|file| {
                self.patches.contains_key(&file.path)
                    || (self.ignore_whitespace && file.whitespace_only)
            })
        };
        if history && listed && first.iter().all(read) {
            self.arrival = None;
            return;
        }
        if let Some(arrival) = &mut self.arrival
            && arrival.first.is_none()
        {
            arrival.first = Some(ctx.now);
            let waker = ctx.env.waker.clone();
            let late = self.late.clone();
            std::thread::spawn(move || {
                std::thread::sleep(TOGETHER);
                late.store(true, std::sync::atomic::Ordering::SeqCst);
                waker.wake();
            });
        }
    }

    /// Woken: shows the worktree without the parts still out, once they
    /// were waited for long enough.
    pub(super) fn arrival_woken(&mut self) {
        if self.late.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.arrival = None;
        }
    }
}
