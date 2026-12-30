//! The past sessions a worktree shown without tabs lists, as the desktop
//! app's empty worktree does: a linked worktree's own and those that
//! mention it, or for the main checkout the whole project's. rampantd is
//! asked (`BrowseHistory`) each time another worktree shows that way;
//! History, from the worktree's menu, continues one.

use rampant_client::host::{HostId, Hosted};
use rampant_protocol::{
    FetchBody, FetchError, FetchId, FetchReq, HistoryHit, ProjectId, WorktreeRef,
};
use rampant_view::history::filter::{Filters, Place};
use rampant_view::sidebar::model::ProjectGroup;

use crate::app::App;
use crate::views::Out;

/// How many it lists before saying there are more.
pub const RECENT: usize = 5;

#[derive(Debug, Default)]
pub struct Recent {
    /// Whose sessions: the project's, and the linked worktree's path for
    /// its own.
    of: Option<(ProjectId, Option<String>)>,
    /// The request on its way, once it has an ID.
    asked: Option<FetchId>,
    asking: Option<FetchReq>,
    /// In the order History lists them; none until rampantd answers.
    pub hits: Vec<HistoryHit>,
    /// History has more of them.
    pub more: bool,
}

impl Recent {
    /// The sessions listed for `worktree`, once rampantd answered.
    pub fn of(
        &self,
        model: &rampant_view::sidebar::SidebarModel,
        worktree: &WorktreeRef,
    ) -> Option<&Self> {
        let group = model.projects.iter().find(|p| p.id == worktree.project)?;
        let key = (worktree.project.clone(), own_sessions(group, worktree));
        (self.of.as_ref() == Some(&key) && !self.hits.is_empty()).then_some(self)
    }
}

/// The linked worktree whose own sessions `worktree`'s card lists: none
/// for the main worktree or a folder, which list the project's.
fn own_sessions(group: &ProjectGroup, worktree: &WorktreeRef) -> Option<String> {
    let w = group.worktrees.iter().find(|w| w.path == worktree.path)?;
    (!w.main && !w.folder && !group.kind.is_folder()).then(|| w.path.clone())
}

/// Asks for the past sessions of the worktree the main area shows without
/// tabs, once each time another does.
pub fn want(app: &mut App, out: &mut Out) {
    let worktree = match (app.shown_window(), app.selected_worktree()) {
        (None, Some(worktree)) if !app.shell.loose => worktree,
        _ => return,
    };
    // Not before rampantd listed the project, or an empty answer would be
    // kept for it.
    let model = &app.sidebar.model;
    let Some(group) = model.projects.iter().find(|p| p.id == worktree.project) else {
        return;
    };
    let only = own_sessions(group, &worktree);
    let key = (worktree.project.clone(), only.clone());
    if app.shell.recent.of.as_ref() == Some(&key) {
        return;
    }
    let place = match &only {
        Some(path) => Place::Worktree(Hosted::new(
            HostId::Local,
            WorktreeRef {
                project: worktree.project.clone(),
                path: path.clone(),
            },
        )),
        None => Place::Project(Hosted::new(HostId::Local, worktree.project.clone())),
    };
    let mut filter = Filters {
        place,
        ..Filters::default()
    }
    .request(model, chrono::Local::now());
    filter.profile = app.sync.workspace().and_then(|w| w.profile.clone());
    let req = FetchReq::BrowseHistory {
        query: String::new(),
        filter,
        after: None,
        limit: RECENT as u32 + 1,
        order: Default::default(),
    };
    app.shell.recent = Recent {
        of: Some(key),
        asked: None,
        asking: Some(req.clone()),
        hits: Vec::new(),
        more: false,
    };
    out.fetch(req);
}

/// The runtime sent `req` as `id`.
pub fn fetch_sent(app: &mut App, id: FetchId, req: &FetchReq) {
    let recent = &mut app.shell.recent;
    if recent.asking.as_ref() == Some(req) {
        recent.asking = None;
        recent.asked = Some(id);
    }
}

/// Takes rampantd's answer; whether it was to this.
pub fn fetched(app: &mut App, id: FetchId, body: &Result<FetchBody, FetchError>) -> bool {
    let recent = &mut app.shell.recent;
    if recent.asked != Some(id) {
        return false;
    }
    recent.asked = None;
    match body {
        Ok(FetchBody::BrowseHistory { hits, .. }) => {
            recent.more = hits.len() > RECENT;
            recent.hits = hits.iter().take(RECENT).cloned().collect();
        }
        // Another view's request took its place: asked again next time.
        Err(FetchError::Superseded {}) => recent.of = None,
        _ => {}
    }
    true
}
