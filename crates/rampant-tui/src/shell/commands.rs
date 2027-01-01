//! The keymap's commands the shell handles: line, tab and pane
//! navigation, the layout edits of the shown tab, and what the sidebar's
//! menus do, on the rows chosen, else the cursor's row while the sidebar
//! has the keyboard, else what the main area shows. Also the sidebar's own
//! keys ([`sidebar_key`]).

use std::time::Instant;

use rampant_keymap::{Cmd, Pressed};
use rampant_model::SessionId;
use rampant_protocol::layout::{Direction, LayoutAction, PlaceResource, Placement, Side};
use rampant_protocol::{ProjectId, WorktreeRef};
use rampant_view::sidebar::traversal::{self, Step};
use rampant_view::workspace::{self, Selection};

use super::pick::{Pick, Rename};
use crate::app::{App, Focus};
use crate::keys::is;
use crate::sidebar::{Item, RowKey};
use crate::status::Tone;
use crate::views::{Out, Ui};

/// How far a resize moves a divider, in thousandths of its split.
const RESIZE_STEP: i32 = 50;

impl App {
    /// The agents a command acts on: those chosen, else the cursor's while
    /// the sidebar has the keyboard, else the one shown.
    pub(crate) fn session_targets(&self) -> Vec<SessionId> {
        let chosen = self.sidebar.chosen.listed(&self.sidebar.session_order());
        if !chosen.is_empty() {
            return chosen;
        }
        if self.focus == Focus::Sidebar && self.sidebar_shown {
            return match self.sidebar.cursor() {
                Some(RowKey::Line(Selection::Agent(id))) => vec![*id],
                _ => Vec::new(),
            };
        }
        self.shown_selection()
            .and_then(Selection::agent)
            .into_iter()
            .collect()
    }

    /// The project a command acts on: the cursor's while the sidebar has
    /// the keyboard, else the selected worktree's.
    pub(crate) fn project_target(&self) -> Option<ProjectId> {
        if self.focus == Focus::Sidebar && self.sidebar_shown {
            return self.sidebar.cursor_project();
        }
        self.selected_worktree().map(|w| w.project)
    }

    /// The worktree something new opens in: the cursor's card's, or its
    /// line's, while the sidebar has the keyboard; else the selected one.
    pub(crate) fn worktree_target(&self) -> Option<WorktreeRef> {
        if self.focus == Focus::Sidebar && self.sidebar_shown {
            let at = self.sidebar.cursor_index()?;
            let rows = self.sidebar.rows();
            let found = rows[..=at].iter().rev().find_map(|r| match &r.key {
                RowKey::Card(w) => Some(Some(w.clone())),
                RowKey::Project(id) => Some(self.main_worktree(id)),
                _ => None,
            });
            if let Some(found) = found {
                return found;
            }
        }
        self.selected_worktree()
    }

    fn main_worktree(&self, project: &ProjectId) -> Option<WorktreeRef> {
        let group = self
            .sidebar
            .model
            .projects
            .iter()
            .find(|p| p.id == *project)?;
        let main = group.worktrees.iter().find(|w| w.main)?;
        Some(WorktreeRef {
            project: project.clone(),
            path: main.path.clone(),
        })
    }

    /// The shown tab's layout and window, for the commands that edit it.
    fn tab(&self) -> Option<(WorktreeRef, rampant_protocol::layout::Window)> {
        self.shown_window()
    }

