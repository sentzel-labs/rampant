//! The commands of History, the archive and the usage page, as the
//! keymap names them: `show-history`, `restore-session` and
//! `show-usage`.

use rampant_keymap::Cmd;

use crate::app::App;
use crate::sidebar::Item;
use crate::views::{Out, Ui};

/// Runs `cmd` if it is one of these. Returns whether it was.
pub fn run(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    let profile = app.sync.workspace().and_then(|w| w.profile.clone());
    match cmd {
        Cmd::ShowHistory => {
            out.ui(Ui::Open(Box::new(super::HistoryView::new(profile))));
            out.ui(Ui::FocusMain);
        }
        Cmd::RestoreSession => {
            let picker = super::restore::Restore::new(&app.sidebar.model, profile);
            out.ui(Ui::Overlay(Box::new(picker)));
        }
        Cmd::ShowMetrics => {
            out.ui(Ui::Open(Box::new(crate::metrics::MetricsView::new())));
            out.ui(Ui::FocusMain);
        }
        Cmd::ShowTasks => {
            let project = match app.sidebar.selected() {
                Some(Item::Project(p)) => Some(p),
                Some(Item::Worktree(w)) => Some(w.project),
                Some(item) => {
                    (item.selection()).and_then(|s| app.sidebar.model.project_of(s).cloned())
                }
                None => None,
            };
            out.ui(Ui::Open(Box::new(crate::tasks::TasksView::new(project))));
            out.ui(Ui::FocusMain);
        }
        Cmd::ShowUsage => {
            out.ui(Ui::Open(Box::new(crate::usage::UsageView::new(profile))));
            out.ui(Ui::FocusMain);
        }
        _ => return false,
    }
    true
}
