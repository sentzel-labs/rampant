//! A pasted text's whole contents over everything, as the desktop app's
//! pasted text view shows an attachment's: opened from its chip in the
//! composer (Enter on a picked chip) or from its line in the chat. ↑↓ (j
//! k) and the page keys scroll, `g` `G` go to its start and end, `y`
//! copies it, Esc or `q` closes it.

use std::cell::Cell;

use rampant_core::channel::ChannelPaths;
use rampant_model::Attachment;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Where the chat's links name a pasted text: the attachment store has no
/// extensions to tell one by.
const PASTED: &str = "pasted:";

/// The link of the pasted text `blob`, which [`open_link`] opens.
pub fn link(blob: &str) -> String {
    format!("{PASTED}{blob}")
}

/// The store a chat's attachments are read from here: this machine's, or
/// for a chat on a server the one its files went there from.
pub fn store<'a>(ctx: &Ctx<'a>) -> Option<&'a ChannelPaths> {
    (ctx.env.paths.as_ref()).or_else(|| ctx.env.server.as_ref().and_then(|s| s.local()))
}

/// Opens the pasted text a chat's `link` names, if it names one; whether
/// it did.
pub fn open_link(ctx: &Ctx, link: &str, out: &mut Out) -> bool {
    let Some(blob) = link.strip_prefix(PASTED) else {
        return false;
    };
    open(ctx, blob, "Pasted text".into(), out);
    true
}

/// Opens `a`, if it is a pasted text; whether it did.
pub fn open_attachment(ctx: &Ctx, a: &Attachment, out: &mut Out) -> bool {
    let Attachment::Text {
        blob,
        lines,
        terminal,
        ..
    } = a
    else {
        return false;
    };
    let title = match terminal {
        Some(t) => format!("{} · {lines} lines", t.label()),
        None => format!("Pasted text · {lines} lines"),
    };
    open(ctx, blob.as_str(), title, out);
    true
}

fn open(ctx: &Ctx, blob: &str, title: String, out: &mut Out) {
    let read = store(ctx)
        .and_then(|paths| std::fs::read(rampant_core::attachments::path(paths, blob)).ok());
    match read {
        Some(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            out.ui(Ui::Overlay(Box::new(Pasted::new(title, text))));
        }
        None => match &ctx.env.server {
            Some(server) => out.message(
                Tone::Plain,
                format!("That text was pasted on {}, not here", server.name()),
            ),
            None => out.message(Tone::Plain, "That pasted text is gone"),
        },
    }
}

pub struct Pasted {
    title: String,
    text: String,
    lines: Vec<String>,
    top: usize,
    height: Cell<usize>,
}

impl Pasted {
    pub fn new(title: String, text: String) -> Self {
        let lines = text.lines().map(|l| l.replace('\t', "    ")).collect();
        Self {
            title,
            text,
            lines,
            top: 0,
            height: Cell::new(1),
        }
    }

    fn max_top(&self) -> usize {
        self.lines.len().saturating_sub(self.height.get())
    }

    fn scroll(&mut self, by: i64) {
        let top = (self.top as i64 + by).max(0) as usize;
        self.top = top.min(self.max_top());
    }
}

impl View for Pasted {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        if area.height == 0 {
            return;
        }
        let body = area.height.saturating_sub(1);
        self.height.set(usize::from(body).max(1));
        let width = self.lines.len().to_string().len();
        let shown: Vec<Line> = (self.lines.iter().enumerate())
            .skip(self.top)
            .take(usize::from(body))
            .map(|(i, text)| {
                Line::from(vec![
                    Span::styled(format!("{:>width$} ", i + 1), theme.faint()),
                    Span::styled(text.clone(), theme.text()),
                ])
            })
            .collect();
        ratatui::widgets::Widget::render(
            Paragraph::new(shown),
            Rect {
                height: body,
                ..area
            },
            buf,
        );
        let foot = format!(
            " {} lines · y copies it · Esc closes",
            self.lines.len().max(1)
        );
        buf.set_stringn(
            area.x,
            area.bottom() - 1,
            foot,
            usize::from(area.width),
            theme.faint(),
        );
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let page = self.height.get().saturating_sub(1).max(1) as i64;
        if is(p, "escape") || is(p, "q") {
            out.ui(Ui::Close);
        } else if is(p, "down") || is(p, "j") {
            self.scroll(1);
        } else if is(p, "up") || is(p, "k") {
            self.scroll(-1);
        } else if is(p, "pagedown") || is(p, "space") {
            self.scroll(page);
        } else if is(p, "pageup") {
            self.scroll(-page);
        } else if is(p, "g") || is(p, "home") {
            self.top = 0;
        } else if is(p, "shift-g") || is(p, "end") {
            self.top = self.max_top();
        } else if is(p, "y") {
            out.effect(Effect::Copy(self.text.clone()));
            out.message(Tone::Plain, "Copied the text");
        } else {
            return false;
        }
        true
    }
}
