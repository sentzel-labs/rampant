//! The window's shell: what the main area
//! shows of the `Workspace` topic (the selected worktree's tabs and their
//! split panes), the layout actions on their way to rampantd
//! ([`LayoutOps`]), opening what the sidebar lists, the snoozes and archives
//! with their undo ([`FocusActions`]), the other undos' toasts
//! ([`toast`]), banners, and what the TUI tells
//! rampantd it shows (`Showing`), where the user is (`StatusFocus`) and
//! that the terminal gained focus (`Focused`).
//!
//! rampantd owns the selection: the main area follows the topic, so a
//! change from `rampant ctl layout` shows here too. A
//! session asked for but not yet in a tab shows by itself meanwhile
//! ([`Shell::loose`]) and moves into its pane once rampantd places it.

pub mod banner;
pub mod commands;
pub mod confirm;
pub mod crash;
pub mod instructions;
pub mod last_place;
pub mod layout;
pub mod menu;
pub mod navigation;
pub mod panes;
pub mod pick;
pub mod place_profile;
pub mod prompt;
pub mod recent;
#[cfg(test)]
mod tests;
pub mod toast;
pub mod type_ahead;
pub mod worktree_log;

use std::borrow::Cow;
use std::collections::HashMap;

use rampant_client::{Showing, WorkspaceView};
use rampant_model::ActionId;
use rampant_model::config::Diagnostic;
use rampant_model::status_bar::Focus as StatusFocus;
use rampant_protocol::layout::{LayoutAction, PlaceResource, Placement, Window};
use rampant_protocol::{ActResult, Action, WorktreeRef};
use rampant_view::actions::draft::{Readiness, describe};
use rampant_view::actions::focus::FocusActions;
use rampant_view::workspace::{self, LayoutOps, Outcome, Selection};

use crate::app::{App, Effect};
use crate::sidebar::{Item, Shown};
use crate::status::Tone;
use crate::views::{self, Home, Out};

pub use panes::Panes;
pub use pick::Pick;

/// The `display` blob's key for a hidden sidebar.
pub const SIDEBAR_HIDDEN: &str = "sidebar_hidden";

#[derive(Default)]
pub struct Shell {
    pub ops: LayoutOps,
    pub focus_actions: FocusActions,
    /// The main area shows the app's main view by itself, in place of the
    /// selected worktree's tab.
    pub loose: bool,
    /// What the loose view shows until rampantd places it in a tab, where
    /// it then moves.
    pub awaiting: Option<Selection>,
    told_showing: Option<Showing>,
    told_focus: Option<StatusFocus>,
    /// The crash reports unseen at startup, until shown or dismissed.
    pub crash: Option<crash::Notice>,
    /// The config problems whose banner was dismissed.
    pub config_dismissed: Option<Vec<Diagnostic>>,
    /// The warning about long agent instruction files.
    pub instructions: instructions::Instructions,
    /// The profile active before this one, for `last-profile`.
    pub last_profile: Option<String>,
    profile_seen: Option<Option<String>>,
    display_seen: Option<Option<String>>,
    display_dirty: bool,
    display_sent: Option<ActionId>,
    /// The projects with live work last asked to be kept in the sidebar.
    keeping: Vec<rampant_protocol::ProjectId>,
    /// What an action on its way does, for its failure's message.
    pub acting: HashMap<ActionId, String>,
    /// The worktree operations and new agents on their way.
    pub work: crate::worktree::Work,
    /// The places shown, for back and forward.
    pub visits: navigation::Visits,
    /// The toast offering to undo what was just done.
    pub toasts: toast::Toasts,
    /// The past sessions the worktree shown without tabs lists.
    pub recent: recent::Recent,
    /// The branch's log the worktree shown without tabs lists.
    pub log: worktree_log::Log,
    /// Which profile a place without one is for, as asked.
    pub place_profile: place_profile::Asking,
    /// What is typed for a chat or terminal on its way.
    pub type_ahead: Option<type_ahead::TypeAhead>,
    /// What the main area showed outside the tabs, kept for the next TUI.
    pub place: last_place::Keeper,
    /// Where the tab strip drew each tab and button, for the mouse.
    pub strip: std::cell::RefCell<Vec<(ratatui::layout::Rect, layout::StripHit)>>,
}

