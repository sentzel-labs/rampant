//! How full the chat's context is, as the desktop's context popover
//! gives it: the size against the window on a bar marked where it
//! compacts, what it holds once the harness says, and what the chat used
//! over all its turns. The chat's controls (`m`) open it from their
//! Context row.

use rampant_model::{Harness, SessionId};
use rampant_protocol::{LiveSnapshot, Topic};
use rampant_view::chat::context::{Figures, usage_notes, usage_rows};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::keys::is;
use crate::style::Styles;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The bar's width, in cells.
const BAR: usize = 32;

pub struct ContextView {
    session: SessionId,
}

impl ContextView {
    pub fn new(session: SessionId) -> Self {
        Self { session }
    }

    fn live<'a>(&self, ctx: &Ctx<'a>) -> Option<&'a LiveSnapshot> {
        match ctx.sync.view(&Topic::Live {
            session: self.session,
        }) {
            Some((rampant_client::View::Live(Some(live)), _)) => Some(&**live),
            _ => None,
        }
    }
}

/// The popover's figures for `live`, once its context's size and window
/// are known.
pub fn figures(live: &LiveSnapshot, harness: Harness) -> Option<Figures> {
    Figures::of(live.state.context.as_ref()?, harness)
}

/// The colour of a context `full` full: muted, then waiting past 70 %,
/// failing past 90 %.
fn tone(styles: &Styles, full: f32) -> Style {
    let s = styles.colors;
    styles.fg(match full {
        f if f > 0.9 => s.fail,
        f if f > 0.7 => s.wait,
        _ => s.muted,
    })
}

/// A label and its figure, the figure at the right of `width`.
fn figure(styles: &Styles, label: &str, figure: &str, width: usize) -> Line<'static> {
    let gap = width.saturating_sub(label.chars().count() + figure.chars().count() + 2);
    Line::from(vec![
        Span::styled(format!(" {label}"), styles.muted()),
        Span::raw(" ".repeat(gap)),
        Span::styled(format!("{figure} "), styles.strong()),
    ])
}

/// The popover's lines, `width` wide.
pub fn lines(
    styles: &Styles,
    live: &LiveSnapshot,
    harness: Harness,
    width: usize,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let ktok = rampant_view::chat::context::ktok;
    match figures(live, harness) {
        None => out.push(Line::from(Span::styled(
            " The agent hasn't said how full its context is yet.",
            styles.faint(),
        ))),
        Some(f) => {
            let full = f.full();
            out.push(figure(
                styles,
                "Context",
                &format!("{} / {}", ktok(f.tokens), ktok(f.window)),
                width,
            ));
            let filled = (full * BAR as f32).round() as usize;
            let mark = (f.compacts_at)
                .map(|at| ((at as f32 / f.window as f32).min(1.) * BAR as f32) as usize);
            let mut bar = vec![Span::raw(" ")];
            for at in 0..BAR {
                let (glyph, style) = match (Some(at) == mark, at < filled) {
                    (true, _) => ("│", styles.fg(styles.colors.wait)),
                    (false, true) => ("█", tone(styles, full)),
                    (false, false) => ("░", styles.border()),
                };
                bar.push(Span::styled(glyph, style));
            }
            bar.push(Span::styled(
                format!(" {}%", (full * 100.).round() as u8),
                tone(styles, full),
            ));
            out.push(Line::from(bar));
            for (label, n) in f.parts().into_iter().flatten() {
                out.push(figure(styles, label, &n, width));
            }
            if let Some(foot) = f.foot() {
                out.push(Line::from(Span::styled(format!(" {foot}"), styles.faint())));
            }
        }
    }
    if let Some(usage) = &live.usage {
        out.push(Line::default());
        out.push(Line::from(Span::styled(
            " Used by this chat",
            styles.muted(),
        )));
        for (label, n) in usage_rows(usage) {
            out.push(figure(styles, label, &n, width));
        }
        for note in usage_notes(usage) {
            out.push(Line::from(Span::styled(format!(" {note}"), styles.faint())));
        }
    }
    out
}

impl View for ContextView {
    fn title(&self, _: &Ctx) -> String {
        "Context".into()
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Live {
            session: self.session,
        }]
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let Some(live) = self.live(ctx) else {
            buf.set_line(
                area.x,
                area.y,
                &Line::from(Span::styled(" Loading…", styles.faint())),
                area.width,
            );
            return;
        };
        let harness = ctx
            .sidebar
            .agent(self.session)
            .map_or(Harness::Claude, |a| a.harness);
        let width = usize::from(area.width).min(60);
        for (i, line) in lines(styles, live, harness, width).iter().enumerate() {
            let y = area.y + i as u16;
            if y + 1 >= area.bottom() {
                break;
            }
            buf.set_line(area.x, y, line, area.width);
        }
        let foot = Line::from(Span::styled(" Esc closes", styles.faint()));
        buf.set_line(area.x, area.bottom().saturating_sub(1), &foot, area.width);
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if is(key.pressed, "escape") || is(key.pressed, "q") || is(key.pressed, "enter") {
            out.ui(Ui::Close);
        }
        true
    }
}
