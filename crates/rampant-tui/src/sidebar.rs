//! The sidebar: the projects rampantd lists for the active profile, their
//! worktrees, and the agents and shells in each, built from the `Index`
//! topic's rows in the `Workspace` topic's order, as the desktop app's
//! sidebar is (its `sidebar::model`, much simplified).
//!
//! [`SidebarModel`] is what the rows say; [`Sidebar`] adds the lines as
//! drawn, the selection and which projects are folded. Drawing is
//! [`render`].

use std::collections::{BTreeSet, HashMap};

use rampant_client::WorkspaceView;
use rampant_model::{Harness, SessionId, TerminalId, UNTITLED};
use rampant_protocol::{
    AttentionRank, Disposition, Key, ProjectId, Row, SessionStatus, SessionSummary, TerminalKind,
    TerminalLifecycle, TerminalRow, WorktreeRef, WorktreeRow,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line as TextLine, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::theme::Theme;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidebarModel {
    pub projects: Vec<ProjectEntry>,
    /// Agents outside every listed project.
    pub other: Vec<SessionEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectEntry {
    pub id: ProjectId,
    pub name: String,
    pub root: String,
    /// The main worktree first, then the others by label.
    pub worktrees: Vec<WorktreeEntry>,
    /// Agents of the project in none of its listed worktrees.
    pub loose: Vec<SessionEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorktreeEntry {
    pub at: WorktreeRef,
    /// Its branch, else its folder's name.
    pub label: String,
    pub main: bool,
    pub sessions: Vec<SessionEntry>,
    pub shells: Vec<ShellEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionEntry {
    pub id: SessionId,
    pub title: String,
    pub harness: Harness,
    pub state: SessionState,
    pub cwd: String,
    pub worktree: Option<WorktreeRef>,
    /// One line describing the request it waits on, if any.
    pub open_request: Option<String>,
}

/// What a session's line says of it, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionState {
    /// It waits on the user: a request, a question, a failure to look at.
    NeedsYou,
    /// Its turn waits on an open request.
    Blocked,
    Working,
    Failed,
    /// Its latest turn finished and the user hasn't looked.
    Unread,
    Idle,
    Snoozed,
    /// Its process is down; a prompt starts it again.
    Ended,
    New,
}

impl SessionState {
    pub fn of(s: &SessionSummary) -> Self {
        if matches!(s.disposition, Some(Disposition::Snoozed { .. })) {
            return Self::Snoozed;
        }
        if (s.effective_attention.as_ref()).is_some_and(|a| a.rank == AttentionRank::NeedsYou) {
            return Self::NeedsYou;
        }
        match &s.status {
            SessionStatus::Blocked {} => Self::Blocked,
            SessionStatus::Working {} => Self::Working,
            SessionStatus::Failed { .. } => Self::Failed,
            _ if s.last_turn_failed => Self::Failed,
            _ if s.unseen && s.completed => Self::Unread,
            SessionStatus::Idle {} => Self::Idle,
            SessionStatus::Ended { starting: true, .. } => Self::Working,
            SessionStatus::Ended { .. } => Self::Ended,
            SessionStatus::New {} => Self::New,
        }
    }

    /// Its mark at the start of the line.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::NeedsYou => "!",
            Self::Blocked => "?",
            Self::Working => "●",
            Self::Failed => "✗",
            Self::Unread => "◆",
            Self::Idle => "○",
            Self::Snoozed => "z",
            Self::Ended => "·",
            Self::New => "+",
        }
    }

    /// In words, for the main pane and tests.
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs you",
            Self::Blocked => "waiting on a request",
            Self::Working => "working",
            Self::Failed => "failed",
            Self::Unread => "finished, unread",
            Self::Idle => "idle",
            Self::Snoozed => "snoozed",
            Self::Ended => "stopped",
            Self::New => "new",
        }
    }

    fn style(self, theme: &Theme) -> Style {
        let s = theme.scheme;
        let rgba = match self {
            Self::NeedsYou => s.ask,
            Self::Blocked => s.wait,
            Self::Working => s.run,
            Self::Failed => s.fail,
            Self::Unread => s.accent,
            Self::Idle => s.muted,
            Self::Snoozed | Self::Ended | Self::New => s.faint,
        };
        theme.fg(rgba)
    }

    pub fn needs_attention(self) -> bool {
        matches!(self, Self::NeedsYou | Self::Blocked | Self::Unread)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShellEntry {
    pub id: TerminalId,
    pub name: String,
    pub at: WorktreeRef,
}

impl SessionEntry {
    fn new(s: &SessionSummary) -> Self {
        let title = (s.title.as_deref())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(UNTITLED);
        Self {
            id: s.id,
            title: title.to_owned(),
            harness: s.harness,
            state: SessionState::of(s),
            cwd: s.cwd.clone(),
            worktree: s.worktree.clone(),
            open_request: s.open_request.clone(),
        }
    }
}

/// Whether the sidebar lists the session: not archived, and not a side
/// chat, which shows beside its parent.
fn listed(s: &SessionSummary) -> bool {
    !matches!(s.disposition, Some(Disposition::Archived { .. })) && s.side_chat_of.is_none()
}

fn live_shell(t: &TerminalRow) -> bool {
    t.kind == TerminalKind::Shell
        && matches!(
            t.lifecycle,
            TerminalLifecycle::Waiting {}
                | TerminalLifecycle::Starting {}
                | TerminalLifecycle::Running {}
                | TerminalLifecycle::Blocked { .. }
        )
}

fn shell_name(t: &TerminalRow) -> String {
    let text = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    (text(&t.foreground))
        .or_else(|| text(&t.title))
        .or_else(|| t.command.as_ref().and_then(|c| c.name.clone()))
        .unwrap_or_else(|| "shell".to_owned())
}

fn basename(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

impl SidebarModel {
    /// The model of `rows`. With a `workspace`, its projects in its order,
    /// of its active profile; without one yet, every project by name.
    pub fn build<'a>(
        rows: impl IntoIterator<Item = &'a Row>,
        workspace: Option<&WorkspaceView>,
    ) -> Self {
        let mut projects: HashMap<ProjectId, ProjectEntry> = HashMap::new();
        let mut worktrees: Vec<&WorktreeRow> = Vec::new();
        let mut sessions: Vec<&SessionSummary> = Vec::new();
        let mut shells: Vec<&TerminalRow> = Vec::new();
        let active = workspace.and_then(|w| w.profile.as_deref());
        for row in rows {
            match row {
                Row::Project(p) => {
                    let ours = active.is_none_or(|a| p.profile.as_deref().is_none_or(|id| id == a));
                    if ours {
                        projects.insert(
                            p.id.clone(),
                            ProjectEntry {
                                id: p.id.clone(),
                                name: p.display_name().to_owned(),
                                root: p.root.clone(),
                                worktrees: Vec::new(),
                                loose: Vec::new(),
                            },
                        );
                    }
                }
                Row::Worktree(w) => worktrees.push(w),
                Row::Session(s) if listed(s) => {
                    let mine = active.is_none_or(|a| s.profile.is_empty() || s.profile == a);
                    if mine {
                        sessions.push(s);
                    }
                }
                Row::Terminal(t) if live_shell(t) => shells.push(t),
                _ => {}
            }
        }
        for w in worktrees {
            if let Some(project) = projects.get_mut(&w.project) {
                project.worktrees.push(WorktreeEntry {
                    at: WorktreeRef {
                        project: w.project.clone(),
                        path: w.path.clone(),
                    },
                    label: (w.branch.clone()).unwrap_or_else(|| basename(&w.path).to_owned()),
                    main: w.main,
                    sessions: Vec::new(),
                    shells: Vec::new(),
                });
            }
        }
        sessions.sort_by_key(|s| (s.created_ms, s.id));
        let mut other = Vec::new();
        for s in sessions {
            let entry = SessionEntry::new(s);
            let Some(project) = (s.project.as_ref()).and_then(|p| projects.get_mut(p)) else {
                other.push(entry);
                continue;
            };
            let worktree = (s.worktree.as_ref())
                .filter(|w| w.project == project.id)
                .and_then(|w| project.worktrees.iter_mut().find(|t| t.at.path == w.path));
            match worktree {
                Some(w) => w.sessions.push(entry),
                None => project.loose.push(entry),
            }
        }
        shells.sort_by_key(|t| (t.created_ms, t.id));
        for t in shells {
            let worktree = (projects.get_mut(&t.worktree.project)).and_then(|p| {
                p.worktrees
                    .iter_mut()
                    .find(|w| w.at.path == t.worktree.path)
            });
            if let Some(w) = worktree {
                w.shells.push(ShellEntry {
                    id: t.id,
                    name: shell_name(t),
                    at: t.worktree.clone(),
                });
            }
        }
        for p in projects.values_mut() {
            p.worktrees.sort_by(|a, b| {
                (!a.main, a.label.to_lowercase(), &a.at.path).cmp(&(
                    !b.main,
                    b.label.to_lowercase(),
                    &b.at.path,
                ))
            });
        }
        let projects = match workspace {
            Some(w) => (w.sidebar_projects.iter())
                .filter_map(|id| projects.remove(id))
                .collect(),
            None => {
                let mut all: Vec<_> = projects.into_values().collect();
                all.sort_by(|a, b| {
                    (a.name.to_lowercase(), &a.id).cmp(&(b.name.to_lowercase(), &b.id))
                });
                all
            }
        };
        Self { projects, other }
    }

    /// Every listed session, in the sidebar's order.
    pub fn sessions(&self) -> impl Iterator<Item = &SessionEntry> {
        (self.projects.iter())
            .flat_map(|p| {
                (p.worktrees.iter())
                    .flat_map(|w| &w.sessions)
                    .chain(&p.loose)
            })
            .chain(&self.other)
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionEntry> {
        self.sessions().find(|s| s.id == id)
    }

    pub fn project(&self, id: &ProjectId) -> Option<&ProjectEntry> {
        self.projects.iter().find(|p| p.id == *id)
    }

    pub fn worktree(&self, at: &WorktreeRef) -> Option<&WorktreeEntry> {
        (self.project(&at.project)?.worktrees.iter()).find(|w| w.at == *at)
    }

    pub fn shell(&self, id: TerminalId) -> Option<&ShellEntry> {
        (self.projects.iter())
            .flat_map(|p| &p.worktrees)
            .flat_map(|w| &w.shells)
            .find(|s| s.id == id)
    }
}

/// What a line of the sidebar is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Project(ProjectId),
    Worktree(WorktreeRef),
    Session(SessionId),
    Shell(TerminalId),
    /// The heading over agents outside every project.
    Other,
}

impl Item {
    pub fn selectable(&self) -> bool {
        !matches!(self, Item::Other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub item: Item,
    pub depth: u16,
}

/// The sidebar as drawn: the model's lines, which is selected, and which
/// projects are folded to their heading.
#[derive(Clone, Debug, Default)]
pub struct Sidebar {
    pub model: SidebarModel,
    lines: Vec<Line>,
    selected: Option<Item>,
    folded: BTreeSet<ProjectId>,
}

impl Sidebar {
    /// Takes the model of what rampantd sent, keeping the selection where
    /// its item still is, else near where it was.
    pub fn rebuild(&mut self, index: &HashMap<Key, Row>, workspace: Option<&WorkspaceView>) {
        self.set_model(SidebarModel::build(index.values(), workspace));
    }

    pub fn set_model(&mut self, model: SidebarModel) {
        let was = self.selected_index();
        self.model = model;
        self.relayout();
        if self.selected_index().is_none() {
            self.selected = None;
            let near = was.map(|i| i.min(self.lines.len().saturating_sub(1)));
            self.select_near(near.unwrap_or(0));
        }
    }

    fn relayout(&mut self) {
        let mut lines = Vec::new();
        let line = |item, depth| Line { item, depth };
        for p in &self.model.projects {
            lines.push(line(Item::Project(p.id.clone()), 0));
            if self.folded.contains(&p.id) {
                continue;
            }
            for w in &p.worktrees {
                let depth = if w.main {
                    1
                } else {
                    lines.push(line(Item::Worktree(w.at.clone()), 1));
                    2
                };
                for s in &w.sessions {
                    lines.push(line(Item::Session(s.id), depth));
                }
                for t in &w.shells {
                    lines.push(line(Item::Shell(t.id), depth));
                }
            }
            for s in &p.loose {
                lines.push(line(Item::Session(s.id), 1));
            }
        }
        if !self.model.other.is_empty() {
            lines.push(line(Item::Other, 0));
            for s in &self.model.other {
                lines.push(line(Item::Session(s.id), 1));
            }
        }
        self.lines = lines;
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub fn selected(&self) -> Option<&Item> {
        self.selected.as_ref()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.lines.iter().position(|l| l.item == *selected)
    }

    /// Selects `item` if a line shows it.
    pub fn select(&mut self, item: Item) -> bool {
        let shown = self.lines.iter().any(|l| l.item == item) && item.selectable();
        if shown {
            self.selected = Some(item);
        }
        shown
    }

    /// Selects the first selectable line at or after `at`, else before.
    fn select_near(&mut self, at: usize) {
        let after = (at..self.lines.len()).find(|&i| self.lines[i].item.selectable());
        let before = || {
            (0..at.min(self.lines.len()))
                .rev()
                .find(|&i| self.lines[i].item.selectable())
        };
        if let Some(i) = after.or_else(before) {
            self.selected = Some(self.lines[i].item.clone());
        }
    }

    /// Moves the selection `by` selectable lines, stopping at the ends.
    pub fn step(&mut self, by: isize) {
        let selectable: Vec<usize> = (0..self.lines.len())
            .filter(|&i| self.lines[i].item.selectable())
            .collect();
        if selectable.is_empty() {
            return;
        }
        let now = self.selected_index();
        let at = now
            .and_then(|i| selectable.iter().position(|&s| s == i))
            .map_or(0, |k| k.saturating_add_signed(by).min(selectable.len() - 1));
        self.selected = Some(self.lines[selectable[at]].item.clone());
    }

    pub fn first(&mut self) {
        self.select_near(0);
    }

    pub fn last(&mut self) {
        self.select_near(self.lines.len());
    }

    /// Selects the `n`th session from 1, in the sidebar's order.
    pub fn select_session(&mut self, n: usize) -> bool {
        let id = (self.lines.iter())
            .filter_map(|l| match l.item {
                Item::Session(id) => Some(id),
                _ => None,
            })
            .nth(n.saturating_sub(1));
        id.is_some_and(|id| self.select(Item::Session(id)))
    }

    /// The next session after the selection that needs attention,
    /// wrapping round.
    pub fn next_attention(&self) -> Option<SessionId> {
        let start = self.selected_index().map_or(0, |i| i + 1);
        let n = self.lines.len();
        (0..n)
            .map(|k| &self.lines[(start + k) % n].item)
            .find_map(|item| match item {
                Item::Session(id) => {
                    (self.model.session(*id)).filter(|s| s.state.needs_attention())?;
                    Some(*id)
                }
                _ => None,
            })
    }

    /// Folds `project` to its heading, or unfolds it.
    pub fn toggle_fold(&mut self, project: &ProjectId) {
        if !self.folded.remove(project) {
            self.folded.insert(project.clone());
        }
        self.relayout();
        if self.selected_index().is_none() {
            self.selected = Some(Item::Project(project.clone()));
        }
    }

    pub fn folded(&self, project: &ProjectId) -> bool {
        self.folded.contains(project)
    }
}

/// Draws `sidebar` in `area`, the selection highlighted, brighter when
/// the sidebar has the keyboard.
pub fn render(sidebar: &Sidebar, theme: &Theme, focused: bool, area: Rect, buf: &mut Buffer) {
    buf.set_style(area, theme.panel());
    let height = usize::from(area.height);
    if height == 0 {
        return;
    }
    let lines = sidebar.lines();
    if lines.is_empty() {
        let text = TextLine::from(Span::styled(" No projects", theme.muted()));
        Paragraph::new(text).render(area, buf);
        return;
    }
    let selected = sidebar.selected_index();
    let offset = selected.map_or(0, |s| (s + 1).saturating_sub(height));
    for (row, (i, line)) in lines
        .iter()
        .enumerate()
        .skip(offset)
        .take(height)
        .enumerate()
    {
        let rect = Rect {
            y: area.y + row as u16,
            height: 1,
            ..area
        };
        let spans = line_spans(sidebar, theme, line);
        let mut style = Style::new();
        if Some(i) == selected {
            style = theme.selected(focused);
            buf.set_style(rect, style);
        }
        Paragraph::new(TextLine::from(spans))
            .style(style)
            .render(rect, buf);
    }
}

fn line_spans<'a>(sidebar: &'a Sidebar, theme: &Theme, line: &'a Line) -> Vec<Span<'a>> {
    let indent = Span::raw(" ".repeat(usize::from(line.depth) * 2 + 1));
    let model = &sidebar.model;
    match &line.item {
        Item::Project(id) => {
            let Some(p) = model.project(id) else {
                return vec![];
            };
            let fold = if sidebar.folded(id) { "▸ " } else { "▾ " };
            let count: usize =
                p.worktrees.iter().map(|w| w.sessions.len()).sum::<usize>() + p.loose.len();
            let mut spans = vec![
                indent,
                Span::styled(fold, theme.faint()),
                Span::styled(p.name.as_str(), theme.strong()),
            ];
            if sidebar.folded(id) && count > 0 {
                spans.push(Span::styled(format!(" {count}"), theme.muted()));
            }
            spans
        }
        Item::Worktree(at) => {
            let label = model.worktree(at).map_or("?", |w| w.label.as_str());
            vec![
                indent,
                Span::styled("⎇ ", theme.faint()),
                Span::styled(label, theme.muted()),
            ]
        }
        Item::Session(id) => {
            let Some(s) = model.session(*id) else {
                return vec![];
            };
            let mut title = theme.text();
            if s.state == SessionState::Unread {
                title = title.add_modifier(Modifier::BOLD);
            }
            vec![
                indent,
                Span::styled(s.state.glyph(), s.state.style(theme)),
                Span::raw(" "),
                Span::styled(s.title.as_str(), title),
                Span::styled(format!("  {}", s.harness.as_str()), theme.faint()),
            ]
        }
        Item::Shell(id) => {
            let name = model.shell(*id).map_or("shell", |t| t.name.as_str());
            vec![
                indent,
                Span::styled("$", theme.muted()),
                Span::raw(" "),
                Span::styled(name, theme.text()),
            ]
        }
        Item::Other => vec![indent, Span::styled("Other agents", theme.muted())],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{project, session, shell, workspace, worktree};

    fn rows() -> Vec<Row> {
        vec![
            project("p1", "alpha"),
            project("p2", "beta"),
            worktree("p1", "/a", Some("main"), true),
            worktree("p1", "/a-feat", Some("feat"), false),
            session(1, Some(("p1", "/a")), "first", SessionStatus::Idle {}),
            session(
                2,
                Some(("p1", "/a-feat")),
                "second",
                SessionStatus::Working {},
            ),
            session(3, None, "stray", SessionStatus::Idle {}),
            shell(9, "p1", "/a", "zsh"),
        ]
    }

    #[test]
    fn projects_follow_the_workspace_s_order() {
        let rows = rows();
        let ws = workspace(&["p2", "p1"]);
        let model = SidebarModel::build(&rows, Some(&ws));
        let names: Vec<_> = model.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["beta", "alpha"]);
        // Unlisted projects aren't shown.
        let ws = workspace(&["p1"]);
        let model = SidebarModel::build(&rows, Some(&ws));
        assert_eq!(model.projects.len(), 1);
        // Before the workspace comes, every project by name.
        let model = SidebarModel::build(&rows, None);
        let names: Vec<_> = model.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["alpha", "beta"]);
    }

    #[test]
    fn sessions_go_in_their_worktrees_and_strays_under_other() {
        let rows = rows();
        let model = SidebarModel::build(&rows, None);
        let alpha = &model.projects[0];
        assert_eq!(alpha.worktrees[0].label, "main");
        assert_eq!(alpha.worktrees[0].sessions[0].title, "first");
        assert_eq!(alpha.worktrees[0].shells[0].name, "zsh");
        assert_eq!(alpha.worktrees[1].sessions[0].title, "second");
        assert_eq!(alpha.worktrees[1].sessions[0].state, SessionState::Working);
        assert_eq!(model.other[0].title, "stray");
    }

    #[test]
    fn lines_nest_worktrees_and_skip_the_main_one_s_heading() {
        let mut sidebar = Sidebar::default();
        sidebar.set_model(SidebarModel::build(&rows(), None));
        let items: Vec<_> = sidebar.lines().iter().map(|l| (&l.item, l.depth)).collect();
        assert_eq!(
            items,
            [
                (&Item::Project(ProjectId("p1".into())), 0),
                (&Item::Session(crate::testing::sid(1)), 1),
                (&Item::Shell(crate::testing::tid(9)), 1),
                (
                    &Item::Worktree(WorktreeRef {
                        project: ProjectId("p1".into()),
                        path: "/a-feat".into()
                    }),
                    1
                ),
                (&Item::Session(crate::testing::sid(2)), 2),
                (&Item::Project(ProjectId("p2".into())), 0),
                (&Item::Other, 0),
                (&Item::Session(crate::testing::sid(3)), 1),
            ]
        );
    }

    #[test]
    fn selection_steps_over_headings_and_survives_rebuilds() {
        let mut sidebar = Sidebar::default();
        sidebar.set_model(SidebarModel::build(&rows(), None));
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Project(ProjectId("p1".into())))
        );
        sidebar.last();
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Session(crate::testing::sid(3)))
        );
        sidebar.step(-1);
        // The "Other agents" heading isn't selectable.
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Project(ProjectId("p2".into())))
        );
        sidebar.step(100);
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Session(crate::testing::sid(3)))
        );
        assert!(sidebar.select(Item::Session(crate::testing::sid(2))));
        let mut rows = rows();
        rows.push(session(
            4,
            Some(("p1", "/a")),
            "fourth",
            SessionStatus::Idle {},
        ));
        sidebar.set_model(SidebarModel::build(&rows, None));
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Session(crate::testing::sid(2)))
        );
        // Its session gone, the selection stays near.
        rows.retain(|r| !matches!(r, Row::Session(s) if s.id == crate::testing::sid(2)));
        sidebar.set_model(SidebarModel::build(&rows, None));
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Project(ProjectId("p2".into())))
        );
    }

    #[test]
    fn folding_hides_a_project_s_lines() {
        let mut sidebar = Sidebar::default();
        sidebar.set_model(SidebarModel::build(&rows(), None));
        sidebar.select(Item::Session(crate::testing::sid(2)));
        sidebar.toggle_fold(&ProjectId("p1".into()));
        assert_eq!(sidebar.lines().len(), 4);
        assert_eq!(
            sidebar.selected(),
            Some(&Item::Project(ProjectId("p1".into())))
        );
        sidebar.toggle_fold(&ProjectId("p1".into()));
        assert_eq!(sidebar.lines().len(), 8);
    }

    #[test]
    fn next_attention_wraps_to_the_session_that_needs_the_user() {
        let mut rows = rows();
        rows.push(session(5, None, "asks", SessionStatus::Blocked {}));
        let mut sidebar = Sidebar::default();
        sidebar.set_model(SidebarModel::build(&rows, None));
        sidebar.last();
        assert_eq!(sidebar.next_attention(), Some(crate::testing::sid(5)));
        sidebar.select(Item::Session(crate::testing::sid(5)));
        assert_eq!(sidebar.next_attention(), Some(crate::testing::sid(5)));
    }

    #[test]
    fn a_session_s_state_is_its_most_pressing() {
        let mut s = match session(1, None, "t", SessionStatus::Idle {}) {
            Row::Session(s) => s,
            _ => unreachable!(),
        };
        assert_eq!(SessionState::of(&s), SessionState::Idle);
        s.unseen = true;
        s.completed = true;
        assert_eq!(SessionState::of(&s), SessionState::Unread);
        s.status = SessionStatus::Working {};
        assert_eq!(SessionState::of(&s), SessionState::Working);
        s.effective_attention = Some(rampant_protocol::EffectiveAttention {
            rank: AttentionRank::NeedsYou,
            reason: rampant_protocol::AttentionReason::Question {},
            cause_id: "c".into(),
            cause_ms: 0,
        });
        assert_eq!(SessionState::of(&s), SessionState::NeedsYou);
    }
}
