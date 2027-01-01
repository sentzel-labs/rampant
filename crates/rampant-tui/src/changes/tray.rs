//! Who gets the comments, and the tray that lists them, as the GUI's
//! `recipient.rs` and `tray.rs` have them. The comments go to the chat
//! picked with `s`, else the one the panel is aimed at, else the
//! worktree's first, else a new chat started there for them; `s` steps
//! through the chats and then a new one. `C` opens the tray: the
//! comments waiting, with where each is and whether its lines show now,
//! the comment being written if its lines are out of view, and who gets
//! them; there Enter goes to one, `d` removes it and `S` sends them all.

use rampant_model::{Harness, SessionId};
use rampant_view::changes::comments::Comment;
use rampant_view::changes::items::Item;
use rampant_view::sidebar::model::AgentRow;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget};

use super::ChangesView;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Out};
use rampant_keymap::Pressed;

/// Who was picked to get the comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SendTo {
    Chat(SessionId),
    New,
}

/// Who gets the comments, as things are now.
#[derive(Clone, Copy, Debug)]
pub(super) enum Goes<'a> {
    Chat(&'a AgentRow),
    New(Harness),
}

impl Goes<'_> {
    pub(super) fn name(&self) -> String {
        match self {
            Self::Chat(chat) => chat.title.clone(),
            Self::New(harness) => format!("New chat ({})", harness.display_name()),
        }
    }

    fn to(&self) -> SendTo {
        match self {
            Self::Chat(chat) => SendTo::Chat(chat.id),
            Self::New(_) => SendTo::New,
        }
    }
}

impl ChangesView {
    /// What a new chat in the worktree runs, if one can start there.
    fn new_chat(&self, ctx: &Ctx) -> Option<Harness> {
        ctx.sidebar.worktree(&self.worktree)?;
        let order = (ctx.sync.workspace().and_then(|w| w.config.as_ref()))
            .and_then(|c| c.agent_order.clone());
        Some(crate::launch::branch::new_harness(
            ctx.sidebar,
            &self.worktree.project,
            order.as_deref(),
        ))
    }

    /// Who gets the comments sent now: the one picked, else the chat the
    /// panel goes to, else a new chat.
    pub(super) fn comments_go<'a>(&self, ctx: &'a Ctx) -> Option<Goes<'a>> {
        if self.picked == Some(SendTo::New) {
            return self.new_chat(ctx).map(Goes::New);
        }
        (self.goes(ctx).map(Goes::Chat)).or_else(|| self.new_chat(ctx).map(Goes::New))
    }

    /// Picks the next chat of the worktree to get the comments, then a new
    /// one, wrapping.
    pub(super) fn choose_recipient(&mut self, ctx: &Ctx, out: &mut Out) {
        let mut offered: Vec<SendTo> = (self.chats(ctx).iter())
            .map(|s| SendTo::Chat(s.id))
            .collect();
        offered.extend(self.new_chat(ctx).map(|_| SendTo::New));
        if offered.is_empty() {
            out.message(Tone::Plain, "No chat can get the comments here");
            return;
        }
        let now = self.comments_go(ctx).map(|g| g.to());
        let at = offered.iter().position(|s| Some(*s) == now);
        self.picked = Some(offered[at.map_or(0, |a| (a + 1) % offered.len())]);
        if let Some(goes) = self.comments_go(ctx) {
            out.message(Tone::Plain, format!("Comments go to {}", goes.name()));
        }
    }

    /// The comment's lines don't show in the diff now: why.
    fn away(&self, comment: &Comment) -> Option<&'static str> {
        if comment.lost {
            return Some("lines gone");
        }
        let shown = (self.files().iter()).any(|f| f.path == comment.path);
        if !shown {
            return Some("not in these changes");
        }
        match (self.patches.get(&comment.path)).and_then(super::rows::Patch::rows) {
            Some(rows) if Self::placed_in(rows, &comment.anchor) => None,
            Some(_) => Some("lines changed"),
            None => Some("not read yet"),
        }
    }

    /// The tray's rows: the comment being written, when its lines are out
    /// of view, then the comments waiting, by ID.
    fn tray_rows(&self) -> Vec<Option<u64>> {
        let drawn = self.items().iter().any(|i| matches!(i, Item::Draft(_)));
        let mut rows = Vec::new();
        if self.draft.is_some() && !drawn {
            rows.push(None);
        }
        rows.extend(self.comments.iter().map(|c| Some(c.id)));
        rows
    }

    /// Opens the tray, or closes it.
    pub(super) fn toggle_tray(&mut self, out: &mut Out) {
        if self.tray.is_some() {
            self.tray = None;
            return;
        }
        if self.tray_rows().is_empty() {
            out.message(Tone::Plain, "There are no comments");
            return;
        }
        self.tray = Some(0);
    }

    /// The tray's keys while it is open.
    pub(super) fn tray_key(&mut self, ctx: &Ctx, at: usize, pressed: &Pressed, out: &mut Out) {
        let rows = self.tray_rows();
        let at = at.min(rows.len().saturating_sub(1));
        if is(pressed, "escape") || is(pressed, "shift-c") || is(pressed, "q") {
            self.tray = None;
        } else if is(pressed, "down") || is(pressed, "j") {
            self.tray = Some((at + 1).min(rows.len().saturating_sub(1)));
        } else if is(pressed, "up") || is(pressed, "k") {
            self.tray = Some(at.saturating_sub(1));
        } else if is(pressed, "enter") {
            self.tray = None;
            match rows.get(at).copied().flatten() {
                Some(id) => self.go_to_comment(id, out),
                None => self.go_to_draft(out),
            }
        } else if is(pressed, "d") || is(pressed, "x") {
            match rows.get(at).copied().flatten() {
                Some(id) => self.delete_comment(id),
                None => self.close_draft(),
            }
            let left = self.tray_rows().len();
            self.tray = (left > 0).then(|| at.min(left - 1));
        } else if is(pressed, "s") {
            self.choose_recipient(ctx, out);
        } else if is(pressed, "shift-s") || is(pressed, "ctrl-enter") {
            self.tray = None;
            self.send_all(ctx, out);
        }
    }

    /// Shows the file comment `id` is on, with the keys on it.
    fn go_to_comment(&mut self, id: u64, out: &mut Out) {
        let Some(path) = self.comment(id).map(|c| c.path.clone()) else {
            return;
        };
        if let Some(index) = self.files().iter().position(|f| f.path == path) {
            self.select(index, out);
        }
        if let Some(at) =
            (self.items().iter()).position(|i| matches!(i, Item::Card(_, c) if *c == id))
        {
            self.diff_at = at;
            self.area = super::Area::Diff;
        } else if let Some(why) = self.comment(id).and_then(|c| self.away(c)) {
            out.message(Tone::Plain, format!("Its lines don't show: {why}"));
        }
    }

    /// Shows the file the comment being written is on, with the keys on it.
    fn go_to_draft(&mut self, out: &mut Out) {
        let Some(path) = self.draft.as_ref().map(|d| d.drafting.path.clone()) else {
            return;
        };
        if let Some(index) = self.files().iter().position(|f| f.path == path) {
            self.select(index, out);
        }
        if let Some(at) = (self.items().iter()).position(|i| matches!(i, Item::Draft(_))) {
            self.diff_at = at;
            self.area = super::Area::Diff;
        }
    }
}

