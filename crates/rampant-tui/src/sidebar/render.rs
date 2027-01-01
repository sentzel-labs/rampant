//! Drawing the sidebar: a row per [`Row`], the cursor's highlighted
//! (brighter while the sidebar has the keyboard), the line the main pane
//! shows marked at the left edge, and chosen rows marked with a dot.

use rampant_view::sidebar::merge::Stage;
use rampant_view::sidebar::{GlyphTone, Mark, StatusGlyph};
use rampant_view::workspace::Selection;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::{Row, RowKey, RowKind, Sidebar};
use crate::theme::Theme;

/// The spinner's frames, a tenth of a second each.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// A glyph as the terminal draws it, `now_ms` turning the spinner.
pub fn glyph(glyph: StatusGlyph, now_ms: i64) -> &'static str {
    match glyph {
        StatusGlyph::Idle => "○",
        StatusGlyph::Running => SPINNER[(now_ms / 100).rem_euclid(10) as usize],
        StatusGlyph::Background => "◍",
        StatusGlyph::Failed => "✗",
        StatusGlyph::Stopped => "◌",
        StatusGlyph::Approval => "!",
        StatusGlyph::Ask => "?",
        StatusGlyph::Limited => "⏸",
        StatusGlyph::Done => "✓",
    }
}

/// The glyph leading a worktree's line while it merges, and a space.
pub fn merge_glyph(theme: &Theme, stage: Stage, now_ms: i64) -> Span<'static> {
    let s = theme.scheme;
    match stage {
        Stage::Queued => Span::styled("◷ ", theme.faint()),
        Stage::Running => Span::styled(
            format!("{} ", glyph(StatusGlyph::Running, now_ms)),
            theme.fg(s.run),
        ),
        Stage::Landed => Span::styled("✓ ", theme.fg(s.done)),
    }
}

pub fn tone(theme: &Theme, tone: GlyphTone) -> Style {
    let s = theme.scheme;
    theme.fg(match tone {
        GlyphTone::Faint => s.faint,
        GlyphTone::Muted => s.muted,
        GlyphTone::Soft => s.soft,
        GlyphTone::Accent => s.accent,
        GlyphTone::Run => s.run,
        GlyphTone::Wait => s.wait,
        GlyphTone::Ask => s.ask,
        GlyphTone::Fail => s.fail,
        GlyphTone::Done => s.done,
    })
}

/// Draws `sidebar` in `area`, scrolled to keep the cursor in view.
pub fn render(sidebar: &Sidebar, theme: &Theme, focused: bool, area: Rect, buf: &mut Buffer) {
    buf.set_style(area, theme.panel());
    let area = profile(sidebar, theme, area, buf);
    let height = usize::from(area.height);
    if height == 0 {
        return;
    }
    let rows = sidebar.rows();
    if rows.is_empty() {
        let text = Line::from(Span::styled(" No projects", theme.muted()));
        Paragraph::new(text).render(area, buf);
        return;
    }
    let cursor = sidebar.cursor_index();
    let offset = cursor.map_or(0, |s| (s + 1).saturating_sub(height));
    let now_ms = rampant_view::sidebar::now_ms();
    for (y, (i, row)) in rows
        .iter()
        .enumerate()
        .skip(offset)
        .take(height)
        .enumerate()
    {
        let rect = Rect {
            y: area.y + y as u16,
            height: 1,
            ..area
        };
        let mut style = Style::new();
        if Some(i) == cursor {
            style = theme.selected(focused);
            buf.set_style(rect, style);
        }
        let (left, right) = spans(sidebar, theme, row, now_ms);
        let right_width = Line::from(right.clone()).width() as u16;
        Paragraph::new(Line::from(left))
            .style(style)
            .render(rect, buf);
        if right_width > 0 && right_width + 8 < rect.width {
            let at = Rect {
                x: rect.x + rect.width - right_width - 1,
                width: right_width,
                ..rect
            };
            Paragraph::new(Line::from(right))
                .style(style)
                .render(at, buf);
        }
    }
}

/// With profiles to tell apart, the active one's name on the first row,
/// in its colour; the area
/// left below it.
fn profile(sidebar: &Sidebar, theme: &Theme, area: Rect, buf: &mut Buffer) -> Rect {
    let model = &sidebar.model;
    let active = (model.scope.as_deref()).and_then(|id| model.profile(id));
    let (Some(active), true, 2..) = (active, model.multi(), area.height) else {
        return area;
    };
    let dot = match hex(&active.color) {
        Some(rgba) => Style::new().fg(theme.color(rgba)),
        None => theme.accent(),
    };
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled("● ", dot),
        Span::styled(active.label.as_str(), theme.muted()),
    ]);
    Paragraph::new(line).render(Rect { height: 1, ..area }, buf);
    Rect {
        y: area.y + 1,
        height: area.height - 1,
        ..area
    }
}

