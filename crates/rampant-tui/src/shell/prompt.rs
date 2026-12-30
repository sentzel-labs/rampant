//! A line of text asked for over everything: a new name for a tab, an
//! agent or a project, or the time a snooze ends, typed as `30m`,
//! `thu 14` or `5 jan 10:00` and read as the desktop app reads it.

use rampant_model::SessionId;
use rampant_protocol::SnoozeUntil;
use rampant_view::sidebar::snooze_time::{self, Unread};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::pick::{Pick, Rename};
use crate::views::{Ctx, Key, Out, Ui, View};

enum Asks {
    Rename(Rename),
    Snooze(Vec<SessionId>),
    /// The path of an image to be the project's icon.
    IconImage(rampant_protocol::ProjectId),
}

pub struct Prompt {
    asks: Asks,
    pub text: String,
}

impl Prompt {
    pub fn rename(target: Rename, current: String) -> Self {
        Self {
            asks: Asks::Rename(target),
            text: current,
        }
    }

    pub fn snooze(ids: Vec<SessionId>) -> Self {
        Self {
            asks: Asks::Snooze(ids),
            text: String::new(),
        }
    }

    pub fn icon_image(project: rampant_protocol::ProjectId) -> Self {
        Self {
            asks: Asks::IconImage(project),
            text: String::new(),
        }
    }

    /// What the text typed asks for, or why it asks for nothing.
    fn reading(&self) -> Result<Pick, String> {
        match &self.asks {
            Asks::Rename(target) => Ok(Pick::Rename(target.clone(), self.text.clone())),
            Asks::Snooze(ids) => {
                let now = rampant_view::sidebar::local_now();
                match snooze_time::parse(&self.text, &now) {
                    Ok(at) => Ok(Pick::Snooze(
                        ids.clone(),
                        SnoozeUntil::Deadline {
                            at_ms: at.timestamp_millis(),
                        },
                    )),
                    Err(Unread::Either(a, b)) => Err(format!("{a} or {b}? Say which.")),
                    Err(Unread::Past) => Err("That time has passed.".to_owned()),
                    Err(Unread::Unknown) => Err("Type a time: 30m, 2h, thu 14, 5 jan 10:00".into()),
                }
            }
            Asks::IconImage(_) if self.text.trim().is_empty() => {
                Err("Type the path of an SVG, PNG, JPEG, WebP or ICO image".into())
            }
            Asks::IconImage(project) => {
                let path = crate::sidebar::icon::expand(&self.text);
                crate::sidebar::icon::readable(&path)?;
                let icon = rampant_protocol::ProjectIcon::Image { path };
                Ok(Pick::SetIcon(project.clone(), Some(icon)))
            }
        }
    }

    /// The time typed, in words, while it reads as one.
    fn preview(&self) -> Option<String> {
        let Asks::Snooze(_) = self.asks else {
            return None;
        };
        let now = rampant_view::sidebar::local_now();
        let at = snooze_time::parse(&self.text, &now).ok()?;
        Some(format!("Until {}", snooze_time::words(&at, &now)))
    }
}

impl View for Prompt {
    fn title(&self, _: &Ctx) -> String {
        match &self.asks {
            Asks::Rename(Rename::Tab(..)) => "Rename tab",
            Asks::Rename(Rename::Session(_)) => "Rename agent",
            Asks::Rename(Rename::Project(_)) => "Rename project",
            Asks::Snooze(ids) if ids.len() > 1 => "Snooze agents until",
            Asks::Snooze(_) => "Snooze until",
            Asks::IconImage(_) => "Image for the project's icon",
        }
        .to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let mut lines = vec![Line::from(vec![
            Span::styled(" › ", theme.accent()),
            Span::styled(self.text.clone(), theme.text()),
        ])];
        lines.push(Line::default());
        let hint = match (self.preview(), self.text.is_empty()) {
            (Some(words), _) => Span::styled(format!(" {words}"), theme.muted()),
            (None, true) => Span::styled(" Enter saves · Esc cancels", theme.faint()),
            (None, false) => match self.reading() {
                Err(why) => Span::styled(format!(" {why}"), theme.fg(theme.scheme.wait)),
                Ok(_) => Span::styled(" Enter saves · Esc cancels", theme.faint()),
            },
        };
        lines.push(Line::from(hint));
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let x = area.x + 3 + self.text.chars().count() as u16;
        Some((x.min(area.right().saturating_sub(1)), area.y))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let is = |k| crate::keys::is(key.pressed, k);
        if is("enter") {
            match self.reading() {
                Ok(pick) => {
                    out.ui(Ui::Close);
                    out.ui(Ui::Shell(pick));
                }
                Err(why) => out.message(crate::status::Tone::Bad, why),
            }
        } else if is("backspace") {
            self.text.pop();
        } else if is("ctrl-u") {
            self.text.clear();
        } else if let Some(typed) = &key.pressed.typed {
            self.text.push_str(typed);
        } else {
            return false;
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.text.push_str(&text.replace(['\n', '\r'], " "));
        true
    }
}
