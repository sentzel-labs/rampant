//! What the panel does to the branch, as the GUI's `changes::acting`:
//! discard a file, a hunk or everything uncommitted (and undo it), push,
//! create a branch at a detached HEAD, continue or stop a stopped rebase,
//! put back changes a rebase set aside, and ask the agent to commit or to
//! resolve a conflict. rampantd does the writes ([`GitAct`]), each naming
//! the state the user saw ([`ChangesView::seen`]); what is said when one
//! ends is the GUI's.

use std::collections::HashMap;
use std::rc::Rc;

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, Created, Discard, GitAct, GitDone, GitRefused, Rejection, Returned,
    SeenFile, SeenRemote, SendMode,
};
use rampant_view::actions::draft::describe;
use rampant_view::changes::acting::{
    Blocked, COMMIT_PROMPT, Doing, GitUndo, HALF_UNDONE, Source, lowered, rebased, resolve_prompt,
};
use rampant_view::changes::timeline::{detached, dirty, own_total};
use rampant_view::paths::{basename, one_line};

use rampant_core::fmt::plural;

use super::{Bar, ChangesView};
use crate::pickers::input::Input;
use crate::status::Tone;
use crate::views::{Ctx, Out};

/// A write or a request the panel offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    AskCommit,
    AskResolve,
    Push,
    DiscardAll,
    DiscardFile(usize),
    DiscardHunk(usize, usize),
    Undo(GitUndo),
    Continue,
    Abort,
    PutBack { rebase: ActionId, conflicts: bool },
    NameBranch,
    Whitespace,
    Tests,
    Refresh,
}

/// An entry of the menu of what can be done: what it says, its key, and
/// why it can't be done now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub label: String,
    pub key: &'static str,
    pub blocked: Option<String>,
    pub what: Do,
}

/// What a push would do.
struct PushOffer {
    to: SeenRemote,
    commits: usize,
    replace: bool,
    blocked: Option<Blocked>,
    tip: String,
}

#[derive(Default)]
pub(super) struct Acting {
    /// What is under way, one at a time.
    doing: Option<(ActionId, Doing)>,
    /// What was said of what was done and can be undone.
    said: HashMap<ActionId, String>,
    /// The files in which changes set aside conflict, by their rebase.
    clashes: HashMap<ActionId, Vec<String>>,
    /// What to say of the rebase carried on, once rampantd tells how to
    /// undo it.
    finished: Option<String>,
    /// Asks sent to the agent that aren't acknowledged, and what to say
    /// if refused.
    asks: HashMap<ActionId, String>,
}

