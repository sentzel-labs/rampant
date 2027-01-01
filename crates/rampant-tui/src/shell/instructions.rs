//! The banner about long agent instruction files
//! ([`rampant_config::instructions`]): once a worktree is shown whose
//! project's `CLAUDE.md` or `AGENTS.md` (and their imports) pass
//! `agents.instruction_lines`, it warns once, until those files change.
//! What was warned of is kept per project in the channel's state directory,
//! so the next TUI doesn't warn again. Shift+D dismisses it.
//!
//! The files are read where the TUI runs: a worktree it can't see (over
//! SSH) isn't measured.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rampant_config::instructions::{self, DEFAULT_LINES};
use rampant_model::Harness;

use super::banner::Banner;
use crate::status::Tone;

/// The file that keeps, per project, the fingerprint last warned of.
pub const STATE_FILE: &str = "instruction-warnings.json";

#[derive(Debug, Default)]
pub struct Instructions {
    /// Where what was warned of is kept; `None` until loaded, when nothing
    /// is measured (as in tests of other things).
    store: Option<PathBuf>,
    warned: BTreeMap<String, u64>,
    /// The worktree last measured.
    checked: Option<String>,
    shown: Option<String>,
}

impl Instructions {
    pub fn load(store: PathBuf) -> Self {
        let warned = (std::fs::read_to_string(&store).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            store: Some(store),
            warned,
            ..Self::default()
        }
    }

    /// Measures `worktree` of `project` if it's another than last time,
    /// and warns if its files pass `limit` lines and weren't warned of as
    /// they are now.
    pub fn check(&mut self, project: &str, worktree: &str, limit: Option<u32>) {
        if self.store.is_none() || self.checked.as_deref() == Some(worktree) {
            return;
        }
        self.checked = Some(worktree.to_owned());
        self.shown = None;
        let limit = limit.unwrap_or(DEFAULT_LINES);
        let path = Path::new(worktree);
        if limit == 0 || !path.is_dir() {
            return;
        }
        let home = rampant_core::os::home_dir();
        // The longer of what either harness reads.
        let measure = [Harness::Claude, Harness::Pi]
            .into_iter()
            .map(|h| {
                let user = home
                    .as_deref()
                    .map(|d| instructions::default_user_dir(h, d));
                instructions::measure(h, path, user.as_deref(), home.as_deref())
            })
            .max_by_key(|m| m.project_lines())
            .unwrap_or_default();
        let Some(text) = measure.warning(limit) else {
            return;
        };
        let fingerprint = measure.fingerprint();
        if self.warned.get(project) == Some(&fingerprint) {
            return;
        }
        self.warned.insert(project.to_owned(), fingerprint);
        self.save();
        self.shown = Some(text);
    }

    pub fn banner(&self) -> Option<Banner> {
        Some(Banner {
            tone: Tone::Busy,
            text: self.shown.clone()?,
            key: Some(("D", "dismiss")),
        })
    }

    /// Dismisses the banner; whether one showed.
    pub fn dismiss(&mut self) -> bool {
        self.shown.take().is_some()
    }

    fn save(&self) {
        let Some(store) = &self.store else {
            return;
        };
        if let Some(dir) = store.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::to_string(&self.warned).unwrap_or_default();
        if let Err(e) = std::fs::write(store, text) {
            eprintln!("rampant-tui: cannot keep the instruction warnings: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_once_per_project_until_the_files_change() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join(".git")).unwrap();
        let file = tree.join("CLAUDE.md");
        std::fs::write(&file, "x\n".repeat(120)).unwrap();
        let store = dir.path().join(STATE_FILE);
        let wt = tree.to_str().unwrap();

        let mut i = Instructions::load(store.clone());
        i.check("p", wt, None);
        assert!(i.banner().unwrap().text.contains("120 lines"));
        // The same worktree again: nothing new.
        i.check("p", wt, None);
        assert!(i.dismiss());
        assert!(i.banner().is_none());

        // The next TUI, the files as they were: no warning.
        let mut i = Instructions::load(store.clone());
        i.check("p", wt, None);
        assert!(i.banner().is_none());

        // Edited: warned again.
        std::fs::write(&file, "y\n".repeat(130)).unwrap();
        let mut i = Instructions::load(store.clone());
        i.check("p", wt, None);
        assert!(i.banner().is_some());

        // Under the limit, or the limit off.
        let mut i = Instructions::load(dir.path().join("other.json"));
        i.check("p", wt, Some(200));
        assert!(i.banner().is_none());
        let mut i = Instructions::load(dir.path().join("other.json"));
        i.check("p", wt, Some(0));
        assert!(i.banner().is_none());
    }
}
