//! Where the files of a worktree copied from another machine came from, for
//! the changes since they left.

use std::path::PathBuf;

use gpui::App;
use rampant_protocol::{ChangeScope, ProjectKind, Row};

use crate::hosts::HostRegistry;
use crate::transfer::TransferOrigin;

/// Where the worktree's files came from, and how far the branch they left
/// has moved on.
#[derive(Clone, Debug, Default)]
pub(super) struct Departure {
    origin: Option<TransferOrigin>,
    /// Counts reads of `local_divergence`, so an older one is dropped.
    epoch: u64,
    local_divergence: Option<String>,
}

impl Departure {
    pub(super) fn origin(&self) -> Option<&TransferOrigin> {
        self.origin.as_ref()
    }

    /// The changes since the files left, if what they were then is known:
    /// nothing, such as `main`, stands in for it.
    pub(super) fn scope(&self) -> Option<ChangeScope> {
        let commit = self.origin.as_ref()?.departure_tip.clone()?;
        Some(ChangeScope::From { commit })
    }

    pub(super) fn local_divergence(&self) -> Option<&str> {
        self.local_divergence.as_deref()
    }

    /// The worktree shown is another, whose files came from `origin`.
    pub(super) fn set_origin(&mut self, origin: Option<TransferOrigin>) {
        self.origin = origin;
        self.epoch += 1;
        self.local_divergence = None;
    }

    /// Begins a read of the divergence, whose answer is to have the epoch
    /// returned.
    pub(super) fn begin(&mut self) -> u64 {
        self.epoch += 1;
        self.epoch
    }

    pub(super) fn set_local_divergence(&mut self, message: Option<String>) {
        self.local_divergence = message;
    }

    /// Takes the divergence read in `epoch` unless it is an older one's.
    /// Returns whether it was taken.
    pub(super) fn apply_local_divergence(&mut self, epoch: u64, message: String) -> bool {
        if epoch != self.epoch {
            return false;
        }
        self.local_divergence = Some(message);
        true
    }
}

/// Resolves the local repository root recorded in `origin.local_project` from
/// the local host's index (never a remote host).
pub(super) fn local_repo_root_for_origin(origin: &TransferOrigin, cx: &App) -> Option<PathBuf> {
    let local_project = origin.local_project.as_ref()?;
    let reg = HostRegistry::try_global(cx)?;
    let local_index = reg.read(cx).local().hub().read(cx).index()?;
    local_index.values().find_map(|r| match r {
        Row::Project(p) if p.id == *local_project && p.kind == ProjectKind::Git => {
            Some(PathBuf::from(&p.root))
        }
        _ => None,
    })
}

pub(super) use rampant_view::changes::departure::local_branch_divergence;
