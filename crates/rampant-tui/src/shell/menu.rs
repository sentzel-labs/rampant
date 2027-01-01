//! The sidebar's menus as a popup over everything: a row's (a project's,
//! a worktree's, an agent's or several chosen agents'), how long to snooze
//! for, and the profiles to switch to. ↑ ↓ move, Enter picks, Esc closes.

use rampant_model::config::GithubLevel;
use rampant_protocol::{SnoozeUntil, WorktreeRef};
use rampant_view::sidebar::model::AgentRow;
use rampant_view::workspace::Selection;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::pick::{Pick, Rename};
use crate::app::App;
use crate::sidebar::{Item, RowKey};
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct Entry {
    pub label: String,
    /// Why it can't be picked, if it can't.
    pub disabled: Option<String>,
    pub pick: Pick,
}

fn entry(label: impl Into<String>, pick: Pick) -> Entry {
    Entry {
        label: label.into(),
        disabled: None,
        pick,
    }
}

pub struct Menu {
    pub title: String,
    pub entries: Vec<Entry>,
    cursor: usize,
}

impl Menu {
    pub fn new(title: impl Into<String>, entries: Vec<Entry>) -> Self {
        let mut menu = Self {
            title: title.into(),
            entries,
            cursor: 0,
        };
        menu.cursor = menu.next(0, 1).unwrap_or(0);
        menu
    }

    /// The first entry that can be picked from `at` on, going `by`.
    fn next(&self, at: usize, by: isize) -> Option<usize> {
        let n = self.entries.len() as isize;
        let mut i = at as isize;
        while (0..n).contains(&i) {
            if self.entries[i as usize].disabled.is_none() {
                return Some(i as usize);
            }
            i += by;
        }
        None
    }

    pub fn labels(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.label.as_str()).collect()
    }
}

impl View for Menu {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let lines: Vec<Line> = (self.entries.iter().enumerate())
            .map(|(i, e)| {
                let style = match (&e.disabled, i == self.cursor) {
                    (Some(_), _) => styles.faint(),
                    (None, true) => styles.selected(true).patch(styles.strong()),
                    (None, false) => styles.text(),
                };
                let mut spans = vec![Span::styled(format!(" {} ", e.label), style)];
                if let Some(why) = &e.disabled {
                    spans.push(Span::styled(format!(" {why}"), styles.faint()));
                }
                Line::from(spans)
            })
            .collect();
        Paragraph::new(lines).render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let is = |k| crate::keys::is(key.pressed, k);
        if is("up") || is("k") {
            self.cursor = self
                .next(self.cursor.saturating_sub(1), -1)
                .unwrap_or(self.cursor);
        } else if is("down") || is("j") {
            self.cursor = self.next(self.cursor + 1, 1).unwrap_or(self.cursor);
        } else if is("enter") {
            if let Some(e) = self
                .entries
                .get(self.cursor)
                .filter(|e| e.disabled.is_none())
            {
                out.ui(Ui::Close);
                out.ui(Ui::Shell(e.pick.clone()));
            }
        } else {
            return false;
        }
        true
    }
}

/// How long to snooze `ids` for.
pub fn snooze(ids: Vec<rampant_model::SessionId>) -> Menu {
    let now_ms = rampant_view::sidebar::now_ms();
    let tomorrow =
        rampant_view::sidebar::snooze_time::parse("tomorrow", &rampant_view::sidebar::local_now())
            .ok()
            .map(|at| at.timestamp_millis());
    let at = |at_ms| SnoozeUntil::Deadline { at_ms };
    let mut entries = vec![
        entry(
            "For 1 hour",
            Pick::Snooze(ids.clone(), at(now_ms + 3_600_000)),
        ),
        entry(
            "For 3 hours",
            Pick::Snooze(ids.clone(), at(now_ms + 3 * 3_600_000)),
        ),
    ];
    if let Some(t) = tomorrow {
        entries.push(entry(
            "Until tomorrow 9:00",
            Pick::Snooze(ids.clone(), at(t)),
        ));
    }
    entries.extend([
        entry(
            "Until it needs you",
            Pick::Snooze(ids.clone(), SnoozeUntil::UntilNeeded {}),
        ),
        entry(
            "Until woken",
            Pick::Snooze(ids.clone(), SnoozeUntil::UntilWoken {}),
        ),
        entry("Until…", Pick::SnoozePrompt(ids)),
    ]);
    Menu::new("Snooze", entries)
}

