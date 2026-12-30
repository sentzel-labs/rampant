//! What a menu entry, a prompt or a confirmation asks the shell to do,
//! and doing it: the sidebar's menus' commands, as the desktop app's
//! sidebar menus have them.

use std::time::Instant;

use rampant_model::{SessionId, WindowId};
use rampant_protocol::layout::{LayoutAction, PlaceResource, Placement};
use rampant_protocol::{Action, ProjectClosePlan, ProjectId, SnoozeUntil, WorktreeRef};
use rampant_view::actions::focus::FocusOp;
use rampant_view::sidebar::close::Closing;
use rampant_view::sidebar::folds::step_place;
use rampant_view::workspace;

use crate::app::App;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// What can be renamed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rename {
    Tab(WorktreeRef, WindowId),
    Session(SessionId),
    Project(ProjectId),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// Opens it as the sidebar's Enter does.
    Open(Item),
    /// Opens the agent in a split right of the selected pane.
    OpenInSplit(SessionId),
    /// Asks how long to snooze for.
    SnoozeMenu(Vec<SessionId>),
    /// Asks for a time typed, as `30m` or `thu 14`.
    SnoozePrompt(Vec<SessionId>),
    Snooze(Vec<SessionId>, SnoozeUntil),
    Wake(Vec<SessionId>),
    Archive(Vec<SessionId>),
    MarkRead(Vec<SessionId>),
    MarkUnread(Vec<SessionId>),
    StopAgent(SessionId),
    RenamePrompt(Rename),
    Rename(Rename, String),
    Mute(ProjectId, bool),
    /// Moves the project a place down, or up, in the sidebar.
    MoveProject(ProjectId, bool),
    Fold(ProjectId),
    ToggleFocusMode,
    /// Closes the project, asking first if that ends work.
    CloseProject(ProjectId),
    /// Closes it as the plan the user confirmed says.
    CloseProjectPlan(ProjectId, Box<ProjectClosePlan>),
    /// Takes an empty project out of the sidebar.
    RemoveProject(ProjectId),
    Profile(String),
    NewShell(WorktreeRef),
    NewAgent(WorktreeRef),
    CloseTab(WorktreeRef, WindowId),
}

