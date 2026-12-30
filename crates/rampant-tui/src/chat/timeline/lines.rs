//! Laying text out in terminal cells: styled pieces wrapped at words to a
//! width, under a prefix on each line, and the links they carry noted by
//! where they land.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// A run of text in one style, maybe a link.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
}

impl Piece {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
            link: None,
        }
    }

    pub fn link(text: impl Into<String>, style: Style, url: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style,
            link: Some(url.into()),
        }
    }
}

/// A link where it was laid out: its line, first column and width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub line: usize,
    pub col: u16,
    pub width: u16,
    pub url: String,
}

/// What a row draws: its lines and the links on them.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    pub lines: Vec<Line<'static>>,
    pub links: Vec<Link>,
    /// The pictures drawn over blank lines left for them
    /// ([`super::thumbs`]).
    pub pictures: Vec<super::thumbs::Spot>,
    /// The width the lines are laid out to.
    pub width: usize,
}

/// The width of `spans` in cells.
pub fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|s| s.content.width()).sum()
}

/// `text` cut to `width` cells, with `…` where it was cut.
pub fn ellipsis(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push('…');
    out
}

/// The plain text of `line`.
pub fn text_of(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

impl Lines {
    pub fn new(width: usize) -> Self {
        Self {
            width: width.max(1),
            ..Self::default()
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn blank(&mut self) {
        self.lines.push(Line::default());
    }

    pub fn push(&mut self, line: Line<'static>) {
        self.lines.push(line);
    }

    /// One line of `spans`, cut to the width.
    pub fn line(&mut self, spans: Vec<Span<'static>>) {
        let mut out = Vec::new();
        let mut room = self.width;
        for span in spans {
            if room == 0 {
                break;
            }
            let w = span.content.width();
            if w <= room {
                room -= w;
                out.push(span);
            } else {
                out.push(Span::styled(ellipsis(&span.content, room), span.style));
                room = 0;
            }
        }
        self.lines.push(Line::from(out));
    }

    /// `text` in `style`, wrapped, each line after `prefix`.
    pub fn text(&mut self, text: &str, style: Style, prefix: &[Span<'static>]) {
        self.wrap(&[Piece::new(text, style)], prefix, prefix);
    }

    /// `pieces` wrapped at words to the width: the first line after
    /// `first`, the others after `rest`. A `\n` starts a new line. A word
    /// wider than a line is cut where the line ends.
    pub fn wrap(&mut self, pieces: &[Piece], first: &[Span<'static>], rest: &[Span<'static>]) {
        let mut builder = Builder {
            out: self,
            line: first.to_vec(),
            used: spans_width(first),
            rest,
            empty: true,
            prefix: first.len(),
        };
        for piece in pieces {
            for (n, part) in piece.text.split('\n').enumerate() {
                if n > 0 {
                    builder.newline();
                }
                for word in words(part) {
                    builder.word(word, piece);
                }
            }
        }
        builder.finish();
    }

    /// Lines of `text` as they are, each cut to the width, after `prefix`:
    /// code and output, which don't wrap at words.
    pub fn verbatim(&mut self, text: &str, style: Style, prefix: &[Span<'static>]) {
        for line in text.split('\n') {
            let mut spans = prefix.to_vec();
            spans.push(Span::styled(line.replace('\t', "    "), style));
            self.line(spans);
        }
    }
}

/// The words and runs of spaces of `text`, in order.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let space = rest.starts_with(' ');
        let end = rest
            .find(|c: char| (c == ' ') != space)
            .unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after;
        Some(word)
    })
}

struct Builder<'a, 'r> {
    out: &'a mut Lines,
    line: Vec<Span<'static>>,
    used: usize,
    rest: &'r [Span<'static>],
    /// Nothing but the prefix is on the line.
    empty: bool,
    /// How many of the line's spans are its prefix's, which text never
    /// joins.
    prefix: usize,
}

impl Builder<'_, '_> {
    /// Drops the spaces a line ends in, past its prefix.
    fn trim(&mut self) {
        while self.line.len() > self.prefix {
            let last = self.line.last_mut().expect("past the prefix");
            let trimmed = last.content.trim_end_matches(' ').len();
            if trimmed > 0 {
                last.content.to_mut().truncate(trimmed);
                break;
            }
            self.line.pop();
        }
    }

    fn newline(&mut self) {
        self.trim();
        let line = std::mem::replace(&mut self.line, self.rest.to_vec());
        self.out.lines.push(Line::from(line));
        self.used = spans_width(self.rest);
        self.empty = true;
        self.prefix = self.rest.len();
    }

    fn word(&mut self, word: &str, piece: &Piece) {
        let width = self.out.width;
        let w = word.width();
        let space = word.starts_with(' ');
        if space {
            // Spaces at a line's end are dropped, as is a line's lead.
            if self.empty || self.used + w > width {
                if !self.empty {
                    self.newline();
                }
                return;
            }
            self.put(word, piece);
            return;
        }
        if self.used + w > width && !self.empty {
            self.newline();
        }
        if self.used + w <= width {
            self.put(word, piece);
            return;
        }
        // Wider than a line: cut it at the line's end, and again.
        let mut chunk = String::new();
        for c in word.chars() {
            let cw = c.width().unwrap_or(0);
            if self.used + chunk.width() + cw > width && !(chunk.is_empty() && self.empty) {
                if !chunk.is_empty() {
                    self.put(&std::mem::take(&mut chunk), piece);
                }
                self.newline();
            }
            chunk.push(c);
        }
        if !chunk.is_empty() {
            self.put(&chunk, piece);
        }
    }

    fn put(&mut self, text: &str, piece: &Piece) {
        if let Some(url) = &piece.link {
            let line = self.out.lines.len();
            let col = self.used as u16;
            let width = text.width() as u16;
            match self.out.links.last_mut() {
                // The same link going on across a space.
                Some(last)
                    if last.line == line && last.url == *url && last.col + last.width == col =>
                {
                    last.width += width;
                }
                _ => self.out.links.push(Link {
                    line,
                    col,
                    width,
                    url: url.clone(),
                }),
            }
        }
        self.used += text.width();
        self.empty = false;
        let past_prefix = self.line.len() > self.prefix;
        match self.line.last_mut() {
            Some(last) if last.style == piece.style && past_prefix => {
                last.content.to_mut().push_str(text);
            }
            _ => self.line.push(Span::styled(text.to_owned(), piece.style)),
        }
    }

    fn finish(mut self) {
        self.trim();
        let line = std::mem::take(&mut self.line);
        self.out.lines.push(Line::from(line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &Lines) -> Vec<String> {
        lines.lines.iter().map(text_of).collect()
    }

    #[test]
    fn text_wraps_at_words_under_its_prefix() {
        let mut lines = Lines::new(12);
        let prefix = [Span::raw("> ")];
        lines.text("one two three four five", Style::new(), &prefix);
        assert_eq!(texts(&lines), ["> one two", "> three four", "> five"]);
    }

    #[test]
    fn a_long_word_is_cut_at_the_line_s_end_and_newlines_break() {
        let mut lines = Lines::new(5);
        lines.text("abcdefghij\nxy", Style::new(), &[]);
        assert_eq!(texts(&lines), ["abcde", "fghij", "xy"]);
    }

    #[test]
    fn links_are_noted_where_they_land() {
        let mut lines = Lines::new(20);
        let pieces = [
            Piece::new("see ", Style::new()),
            Piece::link("the docs", Style::new(), "https://x.test"),
        ];
        lines.wrap(&pieces, &[], &[]);
        assert_eq!(
            lines.links,
            [Link {
                line: 0,
                col: 4,
                width: 8,
                url: "https://x.test".into()
            }]
        );
    }

    #[test]
    fn ellipsis_cuts_to_the_width() {
        assert_eq!(ellipsis("abcdef", 4), "abc…");
        assert_eq!(ellipsis("abc", 4), "abc");
    }
}