/// The profiles config.yaml sets, to switch to.
pub fn profiles(app: &App) -> Option<Menu> {
    let active = app.sync.workspace().and_then(|w| w.profile.clone());
    let profiles = &app.sidebar.model.profiles;
    if profiles.len() < 2 {
        return None;
    }
    let entries = (profiles.iter())
        .map(|p| Entry {
            label: p.label.clone(),
            disabled: (active.as_deref() == Some(p.id.as_str())).then(|| "active".to_owned()),
            pick: Pick::Profile(p.id.clone()),
        })
        .collect();
    Some(Menu::new("Switch profile", entries))
}

/// What a menu says of an entry that needs rampantd while it isn't there.
pub const UNAVAILABLE: &str = "rampantd isn't available";

/// The menu of the row under the cursor, or of the rows chosen. While
/// rampantd can't act, what would ask it is shown but can't be picked.
pub fn for_cursor(app: &App) -> Option<Menu> {
    let mut menu = cursor_menu(app)?;
    if !app.sync.state().can_act() {
        for e in &mut menu.entries {
            if e.disabled.is_none() && e.pick.asks_rampantd() {
                e.disabled = Some(UNAVAILABLE.to_owned());
            }
        }
        menu.cursor = menu.next(0, 1).unwrap_or(0);
    }
    Some(menu)
}

fn cursor_menu(app: &App) -> Option<Menu> {
    let chosen = app.sidebar.chosen.listed(&app.sidebar.session_order());
    if chosen.len() > 1 {
        return Some(sessions(app, chosen));
    }
    let worktrees = (app.sidebar.chosen_worktrees).listed(&app.sidebar.worktree_order());
    if worktrees.len() > 1 {
        return Some(chosen_worktrees(app, worktrees));
    }
    let key = app.sidebar.cursor()?.clone();
    match key {
        RowKey::Project(id) => Some(project(app, id)),
        RowKey::Card(w) => Some(worktree(app, w)),
        RowKey::Line(Selection::Agent(id)) => Some(agent(app, id)),
        RowKey::Line(Selection::Terminal(id)) => Some(terminal(app, id)),
        _ => None,
    }
}

/// A terminal line's menu: open it, its tab's rename and close, its
/// runaway and the processes in its worktree.
fn terminal(app: &App, id: rampant_model::TerminalId) -> Menu {
    let selection = Selection::Terminal(id);
    let name = (app.sidebar.model.any_shell(id))
        .map_or_else(|| "Shell".to_owned(), |s| s.name().to_owned());
    let mut entries = vec![entry("Open", Pick::Open(Item::from(selection)))];
    let place = (app.sync.workspace()).and_then(|v| rampant_view::workspace::find(v, selection));
    if let Some(place) = &place {
        entries.push(entry(
            "Rename tab…",
            Pick::RenamePrompt(Rename::Tab(place.worktree.clone(), place.window)),
        ));
        entries.extend(tab_moves(app, &place.worktree, place.window));
    }
    entries.extend(flagged(app, |owner| {
        *owner == rampant_protocol::JobOwner::Terminal { terminal: id }
    }));
    let worktree = (app.sidebar.model.any_shell(id)).map(|s| s.worktree.clone());
    entries.push(entry("Processes…", Pick::Processes(worktree)));
    if let Some(place) = place {
        entries.push(entry(
            "Close tab",
            Pick::CloseTab(place.worktree, place.window),
        ));
    }
    Menu::new(name, entries)
}

