//! What is typed in the TUI and isn't with rampantd, kept while no view
//! shows it and on disk while the TUI starts again: answers being written
//! to a chat's requests ([`crate::chat::dock::kept`]), review comments on
//! a worktree's changes ([`crate::changes`]) and a launch sheet's new
//! worktree fields ([`crate::launch`]). Drafts are rampantd's already.
//!
//! A view takes its part when it opens and leaves it as it goes. Once
//! [`init`] names the channel's data directory, each change is written to
//! [`FILE`] there, private to the user as the rest of it, and the file
//! goes with the last of what it held. Before that (in tests) nothing
//! leaves memory. Answers to an agent's private forms and secrets are
//! never kept.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

use rampant_model::SessionId;
use rampant_protocol::WorktreeRef;
use rampant_view::changes::comments::Comment;
use serde::{Deserialize, Serialize};

use crate::chat::dock::kept::KeptAnswers;

/// The file, in the channel's data directory.
pub const FILE: &str = "tui-unsaved.json";

/// Where a [`FILE`] that couldn't be read is put aside.
const UNREADABLE: &str = "tui-unsaved.unreadable.json";

/// A launch sheet's fields for a new worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptForm {
    pub branch: String,
    pub base: String,
}

impl KeptForm {
    pub fn is_empty(&self) -> bool {
        self.branch.trim().is_empty() && self.base.trim().is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unsaved {
    pub answers: Vec<(SessionId, KeptAnswers)>,
    /// A worktree's comments not yet sent, and the last comment ID given.
    pub comments: Vec<(WorktreeRef, Vec<Comment>, u64)>,
    pub forms: Vec<(SessionId, KeptForm)>,
}

impl Unsaved {
    pub fn is_empty(&self) -> bool {
        self.answers.is_empty() && self.comments.is_empty() && self.forms.is_empty()
    }
}

#[derive(Default)]
struct Store {
    dir: Option<PathBuf>,
    unsaved: Unsaved,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::default();
}

/// Takes up what the last TUI left in `data_dir`, and keeps what is left
/// from now on there too.
pub fn init(data_dir: &Path) {
    let left = read(data_dir);
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        s.dir = Some(data_dir.to_owned());
        // What this process kept before wins.
        let mine = std::mem::take(&mut s.unsaved);
        s.unsaved = left;
        merge(&mut s.unsaved.answers, mine.answers, |a, b| a.0 == b.0);
        merge(&mut s.unsaved.comments, mine.comments, |a, b| a.0 == b.0);
        merge(&mut s.unsaved.forms, mine.forms, |a, b| a.0 == b.0);
    });
}

fn merge<T>(into: &mut Vec<T>, from: Vec<T>, same: impl Fn(&T, &T) -> bool) {
    for item in from {
        into.retain(|i| !same(i, &item));
        into.push(item);
    }
}

fn read(dir: &Path) -> Unsaved {
    let path = dir.join(FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        // Unreadable or not there, nothing was left.
        Err(_) => return Unsaved::default(),
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        let _ = std::fs::rename(&path, dir.join(UNREADABLE));
        Unsaved::default()
    })
}

fn write(dir: &Path, unsaved: &Unsaved) -> io::Result<()> {
    if unsaved.is_empty() {
        return match std::fs::remove_file(dir.join(FILE)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec(unsaved).map_err(io::Error::other)?;
    // Whole or not at all: a restart mid-write finds the last one.
    let part = dir.join(format!("{FILE}.part"));
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, dir.join(FILE))
}

/// Changes what is kept by `change`, writing it out if it changed.
fn update<R>(change: impl FnOnce(&mut Unsaved) -> R) -> R {
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        let before = s.unsaved.clone();
        let r = change(&mut s.unsaved);
        if s.unsaved != before
            && let Some(dir) = &s.dir
        {
            // What can't be written is still kept while the TUI runs.
            let _ = write(dir, &s.unsaved);
        }
        r
    })
}

fn take<K: PartialEq, V>(list: &mut Vec<(K, V)>, key: &K) -> Option<V> {
    let at = list.iter().position(|(k, _)| k == key)?;
    Some(list.remove(at).1)
}

fn put<K: PartialEq, V>(list: &mut Vec<(K, V)>, key: K, value: Option<V>) {
    list.retain(|(k, _)| *k != key);
    if let Some(value) = value {
        list.push((key, value));
    }
}

/// The answers left for a chat of `session`, which has them from now on.
pub fn take_answers(session: SessionId) -> Option<KeptAnswers> {
    update(|u| take(&mut u.answers, &session))
}

/// Leaves `answers` for the next chat of `session`; `None` leaves none.
pub fn leave_answers(session: SessionId, answers: Option<KeptAnswers>) {
    update(|u| put(&mut u.answers, session, answers));
}

/// The comments left on `worktree`, and the last comment ID given.
pub fn take_comments(worktree: &WorktreeRef) -> Option<(Vec<Comment>, u64)> {
    update(|u| {
        let at = u.comments.iter().position(|(w, ..)| w == worktree)?;
        let (_, comments, next) = u.comments.remove(at);
        Some((comments, next))
    })
}

pub fn leave_comments(worktree: &WorktreeRef, comments: Vec<Comment>, next_id: u64) {
    update(|u| {
        u.comments.retain(|(w, ..)| w != worktree);
        if !comments.is_empty() {
            u.comments.push((worktree.clone(), comments, next_id));
        }
    });
}

/// The new worktree fields left for the launch sheet of `session`.
pub fn take_form(session: SessionId) -> Option<KeptForm> {
    update(|u| take(&mut u.forms, &session))
}

pub fn leave_form(session: SessionId, form: KeptForm) {
    update(|u| put(&mut u.forms, session, (!form.is_empty()).then_some(form)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers() -> KeptAnswers {
        KeptAnswers::with_feedback("1", "not that file")
    }

    #[test]
    fn what_is_left_goes_to_disk_and_the_next_process_takes_it_up() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path());
        let session = crate::testing::sid(7);
        leave_answers(session, Some(answers()));
        leave_form(
            session,
            KeptForm {
                branch: "fix-login".into(),
                base: String::new(),
            },
        );
        let file = dir.path().join(FILE);
        assert!(file.exists());
        // Another process reads it.
        STORE.with(|s| *s.borrow_mut() = Store::default());
        init(dir.path());
        assert_eq!(take_answers(session), Some(answers()));
        assert_eq!(take_form(session).unwrap().branch, "fix-login");
        // Taken up, nothing is left: the file goes.
        assert!(!file.exists());
        assert_eq!(take_answers(session), None);
    }

    #[test]
    fn an_unreadable_file_is_put_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{not json").unwrap();
        init(dir.path());
        assert!(dir.path().join(UNREADABLE).exists());
        assert_eq!(take_answers(crate::testing::sid(1)), None);
    }

    #[test]
    fn without_a_directory_nothing_leaves_memory() {
        let session = crate::testing::sid(3);
        leave_answers(session, Some(answers()));
        assert_eq!(take_answers(session), Some(answers()));
        leave_answers(session, None);
        assert_eq!(take_answers(session), None);
    }
}