impl App {
    /// Does what `pick` asks.
    pub(crate) fn pick(&mut self, pick: Pick, now: Instant, out: &mut Out) {
        match pick {
            Pick::Open(item) => self.open_item(item, out),
            Pick::OpenInSplit(session) => self.open_in_split(session, out),
            Pick::SnoozeMenu(ids) => out.ui(Ui::Overlay(Box::new(super::menu::snooze(ids)))),
            Pick::SnoozePrompt(ids) => {
                out.ui(Ui::Overlay(Box::new(super::prompt::Prompt::snooze(ids))))
            }
            Pick::Snooze(ids, until) => self.focus_op(ids, FocusOp::Snooze(until)),
            Pick::Wake(ids) => self.focus_op(ids, FocusOp::Wake),
            Pick::Archive(ids) => {
                self.focus_op(ids, FocusOp::Archive);
                self.sidebar.chosen.clear();
            }
            Pick::MarkRead(ids) => self.focus_op(ids, FocusOp::MarkRead),
            Pick::MarkUnread(ids) => self.focus_op(ids, FocusOp::MarkUnread),
            Pick::StopAgent(id) => self.focus_op(vec![id], FocusOp::StopAgent(None)),
            Pick::RenamePrompt(target) => {
                let current = self.rename_current(&target);
                out.ui(Ui::Overlay(Box::new(super::prompt::Prompt::rename(
                    target, current,
                ))));
            }
            Pick::Rename(target, name) => self.rename(target, name, out),
            Pick::Mute(project, muted) => {
                let what = if muted { "mute" } else { "unmute" };
                self.act(
                    Action::MuteProject { project, muted },
                    format!("Couldn't {what} the project"),
                    out,
                );
            }
            Pick::MoveProject(project, down) => {
                let listed = self.sync.workspace().map(|v| v.sidebar_projects.clone());
                match listed.and_then(|l| step_place(&l, &project, down)) {
                    Some(to) => self.act(
                        Action::MoveSidebarProject { project, to },
                        "Couldn't move the project",
                        out,
                    ),
                    None => out.message(Tone::Plain, "It can't move further"),
                }
            }
            Pick::Fold(project) => self.sidebar.toggle_fold(&project),
            Pick::ToggleFocusMode => self.sidebar.toggle_focused(),
            Pick::CloseProject(project) => self.close_project(project, out),
            Pick::CloseProjectPlan(project, plan) => {
                let name = self.project_name(&project);
                self.act(
                    Action::CloseProject {
                        project,
                        plan: *plan,
                    },
                    format!("Couldn't close {name}"),
                    out,
                );
            }
            Pick::RemoveProject(project) => {
                let name = self.project_name(&project);
                out.message(Tone::Plain, format!("Removed {name} from the sidebar."));
                self.act(
                    Action::RemoveSidebarProject { project },
                    format!("Couldn't remove {name}"),
                    out,
                );
            }
            Pick::Profile(profile) => self.act(
                Action::SetActiveProfile { profile },
                "Couldn't switch profile",
                out,
            ),
            Pick::NewShell(worktree) => {
                self.layout(LayoutAction::Place {
                    target: workspace::target(&worktree),
                    resource: PlaceResource::Shell { cwd: None },
                    at: Placement::NewTab {
                        name: None,
                        activate: true,
                    },
                });
                self.select_worktree(worktree, out);
                // The new tab takes the keyboard, as the desktop app's does.
                self.focus = crate::app::Focus::Main;
            }
            Pick::NewAgent(worktree) => {
                self.layout(LayoutAction::Place {
                    target: workspace::target(&worktree),
                    resource: new_agent(),
                    at: Placement::NewTab {
                        name: None,
                        activate: true,
                    },
                });
                self.select_worktree(worktree, out);
                // The new tab takes the keyboard, as the desktop app's does.
                self.focus = crate::app::Focus::Main;
            }
            Pick::CloseTab(worktree, window) => {
                let panes = (self.sync.workspace())
                    .and_then(|v| v.layouts.get(&worktree)?.window(window).cloned())
                    .map(|w| w.root.leaves().into_iter().map(|(p, _)| p).collect());
                if let Some(panes) = panes {
                    self.shell
                        .ops
                        .push_close(workspace::target(&worktree), window, panes);
                }
            }
        }
        let _ = now;
    }

    /// Asks for `op` on each of `ids`, as one group when several.
    fn focus_op(&mut self, ids: Vec<SessionId>, op: FocusOp) {
        let titled: Vec<(SessionId, String)> = (ids.into_iter())
            .map(|id| {
                let title = rampant_view::sidebar::model::agent_name(self.sidebar.model.agent(id));
                (id, title)
            })
            .collect();
        match titled.as_slice() {
            [] => {}
            [(id, title)] => {
                self.shell.focus_actions.start(*id, title.clone(), op);
            }
            _ => self.shell.focus_actions.group(titled, op),
        }
    }

    pub(crate) fn project_name(&self, project: &ProjectId) -> String {
        (self.sidebar.model.projects.iter())
            .find(|p| p.id == *project)
            .map_or_else(|| "the project".to_owned(), |p| p.name.clone())
    }

    /// The name `target` has now, which its prompt starts with.
    fn rename_current(&self, target: &Rename) -> String {
        match target {
            Rename::Tab(worktree, window) => (self.sync.workspace())
                .and_then(|v| v.layouts.get(worktree)?.window(*window).cloned())
                .map(|w| workspace::tab_name(&w, &self.sidebar.model))
                .unwrap_or_default(),
            Rename::Session(id) => {
                rampant_view::sidebar::model::agent_name(self.sidebar.model.agent(*id))
            }
            Rename::Project(id) => self.project_name(id),
        }
    }

