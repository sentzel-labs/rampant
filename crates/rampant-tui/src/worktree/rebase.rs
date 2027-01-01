//! Rebase a worktree onto its base, merge it into its base and update
//! the main checkout: what blocks each,
//! the action, and what its result says. A merge that has to rebase under
//! an agent at work asks first ("Rebase and merge"); an update refused for
//! an agent at work offers "Update anyway".

use std::time::{Duration, Instant};

use rampant_protocol::{
    ActResult, Action, BusyReason, Created, GitAct, GitDone, Rejection, SessionStatus, WorktreeRef,
};
use rampant_view::shell::rebase::{BranchBusy, rebased as rebased_text, stopped};

use super::sheet::Ask;
use super::{Do, Pending, couldnt, label};
use crate::app::App;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// How soon after the merge was asked a refusal for an agent at work
/// opens its question at once; later it is only said.
const ASK_AT_ONCE: Duration = Duration::from_secs(3);

/// How many conflicting files a message names.
const NAMED: usize = 3;

/// Why `worktree`'s branch can't be rebased or merged (`main` and
/// `detached` say why for each), if it can't, before anything is busy.
fn branch_blocked(
    app: &App,
    worktree: Option<&WorktreeRef>,
    main: &str,
    detached: &str,
) -> Option<String> {
    let Some(worktree) = worktree else {
        return Some("Not in a git worktree.".into());
    };
    let Some((_, group)) = app.sidebar.model.worktree(worktree) else {
        return Some("The selected worktree is no longer listed.".into());
    };
    if group.folder {
        return Some("A folder project's folder isn't a git worktree.".into());
    }
    if group.main {
        return Some(main.into());
    }
    if group.detached {
        return Some(detached.into());
    }
    None
}

/// What keeps `worktree`'s branch busy, if anything.
pub fn branch_busy(app: &App, worktree: &WorktreeRef) -> Option<BranchBusy> {
    if let Some(busy) = app.shell.work.busy(worktree) {
        return Some(busy);
    }
    let (_, group) = app.sidebar.model.worktree(worktree)?;
    (group.agents.iter())
        .any(|a| {
            matches!(
                a.status,
                SessionStatus::Working {} | SessionStatus::Blocked {}
            )
        })
        .then_some(BranchBusy::Turn)
}

/// Why the worktree can't be rebased now, if it can't.
pub fn rebase_blocked(app: &App, worktree: Option<&WorktreeRef>) -> Option<String> {
    let blocked = branch_blocked(
        app,
        worktree,
        "The main worktree has no base to rebase onto.",
        "HEAD is detached: no branch to rebase.",
    );
    blocked.or_else(|| Some(branch_busy(app, worktree?)?.sentence().to_owned()))
}

/// Why the worktree can't be merged now, if it can't: an agent's turn
/// doesn't stop a merge.
pub fn merge_blocked(app: &App, worktree: Option<&WorktreeRef>) -> Option<String> {
    let blocked = branch_blocked(
        app,
        worktree,
        "The main worktree has no base to merge into.",
        "HEAD is detached: no branch to merge.",
    );
    blocked.or_else(|| {
        let busy = branch_busy(app, worktree?)?;
        busy.stops_merge().then(|| busy.sentence().to_owned())
    })
}

/// Why the worktree can't be merged and removed now, if it can't: an
/// agent's turn stops that too.
pub fn merge_and_remove_blocked(app: &App, worktree: &WorktreeRef) -> Option<String> {
    let blocked = branch_blocked(
        app,
        Some(worktree),
        "The main worktree has no base to merge into.",
        "HEAD is detached: no branch to merge.",
    );
    blocked.or_else(|| Some(branch_busy(app, worktree)?.sentence().to_owned()))
}

pub(super) fn command_rebase(app: &mut App, out: &mut Out) {
    let worktree = app.worktree_target();
    match rebase_blocked(app, worktree.as_ref()) {
        Some(why) => out.message(Tone::Plain, why),
        None => start_rebase(app, worktree.expect("not blocked"), out),
    }
}

pub(super) fn command_merge(app: &mut App, out: &mut Out) {
    let worktree = app.worktree_target();
    match merge_blocked(app, worktree.as_ref()) {
        Some(why) => out.message(Tone::Plain, why),
        None => super::run(
            app,
            Do::Merge {
                worktree: worktree.expect("not blocked"),
                rebase_busy: false,
                allow_flagged: false,
            },
            out,
        ),
    }
}

