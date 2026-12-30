//! The sidebar: rampant-view's model of what rampantd lists
//! ([`SidebarModel`], scoped to the active profile) and its Focus view
//! ([`FocusModel`]), the same the desktop app shows, laid out a row each
//! ([`rows`]), with the keyboard's cursor and the rows chosen together.
//!
//! The folds (projects folded, quiet worktrees and the Snoozed group shown,
//! focus mode, folded workers) are the desktop app's [`Folds`], kept under
//! the `focus` key of the `Workspace` topic's `ui_state` blob and patched
//! into it, so the rest of the blob, which the TUI doesn't read, stays as
//! it is. Drawing is [`render`].

pub mod icon;
mod render;
pub mod rows;
pub mod stop;

use std::collections::HashMap;

use rampant_client::WorkspaceView;
use rampant_model::{ActionId, SessionId, TerminalId};
use rampant_protocol::{ActResult, Action, Key, ProjectId, Row as IndexRow, WorktreeRef};
use rampant_view::shell::chosen::Chosen;
use rampant_view::sidebar::focus::{FocusModel, Presentation, Sorting};
use rampant_view::sidebar::folds::Folds;
use rampant_view::sidebar::traversal;
use rampant_view::workspace::Selection;

pub use rampant_view::sidebar::model::SidebarModel;
pub use render::{glyph as render_glyph, render, tone as render_tone};
pub use rows::{Row, RowKey, RowKind};

use rampant_view::sidebar::StatusGlyph;
use rampant_view::sidebar::model::{AgentRow, ProjectGroup, WorktreeGroup};

/// The project `id` of `model`.
pub fn project<'a>(model: &'a SidebarModel, id: &ProjectId) -> Option<&'a ProjectGroup> {
    model.projects.iter().find(|p| p.id == *id)
}

/// Where `worktree`, of `project`, is.
pub fn worktree_at(project: &ProjectGroup, worktree: &WorktreeGroup) -> WorktreeRef {
    WorktreeRef {
        project: project.id.clone(),
        path: worktree.path.clone(),
    }
}

/// An agent's state in a few words, from its glyph.
pub fn state_word(glyph: StatusGlyph) -> &'static str {
    use StatusGlyph::*;
    match glyph {
        Idle => "idle",
        Running => "working",
        Background => "running in the background",
        Failed => "failed",
        Stopped => "stopped",
        Approval => "waiting for approval",
        Ask => "asks you",
        Limited => "at its usage limit",
        Done => "finished",
    }
}

/// An agent's glyph and its state in words.
pub fn agent_state(agent: &AgentRow) -> (&'static str, &'static str) {
    let (glyph, _) = rampant_view::sidebar::agent_status(Some(agent));
    (render::glyph(glyph, 0), state_word(glyph))
}

/// What a row of the sidebar is, as the main pane opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Project(ProjectId),
    Worktree(WorktreeRef),
    Session(SessionId),
    Shell(TerminalId),
    /// A row that opens nothing: a heading, a disclosure.
    Other,
}

impl Item {
    pub fn selectable(&self) -> bool {
        !matches!(self, Item::Other)
    }

    pub fn selection(&self) -> Option<Selection> {
        match self {
            Item::Session(id) => Some(Selection::Agent(*id)),
            Item::Shell(id) => Some(Selection::Terminal(*id)),
            _ => None,
        }
    }
}

impl From<Selection> for Item {
    fn from(selection: Selection) -> Self {
        match selection {
            Selection::Agent(id) => Item::Session(id),
            Selection::Terminal(id) => Item::Shell(id),
        }
    }
}

impl RowKey {
    pub fn item(&self) -> Item {
        match self {
            RowKey::Project(id) => Item::Project(id.clone()),
            RowKey::Card(w) => Item::Worktree(w.clone()),
            RowKey::Line(s) => Item::from(*s),
            _ => Item::Other,
        }
    }

    /// Whether the cursor stops at it.
    pub(crate) fn stops(&self) -> bool {
        match self {
            RowKey::Remote(id) => id.stops(),
            _ => !matches!(
                self,
                RowKey::Empty | RowKey::OtherHeading | RowKey::Elsewhere(_)
            ),
        }
    }
}

/// What the sidebar is laid out with besides its model: what the main
/// pane shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Shown<'a> {
    /// The workspace as the TUI shows it: rampantd's, with the picks on
    /// their way.
    pub view: Option<&'a WorkspaceView>,
    pub worktree: Option<&'a WorktreeRef>,
    pub selection: Option<Selection>,
}

