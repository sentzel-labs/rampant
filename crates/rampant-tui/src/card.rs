//! The card of every key after the prefix, which `?` opens while the
//! prefix is armed: the keymap's groups ([`rampant_keymap::card::groups`],
//! the desktop app's card) in as many columns as fit, then
//! [`extra_lines`], the TUI's commands those groups leave out. A line
//! whose keys do nothing here is dimmed, and the foot says why. The
//! searchable list of every key, `show-keys`, is
//! [`crate::palette::keys`].

use rampant_keymap::card::{self, Here, Line as CardLine};
use rampant_keymap::{Cmd, Keymap};
use rampant_model::config::keys::display_key;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

use crate::app::App;
use crate::sidebar::Item;

/// How wide a column of keys is.
const COLUMN: u16 = 36;

/// Commands the TUI runs that the card's groups don't list, with what
/// their line says: the palette, the pickers and the sidebar's lines.
const EXTRA: &[(&[&str], &str)] = &[
    (&["command-palette"], "commands…"),
    (&["search"], "search past sessions…"),
    (&["open-project"], "open project…"),
    (&["add-project-root"], "add project root…"),
    (&["prev-line", "next-line"], "previous / next sidebar line"),
    (&["show-keys"], "all keys"),
];

/// The card's lines for [`EXTRA`]'s commands that have keys after the
/// prefix.
pub fn extra_lines(keymap: &Keymap) -> Vec<CardLine> {
    EXTRA
        .iter()
        .filter_map(|(names, text)| {
            let mut keys: Vec<String> = Vec::new();
            for cmd in names.iter().filter_map(|n| Cmd::from_name(n)) {
                for key in keymap.keys_of(cmd) {
                    let key = display_key(key);
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
            (!keys.is_empty()).then(|| CardLine {
                keys,
                also: Vec::new(),
                text: (*text).to_owned(),
                args: None,
                dim: None,
            })
        })
        .collect()
}

/// Where the keyboard is, for the card's heading and its dimming: the TUI
/// shows one pane, so nothing that needs a second pane or window works.
fn here(app: &App) -> Here {
    let title = match &app.opened {
        Some(Item::Session(_)) => Some("this chat".to_owned()),
        Some(Item::Shell(id)) => app
            .sidebar
            .model
            .any_shell(*id)
            .map(|s| s.name().to_owned()),
        _ => None,
    };
    Here {
        title,
        panes: 1,
        window: None,
        closes: false,
    }
}

/// Draws the card centred over `area`.
pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let theme = &app.theme;
    let popups = app.popups();
    let here = here(app);
    let mut groups = card::groups(&app.keymap, &popups, &here);
    let extra = extra_lines(&app.keymap);
    if !extra.is_empty() {
        groups.push(("More", extra));
    }
    let dims: Vec<card::Needs> = (groups.iter())
        .flat_map(|(_, lines)| lines.iter().filter_map(|l| l.dim))
        .collect();
    let note = card::dim_note(&dims);
    let height_of = |lines: &[CardLine]| -> usize {
        lines.len() + lines.iter().filter(|l| !l.also.is_empty()).count() + 2
    };
    let heights: Vec<usize> = groups.iter().map(|(_, lines)| height_of(lines)).collect();
    let fit = (area.width.saturating_sub(4) / COLUMN).max(1);
    let columns = card::columns(&heights, usize::from(fit));
    let tallest = (columns.iter())
        .map(|c| heights[c.clone()].iter().sum::<usize>())
        .max()
        .unwrap_or(0);
    let foot = u16::from(note.is_some());
    let width = (COLUMN * columns.len() as u16 + 2).min(area.width);
    let height = (tallest as u16 + 3 + foot).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    Clear.render(rect, buf);
    let heading = here.heading(&app.keymap.prefix_label());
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
                let mut spans = vec![
                    Span::styled(format!(" {keys:<9}"), theme.key()),
                    Span::styled(format!(" {}", line.text), style),
                ];
                if let Some(args) = &line.args {
                    spans.push(Span::styled(format!(" {args}"), theme.muted()));
                }
                lines.push(Line::from(spans));
                if !line.also.is_empty() {
                    lines.push(Line::from(Span::styled(
                        format!("{:11}also {}", "", line.also.join(" ")),
                        theme.faint(),
                    )));
                }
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
            height: inner.height.saturating_sub(foot),
            ..inner
        };
        Paragraph::new(lines).render(at, buf);
    }
    if let Some(note) = note
        && inner.height > 0
    {
        let at = Rect {
            y: inner.bottom() - 1,
            height: 1,
            ..inner
        };
        Paragraph::new(Span::styled(note, theme.faint())).render(at, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extra_lines_show_the_tui_s_commands_by_their_keys() {
        let lines = extra_lines(&Keymap::default());
        let commands = lines.iter().find(|l| l.text == "commands…").unwrap();
        assert_eq!(commands.keys, [":"]);
        let lines_line = (lines.iter())
            .find(|l| l.text.contains("sidebar line"))
            .unwrap();
        assert_eq!(lines_line.keys, ["(", ")"]);
    }

    #[test]
    fn the_card_dims_what_needs_a_second_pane_and_says_so() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        app.prefix.open_card();
        let text = crate::screen(&app, 160, 50);
        assert!(text.contains("Dimmed keys do nothing here"), "{text}");
        assert!(text.contains("More"), "{text}");
        assert!(text.contains("commands…"), "{text}");
    }
}