impl ChangesView {
    /// The agent at work in the worktree, by name.
    fn at_work(&self, ctx: &Ctx) -> Option<&'static str> {
        (self.chats(ctx).into_iter())
            .find(|s| matches!(s.status, rampant_protocol::SessionStatus::Working {}))
            .map(|s| s.harness.display_name())
    }

    /// Why nothing at all can be done now.
    fn held_up(&self, ctx: &Ctx) -> Option<Blocked> {
        if !ctx.sync.state().connected() {
            return Some(Blocked {
                short: "not connected".into(),
                tip: "Rampant isn't connected to rampantd".into(),
            });
        }
        if let Some((_, doing)) = &self.acting.doing {
            let what = doing.says().to_owned();
            return Some(Blocked {
                tip: format!("Wait: {what}"),
                short: what,
            });
        }
        self.seen().is_none().then(|| Blocked {
            short: "reading".into(),
            tip: "The changes are still being read".into(),
        })
    }

    /// Why the files can't be written now.
    fn blocked(&self, ctx: &Ctx) -> Option<Blocked> {
        self.held_up(ctx).or_else(|| {
            self.at_work(ctx).map(|name| Blocked {
                short: format!("{name} is working"),
                tip: format!("{name} is working. Try again when the turn ends"),
            })
        })
    }

    fn in_rebase(&self) -> bool {
        (self.history.as_ref()).is_some_and(|h| h.rebase.is_some())
    }

    /// The files shown are the uncommitted ones, which can be discarded.
    pub(super) fn discards(&self) -> bool {
        self.scope == (rampant_protocol::ChangeScope::Uncommitted {})
            && !self.in_rebase()
            && !self.files().is_empty()
    }

    /// Why the file at `index` can't be discarded now.
    fn discard_blocked(&self, ctx: &Ctx, index: usize) -> Option<Blocked> {
        self.blocked(ctx).or_else(|| {
            let path = &self.files().get(index)?.path;
            let seen = self.reads.listing_seen.as_ref()?;
            (seen.omitted > 0 && !seen.files.iter().any(|f| f.path == *path)).then(|| Blocked {
                short: "too many files".into(),
                tip: "Too many files changed to discard this one".into(),
            })
        })
    }

    /// The patch of the file at `index`, if its hunks can be discarded one
    /// by one: only a file that was there before has any to keep.
    pub(super) fn hunks_of(&self, index: usize) -> Option<&Rc<Source>> {
        let file = self.files().get(index).filter(|_| self.discards())?;
        match self.patches.get(&file.path) {
            Some(super::rows::Patch::Ready { source, .. }) if matches!(file.status, 'M' | 'R') => {
                source.as_ref().filter(|s| !s.hunks.is_empty())
            }
            _ => None,
        }
    }

    /// The latest thing that can be undone.
    pub(super) fn undoable(&self) -> Option<GitUndo> {
        let state = self.reads.state.as_ref()?;
        let discard = state.discard.map(|id| (id, false));
        let rebase = state.rebase.map(|id| (id, true));
        let (id, rebase) = discard.into_iter().chain(rebase).max()?;
        let said = (self.acting.said.get(&id).cloned()).unwrap_or_else(|| match rebase {
            true => "The last rebase".into(),
            false => "The last discard".into(),
        });
        Some(GitUndo {
            worktree: self.worktree.clone(),
            id,
            rebase,
            said,
        })
    }

    /// The agent asked for things, by name.
    fn helper(&self, ctx: &Ctx) -> &'static str {
        self.goes(ctx)
            .map_or("the agent", |s| s.harness.display_name())
    }

    /// What there is to push, none while a rebase is stopped or HEAD is on
    /// no branch.
    fn push_offer(&self, ctx: &Ctx) -> Option<PushOffer> {
        let history = self.history.as_ref()?;
        let branch = history.branch.clone()?;
        if history.rebase.is_some() {
            return None;
        }
        let blocked = self.held_up(ctx);
        let Some(remote) = &history.remote else {
            let remote = self.reads.state.as_ref()?.first_remote.clone()?;
            let commits = history.base.as_ref().map_or(0, |_| own_total(history));
            return (commits > 0).then(|| PushOffer {
                tip: format!("Push {} to {remote}", plural(commits, "commit", "commits")),
                to: SeenRemote {
                    remote,
                    branch,
                    commit: None,
                },
                commits,
                replace: false,
                blocked,
            });
        };
        let to = SeenRemote {
            remote: remote.remote.clone(),
            branch: remote.branch.clone(),
            commit: Some(remote.commit.clone()),
        };
        let commits = remote.ahead as usize;
        if remote.rewritten {
            return Some(PushOffer {
                to,
                commits,
                replace: true,
                blocked,
                tip: "Replace the pushed commits".into(),
            });
        }
        let behind = (remote.behind > 0).then(|| Blocked {
            short: "behind".into(),
            tip: format!(
                "{}/{} has {} this branch lacks",
                remote.remote,
                remote.branch,
                plural(remote.behind as usize, "commit", "commits")
            ),
        });
        (commits > 0).then(|| PushOffer {
            tip: format!(
                "Push {} to {}",
                plural(commits, "commit", "commits"),
                remote.remote
            ),
            to,
            commits,
            replace: false,
            blocked: blocked.or(behind),
        })
    }

    /// What can be done now, for the menu, with why not where it can't.
    pub(super) fn offers(&self, ctx: &Ctx) -> Vec<Offer> {
        let mut offers = Vec::new();
        let why = |b: Option<Blocked>| b.map(|b| b.short);
        let history = self.history.as_ref();
        if let Some(history) = history.filter(|h| dirty(h) && h.rebase.is_none()) {
            let files = history.uncommitted.map_or(0, |u| u.files as usize);
            let files = plural(files, "file", "files");
            let blocked = match self.goes(ctx) {
                None => Some("no agent here".to_owned()),
                Some(_) => why(self.held_up(ctx)).filter(|_| !ctx.sync.state().connected()),
            };
            offers.push(Offer {
                label: format!("Ask {} to commit {files}", self.helper(ctx)),
                key: "c",
                blocked,
                what: Do::AskCommit,
            });
        }
        if let Some(push) = self.push_offer(ctx) {
            offers.push(Offer {
                label: push.tip,
                key: "P",
                blocked: why(push.blocked),
                what: Do::Push,
            });
        }
        if let Some(rebase) = history.and_then(|h| h.rebase.as_ref()) {
            let conflicts = rebase.conflicts.iter().any(|c| !c.resolved);
            offers.push(Offer {
                label: "Continue the rebase".into(),
                key: "",
                blocked: why(self.blocked(ctx))
                    .or_else(|| conflicts.then(|| "files in conflict".to_owned())),
                what: Do::Continue,
            });
            offers.push(Offer {
                label: "Stop the rebase".into(),
                key: "",
                blocked: why(self.blocked(ctx)),
                what: Do::Abort,
            });
            if conflicts {
                offers.push(Offer {
                    label: format!("Ask {} to resolve the conflicts", self.helper(ctx)),
                    key: "",
                    blocked: self.goes(ctx).is_none().then(|| "no agent here".to_owned()),
                    what: Do::AskResolve,
                });
            }
        }
        if let Some(aside) = self.reads.state.as_ref().and_then(|s| s.set_aside.first()) {
            let clash = self.acting.clashes.get(&aside.rebase);
            offers.push(Offer {
                label: match clash {
                    Some(files) => format!(
                        "Put back the changes set aside, with conflicts in {}",
                        listed_names(files)
                    ),
                    None => "Put back the changes set aside".into(),
                },
                key: "",
                blocked: why(self.blocked(ctx)),
                what: Do::PutBack {
                    rebase: aside.rebase,
                    conflicts: clash.is_some(),
                },
            });
        }
        if history.is_some_and(detached) {
            offers.push(Offer {
                label: "Create branch…".into(),
                key: "",
                blocked: why(self.held_up(ctx)),
                what: Do::NameBranch,
            });
        }
        if let Some(index) = self.selected.filter(|_| self.discards()) {
            let name = one_line(basename(&self.files()[index].path)).into_owned();
            offers.push(Offer {
                label: format!("Discard changes to {name}"),
                key: "D",
                blocked: why(self.discard_blocked(ctx, index)),
                what: Do::DiscardFile(index),
            });
        }
        if history.is_some_and(|h| dirty(h) && h.rebase.is_none()) {
            offers.push(Offer {
                label: "Discard all uncommitted".into(),
                key: "",
                blocked: why(self.blocked(ctx)),
                what: Do::DiscardAll,
            });
        }
        if let Some(undo) = self.undoable() {
            offers.push(Offer {
                label: format!("Undo: {}", lowered(&undo.said)),
                key: "U",
                blocked: why(self.blocked(ctx)),
                what: Do::Undo(undo),
            });
        }
        offers.push(Offer {
            label: match self.ignore_whitespace {
                true => "Show whitespace changes".into(),
                false => "Hide whitespace changes".into(),
            },
            key: "w",
            blocked: None,
            what: Do::Whitespace,
        });
        offers.push(Offer {
            label: match self.hide_tests {
                true => "Show test files".into(),
                false => "Hide test files".into(),
            },
            key: "T",
            blocked: None,
            what: Do::Tests,
        });
        offers.push(Offer {
            label: "Read the changes again".into(),
            key: "r",
            blocked: None,
            what: Do::Refresh,
        });
        offers
    }

    /// Does `what`, asking first where a write takes something away.
    pub(super) fn run(&mut self, ctx: &Ctx, what: Do, out: &mut Out) {
        let question = match &what {
            Do::DiscardFile(index) => (self.files().get(*index))
                .map(|f| format!("Discard changes to {}?", one_line(basename(&f.path)))),
            Do::DiscardHunk(index, k) => {
                let name = self.hunks_of(*index).map(|s| s.name(*k));
                name.map(|name| format!("Discard this part ({name})?"))
            }
            Do::DiscardAll => Some("Discard all uncommitted changes?".into()),
            Do::Abort => Some("Stop the rebase and put the branch back as it was?".into()),
            _ => None,
        };
        match question {
            Some(question) => self.bar = Some(Bar::Confirm(question, what)),
            None => self.confirmed(ctx, what, out),
        }
    }

    /// Does `what`, the user having said yes where it was asked.
    pub(super) fn confirmed(&mut self, ctx: &Ctx, what: Do, out: &mut Out) {
        match what {
            Do::AskCommit => self.ask_to_commit(ctx, out),
            Do::AskResolve => self.ask_to_resolve(ctx, out),
            Do::Push => self.push_branch(ctx, out),
            Do::DiscardAll => self.discard_all(ctx, out),
            Do::DiscardFile(index) => self.discard_file(ctx, index, out),
            Do::DiscardHunk(index, k) => self.discard_hunk(ctx, index, k, out),
            Do::Undo(undo) => {
                if self.blocked(ctx).is_none() {
                    let act = match undo.rebase {
                        true => GitAct::UndoRebase { rebase: undo.id },
                        false => GitAct::UndoDiscard { discard: undo.id },
                    };
                    self.act(act, Doing::Undo(undo), out);
                }
            }
            Do::Continue => {
                let onto = (self.history.as_ref())
                    .and_then(|h| h.base.as_ref())
                    .map_or("the base", |b| b.name.as_str())
                    .to_owned();
                if let Some(version) = self.seen().map(|s| s.version.clone())
                    && self.blocked(ctx).is_none()
                {
                    self.act(
                        GitAct::ContinueRebase { version },
                        Doing::Continue { onto },
                        out,
                    );
                }
            }
            Do::Abort => {
                if let Some(version) = self.seen().map(|s| s.version.clone())
                    && self.blocked(ctx).is_none()
                {
                    self.act(GitAct::AbortRebase { version }, Doing::Abort, out);
                }
            }
            Do::PutBack { rebase, conflicts } => {
                if self.blocked(ctx).is_none() {
                    let act = GitAct::PutBack { rebase, conflicts };
                    self.act(act, Doing::PutBack { rebase }, out);
                }
            }
            Do::NameBranch => self.bar = Some(Bar::Naming(Input::default())),
            Do::Whitespace => {
                self.ignore_whitespace = !self.ignore_whitespace;
                self.patches.clear();
                self.refresh(out);
            }
            Do::Tests => {
                self.hide_tests = !self.hide_tests;
                self.retree();
                self.want_selected(out);
            }
            Do::Refresh => self.refresh(out),
        }
    }

    fn act(&mut self, act: GitAct, doing: Doing, out: &mut Out) {
        if self.acting.doing.is_some() {
            return;
        }
        let id = out.act(Action::Git {
            worktree: self.worktree.clone(),
            act,
        });
        self.acting.doing = Some((id, doing));
    }

    fn discard_file(&mut self, ctx: &Ctx, index: usize, out: &mut Out) {
        if !self.discards() || self.discard_blocked(ctx, index).is_some() {
            return;
        }
        let Some(seen) = self.reads.listing_seen.clone() else {
            return;
        };
        let file = &self.files()[index];
        let path = file.path.clone();
        let moved = file.old_path.as_deref().filter(|_| file.status == 'R');
        let files: Option<Vec<SeenFile>> = ([Some(path.as_str()), moved].into_iter().flatten())
            .map(|path| seen.files.iter().find(|f| f.path == path).cloned())
            .collect();
        let doing = Doing::Discard {
            said: format!("Discarded {}", one_line(basename(&path))),
        };
        match files {
            Some(files) => self.discard(&seen, Discard::Files { files }, doing, out),
            None => self.outdated(&doing, &path, out),
        }
    }

    fn discard_hunk(&mut self, ctx: &Ctx, index: usize, k: usize, out: &mut Out) {
        let Some(source) = self.hunks_of(index).cloned() else {
            return;
        };
        if source.cut && k + 1 == source.hunks.len() {
            out.message(
                Tone::Bad,
                "It is too long to show whole. Discard the file instead",
            );
            return;
        }
        if self.discard_blocked(ctx, index).is_some() {
            return;
        }
        let file = &self.files()[index];
        let (path, old_path) = (file.path.clone(), file.old_path.clone());
        let doing = Doing::Discard {
            said: format!("Discarded part of {}", one_line(basename(&path))),
        };
        let seen = source.seen.as_ref();
        let known = seen.and_then(|s| s.files.iter().find(|f| f.path == path));
        let (Some(seen), Some(file), Some(hunk)) = (seen, known, source.hunks.get(k)) else {
            return self.outdated(&doing, &path, out);
        };
        let what = Discard::Hunk {
            file: file.clone(),
            old_path,
            hunk: hunk.clone(),
        };
        let seen = seen.clone();
        self.discard(&seen, what, doing, out);
    }

    fn discard_all(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.in_rebase() || self.blocked(ctx).is_some() {
            return;
        }
        let Some(seen) = self.seen().cloned() else {
            return;
        };
        let files = (self.history.as_ref())
            .and_then(|h| h.uncommitted)
            .map_or(0, |u| u.files as usize);
        let doing = Doing::Discard {
            said: format!("Discarded {}", plural(files, "file", "files")),
        };
        let what = Discard::All {
            version: seen.version.clone(),
        };
        self.discard(&seen, what, doing, out);
    }

    fn discard(
        &mut self,
        seen: &rampant_protocol::GitState,
        what: Discard,
        doing: Doing,
        out: &mut Out,
    ) {
        let act = GitAct::Discard {
            head: seen.head.clone(),
            branch: seen.branch.clone(),
            what,
        };
        self.act(act, doing, out);
    }

    fn push_branch(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(offer) = self.push_offer(ctx).filter(|o| o.blocked.is_none()) else {
            return;
        };
        let history = self.history.as_ref();
        let Some((branch, head)) = history.and_then(|h| Some((h.branch.clone()?, h.head.clone()?)))
        else {
            return;
        };
        let act = GitAct::Push {
            branch,
            head,
            to: offer.to,
            replace: offer.replace,
        };
        let doing = Doing::Push {
            commits: offer.commits,
            replace: offer.replace,
        };
        self.act(act, doing, out);
    }

    /// Creates branch `name` at the detached HEAD.
    pub(super) fn create_branch(&mut self, ctx: &Ctx, name: String, out: &mut Out) {
        let name = name.trim().to_owned();
        let head = self.history.as_ref().and_then(|h| h.head.clone());
        let (Some(head), false) = (head, name.is_empty()) else {
            return;
        };
        if self.held_up(ctx).is_none() {
            self.act(GitAct::CreateBranch { name, head }, Doing::Branch, out);
        }
    }

    /// Asks the agent comments go to to commit what is uncommitted.
    pub(super) fn ask_to_commit(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(history) = self.history.as_ref() else {
            return;
        };
        let files = history.uncommitted.map_or(0, |u| u.files as usize);
        if files == 0 || history.rebase.is_some() || self.acting.doing.is_some() {
            out.message(Tone::Plain, "Nothing is uncommitted");
            return;
        }
        let Some(to) = self.goes(ctx) else {
            out.message(Tone::Bad, "No agent works in this worktree to commit");
            return;
        };
        let (session, title, agent) = (to.id, to.title.clone(), to.harness.display_name());
        if !ctx.sync.state().connected() {
            out.message(Tone::Bad, format!("“{title}” can't be asked now."));
            return;
        }
        let id = out.act(send(session, COMMIT_PROMPT.to_owned()));
        self.acting
            .asks
            .insert(id, format!("“{title}” can't be asked now."));
        out.message(Tone::Good, format!("Asked {agent} to commit"));
    }

    /// Asks the agent to resolve the conflict the rebase stopped at.
    fn ask_to_resolve(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(text) = self.history.as_ref().and_then(resolve_prompt) else {
            return;
        };
        let Some(to) = self.goes(ctx) else {
            return;
        };
        let title = to.title.clone();
        let id = out.act(send(to.id, text));
        self.acting
            .asks
            .insert(id, format!("“{title}” can't be asked now."));
    }

    /// Says that `what` isn't as it was seen, and reads everything again.
    fn outdated(&mut self, doing: &Doing, what: &str, out: &mut Out) {
        let failed = doing.failed();
        out.message(Tone::Bad, format!("{failed}: {what} changed meanwhile."));
        self.refresh(out);
    }

    /// An action's result, if it is one of the panel's writes.
    pub(super) fn acted(&mut self, _ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if let Some(said) = self.acting.asks.remove(&id) {
            if let ActResult::Rejected { reason } = result {
                out.message(Tone::Bad, format!("{said} {}", describe(reason)));
            }
            return;
        }
        let Some((_, doing)) = self.acting.doing.take_if(|(d, _)| *d == id) else {
            return;
        };
        match result {
            ActResult::Done { created, .. } => self.done(id, doing, created.clone(), out),
            ActResult::Rejected { reason } => self.refused(&doing, reason, out),
        }
        self.refresh(out);
    }

    fn done(&mut self, id: ActionId, doing: Doing, created: Option<Created>, out: &mut Out) {
        let aside = "changes still set aside";
        let mut undoes = false;
        let text = match (doing, created) {
            (Doing::Discard { said }, _) => {
                self.acting.said.insert(id, said.clone());
                undoes = true;
                said
            }
            (Doing::Undo(undone), created) => {
                self.acting.said.remove(&undone.id);
                self.acting.clashes.remove(&undone.id);
                if let Some(Created::Git(GitDone::RebaseUndone {
                    set_aside: Some(_), ..
                })) = created
                {
                    out.message(Tone::Bad, HALF_UNDONE);
                    return;
                }
                format!("Undone: {}", lowered(&undone.said))
            }
            (
                Doing::PutBack { rebase },
                Some(Created::Git(GitDone::PutBack { files, conflicts })),
            ) => {
                self.acting.clashes.remove(&rebase);
                match conflicts.is_empty() {
                    true => format!(
                        "Put back the changes in {}",
                        plural(files as usize, "file", "files")
                    ),
                    false => format!(
                        "Put the changes back, in conflict in {}",
                        listed_names(&conflicts)
                    ),
                }
            }
            (
                Doing::Continue { onto },
                Some(Created::Rebased {
                    commits, set_aside, ..
                }),
            ) => {
                self.note_clash(set_aside.as_deref());
                // Its undo is told with the state read next.
                let mut said = rebased(commits, &onto);
                if matches!(set_aside.as_deref(), Some(Returned::Kept { .. })) {
                    said = format!("{said}, {aside}");
                }
                self.acting.finished = Some(said);
                return;
            }
            (
                Doing::Abort,
                Some(Created::Git(GitDone::RebaseAborted {
                    branch, set_aside, ..
                })),
            ) => {
                self.note_clash(set_aside.as_deref());
                let branch = branch.unwrap_or_else(|| "The branch".into());
                match set_aside.as_deref() {
                    Some(Returned::Kept { .. }) => format!("Stopped the rebase, {aside}"),
                    _ => format!("Stopped the rebase. {branch} is as it was"),
                }
            }
            (Doing::Push { replace: true, .. }, _) => "Replaced the pushed commits".into(),
            (Doing::Push { commits, .. }, _) => {
                format!("Pushed {}", plural(commits, "commit", "commits"))
            }
            (Doing::Branch, Some(Created::Git(GitDone::BranchCreated { name }))) => {
                self.bar = None;
                format!("Created {name}")
            }
            _ => return,
        };
        let text = match undoes {
            true => format!("{text} · ⇧U undoes"),
            false => text,
        };
        out.message(Tone::Good, text);
    }

    fn note_clash(&mut self, kept: Option<&Returned>) {
        let rebase = self.reads.state.as_ref().and_then(|s| s.set_aside.first());
        if let (Some(aside), Some(Returned::Kept { conflicts, .. })) = (rebase, kept)
            && !conflicts.is_empty()
        {
            self.acting.clashes.insert(aside.rebase, conflicts.clone());
        }
    }

    fn refused(&mut self, doing: &Doing, reason: &Rejection, out: &mut Out) {
        match (doing, reason) {
            // The panel shows where it stopped.
            (Doing::Continue { .. }, Rejection::RebaseStopped { .. }) => {}
            (Doing::PutBack { rebase }, Rejection::Git(GitRefused::Conflicts { files })) => {
                self.acting.clashes.insert(*rebase, files.clone());
                out.message(
                    Tone::Bad,
                    format!(
                        "The changes set aside conflict in {}: “Put back” again marks the conflicts",
                        listed_names(files)
                    ),
                );
            }
            _ => {
                let failed = doing.failed();
                out.message(
                    Tone::Bad,
                    format!("{failed}: {}.", describe(reason).trim_end_matches('.')),
                );
            }
        }
    }

    /// Says the rebase carried on is done, now that how to undo it is told.
    pub(super) fn say_finished(&mut self, out: &mut Out) {
        let Some(said) = self.acting.finished.take() else {
            return;
        };
        if let Some(id) = self.reads.state.as_ref().and_then(|s| s.rebase) {
            self.acting.said.insert(id, said.clone());
            return out.message(Tone::Good, format!("{said} · ⇧U undoes"));
        }
        out.message(Tone::Good, said);
    }

    /// What is under way, as the header says it.
    pub(super) fn under_way(&self) -> Option<&'static str> {
        self.acting.doing.as_ref().map(|(_, d)| d.says())
    }
}

/// `text` sent to `session`, queued after its turn, as the GUI's
/// `send_text` sends comments and asks.
fn send(session: rampant_model::SessionId, text: String) -> Action {
    Action::Send {
        session,
        text,
        attachments: Vec::new(),
        mode: SendMode::Queue,
        consumes_draft_rev: None,
        from: None,
        no_report: false,
    }
}

/// A few of `paths` by name, and how many more there are.
fn listed_names(paths: &[String]) -> String {
    const NAMED: usize = 3;
    let names: Vec<_> = (paths.iter().take(NAMED))
        .map(|p| one_line(basename(p)))
        .collect();
    match paths.len().saturating_sub(NAMED) {
        0 => names.join(", "),
        more => format!("{} and {more} more", names.join(", ")),
    }
}
