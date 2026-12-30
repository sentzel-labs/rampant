//! The app's [`rampant_remote::transfer::origin`] index, installed as a GPUI
//! global so views can read where a worktree came from.

use std::path::Path;

use gpui::{App, BorrowAppContext as _, Global};
use rampant_protocol::WorktreeRef;
use rampant_remote::transfer::origin::TransferOriginStore as Store;

use crate::hosts::HostId;

pub(crate) use rampant_remote::transfer::origin::{TransferOrigin, read_local_origin_url};

/// The global [`Store`] of `<data_dir>/transfer-origins.json`.
pub(crate) struct TransferOriginStore(Store);

impl Global for TransferOriginStore {}

impl TransferOriginStore {
    /// Installs the global store backed by `data_dir/transfer-origins.json`.
    pub(crate) fn init(data_dir: &Path, cx: &mut App) {
        cx.set_global(Self(Store::in_dir(data_dir)));
    }

    pub(crate) fn try_get(host: &HostId, wt: &WorktreeRef, cx: &App) -> Option<TransferOrigin> {
        cx.try_global::<Self>()?.0.get(host, wt).cloned()
    }

    pub(crate) fn update_if_present(cx: &mut App, f: impl FnOnce(&mut Store)) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|store, _| f(&mut store.0));
        }
    }
}
