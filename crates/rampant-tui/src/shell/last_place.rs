//! The TUI starts where the last one was, as the desktop app's
//! `last_place.rs` and `shell/reopening.rs` reopen a window: what the main
//! area showed that no rampantd keeps — History, Settings or the usage
//! page, or a server's agent, worktree or shell — and the servers folded
//! in the sidebar. Which tab a worktree shows this machine's rampantd
//! knows already.
//!
//! Kept in [`FILE`] in the channel's data directory, written as it
//! changes once [`Keeper::load`] names that directory; before that (in
//! tests) nothing leaves memory. The desktop app keeps its own
//! `place.json`, with the page beside a chat that the TUI leaves to the
//! system's browser.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use rampant_model::{SessionId, TerminalId};
use rampant_protocol::WorktreeRef;
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::remote::ServerId;
use crate::sidebar::Item;
use crate::views::{Out, Ui};

/// The file, in the channel's data directory.
pub const FILE: &str = "tui-place.json";

/// What the main area showed outside the workspace's tabs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    History,
    Settings,
    Usage,
    /// A server's agent, worktree or shell, by the server's ID.
    Server {
        server: String,
        item: ServerItem,
    },
}

/// What of a server's is shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerItem {
    Session(SessionId),
    Worktree(WorktreeRef),
    Shell(TerminalId),
}

impl ServerItem {
    pub fn of(item: &Item) -> Option<Self> {
        match item {
            Item::Session(id) => Some(Self::Session(*id)),
            Item::Worktree(w) => Some(Self::Worktree(w.clone())),
            Item::Shell(id) => Some(Self::Shell(*id)),
            Item::Project(_) | Item::Other => None,
        }
    }

    fn item(&self) -> Item {
        match self {
            Self::Session(id) => Item::Session(*id),
            Self::Worktree(w) => Item::Worktree(w.clone()),
            Self::Shell(id) => Item::Shell(*id),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub shown: Option<Shown>,
    /// The servers folded to their header in the sidebar, by ID.
    pub folded: BTreeSet<String>,
}

/// The place as last written, and the one to reopen once rampantd answers.
#[derive(Debug, Default)]
pub struct Keeper {
    dir: Option<PathBuf>,
    written: Place,
    /// What to show again, until shown or the user opens something first.
    reopen: Option<Shown>,
}

impl Keeper {
    /// Reads what the last TUI left in `data_dir`, keeping the place there
    /// from now on.
    pub fn load(data_dir: &Path) -> Self {
        let written = std::fs::read(data_dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Place>(&bytes).ok())
            .unwrap_or_default();
        Self {
            dir: Some(data_dir.to_owned()),
            reopen: written.shown.clone(),
            written,
        }
    }
}

fn write(dir: &Path, place: &Place) -> io::Result<()> {
    let bytes = serde_json::to_vec(place).map_err(io::Error::other)?;
    // Whole or not at all.
    let part = dir.join(format!("{FILE}.part"));
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, dir.join(FILE))
}

impl App {
    /// Takes up the place the last TUI left in `data_dir`: its servers
    /// fold again at once, and what it showed opens once rampantd answers.
    pub fn load_place(&mut self, data_dir: &Path) {
        let keeper = Keeper::load(data_dir);
        for id in &keeper.written.folded {
            let server = ServerId::parse(id.clone()).ok();
            if let Some(server) = server.and_then(|s| self.hosts.get_mut(&s)) {
                server.folded = true;
            }
        }
        self.shell.place = keeper;
    }

    /// What the main area shows outside the tabs, and the servers folded.
    pub fn place(&self) -> Place {
        let shown = match self.shell.loose {
            true => self.main.shown(),
            false => None,
        };
        let folded = (self.hosts.servers().iter())
            .filter(|s| s.folded)
            .map(|s| s.id().as_str().to_owned())
            .collect();
        Place { shown, folded }
    }

    /// Reopens what the last TUI showed once this rampantd is there, and
    /// writes the place out when it changed.
    pub(crate) fn keep_place(&mut self, out: &mut Out) {
        if self.shell.place.reopen.is_some() {
            // Until rampantd answers, the place stays as the last TUI left it.
            if self.sync.workspace().is_none() {
                return;
            }
            let shown = self.shell.place.reopen.take();
            // What the user opened meanwhile stays.
            if !self.shell.loose
                && let Some(shown) = shown
            {
                self.reopen(shown, out);
            }
            return;
        }
        let Some(dir) = self.shell.place.dir.clone() else {
            return;
        };
        let place = self.place();
        if place != self.shell.place.written {
            // A place that can't be written is only not reopened.
            let _ = write(&dir, &place);
            self.shell.place.written = place;
        }
    }

    fn reopen(&mut self, shown: Shown, out: &mut Out) {
        let profile = self.sync.workspace().and_then(|w| w.profile.clone());
        let view: Box<dyn crate::views::View> = match shown {
            Shown::History => Box::new(crate::history::HistoryView::new(profile)),
            Shown::Settings => Box::new(crate::settings::Settings::new(
                crate::settings::Section::Agents,
            )),
            Shown::Usage => Box::new(crate::usage::UsageView::new(profile)),
            Shown::Server { server, item } => {
                let Ok(server) = ServerId::parse(server) else {
                    return;
                };
                return crate::remote::on_server::show(self, server, &item.item(), out);
            }
        };
        out.ui(Ui::Open(view));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::tests::Harness;
    use rampant_protocol::SessionStatus;

    #[test]
    fn the_loose_view_shown_last_opens_again_and_the_tabs_close_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = Harness::new(SessionStatus::Idle {});
        h.app.load_place(dir.path());
        h.command(rampant_keymap::Cmd::ShowUsage);
        let kept: Place =
            serde_json::from_slice(&std::fs::read(dir.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(kept.shown, Some(Shown::Usage));

        // The next TUI opens it once rampantd answers.
        let mut next = Harness::new(SessionStatus::Idle {});
        next.app.load_place(dir.path());
        next.ui(Ui::FocusMain);
        assert!(next.app.shell.loose);
        assert_eq!(next.app.main.shown(), Some(Shown::Usage));

        // Back on the tabs, nothing loose is left to reopen.
        let mut out = Out::default();
        next.app.leave_loose(&mut out);
        next.app.apply(out);
        assert!(!next.app.shell.loose);
        let kept: Place =
            serde_json::from_slice(&std::fs::read(dir.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(kept.shown, None);
    }

    #[test]
    fn what_the_user_opens_first_stays() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place {
            shown: Some(Shown::History),
            folded: BTreeSet::new(),
        };
        write(dir.path(), &place).unwrap();
        let mut h = Harness::new(SessionStatus::Idle {});
        h.app.shell.place = Keeper::load(dir.path());
        h.command(rampant_keymap::Cmd::ShowSettings);
        assert_eq!(h.app.main.shown(), Some(Shown::Settings));
    }

    #[test]
    fn a_server_s_agent_is_kept_by_the_server_s_id() {
        let item = ServerItem::of(&Item::Session(crate::testing::sid(4))).unwrap();
        let place = Place {
            shown: Some(Shown::Server {
                server: "s1".into(),
                item,
            }),
            folded: ["s2".to_owned()].into(),
        };
        let text = serde_json::to_string(&place).unwrap();
        assert_eq!(serde_json::from_str::<Place>(&text).unwrap(), place);
        assert_eq!(
            serde_json::from_str::<Place>("{}").unwrap(),
            Place::default()
        );
    }
}
