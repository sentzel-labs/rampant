//! Worktree operations:
//! rebase onto the base, merge into it (asking before it rebases under an
//! agent at work), update the main checkout, remove a worktree (straight
//! away when nothing would be lost, else after its sheet), clean up many,
//! restore one recently removed, change a worktree's base, copy its
//! branch's name, set git or worktrees up, and the progress of a
//! worktree's setup with its retry, continue, skip, stop and dismiss.
//!
//! What outlives a sheet is the app's: the actions on their way and what
//! their results bring ([`Work`], kept in the shell), asked for by views
//! through [`Do`] (as [`Pick::Work`](crate::shell::Pick)). The app hands
//! [`acked`], [`fetched`] and the keymap's commands ([`command`]) here.

pub mod base;
pub mod cleanup;
pub mod former;
pub mod rebase;
pub mod remove;
pub mod removed;
pub mod setup;
pub mod sheet;

#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::time::Instant;

use rampant_keymap::Cmd;
use rampant_model::{ActionId, Harness, SessionId};
use rampant_protocol::layout::{LayoutAction, PlaceResource, Placed, Placement};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, MoveTarget, ProjectId,
    Rejection, WorktreeRef,
};
use rampant_view::actions::draft::describe;
use rampant_view::sidebar::model::SidebarModel;
use rampant_view::workspace::{OpensId, Selection};

use crate::app::App;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// What a view asks the app to do about worktrees and new agents, which
/// outlives the view.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Rebase(WorktreeRef),
    Merge {
        worktree: WorktreeRef,
        /// The user agreed to have it rebased under the agents at work.
        rebase_busy: bool,
        /// The user saw its reward-hacking signals and merges anyway.
        allow_flagged: bool,
    },
    /// Opens the remove sheet, which merges first, for a worktree whose
    /// signals the user saw.
    MergeFlaggedAndRemove(WorktreeRef),
    /// Updates the main checkout `worktree`; `busy` updates it though an
    /// agent works there.
    Update {
        worktree: WorktreeRef,
        busy: bool,
    },
    /// Opens the remove sheet, which merges first with `merge`.
    Remove {
        worktree: WorktreeRef,
        merge: bool,
    },
    /// Opens the project's recently removed worktrees.
    Removed(ProjectId),
    Restore {
        project: ProjectId,
        snapshot: String,
        name: String,
        /// The former checkout it brings back, whose sessions' queued
        /// prompts go on once it is.
        former: Option<WorktreeRef>,
    },
    SetBase {
        worktree: WorktreeRef,
        base: String,
    },
    Fork(SessionId),
    HandOver(SessionId, Harness),
    /// The menu of agents to hand the session over to.
    HandOverMenu(SessionId),
    /// The picker of where to move the session.
    MoveMenu(SessionId),
    /// The rewind sheet of the session.
    Rewind(SessionId),
    Move {
        session: SessionId,
        to: MoveTarget,
        with_changes: bool,
    },
    /// Calls off a move that waits or hasn't happened yet.
    CancelMove(SessionId),
    /// Opens a branch or a pull request picked, with an agent or a shell.
    Open {
        project: ProjectId,
        picked: crate::launch::branch::Picked,
        agent: bool,
    },
    /// A new agent tab in `worktree`, the launch sheet over it; with
    /// `form` it starts a new worktree.
    NewAgent {
        worktree: WorktreeRef,
        form: bool,
    },
    /// A launch started `session` in place of the blank one: shows it, and
    /// lets the blank session go.
    Started {
        blank: SessionId,
        session: SessionId,
    },
    /// A launch opened an existing worktree: a new agent tab there, and the
    /// blank session goes.
    OpenedWorktree {
        blank: SessionId,
        worktree: WorktreeRef,
    },
    /// Closes the blank session's pane, which rampantd then discards.
    Discard(SessionId),
    /// Launches on a server, as the remote module does.
    RemoteLaunch {
        server: crate::remote::ServerId,
        launch: Box<crate::remote::launch::Launch>,
        blank: Option<SessionId>,
    },
    /// Asks for the project's branches, to choose the worktree's base.
    Bases(WorktreeRef),
    /// Copies a branch's name.
    CopyBranch(String),
    /// The picker of the project's branches and pull requests.
    OpenBranch(ProjectId),
    SetUpWorktrees(ProjectId),
    SetUpGit(ProjectId),
    /// Shows the progress of the worktree operation `op`.
    Setup(ActionId),
    /// Places a terminal running `command` in a new tab of `worktree`.
    Command {
        worktree: WorktreeRef,
        command: String,
        name: String,
    },
    /// Checks `branch` out again at a former checkout's path.
    Recreate {
        worktree: WorktreeRef,
        branch: String,
    },
    /// Sends `action`, saying `failed` if rampantd refuses it.
    Act {
        action: Box<Action>,
        failed: String,
    },
}

