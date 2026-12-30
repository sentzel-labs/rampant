//! Markdown's blocks ([`markup::Block`]) as terminal lines: headings,
//! lists and task lists, quotes and alerts, tables in box drawing, code on
//! the well with its syntax coloured, and inline code, emphasis and links.
//! Images stand as a line that names them.

use markup::highlight::Token;
use markup::{Alignment, Block, Span as MdSpan};
use rampant_theme::{Rgba, SyntaxScheme};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use unicode_width::UnicodeWidthStr;

use super::cites::Linker;
use super::lines::{Lines, Piece, ellipsis};
use crate::theme::Theme;

/// Draws markdown in `theme`.
#[derive(Clone, Copy)]
pub struct Md<'a> {
    pub theme: &'a Theme,
    /// The style of body text, which the rest of the inline styles go on.
    pub base: Style,
    /// Links the files and commits the text names, in a reply.
    pub cites: Option<&'a Linker>,
}

impl<'a> Md<'a> {
    pub fn new(theme: &'a Theme) -> Self {
        Self {
            theme,
            base: theme.text(),
            cites: None,
        }
    }

    /// Linking the files and commits the text names with `linker`.
    pub fn citing(self, linker: &'a Linker) -> Self {
        Self {
            cites: Some(linker),
            ..self
        }
    }

