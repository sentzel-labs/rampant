//! Launching agents on a server, durably: what the new-agent flow calls
//! ([`start`], [`projects`], [`target`]) and how a launch is tracked until
//! the server has decided on it.
//!
//! A launch is kept in the server's record ([`PendingLaunch`], saved to
//! `servers.json`) before it is sent, so that a reconnect, even after a
//! restart, asks the server how it went ([`reconcile`], a
//! `FetchReq::LaunchStatus` each) and cancels those the user canceled
//! meanwhile. Its phase ([`RemoteLaunchPhase`]) shows in the sidebar under
//! the server's header until its agent is listed there, or, for one that
//! ended without an agent, until dismissed.

use rampant_model::{ActionId, Attachment, SessionId};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchReq, LaunchAgent, LaunchRequestId,
    LaunchStatus, LaunchTarget, ProjectId, RemoteLaunch,
};
use rampant_remote::hosts::{HostId, PendingLaunch, ServerRecord};
use rampant_remote::launch::{LaunchChoice, LaunchPlace, RemoteLaunchPhase};
use rampant_view::sidebar::model::SidebarModel;

use std::sync::mpsc::{Receiver, TryRecvError};

use super::files::Upload;
use super::hosts::Why;
use super::{Effect, Hosts, Server, ServerId};
use crate::app::App;
use crate::views::Out;

/// A server's project as a launch can start in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// Its worktrees: their folders and branches.
    pub worktrees: Vec<(String, String)>,
}

/// The projects of a server's `model`.
pub fn projects(model: &SidebarModel) -> Vec<Project> {
    (model.projects.iter())
        .map(|p| Project {
            id: p.id.clone(),
            name: p.name.clone(),
            worktrees: (p.worktrees.iter())
                .map(|w| (w.path.clone(), w.label.clone()))
                .collect(),
        })
        .collect()
}

/// Where `choice` starts its agent; an error for the place that needs the
/// draft's files sent first ([`LaunchPlace::CurrentFiles`]), which
/// [`start`] sends through the transfer sheet.
pub fn target(choice: &LaunchChoice) -> Result<LaunchTarget, String> {
    match &choice.place {
        LaunchPlace::Existing { path, .. } => Ok(LaunchTarget::Existing { path: path.clone() }),
        LaunchPlace::NewWorktree { start, base, name } => Ok(LaunchTarget::NewWorktree {
            start: start.clone(),
            base: base.clone(),
            name: name.clone(),
        }),
        LaunchPlace::CurrentFiles(_) => Err("This worktree's files go there first".into()),
    }
}

/// What the new-agent flow launches on a server.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub choice: LaunchChoice,
    pub agent: LaunchAgent,
    pub prompt: String,
    pub attachments: Vec<Attachment>,
    /// What the sidebar calls it while it starts: the prompt's start.
    pub label: String,
    /// The draft it came from, to tell it how it went.
    pub origin: Option<(HostId, SessionId)>,
}

/// A launch made whole elsewhere, as a transfer makes one with the files
/// it sent: [`submit`].
#[derive(Clone, Debug, PartialEq)]
pub struct Submit {
    pub server: ServerId,
    pub launch: RemoteLaunch,
    pub origin: Option<(HostId, SessionId)>,
    pub label: String,
    pub choice: Option<LaunchChoice>,
    /// Where the files it starts on came from, kept for the worktree it
    /// makes ([`TransferOriginStore`]).
    pub transfer: Option<rampant_remote::transfer::origin::TransferOrigin>,
}

/// One launch on a server.
#[derive(Clone, Debug, PartialEq)]
pub struct Tracked {
    pub server: ServerId,
    pub request: LaunchRequestId,
    pub label: String,
    pub phase: RemoteLaunchPhase,
    /// The action it went as, or its cancel did, whose result tells how
    /// it went.
    acts: Vec<ActionId>,
}