/// What an action on its way is, for its result.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    Rebase {
        worktree: WorktreeRef,
        label: String,
    },
    Merge {
        worktree: WorktreeRef,
        label: String,
        asked: Instant,
    },
    Update {
        worktree: WorktreeRef,
        label: String,
    },
    Fork,
    HandOver,
    Move,
    SetBase(String),
    Restore(String, Option<Queued>),
    SetUpGit(String),
    Open {
        label: String,
        agent: bool,
        project: ProjectId,
    },
    Act(String),
    Recreate(Option<Queued>),
}

/// A session's prompt first in its queue, to send once its checkout is
/// back: that resumes it there.
type Queued = (SessionId, ActionId);

/// The prompt to send once the former checkout at `at` is back: first in
/// the queue of the session shown, else
/// of another left there whose chat is open.
fn next_queued(app: &App, at: &WorktreeRef) -> Option<Queued> {
    let f = rampant_view::sidebar::former::find(&app.sidebar.model, at)?;
    let shown =
        (app.shown_selection().and_then(Selection::agent)).filter(|s| f.sessions.contains(s));
    (shown.into_iter().chain(f.sessions.iter().copied())).find_map(|session| {
        match app.sync.view(&rampant_protocol::Topic::Live { session })? {
            (rampant_client::View::Live(Some(live)), _) => {
                Some((session, live.queued.first()?.action))
            }
            _ => None,
        }
    })
}

/// Sends the queued prompt `next` now, if there is one.
fn send_queued(next: Option<Queued>, out: &mut Out) {
    if let Some((session, prompt)) = next {
        out.act(Action::SendQueuedNow { session, prompt });
    }
}

/// What a fetch the app asked is for.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    /// The branches to choose a worktree's base from.
    Bases(WorktreeRef),
}

/// How the launch sheet opens on a new agent tab's blank session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launching {
    /// It starts a new worktree.
    pub form: bool,
    /// The prompt it starts with, not sent.
    pub prompt: Option<String>,
    /// What an action on a GitHub item fills it in with: its harness,
    /// model and effort, the issue or pull request its worktree is for,
    /// and whether the prompt goes at once.
    pub prefill: Option<rampant_view::intent::Prefill>,
}

/// The worktree work on its way: see the [module](self).
#[derive(Debug, Default)]
pub struct Work {
    pending: HashMap<ActionId, Pending>,
    asking: Vec<(FetchReq, Asked)>,
    asked: HashMap<FetchId, Asked>,
    /// New agent tabs asked for, whose blank sessions the launch sheet
    /// opens on.
    launching: Vec<(OpensId, Launching)>,
    next_opens: u64,
}

impl Work {
    fn fetch(&mut self, req: FetchReq, asked: Asked, out: &mut Out) {
        self.asking.push((req.clone(), asked));
        out.fetch(req);
    }