#[derive(Debug, Default)]
pub struct Sidebar {
    /// The active profile's model.
    pub model: SidebarModel,
    /// Every profile's, for the window chooser's second press.
    pub all: SidebarModel,
    /// What to open once the profile it names is active: a window of
    /// another profile chosen.
    pub jump: Option<(String, Item)>,
    pub folds: Folds,
    rows: Vec<Row>,
    cursor: Option<RowKey>,
    /// The session rows chosen together, for what acts on several.
    pub chosen: Chosen<SessionId>,
    /// The worktrees' rows chosen together, never with sessions.
    pub chosen_worktrees: Chosen<WorktreeRef>,
    /// Where ⌃F Space last went.
    pub traversal: Option<traversal::Cursor>,
    /// What the main pane shows, as last laid out.
    pub shown: Option<Selection>,
    pub shown_worktree: Option<WorktreeRef>,
    /// The rows the registered servers add above this machine's and
    /// below them ([`crate::remote::sidebar`]); none without servers.
    pub hosts_above: Vec<Row>,
    pub hosts_below: Vec<Row>,
    sorting: rampant_model::config::SidebarSort,
    /// The files opened lately in each worktree, kept in the same blob
    /// as the folds.
    pub opened: rampant_view::opened_files::OpenedFiles,
    /// The `ui_state` last read, `None` before the first.
    ui_seen: Option<Option<String>>,
    profile_seen: Option<Option<String>>,
    /// The folds changed since they were stored.
    ui_dirty: bool,
    /// The store of them on its way.
    ui_sent: Option<ActionId>,
    /// It was built from both the `Index` and the `Workspace`.
    built: bool,
    /// The terminals' bells and finished commands while out of view
    /// ([`crate::terminal::marks`]).
    pub marks: crate::terminal::marks::Marks,
    /// The runaways and the ports of this machine's lines, from the
    /// `Jobs` topic.
    pub chips: rampant_view::resources::Chips,
    pub ports: rampant_view::resources::Ports,
    /// The agent whose turn its line's menu asked to stop, until its chat
    /// says which turn runs ([`stop`]).
    pub stopping: Option<SessionId>,
}

impl Sidebar {
    /// Takes the model of what rampantd sent, and the folds it stores
    /// unless the user's own changes to them are on their way.
    pub fn rebuild(&mut self, index: &HashMap<Key, IndexRow>, workspace: Option<&WorkspaceView>) {
        let all = SidebarModel::rebuild(index.values(), None);
        let profile = workspace.and_then(|w| w.profile.as_deref());
        // Every profile's is kept only while there are several.
        (self.model, self.all) = match profile {
            Some(p) if all.multi() => (all.scoped_with(p, None), all),
            Some(p) => (all.scoped_with(p, None), SidebarModel::default()),
            None => (all, SidebarModel::default()),
        };
        let Some(view) = workspace else {
            return;
        };
        self.built = true;
        self.sorting = view
            .config
            .as_ref()
            .map(|c| c.sidebar_sort)
            .unwrap_or_default();
        let reprofiled = self
            .profile_seen
            .as_ref()
            .is_some_and(|p| *p != view.profile);
        self.profile_seen = Some(view.profile.clone());
        if self.ui_seen.as_ref() != Some(&view.ui_state) || reprofiled {
            // Another profile's folds are another's entirely.
            let first = self.ui_seen.is_none() || reprofiled;
            self.ui_seen = Some(view.ui_state.clone());
            if first || (self.ui_sent.is_none() && !self.ui_dirty) {
                self.folds = Folds::parse(view.ui_state.as_deref());
                self.opened =
                    rampant_view::opened_files::OpenedFiles::parse(view.ui_state.as_deref());
                self.ui_dirty = false;
            }
        }
    }

    /// Takes in what rampantd's `Jobs` topic says runs: the lines'
    /// runaway chips and ports. Whether that changed what is drawn.
    pub fn jobs(&mut self, jobs: Option<&rampant_protocol::JobsSnapshot>, now_ms: i64) -> bool {
        let (chips, ports) = jobs.map_or_else(Default::default, |s| {
            (
                rampant_view::resources::Chips::of(s, now_ms),
                rampant_view::resources::Ports::of(s),
            )
        });
        let changed = chips != self.chips || ports != self.ports;
        (self.chips, self.ports) = (chips, ports);
        changed
    }