/// A launch's attachments as they got to the server, or why they didn't.
type Sent = Receiver<Result<Vec<Attachment>, String>>;

#[derive(Debug, Default)]
pub struct Launches {
    tracked: Vec<Tracked>,
    /// Launches whose attachments are on their way to the server, to send
    /// once they are there ([`attached`]).
    attaching: Vec<(Sent, Box<Submit>)>,
    /// Launches the servers accepted since asked, and the worktrees they
    /// started in, for a transfer's origin to be kept under
    /// ([`super::flush`]).
    pub(super) landed: Vec<(LaunchRequestId, HostId, rampant_protocol::WorktreeRef)>,
}

impl Launches {
    /// The launches on `server`, oldest first.
    pub fn of<'a>(&'a self, server: &'a ServerId) -> impl Iterator<Item = &'a Tracked> + 'a {
        self.tracked.iter().filter(move |t| t.server == *server)
    }

    pub fn get(&self, request: LaunchRequestId) -> Option<&Tracked> {
        self.tracked.iter().find(|t| t.request == request)
    }

    fn get_mut(&mut self, request: LaunchRequestId) -> Option<&mut Tracked> {
        self.tracked.iter_mut().find(|t| t.request == request)
    }

    pub(super) fn forget_server(&mut self, server: &ServerId) {
        self.tracked.retain(|t| t.server != *server);
    }

    fn track(&mut self, tracked: Tracked) {
        match self.get_mut(tracked.request) {
            Some(t) => *t = tracked,
            None => self.tracked.push(tracked),
        }
    }
}

fn label_of(launch: &PendingLaunch) -> String {
    (launch.label.clone())
        .or_else(|| launch.branch.clone())
        .unwrap_or_else(|| "Agent".to_owned())
}

/// Tracks what `record` kept of its launches, from before a restart.
pub(super) fn restore(launches: &mut Launches, record: &ServerRecord) {
    for pending in &record.pending_launches {
        launches.track(Tracked {
            server: record.id.clone(),
            request: pending.request_id,
            label: label_of(pending),
            phase: RemoteLaunchPhase::Checking,
            acts: Vec::new(),
        });
    }
    for failed in &record.failed_launches {
        launches.track(Tracked {
            server: record.id.clone(),
            request: failed.launch.request_id,
            label: label_of(&failed.launch),
            phase: match &failed.reason {
                Some(reason) => RemoteLaunchPhase::NeedsSetup {
                    reason: reason.clone(),
                },
                None => RemoteLaunchPhase::Canceled,
            },
            acts: Vec::new(),
        });
    }
}

/// Starts `launch` on `server`: keeps it in the server's record, then sends
/// it, once its attachments are there. Returns its request, which the
/// sidebar tracks it under; `None` for one on this worktree's files, which
/// the transfer sheet sends again.
pub fn start(
    app: &mut App,
    server: &ServerId,
    launch: Launch,
    out: &mut Out,
) -> Result<Option<LaunchRequestId>, String> {
    if let LaunchPlace::CurrentFiles(files) = &launch.choice.place {
        return again(app, server, &launch, files.clone(), out).map(|()| None);
    }
    let target = target(&launch.choice)?;
    let s = app
        .hosts
        .get(server)
        .ok_or("That server isn't registered")?;
    if !s.can_act() {
        return Err(format!("{} isn't connected", s.name()));
    }
    let remote = RemoteLaunch {
        request_id: LaunchRequestId(rampant_client::new_action_id()),
        store_id: s.record.store_id.clone(),
        channel: s.record.channel.clone(),
        digest: None,
        project: launch.choice.project.clone(),
        target,
        agent: launch.agent,
        prompt: launch.prompt,
        attachments: launch.attachments,
        snapshot: None,
        trust_setup: false,
    };
    let sent = Submit {
        server: server.clone(),
        launch: remote,
        origin: launch.origin,
        label: launch.label,
        choice: Some(launch.choice),
        transfer: None,
    };
    submit(app, sent, out).map(Some)
}