    /// A fetch went as `id`: one the app asked takes it.
    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asking.iter().position(|(r, _)| r == req) {
            let (_, asked) = self.asking.remove(at);
            self.asked.insert(id, asked);
        }
    }

    /// Whether `worktree` is being rebased, merged or updated by the app.
    pub fn busy(&self, worktree: &WorktreeRef) -> Option<rampant_view::shell::rebase::BranchBusy> {
        use rampant_view::shell::rebase::BranchBusy;
        self.pending.values().find_map(|p| match p {
            Pending::Rebase { worktree: w, .. } if w == worktree => Some(BranchBusy::Rebasing),
            Pending::Update { worktree: w, .. } if w == worktree => Some(BranchBusy::Updating),
            Pending::Merge { worktree: w, .. } if w == worktree => Some(BranchBusy::Merging),
            _ => None,
        })
    }

    /// An open of a branch or pull request on its way, as `id`.
    pub fn track_open(&mut self, id: ActionId, label: String, agent: bool, project: ProjectId) {
        let open = Pending::Open {
            label,
            agent,
            project,
        };
        self.pending.insert(id, open);
    }

    /// A new agent tab to be placed, whose blank session the launch sheet
    /// opens on.
    pub fn launch(&mut self, launching: Launching) -> OpensId {
        self.next_opens += 1;
        let opens = OpensId(self.next_opens);
        self.launching.push((opens, launching));
        opens
    }
}

/// The name a worktree goes by: its branch, else its folder's.
pub fn label(model: &SidebarModel, at: &WorktreeRef) -> String {
    model.worktree(at).map_or_else(
        || rampant_view::paths::basename(&at.path).to_owned(),
        |(_, w)| w.label.clone(),
    )
}

/// The main checkout of `project`.
pub fn main_of(model: &SidebarModel, project: &ProjectId) -> Option<WorktreeRef> {
    let group = model.projects.iter().find(|p| p.id == *project)?;
    let main = group.worktrees.iter().find(|w| w.main && !w.folder)?;
    Some(WorktreeRef {
        project: project.clone(),
        path: main.path.clone(),
    })
}

/// "Couldn't X: why." for a refusal, without a doubled full stop.
pub fn couldnt(what: &str, reason: &Rejection) -> String {
    let why = describe(reason);
    format!("{what}: {}.", why.trim_end_matches('.'))
}

/// What a fetch that failed says.
pub fn fetch_error(error: &FetchError) -> String {
    match error {
        FetchError::NotFound {} => "it isn't there any more".to_owned(),
        FetchError::Superseded {} => "another request replaced it".to_owned(),
        FetchError::Unsupported {} => "this server doesn't support that request".to_owned(),
        FetchError::InvalidInput { message } | FetchError::Internal { message } => message.clone(),
    }
}

/// Runs the keymap's worktree and new-agent commands. Returns whether it
/// handled `cmd`.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    match cmd {
        Cmd::RebaseWorktree => rebase::command_rebase(app, out),
        Cmd::MergeWorktree => rebase::command_merge(app, out),
        Cmd::UpdateMain => rebase::command_update(app, out),
        Cmd::RemoveWorktree | Cmd::MergeAndRemoveWorktree => {
            let merge = cmd == Cmd::MergeAndRemoveWorktree;
            match app.worktree_target() {
                Some(worktree) => {
                    let blocked = match merge {
                        true => rebase::merge_and_remove_blocked(app, &worktree),
                        false => None,
                    };
                    let flags = merge.then(|| flagged(app, &worktree)).flatten();
                    match (blocked, flags) {
                        (Some(why), _) => out.message(Tone::Plain, why),
                        (None, Some(lines)) => {
                            let label = label(&app.sidebar.model, &worktree);
                            let ask = sheet::Ask::new(
                                format!("Merge and remove {label}"),
                                lines,
                                "Merge anyway…",
                                Do::MergeFlaggedAndRemove(worktree),
                            );
                            out.ui(Ui::Overlay(Box::new(ask)));
                        }
                        (None, None) => run(app, Do::Remove { worktree, merge }, out),
                    }
                }
                None => out.message(Tone::Plain, "Not in a git worktree."),
            }
        }
        Cmd::CleanUpWorktrees => {
            let sheet = cleanup::Cleanup::new(cleanup::Scope::All, out);
            out.ui(Ui::Overlay(Box::new(sheet)));
        }
        Cmd::RecentlyRemoved => match app.project_target() {
            Some(project) => run(app, Do::Removed(project), out),
            None => out.message(Tone::Plain, "No project is selected."),
        },
        Cmd::CopyBranchName => base::copy_branch_name(app, out),
        Cmd::SetUpGit => base::set_up_git(app, out),
        Cmd::SetUpWorktrees => base::set_up_worktrees(app, out),
        _ => return crate::launch::command(app, cmd, out),
    }
    true
}