/// Draws the tray over the panel's `area`.
pub(super) fn render(view: &ChangesView, ctx: &Ctx, at: usize, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let rows = view.tray_rows();
    let mut lines: Vec<Line> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (place, text, away, italic) = match row {
            Some(id) => {
                let Some(c) = view.comment(*id) else {
                    continue;
                };
                (
                    format!("{}:{}", basename(&c.path), c.anchor.range),
                    c.text.replace('\n', " "),
                    view.away(c),
                    false,
                )
            }
            None => {
                let Some(d) = &view.draft else {
                    continue;
                };
                let text = match d.input.text().trim() {
                    "" => "Unfinished comment".to_owned(),
                    t => format!("Unfinished comment: {}", t.replace('\n', " ")),
                };
                (
                    format!("{}:{}", basename(&d.drafting.path), d.drafting.anchor.range),
                    text,
                    Some("out of view"),
                    true,
                )
            }
        };
        let mut spans = vec![
            Span::styled(format!(" {place}  "), styles.muted()),
            Span::styled(
                text,
                match italic {
                    true => styles.muted(),
                    false => styles.text(),
                },
            ),
        ];
        if let Some(why) = away {
            spans.push(Span::styled(format!("  · {why}"), styles.faint()));
        }
        let mut line = Line::from(spans);
        if i == at.min(rows.len().saturating_sub(1)) {
            line = line.style(styles.selected(true));
        }
        lines.push(line);
    }
    let n = view.comments.len();
    let away = (view.comments.iter())
        .filter(|c| view.away(c).is_some())
        .count();
    let mut status = vec![Span::styled(
        format!(" {}", rampant_core::fmt::plural(n, "comment", "comments")),
        styles.accent(),
    )];
    if away > 0 {
        status.push(Span::styled(
            format!(" · {away} out of view"),
            styles.faint(),
        ));
    }
    let goes = view.comments_go(ctx);
    status.push(Span::styled(
        match &goes {
            Some(goes) => format!("  → {}", goes.name()),
            None => "  · no chat can get them here".to_owned(),
        },
        styles.muted(),
    ));
    if let Some(sending) = &view.sending {
        status.push(Span::styled(
            format!("  · sending to {}…", sending.to),
            styles.faint(),
        ));
    }
    lines.push(Line::default());
    lines.push(Line::from(status));
    lines.push(Line::from(Span::styled(
        " Enter go to it · d remove · s who gets them · S send all · Esc",
        styles.faint(),
    )));
    let widest = (lines.iter()).map(|l| l.width()).max().unwrap_or(30) as u16;
    let rect = super::render::boxed(area, (widest + 4).max(40), lines.len() as u16 + 2);
    Clear.render(rect, buf);
    let block = Block::bordered()
        .title(" Comments ")
        .border_style(styles.border())
        .style(styles.panel());
    let inner = block.inner(rect);
    block.render(rect, buf);
    Paragraph::new(lines).render(inner, buf);
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
