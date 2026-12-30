//! The user's status bar items as text: what their programs print
//! ([`Picture`]), drawn with what a terminal has. Text is text; a dot is
//! `●`; a graph is a sparkline of block heights; a meter is a bar of
//! eighths; a ring a quarter-filled circle; cells small squares; a row and
//! a column are side by side; a stack is its first piece. Icons and SVG,
//! which a terminal can't draw, leave a `◆` where they were.
//!
//! Lengths in points become cells at about [`POINTS_PER_CELL`].

use rampant_model::status_bar::{Color as ItemColor, Hue, Picture, Piece, Shape, ThemeColor};
use rampant_protocol::{StatusItemRow, StatusItemState};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::theme::Theme;

/// How wide a cell is, in the points an item's lengths are given in.
pub const POINTS_PER_CELL: f32 = 7.;
/// A graph's points shown without a width.
const GRAPH_CELLS: usize = 8;
/// A meter's cells without a width.
const METER_CELLS: usize = 5;
const SPARKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

/// Where a piece is drawn, which decides what the theme's background is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Bar,
    Card,
}

/// What `row` shows in the bar: its picture's bar, or that it broke.
pub fn bar(row: &StatusItemRow, theme: &Theme) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    if let StatusItemState::Failed { .. } = row.state {
        out.push(Span::styled(
            format!("⚠ {}", row.name()),
            theme.fg(theme.scheme.fail),
        ));
        return out;
    }
    if let Some(picture) = &row.picture {
        pieces(&picture.bar, Place::Bar, theme, &mut out);
    }
    out
}

/// The lines of `picture`'s card, each piece on its own.
pub fn card(picture: &Picture, theme: &Theme) -> Vec<Vec<Span<'static>>> {
    (picture.card.iter())
        .map(|piece| {
            let mut line = Vec::new();
            one(piece, Place::Card, theme, &mut line);
            line
        })
        .collect()
}

/// The ids of the pieces of `picture` that can be clicked, with what each
/// says, bar first.
pub fn clickable(picture: &Picture) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for piece in picture.bar.iter().chain(&picture.card) {
        collect_ids(piece, &mut out);
    }
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn collect_ids(piece: &Piece, out: &mut Vec<(String, String)>) {
    if let Some(id) = &piece.id {
        let said = (piece.label.clone())
            .or_else(|| text_of(piece))
            .unwrap_or_else(|| id.clone());
        out.push((id.clone(), said));
    }
    if let Shape::Row { pieces, .. } | Shape::Column { pieces, .. } | Shape::Stack { pieces } =
        &piece.shape
    {
        for p in pieces {
            collect_ids(p, out);
        }
    }
}

/// The text a piece shows, if it is all text.
fn text_of(piece: &Piece) -> Option<String> {
    match &piece.shape {
        Shape::Text { text, .. } => Some(text.clone()),
        Shape::Row { pieces, .. } | Shape::Column { pieces, .. } => {
            let texts: Vec<_> = pieces.iter().filter_map(text_of).collect();
            (!texts.is_empty()).then(|| texts.join(" "))
        }
        _ => None,
    }
}

fn pieces(pieces: &[Piece], place: Place, theme: &Theme, out: &mut Vec<Span<'static>>) {
    for (i, piece) in pieces.iter().enumerate() {
        if i > 0 {
            out.push(Span::raw(" "));
        }
        one(piece, place, theme, out);
    }
}

fn one(piece: &Piece, place: Place, theme: &Theme, out: &mut Vec<Span<'static>>) {
    let paint = piece.color.map(|p| color(p.color, place, theme));
    let style = |quiet: Style| paint.map_or(quiet, |c| Style::default().fg(c));
    match &piece.shape {
        Shape::Text {
            text, bold, width, ..
        } => {
            let mut style = style(theme.text());
            if *bold {
                style = style.add_modifier(Modifier::BOLD);
            }
            let mut text = text.replace(['\n', '\r', '\t'], " ");
            let least = width.map_or(0, cells);
            let len = text.chars().count();
            if len < least {
                text.push_str(&" ".repeat(least - len));
            }
            out.push(Span::styled(text, style));
        }
        Shape::Icon { .. } | Shape::Svg { .. } => out.push(Span::styled("◆", style(theme.muted()))),
        Shape::Dot { .. } => out.push(Span::styled("●", style(theme.muted()))),
        Shape::Graph {
            points,
            min,
            max,
            width,
            ..
        } => {
            let n = width.map_or(GRAPH_CELLS, cells).max(1);
            out.push(Span::styled(
                sparkline(points, *min, *max, n),
                style(theme.muted()),
            ));
        }
        Shape::Meter { value, width, .. } => {
            let n = width.map_or(METER_CELLS, cells).max(1);
            let (filled, rest) = meter(*value, n);
            out.push(Span::styled(filled, style(theme.muted())));
            out.push(Span::styled(rest, theme.faint()));
        }
        Shape::Ring { value, .. } => out.push(Span::styled(ring(*value), style(theme.muted()))),
        Shape::Cells { cells, rows, .. } => {
            let per_row = cells.len().div_ceil((*rows).max(1) as usize).max(1);
            for (i, cell) in cells.iter().enumerate() {
                if i > 0 && i % per_row == 0 {
                    out.push(Span::raw(" "));
                }
                match cell {
                    Some(c) => out.push(Span::styled(
                        "■",
                        Style::default().fg(color(*c, place, theme)),
                    )),
                    None => out.push(Span::styled("□", theme.faint())),
                }
            }
        }
        Shape::Row { pieces: inner, .. } | Shape::Column { pieces: inner, .. } => {
            pieces(inner, place, theme, out);
        }
        Shape::Stack { pieces: inner } => {
            if let Some(first) = inner.first() {
                one(first, place, theme, out);
            }
        }
    }
}

