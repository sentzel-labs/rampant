//! The main pane with nothing opened: what the TUI waits for while it
//! connects, else how to get about.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::{Ctx, View};

pub struct Home;

impl View for Home {
    fn title(&self, _: &Ctx) -> String {
        "Rampant".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let state = ctx.sync.state();
        let mut lines = vec![Line::default()];
        if !state.settled() {
            let waiting = state
                .launch_line()
                .unwrap_or_else(|| crate::status::connection(state).text);
            lines.push(Line::from(Span::styled(
                format!("  {waiting}"),
                styles.muted(),
            )));
        } else {
            let prefix = ctx.keymap.prefix_label();
            let hint = |keys: String, what: &str| {
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled(format!(" {keys} "), styles.key()),
                    Span::styled(format!("  {what}"), styles.text()),
                ])
            };
            lines.push(Line::from(Span::styled(
                "  Choose an agent in the sidebar.",
                styles.strong(),
            )));
            lines.push(Line::default());
            lines.push(hint("↑ ↓  j k".into(), "move"));
            lines.push(hint("Enter".into(), "open, or fold a project"));
            lines.push(hint("Tab".into(), "between the sidebar and the pane"));
            if ctx.keymap.prefix_key.is_some() {
                lines.push(hint(format!("{prefix} ?"), "every key"));
            }
            lines.push(hint("q".into(), "quit"));
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }
}
