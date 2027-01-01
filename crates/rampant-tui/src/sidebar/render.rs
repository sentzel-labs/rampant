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
use crate::style::Styles;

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
pub fn merge_glyph(styles: &Styles, stage: Stage, now_ms: i64) -> Span<'static> {
    let s = styles.colors;
    match stage {
        Stage::Queued => Span::styled("◷ ", styles.faint()),
        Stage::Running => Span::styled(
            format!("{} ", glyph(StatusGlyph::Running, now_ms)),
            styles.fg(s.run),
        ),
        Stage::Landed => Span::styled("✓ ", styles.fg(s.done)),
    }
}

pub fn tone(styles: &Styles, tone: GlyphTone) -> Style {
    let s = styles.colors;
    styles.fg(match tone {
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
pub fn render(sidebar: &Sidebar, styles: &Styles, focused: bool, area: Rect, buf: &mut Buffer) {
    buf.set_style(area, styles.panel());
    let area = profile(sidebar, styles, area, buf);
    let height = usize::from(area.height);
    if height == 0 {
        return;
    }
    let rows = sidebar.rows();
    if rows.is_empty() {
        let text = Line::from(Span::styled(" No projects", styles.muted()));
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
            style = styles.selected(focused);
            buf.set_style(rect, style);
        }
        let (left, right) = spans(sidebar, styles, row, now_ms);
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
fn profile(sidebar: &Sidebar, styles: &Styles, area: Rect, buf: &mut Buffer) -> Rect {
    let model = &sidebar.model;
    let active = (model.scope.as_deref()).and_then(|id| model.profile(id));
    let (Some(active), true, 2..) = (active, model.multi(), area.height) else {
        return area;
    };
    let dot = match hex(&active.color) {
        Some(color) => Style::new().fg(color),
        None => styles.accent(),
    };
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled("● ", dot),
        Span::styled(active.label.as_str(), styles.muted()),
    ]);
    Paragraph::new(line).render(Rect { height: 1, ..area }, buf);
    Rect {
        y: area.y + 1,
        height: area.height - 1,
        ..area
    }
}

/// `#rrggbb` as the nearest of the terminal's colours.
fn hex(text: &str) -> Option<ratatui::style::Color> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6)?;
    u32::from_str_radix(digits, 16).ok().map(crate::style::hex)
}