/// Sends `submit`'s launch once its images and files are on the server, as
/// the desktop app's go: the server refuses a prompt that names what it
/// hasn't got. Returns its request, which the sidebar tracks it under.
pub fn submit(app: &mut App, submit: Submit, out: &mut Out) -> Result<LaunchRequestId, String> {
    if submit
        .launch
        .attachments
        .iter()
        .all(|a| a.origin().is_some())
    {
        return submit_launch(app, submit, out);
    }
    let s = (app.hosts.get(&submit.server)).ok_or("That server isn't registered")?;
    if !s.can_act() {
        return Err(format!("{} isn't connected", s.name()));
    }
    let files = s.files(app.env.paths.clone());
    let attachments = submit.launch.attachments.clone();
    let rx = super::files::spawn("rampant-tui-launch-files", &app.env.waker, move || {
        (attachments.into_iter())
            .map(|a| files.put(&Upload::new(a)))
            .collect()
    });
    let request = submit.launch.request_id;
    app.hosts.launches.track(Tracked {
        server: submit.server.clone(),
        request,
        label: submit.label.clone(),
        phase: RemoteLaunchPhase::Attaching,
        acts: Vec::new(),
    });
    app.hosts.launches.attaching.push((rx, Box::new(submit)));
    app.hosts.touch();
    Ok(request)
}

/// Sends the launches whose attachments got to their server, and says why
/// of those whose didn't.
pub(super) fn attached(app: &mut App, out: &mut Out) {
    let mut done = Vec::new();
    app.hosts.launches.attaching.retain(|(rx, submit)| {
        let sent = match rx.try_recv() {
            Ok(sent) => sent,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => Err("the attachments didn't go".into()),
        };
        done.push((sent, submit.clone()));
        false
    });
    for (sent, mut submit) in done {
        let request = submit.launch.request_id;
        let sent = sent.and_then(|attachments| {
            submit.launch.attachments = attachments;
            submit_launch(app, *submit, out)
        });
        if let Err(reason) = sent {
            if let Some(t) = app.hosts.launches.get_mut(request) {
                t.phase = RemoteLaunchPhase::NeedsSetup {
                    reason: reason.clone(),
                };
            }
            app.hosts.touch();
            out.message(
                crate::status::Tone::Bad,
                format!("Couldn't start it there: {reason}"),
            );
        }
    }
}

/// Tries a launch on this worktree's files again: the transfer sheet
/// checks the files are as they were and sends them by itself if so, as
/// the desktop app's does.
fn again(
    app: &mut App,
    server: &ServerId,
    launch: &Launch,
    files: rampant_remote::launch::CurrentFiles,
    out: &mut Out,
) -> Result<(), String> {
    let worktree = (launch.origin.as_ref())
        .and_then(|(_, session)| app.sidebar.model.agent(*session))
        .and_then(|a| a.worktree.clone())
        .ok_or("The worktree whose files went there isn't known here")?;
    let use_files = super::transfer::UseFiles {
        server: server.clone(),
        worktree,
        prompt: launch.prompt.clone(),
        attachments: launch.attachments.clone(),
        agent: launch.agent.clone(),
        origin: launch.origin.as_ref().map(|(_, s)| *s),
        again: Some((launch.choice.project.clone(), files)),
    };
    out.ui(crate::views::Ui::Remote(super::Request::UseFiles(
        Box::new(use_files),
    )));
    Ok(())
}

