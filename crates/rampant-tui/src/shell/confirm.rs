//! A question put before something that can't be taken back, as the
//! desktop app's sheets ask it: closing a project that ends work.

use rampant_protocol::{ProjectClosePlan, ProjectId};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::pick::Pick;
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct Confirm {
    pub title: String,
    /// What it ends, a sentence each.
    pub lines: Vec<String>,
    pub note: Option<String>,
    /// The button's words.
    pub label: String,
    pick: Pick,
}

impl Confirm {
    /// Closing `name`, which ends what `ends` says.
    pub fn close_project(
        name: String,
        ends: Vec<String>,
        project: ProjectId,
        plan: Box<ProjectClosePlan>,
    ) -> Self {
        Self {
            title: format!("Close {name}"),
            lines: ends,
            note: Some("Its sessions stay in History.".to_owned()),
            label: "Close project".to_owned(),
            pick: Pick::CloseProjectPlan(project, plan),
        }
    }
}

impl View for Confirm {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let mut lines = vec![Line::default()];
        for line in &self.lines {
            lines.push(Line::from(Span::styled(format!(" {line}"), theme.text())));
        }
        if let Some(note) = &self.note {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(format!(" {note}"), theme.muted())));
        }
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(" Enter ", theme.key()),
            Span::styled(format!(" {}", self.label), theme.fg(theme.scheme.fail)),
            Span::raw("   "),
            Span::styled(" Esc ", theme.key()),
            Span::styled(" Cancel", theme.muted()),
        ]));
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "enter") {
            out.ui(Ui::Close);
            out.ui(Ui::Shell(self.pick.clone()));
            return true;
        }
        false
    }
}
