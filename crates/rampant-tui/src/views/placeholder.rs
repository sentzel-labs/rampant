//! What the main pane shows of a sidebar item until it has a view of its
//! own: the item's facts, and that the rest is still to come.

use rampant_model::{SessionId, TerminalId};
use rampant_protocol::{ProjectId, WorktreeRef};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::{Ctx, View};

pub enum Placeholder {
    Session(SessionId),
    Shell(TerminalId),
    Worktree(WorktreeRef),
    Project(ProjectId),
}

impl Placeholder {
    /// Its facts, label and value, and what it will show.
    fn facts(&self, ctx: &Ctx) -> (Vec<(&'static str, String)>, &'static str) {
        let model = ctx.sidebar;
        match self {
            Self::Session(id) => {
                let Some(s) = model.session(*id) else {
                    return (vec![("Agent", "gone".into())], "");
                };
                let mut facts = vec![
                    ("Agent", s.harness.display_name().to_owned()),
                    ("Status", s.state.label().to_owned()),
                    ("Folder", s.cwd.clone()),
                ];
                if let Some(request) = &s.open_request {
                    facts.push(("Asks", request.clone()));
                }
                (facts, "The chat comes to the TUI later.")
            }
            Self::Shell(id) => {
                let name = model.shell(*id).map_or("gone".into(), |t| t.name.clone());
                let path = model.shell(*id).map(|t| t.at.path.clone());
                let mut facts = vec![("Shell", name)];
                facts.extend(path.map(|p| ("Worktree", p)));
                (facts, "Terminals come to the TUI later.")
            }
            Self::Worktree(at) => {
                let label = model
                    .worktree(at)
                    .map_or("gone".into(), |w| w.label.clone());
                (
                    vec![("Branch", label), ("Folder", at.path.clone())],
                    "Changes and merging come to the TUI later.",
                )
            }
            Self::Project(id) => {
                let Some(p) = model.project(id) else {
                    return (vec![("Project", "gone".into())], "");
                };
                let agents: usize = p.worktrees.iter().map(|w| w.sessions.len()).sum();
                (
                    vec![
                        ("Project", p.name.clone()),
                        ("Folder", p.root.clone()),
                        ("Worktrees", p.worktrees.len().to_string()),
                        ("Agents", (agents + p.loose.len()).to_string()),
                    ],
                    "",
                )
            }
        }
    }
}

impl View for Placeholder {
    fn title(&self, ctx: &Ctx) -> String {
        let model = ctx.sidebar;
        match self {
            Self::Session(id) => model
                .session(*id)
                .map_or("Agent".into(), |s| s.title.clone()),
            Self::Shell(id) => model.shell(*id).map_or("Shell".into(), |t| t.name.clone()),
            Self::Worktree(at) => model
                .worktree(at)
                .map_or("Worktree".into(), |w| w.label.clone()),
            Self::Project(id) => model
                .project(id)
                .map_or("Project".into(), |p| p.name.clone()),
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let (facts, later) = self.facts(ctx);
        let mut lines = vec![Line::default()];
        for (label, value) in facts {
            lines.push(Line::from(vec![
                Span::styled(format!("  {label:<10}"), theme.muted()),
                Span::styled(value, theme.text()),
            ]));
        }
        if !later.is_empty() {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                format!("  {later}"),
                theme.faint(),
            )));
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }
}