/// Sends `submit`'s launch: keeps it in the server's record, then sends
/// it. Returns its request, which the sidebar tracks it under.
pub fn submit_launch(
    app: &mut App,
    submit: Submit,
    out: &mut Out,
) -> Result<LaunchRequestId, String> {
    let Submit {
        server,
        launch: remote,
        origin,
        label,
        choice,
        transfer,
    } = submit;
    let server = &server;
    let s = app
        .hosts
        .get(server)
        .ok_or("That server isn't registered")?;
    if !s.can_act() {
        return Err(format!("{} isn't connected", s.name()));
    }
    let request = remote.request_id;
    let store = (app.env.paths.as_ref())
        .map(|p| rampant_remote::transfer::origin::TransferOriginStore::in_dir(&p.data_dir));
    if let (Some(mut store), Some(transfer)) = (store, transfer.clone()) {
        store.record_pending_launch(request, &HostId::Remote(server.clone()), transfer);
    }
    let pending = PendingLaunch::of(
        &remote,
        origin,
        Some(label.clone()),
        choice,
        rampant_view::sidebar::now_ms(),
    );
    let effects = app
        .hosts
        .update_record(server, |r| r.add_pending_launch(pending).unwrap_or(false));
    let mut effects = match effects {
        Ok(effects) => effects,
        Err(why) => {
            if transfer.is_some()
                && let Some(p) = &app.env.paths
            {
                let mut store =
                    rampant_remote::transfer::origin::TransferOriginStore::in_dir(&p.data_dir);
                store.drop_pending_launch(request);
            }
            return Err(why);
        }
    };
    let id = rampant_client::new_action_id();
    effects.push(Effect::Act {
        server: server.clone(),
        id,
        action: Action::LaunchRemote {
            launch: Box::new(remote),
        },
    });
    app.hosts.launches.track(Tracked {
        server: server.clone(),
        request,
        label,
        phase: RemoteLaunchPhase::Starting,
        acts: vec![id],
    });
    app.hosts.touch();
    out.effects.extend(effects.into_iter().map(super::effect));
    Ok(request)
}

/// Asks a server that is back how its launches went, and cancels those
/// the user canceled meanwhile.
pub(super) fn reconcile(launches: &mut Launches, server: &Server) -> Vec<Effect> {
    let mut effects = Vec::new();
    for pending in &server.record.pending_launches {
        let request = pending.request_id;
        if let Some(t) = launches.get_mut(request)
            && t.phase.is_in_flight()
        {
            t.phase = RemoteLaunchPhase::Checking;
        }
        if pending.cancel_requested {
            let id = rampant_client::new_action_id();
            if let Some(t) = launches.get_mut(request) {
                t.acts.push(id);
            }
            effects.push(cancel_effect(server, request, id));
        }
        effects.push(Effect::Fetch {
            server: server.id().clone(),
            req: FetchReq::LaunchStatus {
                request_id: request,
            },
            why: Why::LaunchStatus(request),
        });
    }
    effects
}

fn cancel_effect(server: &Server, request: LaunchRequestId, id: ActionId) -> Effect {
    Effect::Act {
        server: server.id().clone(),
        id,
        action: Action::CancelLaunch {
            store_id: server.record.store_id.clone(),
            channel: server.record.channel.clone(),
            request_id: request,
        },
    }
}

/// Applies `status`, the server's word on `request`, to its launch and the
/// server's record; returns whether the record changed.
fn apply_status(
    launches: &mut Launches,
    server: &mut Server,
    request: LaunchRequestId,
    status: &LaunchStatus,
) -> bool {
    let Some(t) = launches.get_mut(request) else {
        return false;
    };
    let record = &mut server.record;
    match status {
        LaunchStatus::Missing {} => {
            t.phase = RemoteLaunchPhase::Uncertain {
                reason: format!("{} has no word of it yet", record.display_name),
            };
            false
        }
        LaunchStatus::Preparing { .. } | LaunchStatus::SettingUp { .. } => {
            t.phase = RemoteLaunchPhase::Starting;
            false
        }
        LaunchStatus::Accepted {
            session,
            prompt,
            worktree,
            branch,
        } => {
            t.phase = RemoteLaunchPhase::Accepted {
                session: *session,
                prompt: *prompt,
                worktree: worktree.clone(),
                branch: branch.clone(),
            };
            launches
                .landed
                .push((request, HostId::Remote(record.id.clone()), worktree.clone()));
            record.resolve_pending_launch(request)
        }
        LaunchStatus::Refused { reason, left } => {
            t.phase = RemoteLaunchPhase::NeedsSetup {
                reason: reason.clone(),
            };
            record.fail_pending_launch(request, Some(reason.clone()), left.clone())
        }
        LaunchStatus::Canceled { left } => {
            t.phase = RemoteLaunchPhase::Canceled;
            record.fail_pending_launch(request, None, left.clone())
        }
    }
}

