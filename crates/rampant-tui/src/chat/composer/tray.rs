//! The tray over the composer: what waits beside the draft, as the
//! desktop app's dock and Stash tab show it. Prompts queued for the end
//! of the turn, writes to the agent whose delivery failed or is
//! uncertain, and the drafts stashed with the `stash-draft` key.
//!
//! ⌥Q ([`super::TRAY_KEY`]) takes the keyboard to it (or back): ↑↓ move, Enter edits a queued
//! prompt in the composer or restores a stashed draft into it, `n` sends
//! a queued prompt now, `K` and `J` move it up and down the queue, `d` or
//! Delete removes it (`u` puts back the last removed), and a failed write
//! is sent again with `r` or discarded with `d`. Esc gives the keyboard
//! back to the text.

use rampant_model::ActionId;
use rampant_protocol::{LiveSnapshot, OutboxStatus};
use rampant_view::actions::prompts::needs_recovery;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::theme::Theme;

/// The rows the tray shows while the text has the keyboard.
pub const SHOWN: usize = 3;
/// The rows it shows with the keyboard.
pub const OPEN: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Queued {
        prompt: ActionId,
        text: String,
        editable: bool,
    },
    /// A write to the agent to resend or discard.
    Outbox {
        intent: String,
        text: String,
        status: OutboxStatus,
    },
    Stashed {
        id: ActionId,
        text: String,
    },
}

/// The tray's rows for `live`: the queue in its order, the writes that
/// need the user, then the stash, newest first.
pub fn rows(live: &LiveSnapshot) -> Vec<Row> {
    let editing = live.edit.as_ref().map(|e| e.prompt);
    let queued = (live.queued.iter())
        .filter(|q| Some(q.action) != editing)
        .map(|q| Row::Queued {
            prompt: q.action,
            text: summary(&q.text, q.attachments.len()),
            editable: q.editable,
        });
    let outbox = (live.outbox.iter())
        .filter(|r| needs_recovery(r))
        .map(|r| Row::Outbox {
            intent: r.intent_id.clone(),
            text: summary(r.text.as_deref().unwrap_or(""), r.attachments.len()),
            status: r.status,
        });
    let stash = live.stash.iter().map(|s| Row::Stashed {
        id: s.id,
        text: summary(&s.text, s.attachments.len()),
    });
    queued.chain(outbox).chain(stash).collect()
}

/// A prompt as one line: its first line, and how many attachments.
fn summary(text: &str, attachments: usize) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let more = text.trim().lines().count() > 1;
    let mut out = first.trim().to_owned();
    if more {
        out.push_str(" …");
    }
    match attachments {
        0 => {}
        1 => out.push_str(" [1 attachment]"),
        n => out.push_str(&format!(" [{n} attachments]")),
    }
    out
}

/// How many rows the tray takes for `rows`, with the keyboard or not.
pub fn height(rows: &[Row], open: bool) -> u16 {
    let cap = if open { OPEN } else { SHOWN };
    match rows.len() {
        0 => 0,
        n if n > cap => cap as u16 + 1,
        n => n as u16,
    }
}

/// Draws `rows` in `area`, `selected` lit while it has the keyboard.
pub fn render(theme: &Theme, rows: &[Row], selected: Option<usize>, area: Rect, buf: &mut Buffer) {
    let open = selected.is_some();
    let cap = if open { OPEN } else { SHOWN };
    let at = selected.unwrap_or(0);
    let first = at
        .saturating_sub(cap - 1)
        .min(rows.len().saturating_sub(cap));
    let mut y = area.y;
    for (i, row) in rows.iter().enumerate().skip(first).take(cap) {
        if y >= area.bottom() {
            return;
        }
        let (tag, text, keys) = match row {
            Row::Queued { text, editable, .. } => (
                "queued",
                text.as_str(),
                if *editable {
                    "↵ edit · n now · K/J move · d remove"
                } else {
                    "n now · d remove"
                },
            ),
            Row::Outbox { text, status, .. } => (
                match status {
                    OutboxStatus::Failed => "failed",
                    OutboxStatus::Unsent => "unsent",
                    _ => "uncertain",
                },
                text.as_str(),
                "r resend · d discard",
            ),
            Row::Stashed { text, .. } => ("stashed", text.as_str(), "↵ restore · d delete"),
        };
        let lit = selected == Some(i);
        let mut spans = vec![
            Span::styled(if lit { "› " } else { "  " }, theme.accent()),
            Span::styled(format!("{tag:<9} "), theme.muted()),
            Span::styled(text.to_owned(), theme.text()),
        ];
        if lit {
            spans.push(Span::styled(format!("   {keys}"), theme.faint()));
        }
        let line = Line::from(spans);
        let line = if lit {
            line.style(theme.selected(true))
        } else {
            line
        };
        Paragraph::new(line).render(Rect::new(area.x, y, area.width, 1), buf);
        y += 1;
    }
    if rows.len() > cap && y < area.bottom() {
        let key = rampant_model::config::keys::display_key(super::TRAY_KEY);
        let more = match open {
            true => format!("  … {} more", rows.len() - cap),
            false => format!("  … {} more · {key} to see", rows.len() - cap),
        };
        buf.set_stringn(area.x, y, more, usize::from(area.width), theme.faint());
    }
}
