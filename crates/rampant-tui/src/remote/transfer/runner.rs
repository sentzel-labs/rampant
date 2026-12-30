//! What carries out a transfer machine's effects in the TUI, as the
//! desktop app's `transfer::runner` does: fetches and actions to this
//! machine's rampantd or the server's, the bundle sent or fetched over SSH
//! and Git asked on threads of their own, each answered with a
//! [`RunnerReply`] for the machine.
//!
//! A fetch's ID comes once it is sent ([`Runner::sent`] for this
//! machine's, [`Runner::server_sent`] for the server's), matched to what
//! asked it by the request; its answer then maps to a reply. Actions are
//! matched by their ID, unique across hosts.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, TransferAction,
    TransferCreated, TransferFetchBody,
};
use rampant_remote::transfer::failure::{Machines, recognised};
use rampant_remote::transfer::machine::{
    ActionOutcome, ActionPurpose, Effect, RunnerReply, TransferFailure, local_staging_bundle_path,
    new_project_root,
};
use rampant_remote::transfer::runner::{FetchKind, classify_rejection};
use rampant_remote::transfer::{
    git_objects_size, list_local_candidate_commits, run_download_bundle, run_upload_bundle,
};

use super::super::{Effect as HostEffect, ServerId, hosts::Why};
use crate::app::Effect as AppEffect;
use crate::views::{Ctx, Out};

/// What a fetch was asked for, which its answer goes back to.
#[derive(Clone)]
enum Ask {
    Transfer(u64, FetchKind),
    Branches(u64),
    HostInfo(u64),
    Repos(u64),
    Dest(u64, String),
}

/// Which machine something is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum On {
    Here,
    Server,
}

/// What the sheet does itself of the machine's effects.
#[derive(Debug)]
pub enum Done {
    Reply(Box<RunnerReply>),
    Other(Box<Effect>),
}

pub struct Runner {
    pub server: ServerId,
    /// This machine's name and the server's, for what a failure says.
    pub names: (String, String),
    /// Fetches asked and not yet sent, by host.
    asked: Vec<(On, FetchReq, Ask)>,
    fetches: HashMap<(On, FetchId), Ask>,
    acts: HashMap<ActionId, (On, u64, ActionPurpose)>,
    tx: Sender<RunnerReply>,
    rx: Receiver<RunnerReply>,
    cancel: Arc<AtomicBool>,
}

