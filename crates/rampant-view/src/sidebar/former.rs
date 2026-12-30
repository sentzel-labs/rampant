//! Bringing back a former checkout: a worktree removed, or a folder gone
//! or no longer listed, that conversations were left in, as the desktop
//! app's card in the composer's place offers (`rampant-app`'s
//! `shell/former.rs`): recreate it from its branch, restore it from its
//! snapshot, or archive the sessions left there.

use rampant_model::SessionId;
use rampant_protocol::{FormerCheckout, SessionStatus, WorktreeRef};

use super::model::{AgentRow, SidebarModel};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recovery {
    /// Checks the branch out at the checkout's path again.
    Recreate(WorktreeRef, String),
    /// Restores the worktree from its snapshot, by ref.
    Restore(WorktreeRef, String),
    Archive(WorktreeRef, Vec<SessionId>),
}

impl Recovery {
    /// Restoring brings back the snapshot exactly and loses nothing, so it
    /// runs at once. Recreating drops uncommitted files and archiving
    /// hides sessions, so those ask first.
    pub fn asks_first(&self) -> bool {
        !matches!(self, Recovery::Restore(..))
    }

    /// The label of what confirms it.
    pub fn confirm_label(&self) -> &'static str {
        match self {
            Recovery::Recreate(..) => "Recreate",
            Recovery::Restore(..) => "Restore",
            Recovery::Archive(..) => "Archive",
        }
    }

    /// Its button's label, on the checkout `f`.
    pub fn label(&self, f: &FormerCheckout) -> String {
        match self {
            Recovery::Recreate(..) => "Recreate worktree…".to_owned(),
            Recovery::Restore(..) => "Restore worktree".to_owned(),
            Recovery::Archive(_, ids) if ids.len() == 2 && f.sessions.len() == 2 => {
                "Archive both…".to_owned()
            }
            Recovery::Archive(_, ids) => format!("Archive {} sessions…", ids.len()),
        }
    }
}

/// Why rampantd would refuse to archive the session now, as the desktop
/// app's menu says.
pub fn archive_blocker(row: &AgentRow) -> Option<&'static str> {
    if row.open_request.is_some() || row.status == (SessionStatus::Blocked {}) {
        Some("waiting for you")
    } else if row.status == (SessionStatus::Working {}) {
        Some("turn running")
    } else {
        None
    }
}

/// The former checkout at `at`, as its project lists it.
pub fn find<'a>(model: &'a SidebarModel, at: &WorktreeRef) -> Option<&'a FormerCheckout> {
    let project = model.projects.iter().find(|p| p.id == at.project)?;
    project.former.iter().find(|f| f.path == at.path)
}

/// What can be done about the former checkout `f` at `at`, while rampantd
/// takes actions (`can_act`): bring it back, then archive the sessions
/// left there, if more than one can be.
pub fn options(
    model: &SidebarModel,
    at: &WorktreeRef,
    f: &FormerCheckout,
    can_act: bool,
) -> Vec<Recovery> {
    if f.available || !can_act {
        return vec![];
    }
    let mut options = vec![];
    if f.can_recreate
        && let Some(branch) = &f.branch
    {
        options.push(Recovery::Recreate(at.clone(), branch.clone()));
    } else if let Some(snapshot) = &f.snapshot {
        options.push(Recovery::Restore(at.clone(), snapshot.clone()));
    }
    let sessions: Vec<_> = (f.sessions.iter().copied())
        .filter(|id| {
            model.agent(*id).is_some_and(|a| {
                !matches!(a.status, SessionStatus::New {})
                    && archive_blocker(a).is_none()
                    && a.project.as_ref() == Some(&at.project)
                    && a.worktree.is_none()
                    && a.disposition.is_none()
                    && a.side_chat_of.is_none()
            })
        })
        .collect();
    if sessions.len() > 1 {
        options.push(Recovery::Archive(at.clone(), sessions));
    }
    options
}

/// What the checkout's card says: a title naming what happened, and what
/// can be done about it, or the question an action asks first.
#[derive(Debug, PartialEq, Eq)]
pub struct NoticeCopy {
    pub title: &'static str,
    pub detail: String,
}

