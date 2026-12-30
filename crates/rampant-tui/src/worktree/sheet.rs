//! What the worktree sheets draw alike: lines of text in a tone, a row of
//! keys and what they do, and [`Ask`], a question before something that
//! can't be taken back, answered by Enter or Esc.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::Do;
use crate::shell::Pick;
use crate::theme::Theme;
use crate::views::{Ctx, Key, Out, Ui, View};

/// How a line of a sheet reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Muted,
    Faint,
    Strong,
    Bad,
    Wait,
    Good,
}

impl Kind {
    pub fn style(self, theme: &Theme) -> Style {
        match self {
            Self::Text => theme.text(),
            Self::Muted => theme.muted(),
            Self::Faint => theme.faint(),
            Self::Strong => theme.strong(),
            Self::Bad => theme.fg(theme.scheme.fail),
            Self::Wait => theme.fg(theme.scheme.wait),
            Self::Good => theme.fg(theme.scheme.done),
        }
    }
}

/// A key and what it does, as the sheets' last line shows them; a `danger`
/// one is what can't be taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub key: String,
    pub label: String,
    pub danger: bool,
}

pub fn button(key: &str, label: impl Into<String>) -> Button {
    Button {
        key: key.to_owned(),
        label: label.into(),
        danger: false,
    }
}

pub fn danger(key: &str, label: impl Into<String>) -> Button {
    Button {
        danger: true,
        ..button(key, label)
    }
}

/// The buttons as a line.
pub fn buttons<'a>(theme: &Theme, buttons: &[Button]) -> Line<'a> {
    let mut spans = vec![Span::raw(" ")];
    for (i, b) in buttons.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(format!(" {} ", b.key), theme.key()));
        let style = match b.danger {
            true => theme.fg(theme.scheme.fail),
            false => theme.muted(),
        };
        spans.push(Span::styled(format!(" {}", b.label), style));
    }
    Line::from(spans)
}

/// Draws `lines`, wrapped, over the buttons on the last row.
pub fn draw(
    theme: &Theme,
    lines: &[(Kind, String)],
    keys: &[Button],
    area: Rect,
    buf: &mut Buffer,
) {
    let body: Vec<Line> = (lines.iter())
        .map(|(kind, text)| Line::from(Span::styled(format!(" {text}"), kind.style(theme))))
        .collect();
    let height = area.height.saturating_sub(2);
    Paragraph::new(body)
        .wrap(Wrap { trim: false })
        .render(Rect { height, ..area }, buf);
    if area.height >= 1 && !keys.is_empty() {
        let row = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        Paragraph::new(buttons(theme, keys)).render(row, buf);
    }
}

/// A question before something that can't be taken back: Enter does it,
/// Esc doesn't.
pub struct Ask {
    pub title: String,
    pub lines: Vec<String>,
    /// What Enter does, in words.
    pub label: String,
    /// What Esc does, in words.
    pub cancel: String,
    pub what: Do,
}

impl Ask {
    pub fn new(title: impl Into<String>, lines: Vec<String>, label: &str, what: Do) -> Self {
        Self {
            title: title.into(),
            lines,
            label: label.to_owned(),
            cancel: "Cancel".to_owned(),
            what,
        }
    }
}

impl View for Ask {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let mut lines = vec![(Kind::Text, String::new())];
        for line in &self.lines {
            lines.push((Kind::Text, line.clone()));
            lines.push((Kind::Text, String::new()));
        }
        let keys = [danger("Enter", &self.label), button("Esc", &self.cancel)];
        draw(ctx.theme, &lines, &keys, area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "enter") {
            out.ui(Ui::Close);
            out.ui(Ui::Shell(Pick::Work(Box::new(self.what.clone()))));
            return true;
        }
        false
    }
}