/// `points` as cells, at least 1.
fn cells(points: f32) -> usize {
    (points / POINTS_PER_CELL).round().max(1.) as usize
}

/// The newest `n` of `points` as block heights between `min` and `max`;
/// a gap is a space.
pub fn sparkline(points: &[Option<f32>], min: Option<f32>, max: Option<f32>, n: usize) -> String {
    let shown = &points[points.len().saturating_sub(n)..];
    let values = || shown.iter().flatten().copied();
    let low = values().fold(f32::INFINITY, f32::min);
    let low = match min {
        Some(min) => min.min(low),
        None => low.min(0.),
    };
    let high = max.unwrap_or_else(|| values().fold(f32::NEG_INFINITY, f32::max));
    (shown.iter())
        .map(|p| match p {
            None => ' ',
            Some(v) if high <= low || !v.is_finite() => SPARKS[0],
            Some(v) => {
                let at = ((v - low) / (high - low)).clamp(0., 1.);
                SPARKS[((at * 7.).round() as usize).min(7)]
            }
        })
        .collect()
}

/// A bar `n` cells long filled to `value` (0 to 1), in eighths: what is
/// filled, then the rest.
pub fn meter(value: f32, n: usize) -> (String, String) {
    let eighths = (value.clamp(0., 1.) * (n * 8) as f32).round() as usize;
    let mut filled = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        filled.push(EIGHTHS[eighths % 8 - 1]);
    }
    let used = filled.chars().count();
    (filled, "░".repeat(n - used.min(n)))
}

/// A circle filled clockwise to `value`, by quarters.
pub fn ring(value: f32) -> &'static str {
    match (value.clamp(0., 1.) * 4.).round() as u8 {
        0 => "○",
        1 => "◔",
        2 => "◑",
        3 => "◕",
        _ => "●",
    }
}

/// An item's colour on the theme, mixed into the background at its
/// strength.
fn color(c: ItemColor, place: Place, theme: &Theme) -> Color {
    let s = theme.scheme;
    let solid = match c.hue {
        Hue::Theme(name) => match name {
            ThemeColor::Background => match place {
                Place::Bar => s.panel,
                Place::Card => s.panel2,
            },
            ThemeColor::Text => s.text,
            ThemeColor::Text2 => s.text2,
            ThemeColor::Muted => s.muted,
            ThemeColor::Faint => s.faint,
            ThemeColor::Wash => s.wash,
            ThemeColor::Accent => s.accent,
            ThemeColor::Green => s.run,
            ThemeColor::Orange => s.wait,
            ThemeColor::Red => s.fail,
            ThemeColor::Purple => s.merged,
            ThemeColor::Claude => s.claude,
        },
        Hue::Own(rgb) => rampant_theme::Rgba {
            r: ((rgb >> 16) & 0xff) as f32 / 255.,
            g: ((rgb >> 8) & 0xff) as f32 / 255.,
            b: (rgb & 0xff) as f32 / 255.,
            a: 1.,
        },
    };
    let back = match place {
        Place::Bar => s.panel,
        Place::Card => s.panel2,
    };
    let p = f32::from(c.percent.min(100)) / 100.;
    let mix = |a: f32, b: f32| a * p + b * (1. - p);
    theme.color(rampant_theme::Rgba {
        r: mix(solid.r, back.r),
        g: mix(solid.g, back.g),
        b: mix(solid.b, back.b),
        a: 1.,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn picture(line: &str) -> Picture {
        rampant_model::status_bar::read(line, &|_| Err("no files".into()))
            .expect("a picture")
            .picture
    }

    fn row(picture: Option<Picture>, state: StatusItemState) -> StatusItemRow {
        StatusItemRow {
            file: "cachy.py".into(),
            path: "/x/cachy.py".into(),
            state,
            picture: picture.map(Box::new),
            printed_ms: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn a_picture_s_bar_reads_as_text() {
        let theme = Theme::default();
        let p = picture(
            r#"{"bar": [{"dot": "green"}, "cachy", {"graph": [0, 50, 100], "max": 100}, {"meter": 0.5}, {"ring": 0.75}, "81%"]}"#,
        );
        let shown = text(&bar(
            &row(Some(p), StatusItemState::Running { since_ms: 0 }),
            &theme,
        ));
        assert_eq!(shown, "● cachy ▁▅█ ██▌░░ ◕ 81%");
    }

    #[test]
    fn a_broken_item_says_so_by_its_name() {
        let theme = Theme::default();
        let failed = StatusItemState::Failed {
            error: "exited with 1".into(),
            stderr: None,
            again_ms: None,
        };
        assert_eq!(text(&bar(&row(None, failed), &theme)), "⚠ cachy");
    }

    #[test]
    fn clickable_pieces_are_listed_by_what_they_say() {
        let p = picture(r#"{"bar": ["x"], "card": ["Up", {"text": "Sleep", "id": "sleep"}]}"#);
        assert_eq!(clickable(&p), [("sleep".to_owned(), "Sleep".to_owned())]);
    }

    #[test]
    fn sparklines_and_meters_scale() {
        assert_eq!(sparkline(&[Some(1.), None, Some(3.)], None, None, 8), "▃ █");
        assert_eq!(sparkline(&[Some(5.); 12], None, None, 4), "████");
        assert_eq!(meter(0., 4), (String::new(), "░░░░".into()));
        assert_eq!(meter(1., 2), ("██".into(), String::new()));
        assert_eq!(ring(0.), "○");
        assert_eq!(ring(1.), "●");
    }
}