/// A result of the server's: whether it was a launch's, and then whether
/// the server's record changed.
pub(super) fn acked(
    launches: &mut Launches,
    server: &mut Server,
    action: ActionId,
    result: &ActResult,
) -> Option<bool> {
    let t = launches.tracked.iter().find(|t| t.acts.contains(&action))?;
    let request = t.request;
    let changed = match result {
        ActResult::Done {
            created: Some(Created::Launch { status, .. }),
            ..
        } => apply_status(launches, server, request, status),
        ActResult::Done { .. } => false,
        ActResult::Rejected { reason } => {
            let reason = rampant_view::actions::draft::describe(reason);
            let t = launches.get_mut(request).expect("found");
            t.phase = RemoteLaunchPhase::NeedsSetup {
                reason: reason.clone(),
            };
            server
                .record
                .fail_pending_launch(request, Some(reason), None)
        }
    };
    Some(changed)
}

/// The server's answer to a `LaunchStatus` fetch; whether the server's
/// record changed.
pub(super) fn status(
    launches: &mut Launches,
    server: &mut Server,
    request: LaunchRequestId,
    body: Result<FetchBody, FetchError>,
) -> bool {
    match body {
        Ok(FetchBody::LaunchStatus { status, .. }) => {
            apply_status(launches, server, request, &status)
        }
        Ok(_) => false,
        Err(e) => {
            if let Some(t) = launches.get_mut(request) {
                t.phase = RemoteLaunchPhase::Uncertain {
                    reason: format!("{e:?}"),
                };
            }
            false
        }
    }
}

/// Drops the accepted launches whose agents the server lists now.
pub(super) fn settle(launches: &mut Launches, server: &Server) -> bool {
    let before = launches.tracked.len();
    launches.tracked.retain(|t| {
        t.server != *server.id()
            || !(t.phase.session()).is_some_and(|s| server.model.agent(s).is_some())
    });
    launches.tracked.len() != before
}

/// Cancels `request`, durably: a reconnect cancels it again until the
/// server has decided.
pub(super) fn cancel(hosts: &mut Hosts, request: LaunchRequestId) -> Result<Vec<Effect>, String> {
    let t = hosts.launches.get(request).ok_or("That launch is over")?;
    if !t.phase.is_in_flight() {
        return Err("That launch is over".into());
    }
    let server_id = t.server.clone();
    let mut effects = hosts.update_record(&server_id, |r| r.mark_pending_launch_cancel(request))?;
    let server = hosts.get(&server_id).expect("updated");
    let id = rampant_client::new_action_id();
    effects.push(cancel_effect(server, request, id));
    if let Some(t) = hosts.launches.get_mut(request) {
        t.acts.push(id);
    }
    Ok(effects)
}

/// Forgets a launch that is over.
pub(super) fn dismiss(hosts: &mut Hosts, request: LaunchRequestId) -> Result<Vec<Effect>, String> {
    let t = hosts.launches.get(request).ok_or("That launch is gone")?;
    if t.phase.is_in_flight() {
        return Err("That launch is still starting: cancel it first".into());
    }
    let server = t.server.clone();
    hosts.launches.tracked.retain(|t| t.request != request);
    hosts.touch();
    hosts.update_record(&server, |r| r.forget_failed_launch(request))
}
