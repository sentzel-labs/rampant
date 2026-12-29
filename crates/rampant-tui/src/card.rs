//! The card of every key after the prefix, which `?` opens while the
//! prefix is armed and `show-keys` opens by itself: the keymap's groups
//! ([`rampant_keymap::card::groups`]) in as many columns as fit.

use rampant_keymap::card::{self, Here};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

use crate::app::App;

/// How wide a column of keys is.
const COLUMN: u16 = 34;

/// Draws the card centred over `area`.
pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let theme = &app.theme;
    let popups = app.popups();
    let groups = card::groups(&app.keymap, &popups, &Here::default());
    let heights: Vec<usize> = groups.iter().map(|(_, lines)| lines.len() + 2).collect();
    let fit = (area.width.saturating_sub(4) / COLUMN).max(1);
    let columns = card::columns(&heights, usize::from(fit));
    let tallest = (columns.iter())
        .map(|c| heights[c.clone()].iter().sum::<usize>())
        .max()
        .unwrap_or(0);
    let width = (COLUMN * columns.len() as u16 + 2).min(area.width);
    let height = (tallest as u16 + 3).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    Clear.render(rect, buf);
    let heading = Here::default().heading(&app.keymap.prefix_label());
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(theme.border())
        .style(theme.panel())
        .title(Span::styled(format!(" {heading} "), theme.strong()))
        .title_bottom(Span::styled(" Esc closes ", theme.muted()));
    let inner = block.inner(rect);
    block.render(rect, buf);
    for (k, column) in columns.into_iter().enumerate() {
        let mut lines = Vec::new();
        for (name, group) in &groups[column] {
            lines.push(Line::from(Span::styled(*name, theme.accent())));
            for line in group {
                let keys = line.keys.join(" ");
                let style = match line.dim {
                    Some(_) => theme.faint(),
                    None => theme.text(),
                };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {keys:<9}"), theme.key()),
                    Span::styled(format!(" {}", line.text), style),
                ]));
            }
            lines.push(Line::default());
        }
        let x = inner.x + COLUMN * k as u16;
        if x >= inner.right() {
            break;
        }
        let at = Rect {
            x,
            width: COLUMN.min(inner.right() - x),
            ..inner
        };
        Paragraph::new(lines).render(at, buf);
    }
}