/// How many signals a worktree's card and its merge question list.
pub const FLAGS_LISTED: usize = 6;

/// `n` reward-hacking signals, as a heading says them.
pub fn flags_title(n: usize) -> String {
    rampant_view::fmt::plural(n, "reward-hacking signal", "reward-hacking signals")
}

/// What the question before merging `worktree` says of its signals, if it
/// has any.
fn flagged(app: &App, worktree: &WorktreeRef) -> Option<Vec<String>> {
    let (_, group) = app.sidebar.model.worktree(worktree)?;
    let signals = &group.signals;
    if signals.is_empty() {
        return None;
    }
    let mut lines = vec![format!(
        "Its changes have {}: they may make checks pass by weakening them.",
        flags_title(signals.len())
    )];
    lines.extend(signals.iter().take(FLAGS_LISTED).map(|s| s.describe()));
    if signals.len() > FLAGS_LISTED {
        lines.push(format!("and {} more", signals.len() - FLAGS_LISTED));
    }
    lines.push("Merge only once you have reviewed them.".to_owned());
    Some(lines)
}

/// Does what a view asked.
pub fn run(app: &mut App, what: Do, out: &mut Out) {
    let can_act = app.sync.state().can_act();
    match what {
        Do::Rebase(worktree) => rebase::start_rebase(app, worktree, out),
        Do::Merge {
            worktree,
            rebase_busy,
            allow_flagged,
        } => match (!allow_flagged).then(|| flagged(app, &worktree)).flatten() {
            Some(lines) => {
                let label = label(&app.sidebar.model, &worktree);
                let ask = sheet::Ask::new(
                    format!("Merge {label}"),
                    lines,
                    "Merge anyway",
                    Do::Merge {
                        worktree,
                        rebase_busy,
                        allow_flagged: true,
                    },
                );
                out.ui(Ui::Overlay(Box::new(ask)));
            }
            None => rebase::start_merge(app, worktree, rebase_busy, allow_flagged, out),
        },
        Do::MergeFlaggedAndRemove(worktree) => {
            let name = label(&app.sidebar.model, &worktree);
            let sheet = remove::Remove::new(worktree, name, true, out).allow_flagged();
            out.ui(Ui::Overlay(Box::new(sheet)));
        }
        Do::Update { worktree, busy } => rebase::start_update(app, worktree, busy, out),
        Do::Remove { worktree, merge } => {
            let name = label(&app.sidebar.model, &worktree);
            let sheet = remove::Remove::new(worktree, name, merge, out);
            out.ui(Ui::Overlay(Box::new(sheet)));
        }
        Do::Removed(project) => {
            let name = app.project_name(&project);
            let list = removed::Removed::new(project, name, out);
            out.ui(Ui::Overlay(Box::new(list)));
        }
        Do::Restore {
            project,
            snapshot,
            name,
            former,
        } => {
            if !can_act {
                return out.message(
                    Tone::Bad,
                    format!("Couldn't restore {name}: rampantd isn't connected."),
                );
            }
            let next = former.and_then(|at| next_queued(app, &at));
            let id = out.act(Action::RestoreWorktree { project, snapshot });
            app.shell
                .work
                .pending
                .insert(id, Pending::Restore(name, next));
        }
        Do::SetBase { worktree, base } => {
            let id = out.act(Action::SetWorktreeBase {
                worktree,
                base: base.clone(),
            });
            app.shell.work.pending.insert(id, Pending::SetBase(base));
        }
        Do::Fork(session) => {
            let id = out.act(Action::ForkSession { session, at: None });
            app.shell.work.pending.insert(id, Pending::Fork);
        }
        Do::HandOver(session, to) => {
            let id = out.act(Action::HandOver { session, to });
            app.shell.work.pending.insert(id, Pending::HandOver);
        }
        Do::HandOverMenu(session) => {
            if let Some(menu) = crate::launch::moving::handover_menu(app, session) {
                out.ui(Ui::Overlay(Box::new(menu)));
            }
        }
        Do::MoveMenu(session) => crate::launch::moving::move_command(app, session, out),
        Do::Rewind(session) => crate::launch::rewind_command(app, session, out),
        Do::Move {
            session,
            to,
            with_changes,
        } => {
            let id = out.act(Action::MoveSession {
                session,
                to,
                with_changes,
                go_on: false,
            });
            app.shell.work.pending.insert(id, Pending::Move);
        }
        Do::CancelMove(session) => {
            if let Some(op) = app.sidebar.model.move_of(session).cloned() {
                setup::undo(&op, out);
            }
        }
        Do::Open {
            project,
            picked,
            agent,
        } => crate::launch::branch::open(app, project, picked, agent, out),
        Do::NewAgent { worktree, form } => new_agent(app, worktree, form, out),
        Do::Started { blank, session } => {
            app.select_and_show(Selection::Agent(session), out);
            let_go(app, blank, out);
        }
        Do::OpenedWorktree { blank, worktree } => {
            new_agent(app, worktree, false, out);
            let_go(app, blank, out);
        }
        Do::Discard(session) => discard(app, session),
        Do::RemoteLaunch {
            server,
            launch,
            blank,
        } => match crate::remote::launch::start(app, &server, *launch, out) {
            Ok(_) => {
                if let Some(blank) = blank {
                    let_go(app, blank, out);
                }
            }
            Err(why) => out.message(Tone::Bad, format!("Couldn't start it there: {why}")),
        },
        Do::Bases(worktree) => base::ask_bases(app, worktree, out),
        Do::CopyBranch(name) => base::copy(name, out),
        Do::OpenBranch(project) => crate::launch::branch::open_picker(app, Some(project), out),
        Do::SetUpWorktrees(project) => base::set_up_worktrees_in(app, project, out),
        Do::SetUpGit(project) => base::set_up_git_in(app, project, out),
        Do::Setup(op) => out.ui(Ui::Overlay(Box::new(setup::Progress::new(op)))),
        Do::Command {
            worktree,
            command,
            name,
        } => app.layout(LayoutAction::Place {
            target: rampant_view::workspace::target(&worktree),
            resource: PlaceResource::Command {
                command,
                cwd: None,
                remain_on_exit: true,
                env: Vec::new(),
            },
            at: Placement::NewTab {
                name: Some(name),
                activate: true,
            },
        }),
        Do::Act { action, failed } => {
            let id = out.act(*action);
            app.shell.work.pending.insert(id, Pending::Act(failed));
        }
        Do::Recreate { worktree, branch } => {
            if !can_act {
                return out.message(
                    Tone::Bad,
                    "Couldn't recreate checkout: rampantd isn't connected.",
                );
            }
            let next = next_queued(app, &worktree);
            let id = out.act(Action::RecreateWorktree { worktree, branch });
            app.shell.work.pending.insert(id, Pending::Recreate(next));
        }
    }
}