    /// `blocks`, a blank line between each, after `prefix`.
    pub fn blocks(&self, blocks: &[Block], out: &mut Lines, prefix: &[Span<'static>]) {
        for (n, block) in blocks.iter().enumerate() {
            if n > 0 {
                out.line(prefix.to_vec());
            }
            self.block(block, out, prefix);
        }
    }

    /// Item `ix` of `list`, as a part of a reply draws it alone.
    pub fn list_item(
        &self,
        list: &markup::List,
        ix: usize,
        out: &mut Lines,
        prefix: &[Span<'static>],
    ) {
        let Some(item) = list.items.get(ix) else {
            return;
        };
        let marker = match list.start {
            Some(start) => format!("{}. ", start + ix as u64),
            None => "• ".to_owned(),
        };
        let marker = match item.task {
            Some(true) => format!("{marker}☑ "),
            Some(false) => format!("{marker}☐ "),
            None => marker,
        };
        let mut first = prefix.to_vec();
        first.push(Span::styled(marker.clone(), self.theme.muted()));
        let mut rest = prefix.to_vec();
        rest.push(Span::raw(" ".repeat(marker.width())));
        for (n, block) in item.blocks.iter().enumerate() {
            let lead = if n == 0 { &first } else { &rest };
            if n > 0 && !list.tight {
                out.line(rest.clone());
            }
            match block {
                Block::Paragraph(spans) => {
                    let pieces = self.pieces(spans, self.base);
                    let pieces = if item.task == Some(true) {
                        dim(pieces, self.theme)
                    } else {
                        pieces
                    };
                    out.wrap(&pieces, lead, &rest);
                }
                other => {
                    if n == 0 {
                        // The marker stands on a line of its own.
                        out.line(first.clone());
                    }
                    self.block(other, out, &rest);
                }
            }
        }
        if item.blocks.is_empty() {
            out.line(first);
        }
    }

    pub fn block(&self, block: &Block, out: &mut Lines, prefix: &[Span<'static>]) {
        let theme = self.theme;
        match block {
            Block::Paragraph(spans) => {
                out.wrap(&self.pieces(spans, self.base), prefix, prefix);
            }
            Block::Heading { level, spans } => {
                let mut style = self.base.patch(theme.strong());
                if *level <= 1 {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
                if *level >= 4 {
                    style = theme.muted().add_modifier(Modifier::BOLD);
                }
                out.wrap(&self.pieces(spans, style), prefix, prefix);
            }
            Block::List(list) => {
                for ix in 0..list.items.len() {
                    if ix > 0 && !list.tight {
                        out.line(prefix.to_vec());
                    }
                    self.list_item(list, ix, out, prefix);
                }
            }
            Block::Quote { blocks, .. } => {
                let mut inner = prefix.to_vec();
                inner.push(Span::styled("│ ", theme.border()));
                let md = Self {
                    base: theme.muted(),
                    ..*self
                };
                md.blocks(blocks, out, &inner);
            }
            Block::Alert { kind, blocks } => {
                let color = alert_color(theme, *kind);
                let mut inner = prefix.to_vec();
                inner.push(Span::styled("│ ", theme.fg(color)));
                let mut head = inner.clone();
                head.push(Span::styled(
                    kind.label().to_owned(),
                    theme.fg(color).add_modifier(Modifier::BOLD),
                ));
                out.line(head);
                self.blocks(blocks, out, &inner);
            }
            Block::Code {
                lang,
                filename,
                text,
                ..
            } => self.code(lang.as_deref(), filename.as_deref(), text, out, prefix),
            Block::Table(table) => self.table(table, out, prefix),
            Block::Rule => {
                let room = out.width.saturating_sub(super::lines::spans_width(prefix));
                let mut spans = prefix.to_vec();
                spans.push(Span::styled("─".repeat(room), theme.border()));
                out.line(spans);
            }
            Block::Html(html) => out.verbatim(html.trim_end(), theme.muted(), prefix),
            Block::Aligned { block, .. } => self.block(block, out, prefix),
            Block::Details {
                open,
                summary,
                blocks,
            } => {
                let mark = if *open { "▾ " } else { "▸ " };
                let mut first = prefix.to_vec();
                first.push(Span::styled(mark, theme.muted()));
                let mut rest = prefix.to_vec();
                rest.push(Span::raw("  "));
                out.wrap(&self.pieces(summary, self.base), &first, &rest);
                if *open {
                    self.blocks(blocks, out, &rest);
                }
            }
            Block::Grid(grid) => {
                for (n, row) in grid.rows.iter().enumerate() {
                    if n > 0 {
                        out.line(prefix.to_vec());
                    }
                    for cell in row {
                        let md = if cell.header {
                            Self {
                                base: self.base.add_modifier(Modifier::BOLD),
                                ..*self
                            }
                        } else {
                            *self
                        };
                        md.blocks(&cell.blocks, out, prefix);
                    }
                }
            }
        }
    }

    /// Inline `spans` as pieces on `base`.
    pub fn pieces(&self, spans: &[MdSpan], base: Style) -> Vec<Piece> {
        let theme = self.theme;
        spans
            .iter()
            .flat_map(|span| {
                let mut style = base;
                let s = span.style;
                if s.strong {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if s.emph {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                if s.strike {
                    style = style.add_modifier(Modifier::CROSSED_OUT);
                }
                if s.code {
                    style = style
                        .fg(theme.color(theme.scheme.strong))
                        .bg(theme.color(theme.scheme.well));
                }
                if s.kbd {
                    style = theme.key();
                }
                if let Some(image) = &span.image {
                    let alt = if span.text.trim().is_empty() {
                        image.rsplit('/').next().unwrap_or(image).to_owned()
                    } else {
                        span.text.clone()
                    };
                    // A link, which the chat's hints open in the picture
                    // viewer, or the browser ([`crate::external::picture`]).
                    return vec![Piece::link(
                        format!("[image {alt}]"),
                        theme.faint().add_modifier(Modifier::UNDERLINED),
                        image.clone(),
                    )];
                }
                let linked = style
                    .fg(theme.color(theme.scheme.accent))
                    .add_modifier(Modifier::UNDERLINED);
                match (&span.link, self.cites) {
                    (Some(url), _) => vec![Piece::link(span.text.clone(), linked, url.clone())],
                    (None, Some(linker)) if s.code => match linker.link(span.text.trim(), false) {
                        Some(url) => vec![Piece::link(span.text.clone(), linked, url)],
                        None => vec![Piece::new(span.text.clone(), style)],
                    },
                    (None, Some(linker)) => cited(&span.text, style, linked, linker),
                    (None, None) => vec![Piece::new(span.text.clone(), style)],
                }
            })
            .collect()
    }

    /// A fenced block on the well, its syntax coloured where a grammar for
    /// its language is known, each line cut to the width.
    pub fn code(
        &self,
        lang: Option<&str>,
        filename: Option<&str>,
        text: &str,
        out: &mut Lines,
        prefix: &[Span<'static>],
    ) {
        let theme = self.theme;
        let well = Style::new()
            .bg(theme.color(theme.scheme.well))
            .fg(theme.color(theme.scheme.text));
        let label = filename.or(lang).filter(|l| !l.is_empty());
        if let Some(label) = label {
            let mut head = prefix.to_vec();
            head.push(Span::styled(format!(" {label} "), theme.faint()));
            out.line(head);
        }
        let tokens = lang
            .filter(|_| text.len() < 20_000)
            .and_then(|lang| markup::highlight::classify(lang, text));
        let room = out.width.saturating_sub(super::lines::spans_width(prefix));
        let mut at = 0;
        for line in text.split('\n') {
            let start = at;
            at += line.len() + 1;
            let mut spans = prefix.to_vec();
            spans.push(Span::styled(" ", well));
            let mut used = 1;
            let mut push = |piece: &str, style: Style, spans: &mut Vec<Span<'static>>| {
                let piece = piece.replace('\t', "    ");
                let w = piece.width();
                if used >= room {
                    return;
                }
                if used + w > room {
                    spans.push(Span::styled(ellipsis(&piece, room - used), style));
                    used = room;
                } else {
                    spans.push(Span::styled(piece, style));
                    used += w;
                }
            };
            match &tokens {
                Some(tokens) => {
                    let mut pos = start;
                    let end = start + line.len();
                    for (range, token) in tokens.iter() {
                        if range.end <= pos || range.start >= end {
                            continue;
                        }
                        let from = range.start.max(pos);
                        if from > pos {
                            push(&text[pos..from], well, &mut spans);
                        }
                        let to = range.end.min(end);
                        let style = well.fg(theme.color(token_color(&theme.scheme.syntax, *token)));
                        let style = match token {
                            Token::Bold | Token::Heading | Token::RegexpEscape => {
                                style.add_modifier(Modifier::BOLD)
                            }
                            Token::Italic => style.add_modifier(Modifier::ITALIC),
                            _ => style,
                        };
                        push(&text[from..to], style, &mut spans);
                        pos = to;
                    }
                    if pos < end {
                        push(&text[pos..end], well, &mut spans);
                    }
                }
                None => push(line, well, &mut spans),
            }
            // The well fills the line.
            if used < room {
                spans.push(Span::styled(" ".repeat(room - used), well));
            }
            out.line(spans);
        }
    }

    /// A table in box drawing, its columns as wide as their cells up to an
    /// even share of the width; a cell that doesn't fit is cut.
    fn table(&self, table: &markup::Table, out: &mut Lines, prefix: &[Span<'static>]) {
        let theme = self.theme;
        let cols = table.alignments.len().max(table.header.len());
        if cols == 0 {
            return;
        }
        let text = |spans: &[MdSpan]| -> String {
            spans
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
                .replace('\n', " ")
        };
        let header: Vec<String> = (0..cols)
            .map(|c| table.header.get(c).map_or(String::new(), |s| text(s)))
            .collect();
        let rows: Vec<Vec<String>> = (table.rows.iter())
            .map(|r| {
                (0..cols)
                    .map(|c| r.get(c).map_or(String::new(), |s| text(s)))
                    .collect()
            })
            .collect();
        let mut widths: Vec<usize> = (0..cols)
            .map(|c| {
                std::iter::once(&header[c])
                    .chain(rows.iter().map(|r| &r[c]))
                    .map(|t| t.width())
                    .max()
                    .unwrap_or(0)
                    .max(1)
            })
            .collect();
        let room = out
            .width
            .saturating_sub(super::lines::spans_width(prefix))
            .saturating_sub(3 * cols + 1);
        // Narrow the widest columns until the table fits.
        while widths.iter().sum::<usize>() > room {
            let Some(widest) = (0..cols).max_by_key(|&c| widths[c]) else {
                break;
            };
            if widths[widest] <= 3 {
                break;
            }
            widths[widest] -= 1;
        }
        let border = theme.border();
        let rule = |left: &str, mid: &str, right: &str| {
            let mut spans = prefix.to_vec();
            let mut s = left.to_owned();
            for (c, w) in widths.iter().enumerate() {
                s.push_str(&"─".repeat(w + 2));
                s.push_str(if c + 1 == cols { right } else { mid });
            }
            spans.push(Span::styled(s, border));
            spans
        };
        let row = |cells: &[String], style: Style| {
            let mut spans = prefix.to_vec();
            spans.push(Span::styled("│", border));
            for (c, cell) in cells.iter().enumerate() {
                let w = widths[c];
                let cell = ellipsis(cell, w);
                let pad = w.saturating_sub(cell.width());
                let (l, r) = match table.alignments.get(c) {
                    Some(Alignment::Right) => (pad, 0),
                    Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                spans.push(Span::styled(
                    format!(" {}{cell}{} ", " ".repeat(l), " ".repeat(r)),
                    style,
                ));
                spans.push(Span::styled("│", border));
            }
            spans
        };
        out.line(rule("┌", "┬", "┐"));
        out.line(row(&header, self.base.add_modifier(Modifier::BOLD)));
        out.line(rule("├", "┼", "┤"));
        for r in &rows {
            out.line(row(r, self.base));
        }
        out.line(rule("└", "┴", "┘"));
    }
}

fn dim(pieces: Vec<Piece>, theme: &Theme) -> Vec<Piece> {
    pieces
        .into_iter()
        .map(|p| Piece {
            style: p.style.patch(theme.muted()),
            ..p
        })
        .collect()
}

fn alert_color(theme: &Theme, kind: markup::AlertKind) -> Rgba {
    let m = &theme.scheme.markup;
    match kind {
        markup::AlertKind::Note => m.alert_note,
        markup::AlertKind::Tip => m.alert_tip,
        markup::AlertKind::Important => m.alert_important,
        markup::AlertKind::Warning => m.alert_warning,
        markup::AlertKind::Caution => m.alert_caution,
    }
}

/// The colour of `token` in `syntax`.
pub fn token_color(syntax: &SyntaxScheme, token: Token) -> Rgba {
    match token {
        Token::Comment => syntax.comment,
        Token::Keyword => syntax.keyword,
        Token::Import => syntax.import,
        Token::Return => syntax.return_,
        Token::Declaration => syntax.declaration,
        Token::FunctionKeyword => syntax.function_keyword,
        Token::Operator => syntax.operator,
        Token::Punctuation => syntax.punctuation,
        Token::TagPunctuation => syntax.tag_punctuation,
        Token::String => syntax.string,
        Token::Escape => syntax.escape,
        Token::Regexp | Token::RegexpEscape => syntax.regexp,
        Token::Number => syntax.number,
        Token::Boolean => syntax.boolean,
        Token::Constant => syntax.constant,
        Token::Type => syntax.ty,
        Token::BuiltinType => syntax.builtin_type,
        Token::Function => syntax.function,
        Token::BuiltinFunction => syntax.builtin_function,
        Token::Macro => syntax.macro_,
        Token::Identifier => syntax.identifier,
        Token::Variable => syntax.variable,
        Token::BuiltinVariable => syntax.builtin_variable,
        Token::Parameter => syntax.parameter,
        Token::Property => syntax.property,
        Token::Key => syntax.key,
        Token::Tag => syntax.tag,
        Token::Attribute => syntax.attribute,
        Token::Annotation => syntax.annotation,
        Token::Heading | Token::Bold => syntax.heading,
        Token::ListMarker => syntax.list_marker,
        Token::Italic => syntax.identifier,
        Token::Inserted => syntax.inserted,
        Token::Deleted => syntax.deleted,
        Token::Changed => syntax.changed,
        Token::DiffRange => syntax.diff_range,
        Token::Invalid => syntax.invalid,
    }
}

/// Plain `text` in `style`, the files and commits it names linked in
/// `linked`.
fn cited(text: &str, style: Style, linked: Style, linker: &Linker) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut at = 0;
    for range in markup::file_links::candidates(text) {
        let Some(url) = linker.link(&text[range.clone()], true) else {
            continue;
        };
        if range.start > at {
            pieces.push(Piece::new(&text[at..range.start], style));
        }
        pieces.push(Piece::link(&text[range.clone()], linked, url));
        at = range.end;
    }
    if at < text.len() || pieces.is_empty() {
        pieces.push(Piece::new(&text[at..], style));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::timeline::lines::text_of;

    fn draw(markdown: &str, width: usize) -> Vec<String> {
        let theme = Theme::default();
        let doc = markup::github::parse_reply(markdown);
        let mut out = Lines::new(width);
        Md::new(&theme).blocks(&doc.blocks, &mut out, &[]);
        out.lines.iter().map(text_of).collect()
    }

    #[test]
    fn the_kitchen_sink_draws_every_kind_of_block() {
        let sink = include_str!("../../../../rampant-view/fixtures/markdown-kitchen-sink.md");
        let lines = draw(sink, 80);
        let text = lines.join("\n");
        // Every line fits.
        for line in &lines {
            assert!(line.width() <= 80, "{line:?}");
        }
        assert!(text.contains("┌"), "a table:\n{text}");
        assert!(
            text.contains("• ") || text.contains("1. "),
            "a list:\n{text}"
        );
        assert!(text.contains("│ "), "a quote:\n{text}");
    }

    #[test]
    fn lists_quotes_and_tasks_have_their_markers() {
        let lines = draw(
            "- one\n- two\n\n1. first\n\n> said\n\n- [x] done\n- [ ] todo",
            40,
        );
        assert_eq!(
            lines,
            [
                "• one",
                "• two",
                "",
                "1. first",
                "",
                "│ said",
                "",
                "• ☑ done",
                "• ☐ todo"
            ]
        );
    }

    #[test]
    fn a_table_is_boxed_and_fits() {
        let lines = draw("| a | bb |\n|---|---:|\n| 1 | 22 |", 40);
        assert_eq!(
            lines,
            [
                "┌───┬────┐",
                "│ a │ bb │",
                "├───┼────┤",
                "│ 1 │ 22 │",
                "└───┴────┘"
            ]
        );
    }

    #[test]
    fn code_sits_on_the_well_and_links_are_noted() {
        let theme = Theme::default();
        let doc =
            markup::github::parse_reply("```rust\nfn main() {}\n```\n\n[docs](https://d.test)");
        let mut out = Lines::new(30);
        Md::new(&theme).blocks(&doc.blocks, &mut out, &[]);
        let text: Vec<String> = out.lines.iter().map(text_of).collect();
        assert_eq!(text[0].trim(), "rust");
        assert!(text[1].starts_with(" fn main() {}"), "{text:?}");
        assert_eq!(text[1].width(), 30);
        assert_eq!(out.links.len(), 1);
        assert_eq!(out.links[0].url, "https://d.test");
    }
}