/// Why the main checkout of `worktree`'s project can't be updated, else
/// it and its branch.
fn update_target(
    app: &App,
    worktree: Option<&WorktreeRef>,
) -> Result<(WorktreeRef, String), String> {
    let project = worktree
        .map(|w| &w.project)
        .ok_or("Not in a git project.")?;
    let main = super::main_of(&app.sidebar.model, project).ok_or("Not in a git project.")?;
    let (_, group) = (app.sidebar.model.worktree(&main)).ok_or("Not in a git project.")?;
    if group.detached {
        return Err("The main checkout is on no branch.".into());
    }
    if group.upstream.is_none() {
        return Err("The main checkout's branch tracks no remote branch.".into());
    }
    if app.shell.work.busy(&main) == Some(BranchBusy::Updating) {
        return Err("It is being updated.".into());
    }
    Ok((main, group.label.clone()))
}

pub(super) fn command_update(app: &mut App, out: &mut Out) {
    let worktree = app.worktree_target();
    match update_target(app, worktree.as_ref()) {
        Ok((main, _)) => start_update(app, main, false, out),
        Err(why) => out.message(Tone::Plain, why),
    }
}

pub(super) fn start_rebase(app: &mut App, worktree: WorktreeRef, out: &mut Out) {
    let label = label(&app.sidebar.model, &worktree);
    out.message(Tone::Busy, format!("Rebasing {label}…"));
    let action = Action::RebaseWorktree {
        worktree: worktree.clone(),
        onto: None,
        from: None,
        set_aside: None,
    };
    app.work_act(action, Pending::Rebase { worktree, label }, out);
}

pub(super) fn start_merge(
    app: &mut App,
    worktree: WorktreeRef,
    rebase_busy: bool,
    allow_flagged: bool,
    out: &mut Out,
) {
    let label = label(&app.sidebar.model, &worktree);
    let action = Action::MergeWorktree {
        wait: false,
        worktree: worktree.clone(),
        into: None,
        rebase: None,
        no_verify: false,
        from: None,
        remove: false,
        rebase_busy,
        allow_flagged,
    };
    out.message(Tone::Busy, format!("Merging {label}…"));
    let pending = Pending::Merge {
        worktree,
        label,
        asked: Instant::now(),
    };
    app.work_act(action, pending, out);
}

pub(super) fn start_update(app: &mut App, worktree: WorktreeRef, busy: bool, out: &mut Out) {
    let Some((_, group)) = app.sidebar.model.worktree(&worktree) else {
        return out.message(Tone::Plain, "Not in a git project.");
    };
    let label = group.label.clone();
    let action = Action::Git {
        worktree: worktree.clone(),
        act: GitAct::Update {
            branch: label.clone(),
            busy,
        },
    };
    app.work_act(action, Pending::Update { worktree, label }, out);
}

/// The files of a conflict, as a message names them.
fn files(conflicts: &[String]) -> String {
    match conflicts.len() {
        0 => String::new(),
        n if n <= NAMED => format!(" in {}", conflicts.join(", ")),
        n => format!(
            " in {} and {} more",
            conflicts[..NAMED].join(", "),
            n - NAMED
        ),
    }
}

/// What a merge that is done says.
pub fn merged_text(branch: &str, into: &str, commits: Option<u64>, rebased: bool) -> String {
    let commits = match commits {
        Some(1) => ", 1 commit".to_owned(),
        Some(n) => format!(", {n} commits"),
        None => String::new(),
    };
    let rebased = match rebased {
        true => format!(" after rebasing it onto {into}"),
        false => String::new(),
    };
    format!("Merged {branch} into {into}{commits}{rebased}.")
}

/// What a merge stopped by a conflict says.
pub fn conflicted(label: &str, into: &str, conflicts: &[String]) -> String {
    let files = files(conflicts);
    format!(
        "Couldn't merge {label}: it conflicts with {into}{files}. Nothing changed. Rebase it \
         onto {into} first and resolve the conflict there, then merge again."
    )
}

/// Who an agent at work is and what it does, as the busy refusals say.
fn who_does(app: &App, reason: &BusyReason, session: rampant_model::SessionId) -> String {
    let who = match app.sidebar.model.agent(session) {
        Some(a) if !a.title.is_empty() => format!("“{}”", a.title),
        _ => "an agent".to_owned(),
    };
    let does = match reason {
        BusyReason::Request {} => "is waiting for your answer",
        _ => "is running a turn",
    };
    format!("{who} {does}")
}

pub(super) fn rebased(
    app: &mut App,
    worktree: &WorktreeRef,
    label: &str,
    id: rampant_model::ActionId,
    result: &ActResult,
    out: &mut Out,
) {
    let _ = app;
    match result {
        // A rebase that moved the branch can be undone from its toast.
        ActResult::Done {
            created:
                Some(Created::Rebased {
                    branch,
                    onto,
                    moved: true,
                    commits,
                    set_aside,
                }),
            ..
        } => {
            let mut text = rebased_text(branch, onto, true, *commits);
            if let Some(rampant_protocol::Returned::Kept { .. }) = set_aside.as_deref() {
                text = format!("{}, changes still set aside.", text.trim_end_matches('.'));
            }
            let offer = crate::shell::toast::Offer::Git {
                worktree: worktree.clone(),
                id,
                rebase: true,
            };
            out.ui(Ui::Toast(text, offer));
        }
        ActResult::Done {
            created:
                Some(Created::Rebased {
                    branch,
                    onto,
                    moved,
                    commits,
                    ..
                }),
            ..
        } => out.message(Tone::Good, rebased_text(branch, onto, *moved, *commits)),
        ActResult::Done { .. } => {}
        ActResult::Rejected {
            reason: Rejection::RebaseStopped {
                onto, conflicts, ..
            },
        } => out.message(Tone::Bad, stopped(label, onto, conflicts)),
        ActResult::Rejected { reason } => out.message(
            Tone::Bad,
            couldnt(&format!("Couldn't rebase {label}"), reason),
        ),
    }
}