/// A blank agent tab in `worktree`, with the launch sheet over it once rampantd made its session.
pub fn new_agent(app: &mut App, worktree: WorktreeRef, form: bool, out: &mut Out) {
    new_agent_with(app, worktree, form, None, out);
}

/// [`new_agent`], its prompt starting with `prompt`, not sent.
pub fn new_agent_with(
    app: &mut App,
    worktree: WorktreeRef,
    form: bool,
    prompt: Option<String>,
    out: &mut Out,
) {
    let launching = Launching {
        form,
        prompt,
        prefill: None,
    };
    place_agent(
        app,
        worktree,
        launching,
        crate::shell::pick::new_agent(),
        out,
    );
}

/// [`new_agent`] filled in with `prefill`, as an action on a GitHub item
/// starts one: of its harness, in a new worktree unless it says the main
/// checkout.
pub fn new_agent_prefilled(
    app: &mut App,
    worktree: WorktreeRef,
    prefill: rampant_view::intent::Prefill,
    out: &mut Out,
) {
    let mut resource = crate::shell::pick::new_agent();
    if let rampant_protocol::layout::PlaceResource::Agent {
        harness,
        last_picked,
        ..
    } = &mut resource
    {
        *harness = prefill.harness.unwrap_or(*harness);
        *last_picked = prefill.last_picked;
    }
    let launching = Launching {
        form: prefill.worktree,
        prompt: Some(prefill.prompt.clone()),
        prefill: Some(prefill),
    };
    place_agent(app, worktree, launching, resource, out);
}