/// Moving `window`, a tab of `worktree`, a place left or right in its
/// strip, where it can go.
fn tab_moves(app: &App, worktree: &WorktreeRef, window: rampant_model::WindowId) -> Vec<Entry> {
    let windows: Vec<_> = (app.sync.workspace())
        .and_then(|v| v.layouts.get(worktree))
        .map(|l| l.windows.iter().map(|w| w.id).collect())
        .unwrap_or_default();
    let Some(at) = windows.iter().position(|w| *w == window) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    if at > 0 {
        let before = Some(windows[at - 1]);
        entries.push(entry(
            "Move tab left",
            Pick::MoveTab(worktree.clone(), window, before),
        ));
    }
    if at + 1 < windows.len() {
        let before = windows.get(at + 2).copied();
        entries.push(entry(
            "Move tab right",
            Pick::MoveTab(worktree.clone(), window, before),
        ));
    }
    entries
}

/// "Don't flag it" for each runaway job `owns` names.
fn flagged(app: &App, owns: impl Fn(&rampant_protocol::JobOwner) -> bool) -> Vec<Entry> {
    let Some(jobs) = crate::status::bar::jobs(&app.sync) else {
        return Vec::new();
    };
    (jobs.jobs.iter())
        .filter(|j| j.runaway.is_some() && owns(&j.owner))
        .map(|j| {
            entry(
                format!("Don't flag {} · until it restarts", j.command),
                Pick::DismissRunaway {
                    pid: j.pid,
                    start_us: j.start_us,
                },
            )
        })
        .collect()
}

fn sessions(app: &App, ids: Vec<rampant_model::SessionId>) -> Menu {
    let agents: Vec<&AgentRow> = ids
        .iter()
        .filter_map(|id| app.sidebar.model.agent(*id))
        .collect();
    let n = ids.len();
    let mut entries = vec![entry(
        format!("Snooze {n} agents…"),
        Pick::SnoozeMenu(ids.clone()),
    )];
    if agents.iter().any(|a| a.snoozed()) {
        entries.push(entry(format!("Wake {n} agents"), Pick::Wake(ids.clone())));
    }
    entries.push(entry("Mark read", Pick::MarkRead(ids.clone())));
    entries.push(entry("Mark unread", Pick::MarkUnread(ids.clone())));
    entries.push(entry(format!("Archive {n} agents"), Pick::Archive(ids)));
    Menu::new(format!("{n} agents"), entries)
}

/// The menu of worktrees chosen together: copying their paths, and
/// removing those that can go. A main checkout can't, and the entry says
/// how many it leaves out.
fn chosen_worktrees(app: &App, worktrees: Vec<WorktreeRef>) -> Menu {
    let n = worktrees.len();
    let main = |w: &WorktreeRef| (app.sidebar.model.worktree(w)).is_some_and(|(_, g)| g.main);
    let paths: Vec<&str> = worktrees.iter().map(|w| w.path.as_str()).collect();
    let mut entries = vec![entry(
        format!("Copy {n} paths"),
        Pick::Copy(paths.join("\n")),
    )];
    let linked: Vec<WorktreeRef> = worktrees.iter().filter(|w| !main(w)).cloned().collect();
    let label = match linked.len() {
        k if k == n => format!("Remove {n} worktrees…"),
        k => format!("Remove {k} of {n} worktrees…"),
    };
    let skipped = n - linked.len();
    entries.push(Entry {
        disabled: linked.is_empty().then(|| "main checkouts".to_owned()),
        label: match skipped {
            0 => label,
            1 => format!("{label} · leaves out 1 main checkout"),
            k => format!("{label} · leaves out {k} main checkouts"),
        },
        pick: Pick::RemoveWorktrees(linked),
    });
    Menu::new(format!("{n} worktrees"), entries)
}