    /// Opens the line `by` lines on from the one shown, or from the
    /// cursor's while the sidebar has the keyboard.
    fn step_line(&mut self, forward: bool, out: &mut Out) {
        let lines = self.sidebar.lines();
        if lines.is_empty() {
            return;
        }
        let from = match (self.focus, self.sidebar.cursor()) {
            (Focus::Sidebar, Some(RowKey::Line(s))) => Some(*s),
            _ => self.shown_selection(),
        };
        let at = from.and_then(|s| lines.iter().position(|l| *l == s));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => lines.len() - 1,
            (Some(i), true) => (i + 1).min(lines.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.select_and_show(lines[next], out);
    }

    /// Puts the cursor on `selection`'s line and shows it.
    pub(crate) fn select_and_show(&mut self, selection: Selection, out: &mut Out) {
        self.sidebar.select(Item::from(selection));
        self.show(selection, out);
    }
}

/// Runs `cmd` if the shell handles it. Returns whether it did.
pub fn run(app: &mut App, cmd: Cmd, now: Instant, out: &mut Out) -> bool {
    match cmd {
        Cmd::StepLine { forward } => app.step_line(forward, out),
        Cmd::Line(n) => {
            let numbered = (app.sidebar.rows().iter()).find_map(|r| match &r.kind {
                crate::sidebar::RowKind::Agent { shortcut, .. }
                | crate::sidebar::RowKind::Window { shortcut, .. }
                | crate::sidebar::RowKind::Shell { shortcut, .. }
                    if *shortcut == Some(usize::from(n)) =>
                {
                    r.selection()
                }
                _ => None,
            });
            if let Some(selection) = numbered {
                app.select_and_show(selection, out);
            }
        }
        Cmd::NextAttention => {
            let shown = app.shown_selection();
            let step = traversal::step(
                &mut app.sidebar.traversal,
                app.sidebar.model.agents(),
                shown,
            );
            match step {
                Step::Go(id) => app.select_and_show(Selection::Agent(id), out),
                Step::Stay => out.message(Tone::Plain, "Only this agent needs you"),
                Step::Empty => out.message(Tone::Plain, "No agent needs you"),
            }
        }
        Cmd::Focus(dir) => focus(app, dir, out),
        Cmd::Navigate { forward } => super::navigation::step(app, forward, out),
        Cmd::StepProject { down } => match app.project_target() {
            Some(id) => app.pick(Pick::MoveProject(id, down), now, out),
            None => out.message(Tone::Plain, "No project to move"),
        },
        Cmd::Cycle { forward } => {
            if let Some((worktree, window)) = app.tab()
                && let Some(pane) = window.root.cycle(window.selected, forward)
            {
                select_pane(app, &worktree, &window, pane);
            }
            app.focus = Focus::Main;
        }
        Cmd::StepTab { forward } => step_tab(app, out, |layout, active| {
            let n = layout.windows.len();
            let at = layout.windows.iter().position(|w| Some(w.id) == active)?;
            let to = if forward {
                (at + 1) % n
            } else {
                (at + n - 1) % n
            };
            Some(layout.windows[to].id)
        }),
        Cmd::Tab(n) => step_tab(app, out, |layout, _| {
            layout.numbered(usize::from(n)).map(|w| w.id)
        }),
        Cmd::LastTab => step_tab(app, out, |layout, _| layout.previous),
        Cmd::ToggleZoom => {
            if let Some((worktree, window)) = app.tab()
                && window.root.leaves().len() > 1
            {
                app.layout(LayoutAction::SetZoom {
                    target: workspace::target(&worktree),
                    window: window.id,
                    zoomed: !window.zoomed,
                });
            }
        }
        Cmd::ClosePane => {
            if let Some((worktree, window)) = app.tab() {
                app.layout(LayoutAction::ClosePane {
                    target: workspace::target(&worktree),
                    window: window.id,
                    pane: window.selected,
                });
            }
        }
        Cmd::CloseTab => {
            if let Some((worktree, window)) = app.tab() {
                app.pick(Pick::CloseTab(worktree, window.id), now, out);
            }
        }
        Cmd::RenameTab => match app.tab() {
            Some((worktree, window)) => app.pick(
                Pick::RenamePrompt(Rename::Tab(worktree, window.id)),
                now,
                out,
            ),
            None => out.message(Tone::Plain, "No tab to rename"),
        },
        Cmd::RotatePanes => edit_tab(app, |target, window| LayoutAction::RotatePanes {
            target,
            window: window.id,
            forward: true,
        }),
        Cmd::NextLayout => edit_tab(app, |target, window| LayoutAction::NextLayout {
            target,
            window: window.id,
        }),
        Cmd::SwapCycle { forward } => {
            if let Some((worktree, window)) = app.tab()
                && let Some(b) = window.root.cycle(window.selected, forward)
                && b != window.selected
            {
                app.layout(LayoutAction::SwapPanes {
                    target: workspace::target(&worktree),
                    window: window.id,
                    a: window.selected,
                    b,
                });
            }
        }
        Cmd::Swap(dir) => {
            if let Some((worktree, window)) = app.tab()
                && let Some(b) = window.root.neighbour(window.selected, dir)
            {
                app.layout(LayoutAction::SwapPanes {
                    target: workspace::target(&worktree),
                    window: window.id,
                    a: window.selected,
                    b,
                });
            }
        }
        Cmd::Resize(dir) => resize(app, dir),
        Cmd::Split { agent, axis } => match app.tab() {
            Some((worktree, window)) => {
                let resource = match agent {
                    true => super::pick::new_agent(),
                    false => PlaceResource::Shell { cwd: None },
                };
                app.layout(LayoutAction::Place {
                    target: workspace::target(&worktree),
                    resource,
                    at: Placement::Split {
                        window: window.id,
                        pane: window.selected,
                        axis,
                        side: Side::After,
                    },
                });
            }
            None => out.message(Tone::Plain, "No tab to split"),
        },
        Cmd::NewShellTab | Cmd::NewAgentTab => match app.worktree_target() {
            Some(worktree) => {
                let pick = match cmd {
                    Cmd::NewShellTab => Pick::NewShell(worktree),
                    _ => Pick::NewAgent(worktree),
                };
                app.pick(pick, now, out);
            }
            None => out.message(Tone::Plain, "Open a project first"),
        },
        Cmd::CloseTerminal => match (app.shown_selection(), app.tab()) {
            (Some(Selection::Terminal(_)), Some((worktree, window))) => {
                app.layout(LayoutAction::ClosePane {
                    target: workspace::target(&worktree),
                    window: window.id,
                    pane: window.selected,
                });
            }
            _ => out.message(Tone::Plain, "The selected pane isn't a terminal"),
        },
        Cmd::NewShellIn => {
            let entries: Vec<super::menu::Entry> = (app.sidebar.model.projects.iter())
                .flat_map(|p| {
                    p.worktrees.iter().map(move |w| super::menu::Entry {
                        label: format!("{} · {}", p.name, w.label),
                        disabled: None,
                        pick: Pick::NewShell(WorktreeRef {
                            project: p.id.clone(),
                            path: w.path.clone(),
                        }),
                    })
                })
                .collect();
            if entries.is_empty() {
                out.message(Tone::Plain, "Open a project first");
            } else {
                let menu = super::menu::Menu::new("New shell in…", entries);
                out.ui(Ui::Overlay(Box::new(menu)));
            }
        }
        Cmd::RevealInFileManager | Cmd::OpenInEditor => match app.worktree_target() {
            Some(worktree) if cmd == Cmd::OpenInEditor => {
                crate::external::editor::open_worktree(app, &worktree, out)
            }
            Some(worktree) => {
                let path = std::path::Path::new(&worktree.path);
                let run = crate::diagnostics::support::reveal_command(path, false);
                out.effect(crate::app::Effect::Run(run));
            }
            None => out.message(Tone::Plain, "Choose a worktree or an agent in one first"),
        },
        Cmd::ToggleSidebar => {
            let shown = !app.sidebar_shown;
            app.set_sidebar_shown(shown);
        }
        Cmd::ToggleFocus => app.sidebar.toggle_focused(),
        Cmd::ArchiveSession => on_sessions(app, out, Pick::Archive, "No agent to archive"),
        Cmd::SnoozeSession => on_sessions(app, out, Pick::SnoozeMenu, "No agent to snooze"),
        Cmd::WakeSession => on_sessions(app, out, Pick::Wake, "No agent to wake"),
        Cmd::ToggleRead => {
            let ids = app.session_targets();
            let unread = ids
                .iter()
                .filter_map(|id| app.sidebar.model.agent(*id))
                .any(|a| a.needs_attention());
            match (ids.is_empty(), unread) {
                (true, _) => out.message(Tone::Plain, "No agent to mark"),
                (false, true) => app.pick(Pick::MarkRead(ids), now, out),
                (false, false) => app.pick(Pick::MarkUnread(ids), now, out),
            }
        }
        Cmd::StopAgent => match app.session_targets().as_slice() {
            [id] => app.pick(Pick::StopAgent(*id), now, out),
            _ => out.message(Tone::Plain, "No agent to stop"),
        },
        Cmd::RenameSession => match app.session_targets().as_slice() {
            [id] => app.pick(Pick::RenamePrompt(Rename::Session(*id)), now, out),
            _ => out.message(Tone::Plain, "No agent to rename"),
        },
        Cmd::RenameProject => match app.project_target() {
            Some(id) => app.pick(Pick::RenamePrompt(Rename::Project(id)), now, out),
            None => out.message(Tone::Plain, "No project to rename"),
        },
        Cmd::MuteProject => match app.project_target() {
            Some(id) => {
                let muted = (app.sidebar.model.projects.iter()).any(|p| p.id == id && p.muted);
                app.pick(Pick::Mute(id, !muted), now, out);
            }
            None => out.message(Tone::Plain, "No project to mute"),
        },
        Cmd::CloseProject => match app.project_target() {
            Some(id) => app.close_project(id, out),
            None => out.message(Tone::Plain, "No project to close"),
        },
        Cmd::SwitchProfile => match super::menu::profiles(app) {
            Some(menu) => out.ui(Ui::Overlay(Box::new(menu))),
            None => out.message(Tone::Plain, "config.yaml sets one profile"),
        },
        Cmd::LastProfile => match app.shell.last_profile.clone() {
            Some(profile) => app.pick(Pick::Profile(profile), now, out),
            None => out.message(Tone::Plain, "No profile before this one"),
        },
        _ => return false,
    }
    true
}

fn on_sessions(
    app: &mut App,
    out: &mut Out,
    pick: impl FnOnce(Vec<SessionId>) -> Pick,
    none: &str,
) {
    let ids = app.session_targets();
    if ids.is_empty() {
        return out.message(Tone::Plain, none.to_owned());
    }
    app.pick(pick(ids), Instant::now(), out);
}

fn select_pane(
    app: &mut App,
    worktree: &WorktreeRef,
    window: &rampant_protocol::layout::Window,
    pane: rampant_model::PaneId,
) {
    app.layout(LayoutAction::SelectPane {
        target: workspace::target(worktree),
        window: window.id,
        pane,
    });
}

/// Moves the keyboard `dir`: between the panes of the tab shown, and out
/// of its left edge to the sidebar.
fn focus(app: &mut App, dir: Direction, out: &mut Out) {
    if app.focus == Focus::Sidebar {
        match dir {
            Direction::Right => app.focus = Focus::Main,
            Direction::Up => app.sidebar.step(-1),
            Direction::Down => app.sidebar.step(1),
            Direction::Left => {}
        }
        return;
    }
    let neighbour = app.tab().and_then(|(worktree, window)| {
        let pane = window.root.neighbour(window.selected, dir)?;
        Some((worktree, window, pane))
    });
    match neighbour {
        Some((worktree, window, pane)) => select_pane(app, &worktree, &window, pane),
        None if dir == Direction::Left && app.sidebar_shown => app.focus = Focus::Sidebar,
        None => {}
    }
    let _ = out;
}

fn step_tab(
    app: &mut App,
    out: &mut Out,
    pick: impl FnOnce(
        &rampant_protocol::layout::WorktreeLayout,
        Option<rampant_model::WindowId>,
    ) -> Option<rampant_model::WindowId>,
) {
    let Some(worktree) = app.selected_worktree() else {
        return;
    };
    let window = app.workspace_view().and_then(|view| {
        let layout = view.layouts.get(&worktree)?;
        pick(layout, layout.active)
    });
    if let Some(window) = window {
        app.leave_loose(out);
        app.layout(LayoutAction::SelectTab {
            target: workspace::target(&worktree),
            window,
        });
    }
}

fn edit_tab(
    app: &mut App,
    action: impl FnOnce(
        rampant_protocol::layout::LayoutTarget,
        &rampant_protocol::layout::Window,
    ) -> LayoutAction,
) {
    if let Some((worktree, window)) = app.tab()
        && window.root.leaves().len() > 1
    {
        let action = action(workspace::target(&worktree), &window);
        app.layout(action);
    }
}

/// Moves the divider nearest the selected pane along `dir`'s axis, as
/// rampantd's record was when the user asked.
fn resize(app: &mut App, dir: Direction) {
    let Some((worktree, window)) = app.tab() else {
        return;
    };
    let axis = dir.axis();
    let Some((divider, ratio)) = window.root.resize_target(window.selected, axis) else {
        return;
    };
    let delta = match dir {
        Direction::Right | Direction::Down => RESIZE_STEP,
        Direction::Left | Direction::Up => -RESIZE_STEP,
    };
    let rev = app
        .sync
        .workspace()
        .and_then(|v| v.layouts.get(&worktree))
        .map(|l| l.rev);
    let action = LayoutAction::SetRatio {
        target: workspace::target(&worktree),
        window: window.id,
        divider,
        ratio: ratio.moved(delta),
    };
    match rev {
        Some(rev) => app.shell.ops.push_pinned(action, rev),
        None => app.layout(action),
    }
}

/// The sidebar's own keys, while it has the keyboard. Returns whether it
/// took `pressed`.
pub fn sidebar_key(app: &mut App, pressed: &Pressed, now: Instant, out: &mut Out) -> bool {
    let cursor = app.sidebar.cursor().cloned();
    let ranging = is(pressed, "shift-down")
        || is(pressed, "shift-up")
        || is(pressed, "shift-j")
        || is(pressed, "shift-k");
    if is(pressed, "space") {
        match cursor {
            Some(RowKey::Line(Selection::Agent(id))) => {
                // Choosing a row of one kind lets go of the other.
                app.sidebar.chosen_worktrees.clear();
                let shown = app.shown_selection().and_then(Selection::agent);
                app.sidebar.chosen.toggle(id, shown.filter(|s| *s != id));
            }
            Some(RowKey::Card(worktree)) => {
                app.sidebar.chosen.clear();
                app.sidebar.chosen_worktrees.toggle(worktree, None);
            }
            _ => {}
        }
    } else if ranging && matches!(cursor, Some(RowKey::Card(_))) {
        let down = is(pressed, "shift-down") || is(pressed, "shift-j");
        let Some(RowKey::Card(anchor)) = cursor else {
            unreachable!()
        };
        // Steps to the next worktree's row, choosing the rows passed.
        let order = app.sidebar.worktree_order();
        let at = order.iter().position(|w| *w == anchor);
        let next = match (at, down) {
            (Some(i), true) => order.get(i + 1),
            (Some(i), false) => i.checked_sub(1).and_then(|i| order.get(i)),
            (None, _) => None,
        }
        .cloned();
        if let Some(next) = next {
            app.sidebar.chosen.clear();
            let chosen = &mut app.sidebar.chosen_worktrees;
            if chosen.ids().is_empty() {
                chosen.toggle(anchor.clone(), None);
            }
            chosen.extend(next.clone(), Some(anchor), &order);
            app.sidebar.select(Item::Worktree(next));
        }
    } else if ranging {
        app.sidebar.chosen_worktrees.clear();
        let down = is(pressed, "shift-down") || is(pressed, "shift-j");
        let anchor = match cursor {
            Some(RowKey::Line(Selection::Agent(id))) => Some(id),
            _ => None,
        };
        // Steps to the next agent row, choosing the rows passed.
        let order = app.sidebar.session_order();
        let at = anchor.and_then(|a| order.iter().position(|s| *s == a));
        let next = match (at, down) {
            (Some(i), true) => order.get(i + 1),
            (Some(i), false) => i.checked_sub(1).and_then(|i| order.get(i)),
            (None, _) => order.first(),
        }
        .copied();
        if let Some(next) = next {
            if app.sidebar.chosen.ids().is_empty()
                && let Some(anchor) = anchor
            {
                app.sidebar.chosen.toggle(anchor, None);
            }
            app.sidebar.chosen.extend(next, anchor, &order);
            app.sidebar.select(Item::Session(next));
        }
    } else if is(pressed, "escape") && app.sidebar.unchoose() {
    } else if is(pressed, "m") || is(pressed, "shift-f10") {
        if let Some(menu) = super::menu::for_cursor(app) {
            out.ui(Ui::Overlay(Box::new(menu)));
        }
    } else if is(pressed, "left") || is(pressed, "h") {
        match (cursor, app.sidebar.cursor_project()) {
            (Some(RowKey::Project(id)), _) => {
                app.sidebar.fold(&id, true);
            }
            (_, Some(id)) => {
                app.sidebar.select(Item::Project(id));
            }
            _ => {}
        }
    } else if is(pressed, "right") || is(pressed, "l") {
        match cursor {
            Some(RowKey::Project(id)) if !app.sidebar.fold(&id, false) => {
                app.sidebar.step(1);
            }
            _ => app.focus = Focus::Main,
        }
    } else if is(pressed, "a") {
        on_sessions(app, out, Pick::Archive, "No agent to archive");
    } else if is(pressed, "z") {
        on_sessions(app, out, Pick::SnoozeMenu, "No agent to snooze");
    } else if is(pressed, "r") {
        match cursor {
            Some(RowKey::Project(id)) => {
                app.pick(Pick::RenamePrompt(Rename::Project(id)), now, out)
            }
            Some(RowKey::Line(Selection::Agent(id))) => {
                app.pick(Pick::RenamePrompt(Rename::Session(id)), now, out)
            }
            _ => return false,
        }
    } else if is(pressed, "x") {
        match app.sidebar.cursor_project() {
            Some(id) => app.close_project(id, out),
            None => return false,
        }
    } else if is(pressed, "alt-up") {
        if let Some(RowKey::Project(id)) = cursor {
            app.pick(Pick::MoveProject(id, false), now, out);
        }
    } else if is(pressed, "alt-down") {
        if let Some(RowKey::Project(id)) = cursor {
            app.pick(Pick::MoveProject(id, true), now, out);
        }
    } else if is(pressed, "u") {
        if !super::toast::undo_latest(app, now, out) {
            return false;
        }
    } else if is(pressed, "shift-r") {
        if app.sync.state().connected() {
            return false;
        }
        out.effect(crate::app::Effect::Retry);
    } else if is(pressed, "shift-d") {
        let diagnostics = (app.sync.workspace())
            .and_then(|w| w.config.as_ref())
            .map(|c| c.diagnostics.clone());
        match diagnostics.filter(|d| app.shell.config_banner(d)) {
            Some(d) => app.shell.config_dismissed = Some(d),
            // The instructions' banner's, then the crash banner's, once
            // the config's is gone.
            None if app.shell.instructions.dismiss() => {}
            None => match app.shell.crash.take() {
                Some(notice) => notice.seen(),
                None => return false,
            },
        }
    } else if is(pressed, "shift-c") {
        match app.shell.crash.take() {
            Some(notice) => notice.show(out),
            None => return false,
        }
    } else {
        return false;
    }
    true
}

/// What Enter on the cursor's row does: opens a line or a worktree, folds
/// a project, opens a disclosure or a former checkout's card.
pub fn enter(app: &mut App, out: &mut Out) {
    let Some(key) = app.sidebar.cursor().cloned() else {
        return;
    };
    match key {
        RowKey::Project(id) => app.sidebar.toggle_fold(&id),
        RowKey::Card(worktree) => app.select_worktree(worktree, out),
        RowKey::Line(selection) => {
            app.sidebar.unchoose();
            app.show(selection, out);
        }
        RowKey::Workers(lead) => app.sidebar.toggle_workers(lead),
        RowKey::Quiet(id) => app.sidebar.toggle_quiet(&id),
        RowKey::SnoozedHeading => app.sidebar.toggle_snoozed(),
        // Its card offers the way back.
        RowKey::Former(worktree) => out.ui(crate::views::Ui::Overlay(
            crate::worktree::former::open(worktree),
        )),
        RowKey::Elsewhere(_) | RowKey::OtherHeading | RowKey::Empty | RowKey::Remote(_) => {}
    }
}