    fn rename(&mut self, target: Rename, name: String, out: &mut Out) {
        let name = name.trim().to_owned();
        match target {
            Rename::Tab(worktree, window) => self.layout(LayoutAction::RenameTab {
                target: workspace::target(&worktree),
                window,
                name: (!name.is_empty()).then_some(name),
            }),
            Rename::Session(session) => self.act(
                Action::RenameSession {
                    session,
                    title: name,
                },
                "Couldn't rename the agent",
                out,
            ),
            Rename::Project(project) => self.act(
                Action::RenameProject { project, name },
                "Couldn't rename the project",
                out,
            ),
        }
    }

    /// Closes `project`, asking first when it ends an agent at work or
    /// waiting on the user, or a shell running a command.
    pub(crate) fn close_project(&mut self, project: ProjectId, out: &mut Out) {
        if !self.sync.state().can_act() {
            return out.message(
                Tone::Bad,
                "rampantd isn't connected; the project can't be closed now.",
            );
        }
        let closing = {
            let view = self.sync.workspace();
            let focus = self.sidebar.all_projects(view);
            let agents = (focus.projects.iter())
                .find(|p| p.group.id == project)
                .map_or_else(Vec::new, |p| p.agents());
            Closing::plan(&self.sidebar.model, view, &project, &agents)
        };
        if closing.summary().is_none() {
            return out.message(Tone::Plain, "The project has nothing to close.");
        }
        let ends = closing.ends();
        let plan = Box::new(closing.plan);
        if ends.is_empty() {
            return self.pick(Pick::CloseProjectPlan(project, plan), Instant::now(), out);
        }
        let name = self.project_name(&project);
        out.ui(Ui::Overlay(Box::new(
            super::confirm::Confirm::close_project(name, ends, project, plan),
        )));
    }

    /// Opens `session` right of the selected pane of its worktree's tab.
    fn open_in_split(&mut self, session: SessionId, out: &mut Out) {
        use rampant_view::shell::menu_commands::SplitAt;
        let Some(worktree) = (self.sidebar.model.agent(session)).and_then(|a| a.worktree.clone())
        else {
            return out.message(Tone::Plain, "It isn't in a worktree");
        };
        let layout = self
            .sync
            .workspace()
            .and_then(|v| v.layouts.get(&worktree).cloned());
        let Some(layout) = layout else {
            return self.show(rampant_view::workspace::Selection::Agent(session), out);
        };
        let target = workspace::target(&worktree);
        let side = rampant_protocol::layout::Side::After;
        let axis = rampant_protocol::layout::Axis::LeftRight;
        match SplitAt::of(&layout, session) {
            Ok(SplitAt::Place { window, anchor }) => self.layout(LayoutAction::Place {
                target,
                resource: PlaceResource::Existing {
                    binding: rampant_protocol::layout::Binding::Agent { session },
                },
                at: Placement::Split {
                    window,
                    pane: anchor,
                    axis,
                    side,
                },
            }),
            Ok(SplitAt::Move { anchor, pane, .. }) => self.layout(LayoutAction::Pane {
                target,
                pane,
                edit: rampant_protocol::layout::PaneEdit::Move {
                    beside: Some(rampant_protocol::layout::Beside {
                        anchor,
                        axis,
                        side,
                        share: rampant_protocol::layout::Ratio::HALF,
                    }),
                    focus: None,
                },
            }),
            Err(why) => return out.message(Tone::Plain, format!("It can't split: {why}")),
        }
        self.select_worktree(worktree, out);
    }
}

/// A blank agent tab's resource, as the desktop app's new agent tab.
pub fn new_agent() -> PlaceResource {
    PlaceResource::Agent {
        cwd: None,
        harness: rampant_model::Harness::Claude,
        ask_approvals: false,
        last_picked: true,
    }
}