fn place_agent(
    app: &mut App,
    worktree: WorktreeRef,
    launching: Launching,
    resource: rampant_protocol::layout::PlaceResource,
    out: &mut Out,
) {
    let intent = match launching.form {
        true => rampant_view::workspace::AgentIntent::NewWorktree,
        false => rampant_view::workspace::AgentIntent::Chat,
    };
    let opens = app.shell.work.launch(launching);
    app.shell.ops.push_opening(
        LayoutAction::Place {
            target: rampant_view::workspace::target(&worktree),
            resource,
            at: Placement::NewTab {
                name: None,
                activate: true,
            },
        },
        intent,
        opens,
    );
    app.select_worktree(worktree, out);
    // The new tab takes the keyboard, and what is typed before it is
    // there.
    app.focus = crate::app::Focus::Main;
    app.type_ahead();
}

/// Lets a blank session that a launch replaced go: its pane closes, and
/// rampantd discards it once nothing is in it.
fn let_go(app: &mut App, blank: SessionId, out: &mut Out) {
    discard(app, blank);
    let _ = out;
}

/// Closes the pane that shows `session`, if one does.
fn discard(app: &mut App, session: SessionId) {
    let place = (app.sync.workspace())
        .and_then(|v| rampant_view::workspace::find(v, Selection::Agent(session)));
    if let Some(place) = place {
        app.layout(LayoutAction::ClosePane {
            target: rampant_view::workspace::target(&place.worktree),
            window: place.window,
            pane: place.pane,
        });
    }
}

/// Says that a merge the app asked for joined its target's queue
/// ([`rampant_client::sync::state::MergeWaiting`]): its Ack comes once it
/// runs.
pub fn merge_waiting(
    app: &App,
    waiting: &rampant_client::sync::state::MergeWaiting,
    out: &mut Out,
) {
    if let Some(Pending::Merge { label, .. }) = app.shell.work.pending.get(&waiting.action_id) {
        let text = rampant_view::sidebar::merge::waiting(label, &waiting.into, waiting.ahead);
        out.message(Tone::Busy, format!("{text}…"));
    }
}