impl Runner {
    pub fn new(server: ServerId, names: (String, String)) -> Self {
        let (tx, rx) = channel();
        Self {
            server,
            names,
            asked: Vec::new(),
            fetches: HashMap::new(),
            acts: HashMap::new(),
            tx,
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn name(&self, on: On) -> &str {
        match on {
            On::Here => &self.names.0,
            On::Server => &self.names.1,
        }
    }

    fn explained(&self, failure: TransferFailure, on: On) -> TransferFailure {
        failure.explained(&Machines {
            on: self.name(on),
            server: &self.names.1,
        })
    }

    fn unanswered(&self, on: On, why: &FetchError) -> String {
        let name = self.name(on);
        let said = crate::worktree::fetch_error(why);
        let machines = Machines {
            on: name,
            server: name,
        };
        recognised(&said, &machines).unwrap_or(said)
    }

    fn fetch(&mut self, on: On, req: FetchReq, ask: Ask, out: &mut Out) {
        self.asked.push((on, req.clone(), ask));
        match on {
            On::Here => out.fetch(req),
            On::Server => out.effect(AppEffect::Remote(HostEffect::Fetch {
                server: self.server.clone(),
                req,
                why: Why::View,
            })),
        }
    }

    fn act(&mut self, on: On, op_gen: u64, purpose: ActionPurpose, action: Action, out: &mut Out) {
        let id = match on {
            On::Here => out.act(action),
            On::Server => {
                let id = rampant_client::new_action_id();
                out.effect(AppEffect::Remote(HostEffect::Act {
                    server: self.server.clone(),
                    id,
                    action,
                }));
                id
            }
        };
        self.acts.insert(id, (on, op_gen, purpose));
    }

    /// A fetch of `on`'s was sent as `id`.
    pub fn sent(&mut self, on: On, id: FetchId, req: &FetchReq) {
        if let Some(at) = (self.asked.iter()).position(|(o, r, _)| *o == on && r == req) {
            let (_, _, ask) = self.asked.remove(at);
            self.fetches.insert((on, id), ask);
        }
    }

    /// A fetch of `on`'s was answered; the reply, if it was one of ours.
    pub fn fetched(
        &mut self,
        on: On,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
    ) -> Option<RunnerReply> {
        let ask = self.fetches.remove(&(on, id))?;
        Some(match ask {
            Ask::Transfer(op_gen, kind) => match body {
                Ok(FetchBody::Transfer { body }) => match (**body).clone() {
                    TransferFetchBody::Preview { preview } => RunnerReply::Preview {
                        op_gen,
                        result: Ok(preview),
                    },
                    TransferFetchBody::Pairings { pairings } => RunnerReply::Pairings {
                        op_gen,
                        result: Ok(pairings),
                    },
                    TransferFetchBody::Suggestions {
                        suggestions,
                        ambiguous,
                    } => RunnerReply::Suggestions {
                        op_gen,
                        result: Ok((suggestions, ambiguous)),
                    },
                    TransferFetchBody::CommonCommits { oids } => RunnerReply::CommonCommits {
                        op_gen,
                        result: Ok(oids),
                    },
                    other => kind.err(op_gen, format!("Unexpected transfer response: {other:?}")),
                },
                Ok(other) => kind.err(op_gen, format!("Unexpected response: {other:?}")),
                Err(e) => kind.err(op_gen, self.unanswered(on, e)),
            },
            Ask::Branches(op_gen) => RunnerReply::Branches {
                op_gen,
                result: match body {
                    Ok(FetchBody::Branches { branches }) => Ok(branches.clone()),
                    Ok(other) => Err(format!("Unexpected branches response: {other:?}")),
                    Err(e) => Err(self.unanswered(on, e)),
                },
            },
            // Without an answer the field stays as it is, for the user to
            // fill in; the server checks the destination again on copying.
            Ask::HostInfo(op_gen) => match body {
                Ok(FetchBody::HostInfo { info }) => RunnerReply::RemoteHome {
                    op_gen,
                    home: info.home.clone(),
                },
                _ => return None,
            },
            Ask::Repos(op_gen) => match body {
                Ok(FetchBody::Repos { repos, roots, .. }) => RunnerReply::RemoteRoot {
                    op_gen,
                    root: new_project_root(repos, roots),
                },
                _ => return None,
            },
            Ask::Dest(op_gen, path) => match body {
                Ok(FetchBody::ValidateCheckout { result }) => RunnerReply::DestChecked {
                    op_gen,
                    path,
                    found: result.clone(),
                },
                _ => return None,
            },
        })
    }

    /// An action's result; the reply, if it was one of ours.
    pub fn acked(&mut self, id: ActionId, result: &ActResult) -> Option<RunnerReply> {
        let (on, op_gen, purpose) = self.acts.remove(&id)?;
        let outcome = match result {
            ActResult::Done { created, .. } => match created {
                Some(Created::Transfer { result }) => match (**result).clone() {
                    TransferCreated::Pairing { pairing } => Ok(ActionOutcome::Pairing(pairing)),
                    TransferCreated::Prepared { record, manifest } => {
                        Ok(ActionOutcome::Prepared { record, manifest })
                    }
                    TransferCreated::Updated { record, .. } => Ok(ActionOutcome::Updated(record)),
                    _ if purpose == ActionPurpose::Discard => Ok(ActionOutcome::Empty),
                    other => Err(TransferFailure::Transport(format!(
                        "Unexpected transfer result: {other:?}"
                    ))),
                },
                None if purpose == ActionPurpose::Discard => Ok(ActionOutcome::Empty),
                other => Err(TransferFailure::Transport(format!(
                    "Unexpected action result: {other:?}"
                ))),
            },
            ActResult::Rejected { reason } => Err(classify_rejection(reason)),
        };
        Some(RunnerReply::ActionCompleted {
            op_gen,
            purpose,
            result: outcome.map_err(|f| self.explained(f, on)),
        })
    }

    /// What the threads found since.
    pub fn take(&mut self) -> Vec<RunnerReply> {
        self.rx.try_iter().collect()
    }

    /// Runs `work` on a thread, its reply for the machine, waking the loop.
    fn spawn(&self, ctx: &Ctx, work: impl FnOnce(&dyn Fn(RunnerReply)) + Send + 'static) {
        let tx = self.tx.clone();
        let waker = ctx.env.waker.clone();
        std::thread::Builder::new()
            .name("rampant-tui-transfer".into())
            .spawn(move || {
                let send = |reply| {
                    let _ = tx.send(reply);
                    waker.wake();
                };
                work(&send);
            })
            .expect("spawn a transfer's thread");
    }

    /// Carries out `effects`; returns what the sheet does itself.
    pub fn run(&mut self, effects: Vec<Effect>, ctx: &Ctx, out: &mut Out) -> Vec<Done> {
        let mut done = Vec::new();
        for effect in effects {
            match effect {
                Effect::FetchLocal { op_gen, query } => {
                    let ask = Ask::Transfer(op_gen, FetchKind::of(&query));
                    let req = FetchReq::Transfer {
                        query: Box::new(query),
                    };
                    self.fetch(On::Here, req, ask, out);
                }
                Effect::FetchRemote { op_gen, query, .. } => {
                    let ask = Ask::Transfer(op_gen, FetchKind::of(&query));
                    let req = FetchReq::Transfer {
                        query: Box::new(query),
                    };
                    self.fetch(On::Server, req, ask, out);
                }
                Effect::FetchRemoteRoot { op_gen, .. } => {
                    self.fetch(
                        On::Server,
                        FetchReq::HostInfo {},
                        Ask::HostInfo(op_gen),
                        out,
                    );
                    self.fetch(On::Server, FetchReq::Repos {}, Ask::Repos(op_gen), out);
                }
                Effect::CheckRemoteDest { op_gen, path, .. } => {
                    let req = FetchReq::ValidateCheckout { path: path.clone() };
                    self.fetch(On::Server, req, Ask::Dest(op_gen, path), out);
                }
                Effect::FetchRemoteBranches {
                    op_gen, project, ..
                } => {
                    let req = FetchReq::Branches { project };
                    self.fetch(On::Server, req, Ask::Branches(op_gen), out);
                }
                Effect::FetchLocalBranches { op_gen, project } => {
                    let req = FetchReq::Branches { project };
                    self.fetch(On::Here, req, Ask::Branches(op_gen), out);
                }
                Effect::MeasureLocalRepoSize { op_gen, path } => {
                    self.spawn(ctx, move |send| {
                        let bytes = git_objects_size(&path);
                        send(RunnerReply::RepoSize { op_gen, bytes });
                    });
                }
                Effect::ListLocalCandidateCommits {
                    op_gen,
                    path,
                    fallback_head,
                } => {
                    self.spawn(ctx, move |send| {
                        let candidates = list_local_candidate_commits(&path, &fallback_head);
                        send(RunnerReply::CandidateCommits { op_gen, candidates });
                    });
                }
                Effect::ActLocal {
                    op_gen,
                    purpose,
                    action,
                } => self.act(On::Here, op_gen, purpose, action, out),
                Effect::ActRemote {
                    op_gen,
                    purpose,
                    action,
                    ..
                } => self.act(On::Server, op_gen, purpose, action, out),
                Effect::UploadBundle {
                    op_gen,
                    transfer_id,
                    expected_bytes,
                    expected_sha256,
                    max_bytes,
                    ..
                } => match self.bundle_path(ctx, &transfer_id) {
                    Ok((ssh, path)) => {
                        let cancel = self.cancel.clone();
                        self.bundle(ctx, op_gen, On::Server, move |progress| {
                            run_upload_bundle(
                                &ssh,
                                &transfer_id.0,
                                &path,
                                expected_bytes,
                                &expected_sha256,
                                max_bytes,
                                cancel,
                                progress,
                            )
                        });
                    }
                    Err(why) => done.push(Done::Reply(Box::new(self.unsent(op_gen, why)))),
                },
                Effect::DownloadBundle {
                    op_gen,
                    transfer_id,
                    transfer_kind,
                    max_bytes,
                    ..
                } => match self.bundle_path(ctx, &transfer_id) {
                    Ok((ssh, path)) => {
                        let cancel = self.cancel.clone();
                        self.bundle(ctx, op_gen, On::Here, move |progress| {
                            run_download_bundle(
                                &ssh,
                                &transfer_id.0,
                                &transfer_kind,
                                &path,
                                max_bytes,
                                cancel,
                                progress,
                            )
                        });
                    }
                    Err(why) => done.push(Done::Reply(Box::new(self.unsent(op_gen, why)))),
                },
                Effect::CancelTransfer { host, transfer_id } => {
                    self.cancel.store(true, Ordering::Release);
                    let action = Action::Transfer {
                        action: Box::new(TransferAction::Cancel { transfer_id }),
                    };
                    match host.is_local() {
                        true => {
                            out.act(action);
                        }
                        false => out.effect(AppEffect::Remote(HostEffect::Act {
                            server: self.server.clone(),
                            id: rampant_client::new_action_id(),
                            action,
                        })),
                    }
                }
                other => done.push(Done::Other(Box::new(other))),
            }
        }
        done
    }

    /// A bundle that couldn't go.
    fn unsent(&self, op_gen: u64, why: String) -> RunnerReply {
        RunnerReply::BundleFinished {
            op_gen,
            result: Err(self.explained(TransferFailure::Transport(why), On::Server)),
        }
    }

    /// The server's SSH settings and where the transfer's bundle is kept
    /// here.
    fn bundle_path(
        &self,
        ctx: &Ctx,
        transfer: &rampant_protocol::TransferId,
    ) -> Result<(rampant_client::ssh::SshConfig, PathBuf), String> {
        let info = (ctx.env.hosts.get(&self.server))
            .ok_or_else(|| "The server is no longer registered.".to_owned())?;
        let paths = (ctx.env.paths.as_ref())
            .ok_or_else(|| "No channel folder here to keep the copy in.".to_owned())?;
        Ok((
            info.record.ssh_config(),
            local_staging_bundle_path(&paths.data_dir, transfer),
        ))
    }

    /// Sends or fetches a bundle on a thread, passing its progress on;
    /// a cancelled one says nothing more.
    fn bundle(
        &self,
        ctx: &Ctx,
        op_gen: u64,
        on: On,
        run: impl FnOnce(&mut dyn FnMut(u64)) -> Result<(), String> + Send + 'static,
    ) {
        let cancel = self.cancel.clone();
        let machines = (self.name(on).to_owned(), self.names.1.clone());
        self.spawn(ctx, move |send| {
            // A few times a second, not on every block.
            let mut last: Option<std::time::Instant> = None;
            let mut progress = |bytes| {
                let due =
                    last.is_none_or(|at| at.elapsed() >= std::time::Duration::from_millis(80));
                if due && !cancel.load(Ordering::Acquire) {
                    last = Some(std::time::Instant::now());
                    send(RunnerReply::BundleProgress { op_gen, bytes });
                }
            };
            let result = run(&mut progress).map_err(|why| {
                TransferFailure::Transport(why).explained(&Machines {
                    on: &machines.0,
                    server: &machines.1,
                })
            });
            if !cancel.load(Ordering::Acquire) {
                send(RunnerReply::BundleFinished { op_gen, result });
            }
        });
    }
}