fn agent(app: &App, id: rampant_model::SessionId) -> Menu {
    let row = app.sidebar.model.agent(id);
    let title = rampant_view::sidebar::model::agent_name(row);
    let mut entries = vec![
        entry("Open", Pick::Open(Item::Session(id))),
        entry("Open in split right", Pick::OpenInSplit(id)),
        entry("Rename…", Pick::RenamePrompt(Rename::Session(id))),
    ];
    match row.is_some_and(AgentRow::snoozed) {
        true => entries.push(entry("Wake", Pick::Wake(vec![id]))),
        false => entries.push(entry("Snooze…", Pick::SnoozeMenu(vec![id]))),
    }
    let unread = row.is_some_and(|r| r.needs_attention());
    entries.push(match unread {
        true => entry("Mark read", Pick::MarkRead(vec![id])),
        false => entry("Mark unread", Pick::MarkUnread(vec![id])),
    });
    if row.is_some_and(|r| {
        rampant_view::sidebar::has_process(r)
            && r.status == rampant_protocol::SessionStatus::Idle {}
    }) {
        entries.push(entry("Stop agent", Pick::StopAgent(id)));
    }
    if row.is_some_and(|r| {
        matches!(
            r.status,
            rampant_protocol::SessionStatus::Working {}
                | rampant_protocol::SessionStatus::Blocked {}
        )
    }) {
        entries.push(entry("Stop turn", Pick::StopTurn(id)));
    }
    entries.extend(flagged(app, |owner| {
        *owner == rampant_protocol::JobOwner::Agent { session: id }
    }));
    let place =
        (app.sync.workspace()).and_then(|v| rampant_view::workspace::find(v, Selection::Agent(id)));
    if let Some(place) = place {
        entries.extend(tab_moves(app, &place.worktree, place.window));
    }
    entries.extend(crate::launch::agent_entries(app, id));
    // The link is the session's ID, so it needs nothing of rampantd.
    entries.push(entry(
        "Copy session link",
        Pick::Command(rampant_keymap::Cmd::CopySessionLink),
    ));
    entries.push(entry(
        "Copy debug info",
        Pick::Command(rampant_keymap::Cmd::CopyDebugInfo),
    ));
    if let Some(at) = row.and_then(|r| r.worktree.clone()) {
        entries.push(entry("Open in editor", Pick::Edit(at.clone())));
        entries.push(entry(reveal(), Pick::Reveal(at)));
    }
    entries.push(entry("Archive", Pick::Archive(vec![id])));
    Menu::new(title, entries)
}

fn project(app: &App, id: rampant_protocol::ProjectId) -> Menu {
    let group = app.sidebar.model.projects.iter().find(|p| p.id == id);
    let name = app.project_name(&id);
    let folded = app.sidebar.folds.folded.contains(&id);
    let mut entries = vec![entry(
        if folded { "Unfold" } else { "Fold" },
        Pick::Fold(id.clone()),
    )];
    if let Some(main) = group.and_then(|g| g.worktrees.iter().find(|w| w.main)) {
        let at = WorktreeRef {
            project: id.clone(),
            path: main.path.clone(),
        };
        entries.push(entry("New agent tab", Pick::NewAgent(at.clone())));
        entries.push(entry("New shell tab", Pick::NewShell(at)));
    }
    entries.extend(crate::worktree::base::project_entries(app, &id));
    entries.push(entry(
        "Rename…",
        Pick::RenamePrompt(Rename::Project(id.clone())),
    ));
    entries.push(entry("Icon…", Pick::IconMenu(id.clone())));
    let muted = group.is_some_and(|g| g.muted);
    entries.push(entry(
        if muted { "Unmute" } else { "Mute" },
        Pick::Mute(id.clone(), !muted),
    ));
    let active = app.sync.workspace().and_then(|w| w.profile.clone());
    let profiles = &app.sidebar.model.profiles;
    if profiles.len() > 1 {
        let others: Vec<_> = (profiles.iter())
            .filter(|p| active.as_deref() != Some(p.id.as_str()))
            .map(|p| (p.id.clone(), p.label.clone()))
            .collect();
        entries.push(entry(
            "Move to profile…",
            Pick::ProfileMenu(id.clone(), others),
        ));
    }
    if let Some(github) = group.and_then(|g| g.github.as_ref()) {
        let level = github.choice.or(github.level);
        let label = match level {
            Some(level) => format!("New on GitHub ({})…", github_level_label(level).0),
            None => "New on GitHub…".to_owned(),
        };
        entries.push(entry(label, Pick::GithubLevels(id.clone())));
    }
    entries.push(entry("Move up", Pick::MoveProject(id.clone(), false)));
    entries.push(entry("Move down", Pick::MoveProject(id.clone(), true)));
    let focused = app.sidebar.folds.focused;
    entries.push(entry(
        if focused {
            "Show every project"
        } else {
            "Show only this project"
        },
        Pick::ToggleFocusMode,
    ));
    let bare = (app.sidebar.rows().iter()).any(|r| {
        r.key == RowKey::Project(id.clone())
            && matches!(r.kind, crate::sidebar::RowKind::Project { bare: true, .. })
    });
    entries.push(match bare {
        true => entry("Remove from sidebar", Pick::RemoveProject(id)),
        false => entry("Close project", Pick::CloseProject(id)),
    });
    Menu::new(name, entries)
}

