//! What the main pane shows of a sidebar item until it has a view of its
//! own: the item's facts, and that the rest is still to come.

use rampant_model::{SessionId, TerminalId};
use rampant_protocol::{ProjectId, WorktreeRef};
use rampant_view::sidebar::model::agent_name;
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
                let Some(s) = model.agent(*id) else {
                    return (vec![("Agent", "gone".into())], "");
                };
                let (glyph, _) = rampant_view::sidebar::agent_status(Some(s));
                let mut facts = vec![
                    ("Agent", s.harness.display_name().to_owned()),
                    ("Status", crate::sidebar::state_word(glyph).to_owned()),
                    ("Folder", s.cwd.clone()),
                ];
                if let Some(request) = &s.open_request {
                    facts.push(("Asks", request.clone()));
                }
                (facts, "The chat comes to the TUI later.")
            }
            Self::Shell(id) => {
                let shell = model.any_shell(*id);
                let name = shell.map_or("gone".into(), |t| t.name().to_owned());
                let path = shell.map(|t| t.worktree.path.clone());
                let mut facts = vec![("Shell", name)];
                facts.extend(path.map(|p| ("Worktree", p)));
                (facts, "Terminals come to the TUI later.")
            }
            Self::Worktree(at) => {
                let label = model
                    .worktree(at)
                    .map_or("gone".into(), |(_, w)| w.label.clone());
                (
                    vec![("Branch", label), ("Folder", at.path.clone())],
                    "Changes and merging come to the TUI later.",
                )
            }
            Self::Project(id) => {
                let Some(p) = model.projects.iter().find(|p| p.id == *id) else {
                    return (vec![("Project", "gone".into())], "");
                };
                let agents: usize = p.worktrees.iter().map(|w| w.agents.len()).sum();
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
            Self::Session(id) => agent_name(model.agent(*id)),
            Self::Shell(id) => model
                .any_shell(*id)
                .map_or("Shell".into(), |t| t.name().to_owned()),
            Self::Worktree(at) => model
                .worktree(at)
                .map_or("Worktree".into(), |(_, w)| w.label.clone()),
            Self::Project(id) => (model.projects.iter())
                .find(|p| p.id == *id)
                .map_or("Project".into(), |p| p.name.clone()),
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let (facts, later) = self.facts(ctx);
        let mut lines = vec![Line::default()];
        for (label, value) in facts {
            lines.push(Line::from(vec![
                Span::styled(format!("  {label:<10}"), styles.muted()),
                Span::styled(value, styles.text()),
            ]));
        }
        if !later.is_empty() {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                format!("  {later}"),
                styles.faint(),
            )));
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }
}