pub fn notice_copy(
    f: &FormerCheckout,
    options: &[Recovery],
    confirming: Option<&Recovery>,
) -> NoticeCopy {
    let title = if f.available {
        "Folder isn't a worktree anymore"
    } else if f.removed {
        "Worktree removed"
    } else {
        "Checkout folder missing"
    };
    let offers = |m: fn(&Recovery) -> bool| options.iter().any(m);
    let detail = match confirming {
        Some(Recovery::Recreate(_, branch)) => {
            format!("Check out {branch} here again? Only committed files will be available.")
        }
        Some(Recovery::Archive(_, ids)) => {
            format!(
                "Archive {} sessions from this checkout? You can undo this.",
                ids.len()
            )
        }
        // Restoring runs without asking, so it is never pending.
        Some(Recovery::Restore(..)) | None => {
            if f.available {
                "The folder is there, but the project no longer lists it as a worktree.".to_owned()
            } else if offers(|o| matches!(o, Recovery::Recreate(..))) {
                "Recreate it from its branch to send a follow-up.".to_owned()
            } else if offers(|o| matches!(o, Recovery::Restore(..))) {
                "Restore it to send a follow-up.".to_owned()
            } else if f.can_recreate || f.snapshot.is_some() {
                "It can be brought back once Rampant reconnects.".to_owned()
            } else if f.branch.is_none() {
                "Its branch is unknown, so it can't be recreated. \
                 You can still read this conversation."
                    .to_owned()
            } else {
                "It can't be brought back. You can still read this conversation.".to_owned()
            }
        }
    };
    NoticeCopy { title, detail }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_protocol::ProjectId;

    fn gone(removed: bool, branch: Option<&str>) -> FormerCheckout {
        FormerCheckout {
            path: "/gone".into(),
            branch: branch.map(Into::into),
            available: false,
            removed,
            can_recreate: false,
            snapshot: None,
            sessions: vec![],
        }
    }

    fn worktree() -> WorktreeRef {
        WorktreeRef {
            project: ProjectId("p".into()),
            path: "/gone".into(),
        }
    }

    #[test]
    fn the_checkout_card_names_what_happened_and_the_way_back() {
        let restore = Recovery::Restore(worktree(), "refs/rampant/removed/topic-1".into());
        let recreate = Recovery::Recreate(worktree(), "topic".into());
        let removed = FormerCheckout {
            snapshot: Some("refs/rampant/removed/topic-1".into()),
            ..gone(true, Some("topic"))
        };
        assert_eq!(
            notice_copy(&removed, std::slice::from_ref(&restore), None),
            NoticeCopy {
                title: "Worktree removed",
                detail: "Restore it to send a follow-up.".into(),
            }
        );
        let missing = FormerCheckout {
            can_recreate: true,
            ..gone(false, Some("topic"))
        };
        assert_eq!(
            notice_copy(&missing, std::slice::from_ref(&recreate), None),
            NoticeCopy {
                title: "Checkout folder missing",
                detail: "Recreate it from its branch to send a follow-up.".into(),
            }
        );
        // Offline, the way back isn't offered yet.
        assert_eq!(
            notice_copy(&missing, &[], None).detail,
            "It can be brought back once Rampant reconnects."
        );
        assert_eq!(
            notice_copy(&gone(false, None), &[], None).detail,
            "Its branch is unknown, so it can't be recreated. \
             You can still read this conversation."
        );
        assert_eq!(
            notice_copy(&gone(true, Some("topic")), &[], None).detail,
            "It can't be brought back. You can still read this conversation."
        );
        let listed_no_more = FormerCheckout {
            available: true,
            ..gone(false, Some("topic"))
        };
        assert_eq!(
            notice_copy(&listed_no_more, &[], None).title,
            "Folder isn't a worktree anymore"
        );
    }

    #[test]
    fn recreating_and_archiving_ask_before_they_run() {
        let recreate = Recovery::Recreate(worktree(), "topic".into());
        let f = FormerCheckout {
            can_recreate: true,
            ..gone(false, Some("topic"))
        };
        let copy = notice_copy(&f, std::slice::from_ref(&recreate), Some(&recreate));
        assert_eq!(
            copy.detail,
            "Check out topic here again? Only committed files will be available."
        );
        assert_eq!(recreate.confirm_label(), "Recreate");
        let archive = Recovery::Archive(worktree(), vec![]);
        assert!(recreate.asks_first() && archive.asks_first());
    }

    #[test]
    fn restoring_a_snapshot_runs_without_asking() {
        let restore = Recovery::Restore(worktree(), "refs/rampant/removed/topic-1".into());
        assert!(!restore.asks_first());
    }
}