/// Takes an action's result, if the app's worktree work sent it. Returns
/// whether it did; a new agent tab's placing goes on to the layout's own
/// handling after the launch sheet opens over it.
pub fn acked(app: &mut App, id: ActionId, result: &ActResult, now: Instant, out: &mut Out) -> bool {
    // One rejected as its place has no profile goes again once it has
    // one, its sheet still to open.
    let unplaced = matches!(
        result,
        ActResult::Rejected {
            reason: Rejection::ProfileRequired { .. }
        }
    ) && app.sidebar.model.multi();
    if let Some(opens) = app.shell.ops.opens(id)
        && let Some(at) = (app.shell.work.launching.iter()).position(|(o, _)| *o == opens)
        && !unplaced
    {
        let (_, launching) = app.shell.work.launching.remove(at);
        if let ActResult::Done {
            created:
                Some(Created::Placed {
                    resource: Placed::Agent { session },
                    ..
                }),
            ..
        } = result
        {
            let sheet = crate::launch::Launch::with(*session, launching);
            out.ui(Ui::Overlay(Box::new(sheet)));
        }
        return false;
    }
    let Some(pending) = app.shell.work.pending.remove(&id) else {
        return false;
    };
    match pending {
        Pending::Rebase { worktree, label } => {
            rebase::rebased(app, &worktree, &label, id, result, out)
        }
        Pending::Merge {
            worktree,
            label,
            asked,
        } => rebase::merged(app, worktree, &label, asked, now, result, out),
        Pending::Update { worktree, label } => rebase::updated(app, worktree, &label, result, out),
        Pending::Fork | Pending::HandOver => {
            let what = match pending {
                Pending::Fork => "Couldn't fork",
                _ => "Couldn't hand over",
            };
            match result {
                ActResult::Done {
                    created: Some(Created::Session { session }),
                    ..
                } => app.select_and_show(Selection::Agent(*session), out),
                ActResult::Done { .. } => {}
                ActResult::Rejected { reason } => {
                    out.message(Tone::Bad, format!("{what}: {}", describe(reason)))
                }
            }
        }
        Pending::Move => {
            if let ActResult::Rejected { reason } = result {
                let why = match reason {
                    Rejection::WorktreeFailed(f) => f.message.clone(),
                    Rejection::WorktreeBusy {} => "another worktree operation is running".into(),
                    other => describe(other),
                };
                out.message(Tone::Bad, format!("Couldn't move the session: {why}"));
            }
        }
        Pending::SetBase(base) => match result {
            ActResult::Done { .. } => out.message(Tone::Good, format!("The base is now {base}")),
            ActResult::Rejected { reason } => out.message(
                Tone::Bad,
                format!("Couldn't change the base: {}", describe(reason)),
            ),
        },
        Pending::Restore(name, next) => match result {
            ActResult::Done {
                created: Some(Created::Worktree { path, .. }),
                ..
            } => {
                out.message(Tone::Good, format!("Restored {name}"));
                send_queued(next, out);
                let project = (app.sidebar.model.projects.iter())
                    .find(|p| p.worktrees.iter().any(|w| w.path == *path))
                    .map(|p| p.id.clone());
                if let Some(project) = project {
                    let worktree = WorktreeRef {
                        project,
                        path: path.clone(),
                    };
                    app.select_worktree(worktree, out);
                }
            }
            ActResult::Done { .. } => {
                out.message(Tone::Good, format!("Restored {name}"));
                send_queued(next, out);
            }
            ActResult::Rejected { reason } => out.message(
                Tone::Bad,
                couldnt(&format!("Couldn't restore {name}"), reason),
            ),
        },
        Pending::SetUpGit(name) => match result {
            ActResult::Done { .. } => out.message(
                Tone::Good,
                format!("Set up git in {name}: git init and an empty first commit"),
            ),
            ActResult::Rejected { reason } => out.message(
                Tone::Bad,
                format!("Couldn't set up git in {name}: {}", describe(reason)),
            ),
        },
        Pending::Open {
            label,
            agent,
            project,
        } => crate::launch::branch::opened(app, &label, agent, project, id, result, out),
        Pending::Act(failed) => {
            if let ActResult::Rejected { reason } = result {
                out.message(Tone::Bad, format!("{failed}: {}", describe(reason)));
            }
        }
        Pending::Recreate(next) => match result {
            ActResult::Done { .. } => {
                out.message(Tone::Good, "Checkout recreated");
                send_queued(next, out);
            }
            ActResult::Rejected { reason } => out.message(
                Tone::Bad,
                format!("Couldn't recreate checkout: {}", describe(reason)),
            ),
        },
    }
    true
}

/// Takes a fetch's result, if the app's worktree work asked it. Returns
/// whether it did.
pub fn fetched(
    app: &mut App,
    id: FetchId,
    body: &Result<FetchBody, FetchError>,
    out: &mut Out,
) -> bool {
    let Some(asked) = app.shell.work.asked.remove(&id) else {
        return false;
    };
    match asked {
        Asked::Bases(worktree) => base::bases_fetched(app, worktree, body, out),
    }
    true
}

impl App {
    /// Sends `action` as the worktree work, its result handled by
    /// [`acked`].
    fn work_act(&mut self, action: Action, pending: Pending, out: &mut Out) -> ActionId {
        let id = out.act(action);
        self.shell.work.pending.insert(id, pending);
        id
    }
}