/// `#rrggbb` as a colour.
fn hex(text: &str) -> Option<rampant_theme::Rgba> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6)?;
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    let part = |i| byte(i).map(|b| f32::from(b) / 255.);
    Some(rampant_theme::Rgba {
        r: part(0)?,
        g: part(2)?,
        b: part(4)?,
        a: 1.,
    })
}

/// What a row says on the left, and what it says right-aligned.
fn spans<'a>(
    sidebar: &Sidebar,
    theme: &Theme,
    row: &'a Row,
    now_ms: i64,
) -> (Vec<Span<'a>>, Vec<Span<'a>>) {
    let shows = |s: Selection| sidebar.shown == Some(s);
    let marker = match &row.key {
        RowKey::Line(s) if shows(*s) => Span::styled("▍", theme.accent()),
        RowKey::Card(w) if sidebar.shown_worktree.as_ref() == Some(w) => {
            Span::styled("▏", theme.faint())
        }
        _ => Span::raw(" "),
    };
    let chosen = match row.key {
        RowKey::Line(Selection::Agent(id)) if sidebar.chosen.ids().contains(&id) => {
            Span::styled("•", theme.accent())
        }
        RowKey::Card(ref w) if sidebar.chosen_worktrees.ids().contains(w) => {
            Span::styled("•", theme.accent())
        }
        _ => Span::raw(" "),
    };
    let indent = Span::raw(" ".repeat(usize::from(row.depth.saturating_sub(1)) * 2));
    let mut left = vec![marker, chosen, indent];
    let mut right = Vec::new();
    let number = |n: Option<usize>| n.map(|n| Span::styled(format!("{n}"), theme.faint()));
    match &row.kind {
        RowKind::Project {
            name,
            folded,
            needs_you,
            unread,
            muted,
            bare,
        } => {
            let fold = match (bare, folded) {
                (true, _) => "  ",
                (false, true) => "▸ ",
                (false, false) => "▾ ",
            };
            left.push(Span::styled(fold, theme.faint()));
            let group = match &row.key {
                RowKey::Project(id) => sidebar.model.projects.iter().find(|p| p.id == *id),
                _ => None,
            };
            if let Some(emoji) = group.and_then(super::icon::glyph) {
                left.push(Span::raw(format!("{emoji} ")));
            }
            left.push(Span::styled(name.as_str(), theme.strong()));
            if *muted {
                left.push(Span::styled(" (muted)", theme.faint()));
            }
            if let (true, RowKey::Project(id)) = (*folded, &row.key) {
                jobs(theme, sidebar.chips.project(id), &[], &mut right);
            }
            if *folded {
                if *needs_you > 0 {
                    right.push(Span::styled(
                        format!("!{needs_you}"),
                        theme.fg(theme.scheme.ask),
                    ));
                }
                if *unread > 0 {
                    right.push(Span::styled(
                        format!(" ✓{unread}"),
                        theme.fg(theme.scheme.done),
                    ));
                }
            }
        }
        RowKind::Card {
            label,
            main,
            diff,
            behind,
            pr,
            flags,
            tag,
            merge,
            landed,
        } => {
            let label_style = if *main { theme.muted() } else { theme.text() };
            // While a merge is what the line is about, its stage leads it.
            let stage = merge.as_ref().and_then(|m| m.stage());
            match stage {
                Some(stage) => left.push(merge_glyph(theme, stage, now_ms)),
                None => left.push(Span::styled("⎇ ", theme.faint())),
            }
            left.push(Span::styled(label.as_str(), label_style));
            if let Some(tag) = tag {
                left.push(Span::styled(format!(" {tag}"), theme.fg(theme.scheme.wait)));
            } else if let Some(merge) = merge {
                let (text, t) = merge.tag(now_ms);
                left.push(Span::styled(format!(" {text}"), tone(theme, t)));
            }
            if let Some(count) = landed.as_ref().filter(|c| c.shows(now_ms)) {
                left.push(Span::styled(" ✓", theme.fg(theme.scheme.done)));
                left.push(Span::styled(count.label(), theme.muted()));
            }
            if let Some((added, deleted)) = diff {
                right.push(Span::styled(
                    format!("+{added}"),
                    theme.fg(theme.scheme.done),
                ));
                right.push(Span::styled(
                    format!(" −{deleted} "),
                    theme.fg(theme.scheme.fail),
                ));
            }
            if let Some(n) = behind {
                right.push(Span::styled(format!("↓{n} "), theme.fg(theme.scheme.wait)));
            }
            // Its changes may weaken checks: its merge needs a look.
            if *flags > 0 {
                right.push(Span::styled(
                    format!("⚑{flags} "),
                    theme.fg(theme.scheme.fail),
                ));
            }
            if let Some(n) = pr {
                right.push(Span::styled(format!("#{n}"), theme.accent()));
            }
        }
        RowKind::Agent {
            title,
            glyph: g,
            tone: t,
            shortcut,
            note,
            unread,
            worker,
            detached,
            clock,
            armed,
            beside,
        } => {
            if *worker {
                left.push(Span::styled("└ ", theme.faint()));
            }
            left.push(Span::styled(glyph(*g, now_ms), tone(theme, *t)));
            left.push(Span::raw(" "));
            let mut style = if *detached {
                theme.muted()
            } else {
                theme.text()
            };
            if *unread {
                style = style.add_modifier(Modifier::BOLD);
            }
            left.push(Span::styled(title.as_str(), style));
            if let Some(note) = note {
                left.push(Span::styled(format!("  {note}"), theme.faint()));
            }
            if let RowKey::Line(Selection::Agent(id)) = row.key {
                let chip = sidebar.chips.agent(id, beside);
                let ports = sidebar.ports.agent(id, beside);
                jobs(theme, chip, &ports, &mut right);
            }
            if *armed {
                right.push(Span::styled("◷ ", theme.muted()));
            }
            if let Some(clock) = clock {
                right.push(Span::styled(clock.text.clone(), tone(theme, clock.tone)));
                right.push(Span::raw(" "));
            }
            right.extend(number(*shortcut));
        }
        RowKind::Window {
            name,
            shortcut,
            terminals,
            ids,
        } => {
            left.push(Span::styled("$", theme.muted()));
            left.push(Span::raw(" "));
            left.push(Span::styled(name.as_str(), theme.text()));
            if *terminals > 1 {
                left.push(Span::styled(format!("  {terminals}"), theme.faint()));
            }
            if let RowKey::Line(_) = row.key {
                let chip = sidebar.chips.window(ids);
                jobs(theme, chip, &sidebar.ports.window(ids), &mut right);
            }
            right.extend(number(*shortcut));
        }
        RowKind::Shell { name, shortcut } => {
            left.push(Span::styled("$", theme.muted()));
            left.push(Span::raw(" "));
            left.push(Span::styled(name.as_str(), theme.text()));
            if let RowKey::Line(Selection::Terminal(id)) = row.key {
                match sidebar.marks.get(id) {
                    Mark::Bell => left.push(Span::styled(" 🔔", theme.fg(theme.scheme.wait))),
                    Mark::Command => left.push(Span::styled(" •", theme.muted())),
                    Mark::None => {}
                }
            }
            if let RowKey::Line(Selection::Terminal(id)) = row.key {
                let chip = sidebar.chips.window(&[id]);
                jobs(theme, chip, &sidebar.ports.window(&[id]), &mut right);
            }
            right.extend(number(*shortcut));
        }
        RowKind::Workers { count } => {
            left.push(Span::styled(
                format!(
                    "└ {}",
                    rampant_view::fmt::plural(*count, "worker", "workers")
                ),
                theme.muted(),
            ));
        }
        RowKind::Quiet { count, open } => {
            let fold = if *open { "▾" } else { "▸" };
            left.push(Span::styled(
                format!(
                    "{fold} {}",
                    rampant_view::fmt::plural(*count, "quiet worktree", "quiet worktrees")
                ),
                theme.muted(),
            ));
        }
        RowKind::Former { branch, removed } => {
            left.push(Span::styled("⎇ ", theme.faint()));
            left.push(Span::styled(branch.as_str(), theme.muted()));
            let what = if *removed { " removed" } else { " not listed" };
            left.push(Span::styled(what, theme.faint()));
        }
        RowKind::Heading(text) => left.push(Span::styled(text.as_str(), theme.muted())),
        RowKind::Empty => left.push(Span::styled("No projects open", theme.muted())),
        RowKind::Remote(kind) => crate::remote::sidebar::spans(kind, theme, &mut left, &mut right),
    }
    (left, right)
}

/// A line's runaway chip, else its ports: the first, a web page's in the
/// accent, and how many more. The processes popover lists them all.
fn jobs<'a>(
    theme: &Theme,
    chip: Option<&rampant_view::resources::Chip>,
    ports: &[rampant_view::resources::LinePort],
    right: &mut Vec<Span<'a>>,
) {
    if let Some(chip) = chip {
        let color = if chip.red {
            theme.scheme.fail
        } else {
            theme.scheme.wait
        };
        right.push(Span::styled(format!("▲{} ", chip.label), theme.fg(color)));
        return;
    }
    let Some(first) = ports.first() else {
        return;
    };
    let style = if first.is_web() {
        theme.accent()
    } else {
        theme.muted()
    };
    right.push(Span::styled(format!(":{}", first.listener.port), style));
    if ports.len() > 1 {
        right.push(Span::styled(format!("+{}", ports.len() - 1), theme.faint()));
    }
    right.push(Span::raw(" "));
}
