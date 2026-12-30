//! The machines History lists the sessions of, as the desktop app's
//! `history/source.rs` has them: this one and every server connected.
//! Each is asked the same question, its filter made of its own projects,
//! and answers a page at a time; [`merged`](rampant_view::history::merge)
//! puts their rows in one order. A server's fetches and actions go to its
//! client, and come back through [`View::server_news`] and the acks every
//! view hears.
//!
//! [`View::server_news`]: crate::views::View::server_news

use rampant_client::host::HostId;
use rampant_model::ActionId;
use rampant_protocol::{Action, FetchReq, HistoryCursor, HistoryHit};
use rampant_view::sidebar::model::SidebarModel;

use super::Question;
use crate::app::Effect as AppEffect;
use crate::remote::{Effect, ServerId, Why};
use crate::views::{Ctx, Out};

/// One machine's sessions, as far as they are read.
#[derive(Debug, Default)]
pub(super) struct Source {
    /// `None` for this machine.
    pub server: Option<ServerId>,
    pub name: String,
    /// Its rows loaded, in the order it gave them.
    pub hits: Vec<HistoryHit>,
    pub next: Option<HistoryCursor>,
    /// A browse waiting for its ID, and whether it asks the next page.
    pub waiting: Option<(Question, bool)>,
    pub asked: Option<(rampant_protocol::FetchId, Question, bool)>,
    /// The question its rows answer.
    pub shown: Option<Question>,
    pub indexing: bool,
    pub error: Option<String>,
}

impl Source {
    pub fn local() -> Self {
        Self {
            name: rampant_remote::hosts::local_display_name().to_owned(),
            ..Self::default()
        }
    }

    pub fn host(&self) -> HostId {
        match &self.server {
            Some(server) => HostId::Remote(server.clone()),
            None => HostId::Local,
        }
    }

    /// A page of it is on its way.
    pub fn busy(&self) -> bool {
        self.waiting.is_some() || self.asked.is_some()
    }
}

/// The machines whose sessions are listed: this one, and the servers
/// connected now, keeping what those already listed have.
pub(super) fn refresh(sources: &mut Vec<Source>, ctx: &Ctx) {
    let connected: Vec<(ServerId, String)> = (ctx.hosts.servers().iter())
        .filter(|s| s.can_act())
        .map(|s| (s.id().clone(), s.name().to_owned()))
        .collect();
    sources.retain(|s| (s.server.as_ref()).is_none_or(|id| connected.iter().any(|(c, _)| c == id)));
    if !sources.iter().any(|s| s.server.is_none()) {
        sources.insert(0, Source::local());
    }
    for (id, name) in connected {
        match sources.iter_mut().find(|s| s.server.as_ref() == Some(&id)) {
            Some(source) => source.name = name,
            None => sources.push(Source {
                server: Some(id),
                name,
                ..Source::default()
            }),
        }
    }
}

/// The projects and worktrees of `server`, or this machine's.
pub(super) fn model<'a>(ctx: &Ctx<'a>, server: Option<&ServerId>) -> Option<&'a SidebarModel> {
    match server {
        None => Some(ctx.sidebar),
        Some(id) => ctx.hosts.get(id).map(|s| &s.model),
    }
}

/// The projects and worktrees of `host`.
pub(super) fn model_of<'a>(ctx: &Ctx<'a>, host: &HostId) -> Option<&'a SidebarModel> {
    model(ctx, host.remote_id())
}

/// Asks `req` of `server`'s rampantd, or this machine's.
pub(super) fn fetch(server: Option<&ServerId>, req: FetchReq, out: &mut Out) {
    match server {
        None => out.fetch(req),
        Some(server) => out.effect(AppEffect::Remote(Effect::Fetch {
            server: server.clone(),
            req,
            why: Why::View,
        })),
    }
}

/// Sends `action` to `server`'s rampantd, or this machine's.
pub(super) fn act(server: Option<&ServerId>, action: Action, out: &mut Out) -> ActionId {
    match server {
        None => out.act(action),
        Some(server) => {
            let id = rampant_client::new_action_id();
            out.effect(AppEffect::Remote(Effect::Act {
                server: server.clone(),
                id,
                action,
            }));
            id
        }
    }
}

/// What `inner` asked, its fetches sent to `server`'s rampantd.
pub(super) fn pass(server: Option<&ServerId>, inner: Out, out: &mut Out) {
    let Some(server) = server else {
        out.effects.extend(inner.effects);
        out.ui.extend(inner.ui);
        return;
    };
    for effect in inner.effects {
        match effect {
            AppEffect::Fetch(req) => fetch(Some(server), req, out),
            other => out.effect(other),
        }
    }
    out.ui.extend(inner.ui);
}