/// Whether a `display` blob keeps the sidebar hidden; it shows when the
/// blob says nothing or can't be read.
pub fn sidebar_hidden_in(blob: Option<&str>) -> bool {
    blob.and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok())
        .and_then(|v| v.get(SIDEBAR_HIDDEN)?.as_bool())
        .unwrap_or(false)
}

impl Shell {
    /// Notes the config's problems as rampantd read them: other problems,
    /// or none, end the dismissal.
    fn read_config(&mut self, diagnostics: &[Diagnostic]) {
        if self.config_dismissed.as_deref() != Some(diagnostics) {
            self.config_dismissed = None;
        }
    }

    /// Whether the config's banner shows for `diagnostics`.
    pub fn config_banner(&self, diagnostics: &[Diagnostic]) -> bool {
        !diagnostics.is_empty() && self.config_dismissed.as_deref() != Some(diagnostics)
    }
}

impl App {
    /// The workspace as the TUI shows it: rampantd's, with the tab and
    /// pane picks still on their way.
    pub fn workspace_view(&self) -> Option<Cow<'_, WorkspaceView>> {
        let view = self.sync.workspace()?;
        Some(self.shell.ops.picked_view(view))
    }

    /// The worktree the main area is of: the one picked, else rampantd's.
    pub fn selected_worktree(&self) -> Option<WorktreeRef> {
        if let Some(picked) = self.shell.ops.picked_worktree() {
            return Some(picked.clone());
        }
        let view = self.sync.workspace()?;
        workspace::selected_worktree(view).cloned()
    }

    /// The selected worktree's active tab, while the main area shows it.
    pub fn shown_window(&self) -> Option<(WorktreeRef, Window)> {
        if self.shell.loose {
            return None;
        }
        self.active_window()
    }

    /// The selected worktree's active tab, shown or not.
    pub fn active_window(&self) -> Option<(WorktreeRef, Window)> {
        let worktree = self.selected_worktree()?;
        let view = self.workspace_view()?;
        let layout = view.layouts.get(&worktree)?;
        let window = layout.window(layout.active?)?.clone();
        Some((worktree, window))
    }

    /// What the main area shows with the keyboard on it: the loose view's
    /// agent or shell, else the shown tab's selected pane's.
    /// What the main area shows, else the sidebar's selection: where a
    /// command about "here" acts.
    pub fn here(&self) -> Option<Item> {
        (self.shown_selection().map(Item::from))
            .or_else(|| self.opened.clone())
            .or_else(|| self.sidebar.selected())
    }

    pub fn shown_selection(&self) -> Option<Selection> {
        if self.shell.loose {
            return self.opened.as_ref().and_then(Item::selection);
        }
        let (_, window) = self.active_window()?;
        window.root.binding(window.selected).map(Selection::from)
    }

    /// What the sidebar is laid out with.
    fn relayout_sidebar(&mut self) {
        let view = self.sync.workspace().map(|v| self.shell.ops.picked_view(v));
        let worktree = self.selected_worktree().filter(|_| !self.shell.loose);
        let selection = self.shown_selection();
        let shown = Shown {
            view: view.as_deref(),
            worktree: worktree.as_ref(),
            selection,
        };
        self.sidebar.relayout(&shown);
    }

    /// Asks for a layout edit, sent once its record is free.
    pub(crate) fn layout(&mut self, action: LayoutAction) {
        self.shell
            .ops
            .push_with_intent(action, workspace::AgentIntent::Chat);
    }

    /// Selects `worktree`: the main area shows its active tab, or what it
    /// has without one.
    pub(crate) fn select_worktree(&mut self, worktree: WorktreeRef, out: &mut Out) {
        self.leave_loose(out);
        self.sidebar.unfold(&worktree.project);
        self.layout(LayoutAction::SelectWorktree {
            worktree,
            base_rev: None,
        });
    }

    /// Shows an agent or shell: the pane that
    /// shows it, else a new tab of its worktree. One outside every
    /// worktree, or whose worktree is gone, shows by itself; one on its way
    /// to a tab shows by itself until it is there.
    pub(crate) fn show(&mut self, selection: Selection, out: &mut Out) {
        let shown = self.shown_selection();
        self.shell.visits.visit(shown, selection);
        let found = self
            .sync
            .workspace()
            .and_then(|v| workspace::find(v, selection));
        if let Some(project) = (selection.agent())
            .and_then(|id| self.sidebar.model.agent(id))
            .and_then(|a| a.project.clone())
        {
            self.sidebar.unfold(&project);
        }
        if let Some(place) = found {
            if workspace::gone(&self.sidebar.model, &place.worktree) {
                return self.show_loose(selection, out);
            }
            self.leave_loose(out);
            // The keyboard goes to it, as to one shown by itself.
            self.focus = crate::app::Focus::Main;
            self.layout(LayoutAction::SelectPane {
                target: workspace::target(&place.worktree),
                window: place.window,
                pane: place.pane,
            });
            self.sidebar.unfold(&place.worktree.project);
            self.shell.ops.push_showing(
                LayoutAction::SelectWorktree {
                    worktree: place.worktree,
                    base_rev: None,
                },
                selection,
                None,
            );
            return;
        }
        let Some(worktree) = self.sidebar.model.selected_worktree(Some(selection)) else {
            return self.show_loose(selection, out);
        };
        if !self.sync.state().can_act() {
            return self.show_loose(selection, out);
        }
        let target = workspace::target(&worktree);
        let action = match selection {
            Selection::Agent(session) => LayoutAction::OpenAgent { target, session },
            Selection::Terminal(_) => LayoutAction::Place {
                target,
                resource: PlaceResource::Existing {
                    binding: selection.binding(),
                },
                at: Placement::NewTab {
                    name: None,
                    activate: true,
                },
            },
        };
        self.sidebar.unfold(&worktree.project);
        self.shell.ops.push_showing(action, selection, None);
        self.shell.ops.push_showing(
            LayoutAction::SelectWorktree {
                worktree,
                base_rev: None,
            },
            selection,
            None,
        );
        // It shows by itself until its tab comes.
        self.show_loose(selection, out);
        self.shell.awaiting = Some(selection);
    }

    /// Shows an agent or shell by itself, outside any tab.
    pub(crate) fn show_loose(&mut self, selection: Selection, out: &mut Out) {
        let item = Item::from(selection);
        if self.shell.loose && self.opened.as_ref() == Some(&item) {
            return;
        }
        self.shell.awaiting = None;
        self.open_loose(item, out);
    }

    /// Shows `item`'s view by itself in the main area.
    pub(crate) fn open_loose(&mut self, item: Item, out: &mut Out) {
        let view = views::open(&item);
        self.opened = Some(item);
        self.set_main(view, out);
        self.shell.loose = true;
    }

    /// Goes back to showing the selected worktree's tab.
    pub(crate) fn leave_loose(&mut self, out: &mut Out) {
        if !self.shell.loose {
            return;
        }
        self.shell.loose = false;
        self.shell.awaiting = None;
        self.opened = None;
        self.set_main(Box::new(Home), out);
    }

    /// What follows anything that changed: the layout edits that can go,
    /// the panes for the tab shown, the sidebar's rows, and what rampantd
    /// is told.
    pub(crate) fn settle(&mut self, out: &mut Out) {
        self.read_workspace();
        self.check_instructions();
        self.send_layout(out);
        self.land_awaited(out);
        self.sync_panes(out);
        self.relayout_sidebar();
        recent::want(self, out);
        worktree_log::want(self, out);
        self.advance_focus_actions(out);
        if let Some(action) =
            (self.sidebar).save(self.sync.workspace(), self.sync.state().can_act())
        {
            let id = out.act(action);
            self.sidebar.saving(id);
        }
        self.save_display(out);
        self.keep_live_projects(out);
        self.tell(out);
    }

    /// Asks rampantd to keep every project with live work in the sidebar
    /// from now on: rampantd lists a new one last,
    /// so what two windows ask for doesn't undo each other's order.
    fn keep_live_projects(&mut self, out: &mut Out) {
        let state = self.sync.state();
        if !state.settled() || !self.sidebar.built() {
            return;
        }
        if !state.can_act() {
            self.shell.keeping.clear();
            return;
        }
        let Some(view) = self.sync.workspace() else {
            return;
        };
        let missing: Vec<rampant_protocol::ProjectId> = {
            let focus = self.sidebar.all_projects(Some(view));
            (focus.projects.iter())
                .filter(|p| !p.empty)
                .map(|p| p.group.id.clone())
                .filter(|id| !view.sidebar_projects.contains(id))
                .collect()
        };
        if missing.is_empty() {
            self.shell.keeping.clear();
            return;
        }
        // Asked once for the current view of the projects' work.
        if self.shell.keeping == missing {
            return;
        }
        self.shell.keeping = missing.clone();
        out.act(Action::KeepSidebarProjects { projects: missing });
    }

    /// Measures the shown worktree's agent instruction files, once each.
    fn check_instructions(&mut self) {
        let Some(worktree) = self.selected_worktree() else {
            return;
        };
        let limit = (self.sync.workspace())
            .and_then(|w| w.config.as_ref())
            .and_then(|c| c.instruction_lines);
        (self.shell.instructions).check(&worktree.project.0, &worktree.path, limit);
    }

    /// Reads what of the workspace the shell keeps: the sidebar hidden,
    /// the profile, the config's problems.
    fn read_workspace(&mut self) {
        let Some(view) = self.sync.workspace() else {
            return;
        };
        let (display, profile) = (view.display.clone(), view.profile.clone());
        let diagnostics = (view.config.as_ref()).map(|c| c.diagnostics.clone());
        self.shell
            .read_config(diagnostics.as_deref().unwrap_or_default());
        if self.shell.display_seen.as_ref() != Some(&display) {
            let first = self.shell.display_seen.is_none();
            self.shell.display_seen = Some(display.clone());
            if first || (self.shell.display_sent.is_none() && !self.shell.display_dirty) {
                self.sidebar_shown = !sidebar_hidden_in(display.as_deref());
                if !self.sidebar_shown && self.focus == crate::app::Focus::Sidebar {
                    self.focus = crate::app::Focus::Main;
                }
            }
        }
        match &self.shell.profile_seen {
            Some(seen) if *seen != profile => {
                self.shell.last_profile = seen.clone();
                self.shell.profile_seen = Some(profile);
            }
            None => self.shell.profile_seen = Some(profile),
            _ => {}
        }
    }

    /// Hides or shows the sidebar, as the `display` blob keeps it.
    pub(crate) fn set_sidebar_shown(&mut self, shown: bool) {
        if shown == self.sidebar_shown {
            return;
        }
        self.sidebar_shown = shown;
        self.focus = match shown {
            true => crate::app::Focus::Sidebar,
            false => crate::app::Focus::Main,
        };
        if !shown {
            // No command acts on rows chosen out of sight.
            self.sidebar.unchoose();
        }
        self.shell.display_dirty = true;
    }

    fn save_display(&mut self, out: &mut Out) {
        if !self.shell.display_dirty
            || self.shell.display_sent.is_some()
            || !self.sync.state().can_act()
        {
            return;
        }
        let Some(view) = self.sync.workspace() else {
            return;
        };
        let current = view.display.as_deref();
        let hidden = (!self.sidebar_shown).then_some(serde_json::Value::Bool(true));
        self.shell.display_dirty = false;
        let Some(blob) = rampant_view::display_blob::with(current, SIDEBAR_HIDDEN, hidden) else {
            return;
        };
        if Some(blob.as_str()) != current {
            let id = out.act(Action::SetDisplayState { display: blob });
            self.shell.display_sent = Some(id);
        }
    }

    /// Sends the layout edits that can go now, against the workspace as
    /// rampantd last published it.
    fn send_layout(&mut self, out: &mut Out) {
        let Some((rampant_client::View::Workspace(view), true)) = self
            .sync
            .handle(&rampant_protocol::Topic::Workspace {})
            .and_then(|h| self.sync.state().view(h))
        else {
            return;
        };
        if !self.sync.state().can_act() {
            return;
        }
        let ready = self.shell.ops.ready(view, |_| Readiness::Ready);
        if let Some(why) = self.shell.ops.take_blocked() {
            out.message(Tone::Bad, format!("It stays open: {why}."));
        }
        if self.shell.ops.take_outdated() > 0 {
            out.message(
                Tone::Bad,
                "The tab changed before it closed, so it stays open.",
            );
        }
        for (id, action) in ready {
            out.effect(Effect::Act { id, action });
        }
    }

    /// The loose view's agent or shell, once rampantd shows it in the
    /// selected tab, moves into its pane there.
    fn land_awaited(&mut self, out: &mut Out) {
        let Some(awaited) = self.shell.awaiting else {
            return;
        };
        if self.shell.ops.showing(awaited) {
            return;
        }
        let Some((_, window)) = self.active_window() else {
            return;
        };
        let landed = workspace::shown_leaves(&window)
            .into_iter()
            .any(|(_, b)| Selection::from(b) == awaited);
        if !landed {
            return;
        }
        let view = std::mem::replace(&mut self.main, Box::new(Home));
        let topics = std::mem::take(&mut self.main_topics);
        self.panes.adopt(awaited, view, topics);
        self.shell.awaiting = None;
        self.shell.loose = false;
        self.opened = None;
        let _ = out;
    }

    /// Opens a view for each pane of the tab shown, and lets go of those
    /// no longer shown.
    fn sync_panes(&mut self, out: &mut Out) {
        let wanted: Vec<Selection> = match self.shown_window() {
            Some((_, window)) => workspace::shown_leaves(&window)
                .into_iter()
                .map(|(_, b)| Selection::from(b))
                .collect(),
            None => Vec::new(),
        };
        let (opened, closed) = self.panes.sync(&wanted, &mut self.sync, out);
        let now = std::time::Instant::now();
        for mut view in closed {
            view.closed(&self.ctx(false, now), out);
        }
        if opened.is_empty() {
            return;
        }
        let shown = self.focused_pane();
        let main = self.overlay.is_none() && self.focus == crate::app::Focus::Main;
        let mut panes = std::mem::take(&mut self.panes);
        for selection in opened {
            if let Some(view) = panes.get_mut(selection) {
                let focused = main && shown == Some(selection);
                view.opened(&self.ctx(focused, now), out);
            }
        }
        self.panes = panes;
    }

    fn advance_focus_actions(&mut self, out: &mut Out) {
        let connected = self.sync.state().connected();
        let can_act = self.sync.state().can_act();
        let mut sent = Vec::new();
        self.shell
            .focus_actions
            .advance(connected, can_act, |_| Readiness::Ready, &mut |action| {
                let id = rampant_client::new_action_id();
                sent.push((id, action));
                id
            });
        for (id, action) in sent {
            out.effect(Effect::Act { id, action });
        }
        if let Some(notice) = self.shell.focus_actions.notice() {
            out.message(Tone::Bad, notice.to_owned());
            self.shell.focus_actions.dismiss_notice();
        }
    }

    /// Tells rampantd what the TUI shows, which it doesn't remove on merge,
    /// and where the user is, for the status items that ask.
    fn tell(&mut self, out: &mut Out) {
        let mut showing = Showing::default();
        if let Some((worktree, window)) = self.shown_window() {
            showing.worktrees.push(worktree);
            for (_, binding) in workspace::shown_leaves(&window) {
                match Selection::from(binding) {
                    Selection::Agent(id) => showing.sessions.push(id),
                    Selection::Terminal(id) => showing.terminals.push(id),
                }
            }
        }
        if self.shell.told_showing.as_ref() != Some(&showing) {
            self.shell.told_showing = Some(showing.clone());
            out.effect(Effect::Showing(showing));
        }
        if !self.sync.state().settled() || !self.sidebar.built() {
            return;
        }
        let focus = match self.selected_worktree() {
            None => StatusFocus::default(),
            Some(at) => match self.sidebar.model.worktree(&at) {
                Some((project, worktree)) => StatusFocus {
                    project: Some(project.name.clone()),
                    path: Some(project.root.clone()),
                    worktree: (!worktree.folder).then(|| worktree.path.clone()),
                    branch: (!worktree.detached).then(|| worktree.label.clone()),
                },
                // Not listed yet.
                None => return,
            },
        };
        if self.shell.told_focus.as_ref() != Some(&focus) {
            self.shell.told_focus = Some(focus.clone());
            out.effect(Effect::StatusFocus(focus));
        }
    }

    /// Takes an action's result, if it is one the shell sent. Returns
    /// whether it was.
    pub(crate) fn shell_acked(
        &mut self,
        id: ActionId,
        result: &ActResult,
        now: std::time::Instant,
        out: &mut Out,
    ) -> bool {
        if crate::worktree::acked(self, id, result, now, out) {
            return true;
        }
        if self.place_assigned(id, result, out) {
            return true;
        }
        if toast::acked(self, id, result, out) {
            return true;
        }
        if let Some(why) = self.sidebar.acked(id, result) {
            if let Some(why) = why {
                out.message(Tone::Bad, why);
            }
            return true;
        }
        if self.shell.display_sent == Some(id) {
            self.shell.display_sent = None;
            return true;
        }
        if let Some(what) = self.shell.acting.remove(&id) {
            if let ActResult::Rejected { reason } = result {
                out.message(Tone::Bad, format!("{what}: {}", describe(reason)));
            }
            return true;
        }
        if self.shell.focus_actions.acked(id, result, now) {
            return true;
        }
        match self.shell.ops.acked(id, result) {
            None => false,
            Some(Outcome::Rejected {
                reason: rampant_protocol::Rejection::ProfileRequired { path },
                unplaced: Some((action, intent)),
                opens,
                ..
            }) => {
                self.drop_typed(out);
                self.ask_place_profile(path, *action, intent, opens, out);
                true
            }
            Some(Outcome::Rejected {
                reason,
                quiet,
                shows,
                ..
            }) => {
                if let Some(selection) = shows {
                    self.show_loose(selection, out);
                } else if !quiet {
                    out.message(
                        Tone::Bad,
                        format!("Couldn't change the layout: {}", describe(&reason)),
                    );
                }
                // What was typed for what didn't open is said last.
                if !quiet {
                    self.drop_typed(out);
                }
                true
            }
            Some(_) => true,
        }
    }

    /// Sends `action`, saying `what` failed if rampantd rejects it.
    pub(crate) fn act(&mut self, action: Action, what: impl Into<String>, out: &mut Out) {
        let id = out.act(action);
        self.shell.acting.insert(id, what.into());
    }
}