    /// When a line's clock next reads differently after `now_ms`.
    pub fn next_change(&self, now_ms: i64) -> Option<i64> {
        (self.model.agents())
            .filter_map(|a| rampant_view::sidebar::clock::next_change(a, now_ms))
            .min()
    }

    /// Whether it was built from both the `Index` and the `Workspace`.
    pub fn built(&self) -> bool {
        self.built
    }

    /// The Focus model as `shown` says, for what acts on it.
    pub fn focus<'a>(&'a self, shown: &Shown) -> FocusModel<'a> {
        let presentation = Presentation {
            folds: Some(&self.folds),
            selected: shown.worktree,
            showing: shown.selection,
            order: shown.view.map_or(&[], |v| &v.sidebar_projects),
            sorting: match self.sorting {
                rampant_model::config::SidebarSort::Manual => Sorting::Manual,
                rampant_model::config::SidebarSort::Activity => Sorting::Activity(None),
            },
            ..Presentation::default()
        };
        FocusModel::build(&self.model, shown.view, presentation)
    }

    /// The Focus model of every project unfolded, as closing one reads it.
    pub fn all_projects<'a>(&'a self, view: Option<&WorkspaceView>) -> FocusModel<'a> {
        let presentation = Presentation {
            order: view.map_or(&[], |v| &v.sidebar_projects),
            worktrees: Some(&self.folds.worktrees),
            ..Presentation::default()
        };
        FocusModel::build(&self.model, view, presentation)
    }

    /// Lays the rows out again, keeping the cursor on its row while it is
    /// there, else near where it was.
    pub fn relayout(&mut self, shown: &Shown) {
        let was = self.cursor_index();
        let rows = {
            let focus = self.focus(shown);
            rows::rows(&focus, &self.model, rampant_view::sidebar::now_ms())
        };
        self.rows = (self.hosts_above.iter().cloned())
            .chain(rows)
            .chain(self.hosts_below.iter().cloned())
            .collect();
        self.shown = shown.selection;
        self.shown_worktree = shown.worktree.cloned();
        traversal::observe(&mut self.traversal, shown.selection);
        if self.cursor_index().is_none() {
            self.cursor = None;
            let near = was.map(|i| i.min(self.rows.len().saturating_sub(1)));
            self.cursor_near(near.unwrap_or(0));
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn cursor(&self) -> Option<&RowKey> {
        self.cursor.as_ref()
    }

    pub fn cursor_row(&self) -> Option<&Row> {
        self.rows.get(self.cursor_index()?)
    }

    pub fn cursor_index(&self) -> Option<usize> {
        let cursor = self.cursor.as_ref()?;
        self.rows.iter().position(|r| r.key == *cursor)
    }

    /// What the cursor is on, as the main pane would open it.
    pub fn selected(&self) -> Option<Item> {
        self.cursor.as_ref().map(RowKey::item)
    }

    /// Puts the cursor on `item`'s row, if a row shows it.
    pub fn select(&mut self, item: Item) -> bool {
        let key = match &item {
            Item::Project(id) => RowKey::Project(id.clone()),
            Item::Worktree(w) => RowKey::Card(w.clone()),
            Item::Session(_) | Item::Shell(_) => RowKey::Line(item.selection().expect("a line")),
            Item::Other => return false,
        };
        self.select_key(key)
    }

    pub fn select_key(&mut self, key: RowKey) -> bool {
        let shown = self.rows.iter().any(|r| r.key == key) && key.stops();
        if shown {
            self.cursor = Some(key);
        }
        shown
    }

    /// Puts the cursor on the first row it stops at, at or after `at`,
    /// else before.
    fn cursor_near(&mut self, at: usize) {
        let after = (at..self.rows.len()).find(|&i| self.rows[i].key.stops());
        let before = || {
            (0..at.min(self.rows.len()))
                .rev()
                .find(|&i| self.rows[i].key.stops())
        };
        if let Some(i) = after.or_else(before) {
            self.cursor = Some(self.rows[i].key.clone());
        }
    }

    /// Moves the cursor `by` rows it stops at, stopping at the ends.
    pub fn step(&mut self, by: isize) {
        let stops: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.rows[i].key.stops())
            .collect();
        if stops.is_empty() {
            return;
        }
        let at = (self.cursor_index())
            .and_then(|i| stops.iter().position(|&s| s == i))
            .map_or(0, |k| k.saturating_add_signed(by).min(stops.len() - 1));
        self.cursor = Some(self.rows[stops[at]].key.clone());
    }

    pub fn first(&mut self) {
        self.cursor_near(0);
    }

    pub fn last(&mut self) {
        self.cursor_near(self.rows.len());
    }

    /// The lines shown, as line navigation goes through them.
    pub fn lines(&self) -> Vec<Selection> {
        self.rows.iter().filter_map(Row::selection).collect()
    }

    /// The worktrees' rows shown, in order, as a range of chosen rows
    /// reads them.
    pub fn worktree_order(&self) -> Vec<WorktreeRef> {
        (self.rows.iter())
            .filter_map(|r| match &r.key {
                RowKey::Card(w) => Some(w.clone()),
                _ => None,
            })
            .collect()
    }

    /// Lets go of every row chosen. Whether any was.
    pub fn unchoose(&mut self) -> bool {
        let sessions = self.chosen.clear();
        self.chosen_worktrees.clear() || sessions
    }

    /// The session rows shown, in order, as a range of chosen rows reads
    /// them.
    pub fn session_order(&self) -> Vec<SessionId> {
        self.lines()
            .into_iter()
            .filter_map(Selection::agent)
            .collect()
    }

    /// The project the cursor's row is of.
    pub fn cursor_project(&self) -> Option<ProjectId> {
        let at = self.cursor_index()?;
        let project = self.rows[..=at].iter().rev().find_map(|r| match &r.key {
            RowKey::Project(id) => Some(id.clone()),
            RowKey::OtherHeading | RowKey::SnoozedHeading | RowKey::Remote(_) => {
                Some(ProjectId(String::new()))
            }
            _ => None,
        })?;
        (!project.0.is_empty()).then_some(project)
    }

    /// Folds `project` to its heading, or unfolds it; the cursor goes to
    /// its heading if its row went.
    pub fn toggle_fold(&mut self, project: &ProjectId) {
        self.folds.toggle_fold(project);
        self.ui_dirty = true;
    }

    pub fn fold(&mut self, project: &ProjectId, folded: bool) -> bool {
        if self.folds.folded.contains(project) == folded {
            return false;
        }
        self.toggle_fold(project);
        true
    }

    pub fn toggle_quiet(&mut self, project: &ProjectId) {
        self.folds.toggle_quiet(project);
        self.ui_dirty = true;
    }

    pub fn toggle_snoozed(&mut self) {
        self.folds.toggle_snoozed();
        self.ui_dirty = true;
    }

    pub fn toggle_workers(&mut self, lead: SessionId) {
        self.folds.toggle_workers(lead);
        self.ui_dirty = true;
    }

    /// Notes that `file` of the worktree at `worktree` was opened, to be
    /// stored.
    pub fn note_opened(&mut self, worktree: &str, file: &str) {
        if self.opened.record(worktree, file) {
            self.ui_dirty = true;
        }
    }

    /// Focus mode: only the project in view is listed.
    pub fn toggle_focused(&mut self) {
        self.folds.focused = !self.folds.focused;
        self.ui_dirty = true;
    }

    /// Unfolds `project`, as the desktop app does for what it opens in it.
    pub fn unfold(&mut self, project: &ProjectId) {
        self.fold(project, false);
    }

    /// The store of the folds, once one can go: the `ui_state` as `view`
    /// has it with the folds patched in, the profile it is of named.
    pub fn save(&mut self, view: Option<&WorkspaceView>, can_act: bool) -> Option<Action> {
        if !self.ui_dirty || self.ui_sent.is_some() || !can_act {
            return None;
        }
        let view = view?;
        let current = view.ui_state.as_deref();
        self.ui_dirty = false;
        let blob = self.folds.patch(current)?;
        let blob = self.opened.patch(Some(&blob))?;
        (Some(blob.as_str()) != current).then(|| Action::SetUiState {
            ui_state: blob,
            profile: view.profile.clone(),
        })
    }

    /// The store went as `id`.
    pub fn saving(&mut self, id: ActionId) {
        self.ui_sent = Some(id);
    }

    /// A result: whether it was the folds' store's, and why that failed.
    pub fn acked(&mut self, id: ActionId, result: &ActResult) -> Option<Option<String>> {
        if self.ui_sent != Some(id) {
            return None;
        }
        self.ui_sent = None;
        Some(match result {
            ActResult::Rejected { reason } => Some(format!(
                "Couldn't keep the folds: {}",
                rampant_view::actions::draft::describe(reason)
            )),
            ActResult::Done { .. } => None,
        })
    }
}

#[cfg(test)]
mod tests;