/// What a row says on the left, and what it says right-aligned.
fn spans<'a>(
    sidebar: &Sidebar,
    styles: &Styles,
    row: &'a Row,
    now_ms: i64,
) -> (Vec<Span<'a>>, Vec<Span<'a>>) {
    let shows = |s: Selection| sidebar.shown == Some(s);
    let marker = match &row.key {
        RowKey::Line(s) if shows(*s) => Span::styled("▍", styles.accent()),
        RowKey::Card(w) if sidebar.shown_worktree.as_ref() == Some(w) => {
            Span::styled("▏", styles.faint())
        }
        _ => Span::raw(" "),
    };
    let chosen = match row.key {
        RowKey::Line(Selection::Agent(id)) if sidebar.chosen.ids().contains(&id) => {
            Span::styled("•", styles.accent())
        }
        RowKey::Card(ref w) if sidebar.chosen_worktrees.ids().contains(w) => {
            Span::styled("•", styles.accent())
        }
        _ => Span::raw(" "),
    };
    let indent = Span::raw(" ".repeat(usize::from(row.depth.saturating_sub(1)) * 2));
    let mut left = vec![marker, chosen, indent];
    let mut right = Vec::new();
    let number = |n: Option<usize>| n.map(|n| Span::styled(format!("{n}"), styles.faint()));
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
            left.push(Span::styled(fold, styles.faint()));
            let group = match &row.key {
                RowKey::Project(id) => sidebar.model.projects.iter().find(|p| p.id == *id),
                _ => None,
            };
            if let Some(emoji) = group.and_then(super::icon::glyph) {
                left.push(Span::raw(format!("{emoji} ")));
            }
            left.push(Span::styled(name.as_str(), styles.strong()));
            if *muted {
                left.push(Span::styled(" (muted)", styles.faint()));
            }
            if let (true, RowKey::Project(id)) = (*folded, &row.key) {
                jobs(styles, sidebar.chips.project(id), &[], &mut right);
            }
            if *folded {
                if *needs_you > 0 {
                    right.push(Span::styled(
                        format!("!{needs_you}"),
                        styles.fg(styles.colors.ask),
                    ));
                }
                if *unread > 0 {
                    right.push(Span::styled(
                        format!(" ✓{unread}"),
                        styles.fg(styles.colors.done),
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
            let label_style = if *main { styles.muted() } else { styles.text() };
            // While a merge is what the line is about, its stage leads it.
            let stage = merge.as_ref().and_then(|m| m.stage());
            match stage {
                Some(stage) => left.push(merge_glyph(styles, stage, now_ms)),
                None => left.push(Span::styled("⎇ ", styles.faint())),
            }
            left.push(Span::styled(label.as_str(), label_style));
            if let Some(tag) = tag {
                left.push(Span::styled(
                    format!(" {tag}"),
                    styles.fg(styles.colors.wait),
                ));
            } else if let Some(merge) = merge {
                let (text, t) = merge.tag(now_ms);
                left.push(Span::styled(format!(" {text}"), tone(styles, t)));
            }
            if let Some(count) = landed.as_ref().filter(|c| c.shows(now_ms)) {
                left.push(Span::styled(" ✓", styles.fg(styles.colors.done)));
                left.push(Span::styled(count.label(), styles.muted()));
            }
            if let Some((added, deleted)) = diff {
                right.push(Span::styled(
                    format!("+{added}"),
                    styles.fg(styles.colors.done),
                ));
                right.push(Span::styled(
                    format!(" −{deleted} "),
                    styles.fg(styles.colors.fail),
                ));
            }
            if let Some(n) = behind {
                right.push(Span::styled(
                    format!("↓{n} "),
                    styles.fg(styles.colors.wait),
                ));
            }
            // Its changes may weaken checks: its merge needs a look.
            if *flags > 0 {
                right.push(Span::styled(
                    format!("⚑{flags} "),
                    styles.fg(styles.colors.fail),
                ));
            }
            if let Some(n) = pr {
                right.push(Span::styled(format!("#{n}"), styles.accent()));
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
                left.push(Span::styled("└ ", styles.faint()));
            }
            left.push(Span::styled(glyph(*g, now_ms), tone(styles, *t)));
            left.push(Span::raw(" "));
            let mut style = if *detached {
                styles.muted()
            } else {
                styles.text()
            };
            if *unread {
                style = style.add_modifier(Modifier::BOLD);
            }
            left.push(Span::styled(title.as_str(), style));
            if let Some(note) = note {
                left.push(Span::styled(format!("  {note}"), styles.faint()));
            }
            if let RowKey::Line(Selection::Agent(id)) = row.key {
                let chip = sidebar.chips.agent(id, beside);
                let ports = sidebar.ports.agent(id, beside);
                jobs(styles, chip, &ports, &mut right);
            }
            if *armed {
                right.push(Span::styled("◷ ", styles.muted()));
            }
            if let Some(clock) = clock {
                right.push(Span::styled(clock.text.clone(), tone(styles, clock.tone)));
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
            left.push(Span::styled("$", styles.muted()));
            left.push(Span::raw(" "));
            left.push(Span::styled(name.as_str(), styles.text()));
            if *terminals > 1 {
                left.push(Span::styled(format!("  {terminals}"), styles.faint()));
            }
            if let RowKey::Line(_) = row.key {
                let chip = sidebar.chips.window(ids);
                jobs(styles, chip, &sidebar.ports.window(ids), &mut right);
            }
            right.extend(number(*shortcut));
        }
        RowKind::Shell { name, shortcut } => {
            left.push(Span::styled("$", styles.muted()));
            left.push(Span::raw(" "));
            left.push(Span::styled(name.as_str(), styles.text()));
            if let RowKey::Line(Selection::Terminal(id)) = row.key {
                match sidebar.marks.get(id) {
                    Mark::Bell => left.push(Span::styled(" 🔔", styles.fg(styles.colors.wait))),
                    Mark::Command => left.push(Span::styled(" •", styles.muted())),
                    Mark::None => {}
                }
            }
            if let RowKey::Line(Selection::Terminal(id)) = row.key {
                let chip = sidebar.chips.window(&[id]);
                jobs(styles, chip, &sidebar.ports.window(&[id]), &mut right);
            }
            right.extend(number(*shortcut));
        }
        RowKind::Workers { count } => {
            left.push(Span::styled(
                format!(
                    "└ {}",
                    rampant_view::fmt::plural(*count, "worker", "workers")
                ),
                styles.muted(),
            ));
        }
        RowKind::Quiet { count, open } => {
            let fold = if *open { "▾" } else { "▸" };
            left.push(Span::styled(
                format!(
                    "{fold} {}",
                    rampant_view::fmt::plural(*count, "quiet worktree", "quiet worktrees")
                ),
                styles.muted(),
            ));
        }
        RowKind::Former { branch, removed } => {
            left.push(Span::styled("⎇ ", styles.faint()));
            left.push(Span::styled(branch.as_str(), styles.muted()));
            let what = if *removed { " removed" } else { " not listed" };
            left.push(Span::styled(what, styles.faint()));
        }
        RowKind::Heading(text) => left.push(Span::styled(text.as_str(), styles.muted())),
        RowKind::Empty => left.push(Span::styled("No projects open", styles.muted())),
        RowKind::Remote(kind) => crate::remote::sidebar::spans(kind, styles, &mut left, &mut right),
    }
    (left, right)
}

/// A line's runaway chip, else its ports: the first, a web page's in the
/// accent, and how many more. The processes popover lists them all.
fn jobs<'a>(
    styles: &Styles,
    chip: Option<&rampant_view::resources::Chip>,
    ports: &[rampant_view::resources::LinePort],
    right: &mut Vec<Span<'a>>,
) {
    if let Some(chip) = chip {
        let color = if chip.red {
            styles.colors.fail
        } else {
            styles.colors.wait
        };
        right.push(Span::styled(format!("▲{} ", chip.label), styles.fg(color)));
        return;
    }
    let Some(first) = ports.first() else {
        return;
    };
    let style = if first.is_web() {
        styles.accent()
    } else {
        styles.muted()
    };
    right.push(Span::styled(format!(":{}", first.listener.port), style));
    if ports.len() > 1 {
        right.push(Span::styled(
            format!("+{}", ports.len() - 1),
            styles.faint(),
        ));
    }
    right.push(Span::raw(" "));
}