pub(super) fn merged(
    app: &mut App,
    worktree: WorktreeRef,
    label: &str,
    asked: Instant,
    now: Instant,
    result: &ActResult,
    out: &mut Out,
) {
    match result {
        ActResult::Done {
            created:
                Some(Created::Merged {
                    branch,
                    into,
                    moved: false,
                    ..
                }),
            ..
        } => out.message(
            Tone::Bad,
            format!(
                "Couldn't merge {label}: nothing to merge: {into} has every commit of {branch}."
            ),
        ),
        ActResult::Done {
            created:
                Some(Created::Merged {
                    branch,
                    into,
                    commits,
                    rebased,
                    ..
                }),
            ..
        } => {
            let text = merged_text(branch, into, *commits, *rebased);
            // The toast's "Remove worktree…": the sheet, which says what
            // goes and lets it be kept.
            out.message(Tone::Good, text);
            let ask = Ask::new(
                format!("Merged {label}"),
                vec![
                    merged_text(branch, into, *commits, *rebased),
                    "Remove the worktree now?".to_owned(),
                ],
                "Remove worktree…",
                Do::Remove {
                    worktree,
                    merge: false,
                },
            );
            out.ui(Ui::Overlay(Box::new(Ask {
                cancel: "Keep it".into(),
                ..ask
            })));
        }
        ActResult::Done { .. } => {}
        ActResult::Rejected {
            reason: Rejection::MergeConflict { into, conflicts },
        } => out.message(Tone::Bad, conflicted(label, into, conflicts)),
        ActResult::Rejected {
            reason:
                Rejection::Busy {
                    reason,
                    agent: Some(agent),
                },
        } if agent.rebase_onto.is_some() => {
            let onto = agent.rebase_onto.clone().unwrap_or_default();
            let busy = who_does(app, reason, agent.session);
            if now.saturating_duration_since(asked) < ASK_AT_ONCE {
                let ask = Ask::new(
                    format!("Merge {label}"),
                    vec![
                        format!("In this worktree, {busy}."),
                        format!(
                            "{onto} has commits {label} lacks, so merging first rebases \
                             {label} onto {onto} under the agent: its commits are rewritten \
                             and files can change while it works."
                        ),
                    ],
                    "Rebase and merge",
                    Do::Merge {
                        worktree,
                        rebase_busy: true,
                        allow_flagged: false,
                    },
                );
                out.ui(Ui::Overlay(Box::new(ask)));
            } else {
                out.message(
                    Tone::Busy,
                    format!("Merging {label} now has to rebase it onto {onto}, but {busy} there."),
                );
            }
        }
        ActResult::Rejected { reason } => out.message(
            Tone::Bad,
            couldnt(&format!("Couldn't merge {label}"), reason),
        ),
    }
}

pub(super) fn updated(
    app: &mut App,
    worktree: WorktreeRef,
    label: &str,
    result: &ActResult,
    out: &mut Out,
) {
    match result {
        ActResult::Done {
            created:
                Some(Created::Git(GitDone::Updated {
                    branch,
                    from,
                    commits,
                })),
            ..
        } => {
            let text = match commits {
                0 => format!("{branch} has every commit of {from}."),
                n => format!(
                    "Updated {branch}, {} from {from}.",
                    rampant_core::fmt::plural(*n as usize, "commit", "commits")
                ),
            };
            out.message(Tone::Good, text);
        }
        ActResult::Done { .. } => {}
        ActResult::Rejected {
            reason:
                Rejection::Busy {
                    reason,
                    agent: Some(agent),
                },
        } => {
            let busy = who_does(app, reason, agent.session);
            let ask = Ask::new(
                format!("Update {label}"),
                vec![format!(
                    "Updating {label} changes files in its checkout, where {busy}."
                )],
                "Update anyway",
                Do::Update {
                    worktree,
                    busy: true,
                },
            );
            out.ui(Ui::Overlay(Box::new(ask)));
        }
        ActResult::Rejected { reason } => out.message(
            Tone::Bad,
            couldnt(&format!("Couldn't update {label}"), reason),
        ),
    }
}
