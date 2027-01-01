//! Starting a shell: a new one in a worktree (`new-shell-tab`), or the
//! popup shell (`toggle-popup`), the worktree's or the profile's global
//! one as `terminal.popup_scope` says. [`NewShell`] shows while rampantd
//! starts it, then opens it: in the main pane, selected in the sidebar,
//! or for the popup over everything.

use rampant_model::{ActionId, TerminalId};
use rampant_protocol::{ActResult, Action, Created, WorktreeRef};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::TerminalView;
use crate::sidebar::{Item, SidebarModel};
use crate::status::Tone;
use crate::views::{Ctx, Out, Ui, View};

/// The worktree `item` is in, or for a project its main worktree.
pub fn worktree_of(item: Option<&Item>, model: &SidebarModel) -> Option<WorktreeRef> {
    match item? {
        Item::Worktree(at) => Some(at.clone()),
        Item::Session(id) => model.agent(*id)?.worktree.clone(),
        Item::Shell(id) => Some(model.any_shell(*id)?.worktree.clone()),
        Item::Project(id) => {
            let p = model.projects.iter().find(|p| &p.id == id)?;
            let w = (p.worktrees.iter().find(|w| w.main)).or(p.worktrees.first())?;
            Some(WorktreeRef {
                project: p.id.clone(),
                path: w.path.clone(),
            })
        }
        Item::Other => None,
    }
}

pub struct NewShell {
    action: Action,
    popup: bool,
    sent: Option<ActionId>,
    /// The shell rampantd started, until the sidebar lists it.
    started: Option<TerminalId>,
}

impl NewShell {
    /// A new shell in `worktree`, for the main pane.
    pub fn shell(worktree: WorktreeRef) -> Self {
        Self {
            action: Action::CreateShell { worktree },
            popup: false,
            sent: None,
            started: None,
        }
    }

    /// The popup shell: `worktree`'s, or with none the profile's global
    /// one.
    pub fn popup(worktree: Option<WorktreeRef>) -> Self {
        let action = match worktree {
            Some(worktree) => Action::EnsurePopup { worktree },
            None => Action::EnsureGlobalPopup { profile: None },
        };
        Self {
            action,
            popup: true,
            sent: None,
            started: None,
        }
    }

    /// Opens the shell once the sidebar lists it.
    fn open(&mut self, ctx: &Ctx, out: &mut Out) {
        if let Some(id) = self.started
            && ctx.sidebar.shell(id).is_some()
        {
            self.started = None;
            out.ui(Ui::Select(Item::Shell(id)));
        }
    }
}

impl View for NewShell {
    fn title(&self, _: &Ctx) -> String {
        if self.popup {
            "Popup shell".into()
        } else {
            "New shell".into()
        }
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        self.sent = Some(out.act(self.action.clone()));
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.sent != Some(id) {
            return;
        }
        match result {
            ActResult::Done {
                created: Some(Created::Terminal { terminal }),
                ..
            } => {
                if self.popup {
                    out.ui(Ui::Overlay(Box::new(TerminalView::popup(*terminal))));
                } else {
                    self.started = Some(*terminal);
                    self.open(ctx, out);
                }
            }
            ActResult::Done { .. } => {
                out.message(Tone::Bad, "rampantd started no shell");
                if self.popup {
                    out.ui(Ui::Close);
                }
            }
            ActResult::Rejected { reason } => {
                out.message(Tone::Bad, format!("No shell: {reason:?}"));
                if self.popup {
                    out.ui(Ui::Close);
                }
            }
        }
    }

    fn command(&mut self, _: &Ctx, cmd: rampant_keymap::Cmd, out: &mut Out) -> bool {
        let close = self.popup && cmd == rampant_keymap::Cmd::TogglePopup;
        if close {
            out.ui(Ui::Close);
        }
        close
    }

    fn changed(&mut self, ctx: &Ctx, _: &[rampant_protocol::Topic], out: &mut Out) {
        self.open(ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        Paragraph::new(vec![
            Line::default(),
            Line::from(Span::styled("  Starting a shell…", ctx.styles.muted())),
        ])
        .render(area, buf);
    }
}
