//! Since departure: what changed in a worktree whose files came from
//! another machine, since they left it, as the GUI's toolbar toggle
//! shows ([`ChangeScope::From`]). Where they came from is what the move
//! recorded in this machine's data folder ([`TransferOriginStore`]).

use rampant_protocol::ChangeScope;
use rampant_remote::hosts::HostId;
use rampant_remote::transfer::origin::TransferOriginStore;

use super::ChangesView;
use crate::status::Tone;
use crate::views::{Ctx, Out};

impl ChangesView {
    /// Reads where the worktree's files came from, if they did.
    pub(super) fn read_departure(&mut self, ctx: &Ctx) {
        let at = match &ctx.env.server {
            Some(files) => (files.local()).map(|p| (HostId::Remote(files.id().clone()), p)),
            None => (ctx.env.paths.as_ref()).map(|p| (HostId::Local, p)),
        };
        self.departure = at.and_then(|(host, paths)| {
            (TransferOriginStore::in_dir(&paths.data_dir).get(&host, &self.worktree))
                .and_then(|o| o.departure_tip.clone())
        });
    }

    /// The changes since the files left, if what they were then is known.
    fn departure_scope(&self) -> Option<ChangeScope> {
        let commit = self.departure.clone()?;
        Some(ChangeScope::From { commit })
    }

    /// Whether the panel shows what changed since the files left.
    pub(super) fn since_departure(&self) -> bool {
        Some(&self.scope) == self.departure_scope().as_ref()
    }

    /// Why there are no changes to show, as rampantd said it.
    pub(super) fn unavailable(&self, why: &str) -> String {
        match self.since_departure() {
            true => format!("What changed since the files left can't be shown: {why}."),
            false => why.to_owned(),
        }
    }

    /// Shows what changed since the files left, or everything again.
    pub(super) fn toggle_departure(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.since_departure() {
            return self.set_scope(ChangeScope::Branch {}, out);
        }
        self.read_departure(ctx);
        match self.departure_scope() {
            Some(scope) => self.set_scope(scope, out),
            None => out.message(Tone::Plain, "These files didn't come from another machine"),
        }
    }
}
