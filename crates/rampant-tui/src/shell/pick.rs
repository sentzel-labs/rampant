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
    /// Worktree work and new agents ([`crate::worktree::run`]).
    Work(Box<crate::worktree::Do>),
    /// Runs the configured popup of this name, with these arguments
    /// ([`crate::terminal::command`]).
    Popup(String, String),
    /// Runs a command of the keymap, on what the sidebar's cursor is on.
    Command(rampant_keymap::Cmd),
    /// Stops the agent's running turn, once its chat says which it is.
    StopTurn(SessionId),
    /// Stops flagging the job as running away until it restarts.
    DismissRunaway {
        pid: i32,
        start_us: u64,
    },
    /// Opens the worktree in the `editor` config's editor.
    Edit(WorktreeRef),
    /// Shows the worktree in the file manager.
    Reveal(WorktreeRef),
    Copy(String),
    /// History of the sessions in the worktree.
    PastSessions(WorktreeRef),
    /// The processes of a worktree, or every one.
    Processes(Option<WorktreeRef>),
    /// Asks which profile to move the project to, of those listed by ID
    /// and label.
    ProfileMenu(ProjectId, Vec<(String, String)>),
    MoveProjectProfile(ProjectId, String),
    /// Asks which of the project's GitHub items count as new.
    GithubLevels(ProjectId),
    GithubLevel(ProjectId, Option<rampant_model::config::GithubLevel>),
    /// Opens the page in the system's browser.
    OpenUrl(String),
    /// Starts an agent on a GitHub item of `project`, filled in as the
    /// action says: in a new worktree for the item, or in the main
    /// checkout; the item seen.
    StartOnGithub {
        project: ProjectId,
        prefill: Box<rampant_view::intent::Prefill>,
        seen: Option<rampant_protocol::SeenItem>,
    },
    /// Makes the profile active, then opens what another profile's
    /// window chooser chose.
    JumpTo(String, Item),
    /// Moves the tab in front of another, or to the end.
    MoveTab(WorktreeRef, WindowId, Option<WindowId>),
    /// The clean-up sheet on the worktrees chosen together.
    RemoveWorktrees(Vec<WorktreeRef>),
    /// Opens a file of the worktree at the path in the `editor` config's
    /// editor, at a line, as the file picker's open-in-editor key does.
    EditFile(String, String, Option<u32>),
    /// A file was opened from the picker: the worktree's path and the
    /// file in it, remembered to list first next time.
    Opened(String, String),
    /// Lists the icons the project can have.
    IconMenu(ProjectId),
    /// Gives the project that icon, or lets it follow its repository's
    /// images.
    SetIcon(ProjectId, Option<rampant_protocol::ProjectIcon>),
    /// Opens the emoji to choose the project's icon from.
    ChooseEmoji(ProjectId),
    /// Asks for an image file's path to be the project's icon.
    ChooseIcon(ProjectId),
    /// Opens a chat asking an agent to give the project an icon.
    AskForIcon(ProjectId),
    /// Gives the place asked about this profile
    /// ([`super::place_profile`]).
    AssignPlace(String),
}