fn worktree(app: &App, at: WorktreeRef) -> Menu {
    let label =
        (app.sidebar.model.worktree(&at)).map_or_else(|| at.path.clone(), |(_, w)| w.label.clone());
    let mut entries = vec![
        entry("Open", Pick::Open(Item::Worktree(at.clone()))),
        entry("New agent tab", Pick::NewAgent(at.clone())),
        entry("New shell tab", Pick::NewShell(at.clone())),
    ];
    entries.push(entry("Open in editor", Pick::Edit(at.clone())));
    entries.push(entry(reveal(), Pick::Reveal(at.clone())));
    entries.push(entry("Copy path", Pick::Copy(at.path.clone())));
    let main = (app.sidebar.model.worktree(&at)).is_some_and(|(_, w)| w.main);
    // The main worktree's are the project's, not those of a task.
    if !main {
        entries.push(entry("Past sessions", Pick::PastSessions(at.clone())));
    }
    entries.push(entry("Processes…", Pick::Processes(Some(at.clone()))));
    entries.extend(crate::worktree::base::worktree_entries(app, &at));
    Menu::new(label, entries)
}

/// What a GitHub level is called, and what it counts.
pub fn github_level_label(level: GithubLevel) -> (&'static str, &'static str) {
    match level {
        GithubLevel::Everything => ("Everything", "every new issue and PR"),
        GithubLevel::ForMe => ("For me", "reviews, assignments and mentions"),
        GithubLevel::Off => ("Off", "don't check this project"),
    }
}

/// Which of project `id`'s issues and pull requests count as new, its own
/// choice marked.
pub fn github_levels(app: &App, id: rampant_protocol::ProjectId) -> Option<Menu> {
    let group = app.sidebar.model.projects.iter().find(|p| p.id == id)?;
    let github = group.github.as_ref()?;
    let mark = |level| if github.choice == level { "✓ " } else { "  " };
    let default = (github.level)
        .filter(|_| github.choice.is_none())
        .map(|level| format!(" · {}", github_level_label(level).0))
        .unwrap_or_default();
    let mut entries = vec![entry(
        format!("{}Use default{default}", mark(None)),
        Pick::GithubLevel(id.clone(), None),
    )];
    for level in [
        GithubLevel::Everything,
        GithubLevel::ForMe,
        GithubLevel::Off,
    ] {
        let (label, detail) = github_level_label(level);
        entries.push(entry(
            format!("{}{label} · {detail}", mark(Some(level))),
            Pick::GithubLevel(id.clone(), Some(level)),
        ));
    }
    let mut menu = Menu::new("New on GitHub", entries);
    if !app.sync.state().can_act() {
        for e in &mut menu.entries {
            e.disabled = Some(UNAVAILABLE.to_owned());
        }
    }
    Some(menu)
}

/// The profiles to move project `id` to.
pub fn move_to_profile(id: rampant_protocol::ProjectId, to: Vec<(String, String)>) -> Menu {
    let entries = (to.into_iter())
        .map(|(profile, label)| entry(label, Pick::MoveProjectProfile(id.clone(), profile)))
        .collect();
    Menu::new("Move to profile", entries)
}

/// What showing a folder in the file manager is called here.
fn reveal() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else {
        "Reveal in File Manager"
    }
}
