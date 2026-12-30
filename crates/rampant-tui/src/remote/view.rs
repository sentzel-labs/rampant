//! What the main pane shows of a server's agent or worktree until the
//! chat and changes views read servers: its facts as they were when it
//! was opened, and where it runs.

use rampant_model::SessionId;
use rampant_protocol::WorktreeRef;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::Server;
use crate::views::{Ctx, View};

/// Facts, label and value, under a title.
struct Facts {
    title: String,
    facts: Vec<(&'static str, String)>,
    note: &'static str,
}

impl Facts {
    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let mut lines: Vec<Line> = (self.facts.iter())
            .map(|(label, value)| {
                Line::from(vec![
                    Span::styled(format!(" {label:<10}"), theme.muted()),
                    Span::styled(value.clone(), theme.text()),
                ])
            })
            .collect();
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            format!(" {}", self.note),
            theme.faint(),
        )));
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }
}

/// A server's agent.
pub struct RemoteAgent(Facts);

impl RemoteAgent {
    pub fn new(server: &Server, id: SessionId) -> Self {
        let mut facts = vec![("Server", server.name().to_owned())];
        let title = match server.model.agent(id) {
            Some(s) => {
                let (glyph, _) = rampant_view::sidebar::agent_status(Some(s));
                facts.push(("Agent", s.harness.display_name().to_owned()));
                facts.push(("Status", crate::sidebar::state_word(glyph).to_owned()));
                facts.push(("Folder", s.cwd.clone()));
                if let Some(request) = &s.open_request {
                    facts.push(("Asks", request.clone()));
                }
                rampant_view::sidebar::model::agent_name(Some(s))
            }
            None => "Agent".to_owned(),
        };
        Self(Facts {
            title: format!("{title} · {}", server.name()),
            facts,
            note: "The chat of an agent on a server comes to the TUI with the chat view.",
        })
    }
}

impl View for RemoteAgent {
    fn title(&self, _: &Ctx) -> String {
        self.0.title.clone()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.0.render(ctx, area, buf);
    }
}

/// A server's worktree.
pub struct RemoteWorktree(Facts);

impl RemoteWorktree {
    pub fn new(server: &Server, at: &WorktreeRef) -> Self {
        let label =
            (server.model.worktree(at)).map_or_else(|| at.path.clone(), |(_, w)| w.label.clone());
        Self(Facts {
            title: format!("{label} · {}", server.name()),
            facts: vec![
                ("Server", server.name().to_owned()),
                ("Branch", label),
                ("Folder", at.path.clone()),
            ],
            note: "Changes of a worktree on a server come to the TUI with the changes panel.",
        })
    }
}

impl View for RemoteWorktree {
    fn title(&self, _: &Ctx) -> String {
        self.0.title.clone()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.0.render(ctx, area, buf);
    }
}