impl Pick {
    /// Whether doing it asks rampantd, so it can't while rampantd isn't
    /// there. Opening another menu or what is shown, and copying, don't.
    pub fn asks_rampantd(&self) -> bool {
        !matches!(
            self,
            Pick::Open(_)
                | Pick::SnoozeMenu(_)
                | Pick::Fold(_)
                | Pick::ToggleFocusMode
                | Pick::Edit(_)
                | Pick::Reveal(_)
                | Pick::Copy(_)
                | Pick::Opened(..)
                | Pick::EditFile(..)
                | Pick::OpenUrl(_)
                | Pick::Processes(_)
                | Pick::PastSessions(_)
                | Pick::ProfileMenu(..)
                | Pick::GithubLevels(_)
                | Pick::IconMenu(_)
                | Pick::ChooseEmoji(_)
                | Pick::ChooseIcon(_)
                | Pick::Command(
                    rampant_keymap::Cmd::CopySessionLink | rampant_keymap::Cmd::CopyBranchName
                )
        )
    }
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
                self.type_ahead();
            }
            Pick::NewAgent(worktree) => crate::worktree::new_agent(self, worktree, false, out),
            Pick::Work(what) => crate::worktree::run(self, *what, out),
            Pick::Popup(name, args) => crate::terminal::command::run_popup(self, &name, &args, out),
            Pick::Command(cmd) => {
                crate::commands::run(self, cmd, out);
            }
            Pick::StopTurn(session) => crate::sidebar::stop::start(self, session, out),
            Pick::DismissRunaway { pid, start_us } => self.act(
                Action::DismissRunaway { pid, start_us },
                "Couldn't stop flagging it",
                out,
            ),
            Pick::Edit(worktree) => crate::external::editor::open_worktree(self, &worktree, out),
            Pick::Reveal(worktree) => {
                let path = std::path::Path::new(&worktree.path);
                let run = crate::diagnostics::support::reveal_command(path, false);
                out.effect(crate::app::Effect::Run(run));
            }
            Pick::Opened(worktree, file) => self.sidebar.note_opened(&worktree, &file),
            Pick::AssignPlace(profile) => self.assign_place(profile, out),
            Pick::IconMenu(project) => {
                if let Some(group) = self.sidebar.model.projects.iter().find(|p| p.id == project) {
                    let menu = crate::sidebar::icon::menu(group);
                    out.ui(Ui::Overlay(Box::new(menu)));
                }
            }
            Pick::SetIcon(project, icon) => self.act(
                Action::SetProjectIcon { project, icon },
                "Couldn't change the project's icon",
                out,
            ),
            Pick::ChooseEmoji(project) => {
                if let Some(group) = self.sidebar.model.projects.iter().find(|p| p.id == project) {
                    let picker = crate::sidebar::icon::Emoji::new(group);
                    out.ui(Ui::Overlay(Box::new(picker)));
                }
            }
            Pick::ChooseIcon(project) => {
                let prompt = super::prompt::Prompt::icon_image(project);
                out.ui(Ui::Overlay(Box::new(prompt)));
            }
            Pick::AskForIcon(project) => crate::sidebar::icon::ask_for_icon(self, project, out),
            Pick::EditFile(root, file, line) => {
                let model = &self.sidebar.model;
                let at = (model.projects.iter())
                    .flat_map(|p| p.worktrees.iter().map(move |w| (p, w)))
                    .find(|(_, w)| w.path == root)
                    .map(|(p, w)| crate::sidebar::worktree_at(p, w));
                match at {
                    Some(at) => {
                        self.sidebar.note_opened(&root, &file);
                        let path = std::path::Path::new(&root).join(&file);
                        crate::external::editor::open_file(self, &at, &path, line, out);
                    }
                    None => out.message(Tone::Plain, "That worktree is gone"),
                }
            }
            Pick::Copy(text) => {
                out.effect(crate::app::Effect::Copy(text));
                out.message(Tone::Good, "Copied");
            }
            Pick::PastSessions(worktree) => {
                let profile = self.sync.workspace().and_then(|w| w.profile.clone());
                let view = crate::history::HistoryView::of_worktree(profile, worktree);
                out.ui(Ui::Open(Box::new(view)));
                out.ui(Ui::FocusMain);
            }
            Pick::Processes(worktree) => {
                let scope = match worktree {
                    Some(w) => crate::attention::processes::Scope::Worktree(w),
                    None => crate::attention::processes::Scope::All,
                };
                out.ui(Ui::Overlay(crate::attention::processes::open(scope)));
            }
            Pick::ProfileMenu(project, to) => {
                let menu = super::menu::move_to_profile(project, to);
                out.ui(Ui::Overlay(Box::new(menu)));
            }
            Pick::MoveProjectProfile(project, profile) => {
                let name = self.project_name(&project);
                let label = (self.sidebar.model.profiles.iter())
                    .find(|p| p.id == profile)
                    .map_or_else(|| profile.clone(), |p| p.label.clone());
                out.message(Tone::Plain, format!("Moving {name} to {label}…"));
                self.act(
                    Action::MoveProjectProfile { project, profile },
                    format!("Couldn't move {name} to {label}"),
                    out,
                );
            }
            Pick::GithubLevels(project) => {
                if let Some(menu) = super::menu::github_levels(self, project) {
                    out.ui(Ui::Overlay(Box::new(menu)));
                }
            }
            Pick::GithubLevel(project, level) => self.act(
                Action::SetGithubLevel { project, level },
                "Couldn't change what counts as new on GitHub",
                out,
            ),
            Pick::JumpTo(profile, item) => {
                self.sidebar.jump = Some((profile.clone(), item));
                self.act(
                    Action::SetActiveProfile { profile },
                    "Couldn't switch profile",
                    out,
                );
            }
            Pick::OpenUrl(url) => out.effect(crate::app::Effect::OpenUrl(url)),
            Pick::StartOnGithub {
                project,
                prefill,
                seen,
            } => {
                let worktree = (self.sidebar.model.projects.iter())
                    .find(|p| p.id == project)
                    .and_then(|p| p.worktrees.iter().find(|w| w.main))
                    .map(|w| WorktreeRef {
                        project: project.clone(),
                        path: w.path.clone(),
                    });
                let Some(worktree) = worktree else {
                    return out.message(
                        Tone::Plain,
                        "The project has no main checkout to start an agent in.",
                    );
                };
                if let Some(item) = seen {
                    out.act(Action::MarkGithubSeen {
                        project,
                        items: vec![item],
                    });
                }
                crate::worktree::new_agent_prefilled(self, worktree, *prefill, out);
            }
            Pick::MoveTab(worktree, window, before) => self.layout(LayoutAction::MoveTab {
                target: workspace::target(&worktree),
                window,
                before,
            }),
            Pick::RemoveWorktrees(worktrees) => {
                self.sidebar.unchoose();
                let scope = crate::worktree::cleanup::Scope::Picked(worktrees);
                let sheet = crate::worktree::cleanup::Cleanup::new(scope, out);
                out.ui(Ui::Overlay(Box::new(sheet)));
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
