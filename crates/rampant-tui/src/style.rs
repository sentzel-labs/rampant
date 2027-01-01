//! The TUI's styles: each role the UI draws (text, muted text, accents,
//! status tones, selection, diffs, code) as the terminal's own colours.
//!
//! Everything is drawn in the default foreground and background
//! (`Color::Reset`), the 16 ANSI colours and modifiers, never RGB or the
//! 256-colour palette, so the terminal's own palette styles Rampant and
//! it reads in a light terminal as well as a dark one. Emphasis leans on
//! modifiers: a selection is reversed rather than given a background that
//! suits only one of them, and the faintest text is dimmed.
//!
//! Terminal panes are the exception: they draw their program's colours
//! (`crate::terminal::colors`).

use markup::highlight::Token;
use ratatui::style::{Color, Modifier, Style};

/// The colour of each role, as the terminal's palette draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    /// Body text, and the surfaces behind it: the terminal's own.
    pub text: Color,
    pub text2: Color,
    pub strong: Color,
    pub soft: Color,
    pub muted: Color,
    pub faint: Color,
    pub bg: Color,
    pub panel: Color,
    pub panel2: Color,
    /// Behind a meter's unfilled part.
    pub wash: Color,
    pub accent: Color,
    /// Running, connected, allowed.
    pub run: Color,
    /// Waiting for the user, nearly full.
    pub wait: Color,
    /// Failed, refused, full.
    pub fail: Color,
    pub done: Color,
    /// A question to the user.
    pub ask: Color,
    pub merged: Color,
    pub draft: Color,
    pub claude: Color,
    pub diff_added: Color,
    pub diff_removed: Color,
}

/// The colours every role takes.
pub const COLORS: Colors = Colors {
    text: Color::Reset,
    text2: Color::Reset,
    strong: Color::Reset,
    soft: Color::Reset,
    muted: Color::DarkGray,
    faint: Color::DarkGray,
    bg: Color::Reset,
    panel: Color::Reset,
    panel2: Color::Reset,
    wash: Color::DarkGray,
    accent: Color::Cyan,
    run: Color::Green,
    wait: Color::Yellow,
    fail: Color::Red,
    done: Color::Green,
    ask: Color::Blue,
    merged: Color::Magenta,
    draft: Color::DarkGray,
    claude: Color::LightRed,
    diff_added: Color::Green,
    diff_removed: Color::Red,
};

/// The styles the UI draws with, by role.
#[derive(Clone, Copy, Debug, Default)]
pub struct Styles {
    pub colors: Colors,
}

impl Default for Colors {
    fn default() -> Self {
        COLORS
    }
}

impl Styles {
    /// Text in `color` on whatever is behind it.
    pub fn fg(&self, color: Color) -> Style {
        Style::new().fg(color)
    }

    /// The window's background and its body text.
    pub fn base(&self) -> Style {
        Style::new().fg(Color::Reset).bg(Color::Reset)
    }

    /// The sidebar's surface: the window's.
    pub fn panel(&self) -> Style {
        self.base()
    }

    pub fn text(&self) -> Style {
        Style::new().fg(self.colors.text)
    }

    pub fn strong(&self) -> Style {
        Style::new()
            .fg(self.colors.strong)
            .add_modifier(Modifier::BOLD)
    }

    /// Secondary text: bright black, which terminals draw as a grey that
    /// reads on a light background and a dark one.
    pub fn muted(&self) -> Style {
        Style::new().fg(self.colors.muted)
    }

    /// Text quieter still: grey, dimmed.
    pub fn faint(&self) -> Style {
        Style::new()
            .fg(self.colors.faint)
            .add_modifier(Modifier::DIM)
    }

    pub fn accent(&self) -> Style {
        Style::new().fg(self.colors.accent)
    }

    /// A selected line: reversed under the keyboard, which reads in any
    /// palette; bold where the list hasn't the focus.
    pub fn selected(&self, focused: bool) -> Style {
        if focused {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        }
    }

    /// Selected text, as the mouse selects it.
    pub fn selection(&self) -> Style {
        Style::new().add_modifier(Modifier::REVERSED)
    }

    /// Find's matches, and the one it is at.
    pub fn found(&self, current: bool) -> Style {
        let style = Style::new().fg(Color::Black).bg(Color::Yellow);
        if current {
            style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            style
        }
    }

    /// A border or rule.
    pub fn border(&self) -> Style {
        Style::new().fg(Color::DarkGray)
    }

    /// The footer's surface.
    pub fn bar(&self) -> Style {
        self.base()
    }

    /// A keycap, as the help card and the footer show keys.
    pub fn key(&self) -> Style {
        Style::new().add_modifier(Modifier::BOLD)
    }

    /// Code's surface: the window's, the code told apart by its colours.
    pub fn well(&self) -> Style {
        Style::new()
    }

    /// The changed words of an added or a removed line: that line's
    /// colour, reversed.
    pub fn diff_mark(&self, added: bool) -> Style {
        let color = if added {
            self.colors.diff_added
        } else {
            self.colors.diff_removed
        };
        Style::new().fg(color).add_modifier(Modifier::REVERSED)
    }
}

/// The colour an alert of `kind` (`> [!NOTE]` and the like) is drawn in.
pub fn alert(kind: markup::AlertKind) -> Color {
    use markup::AlertKind;
    match kind {
        AlertKind::Note => Color::Blue,
        AlertKind::Tip => Color::Green,
        AlertKind::Important => Color::Magenta,
        AlertKind::Warning => Color::Yellow,
        AlertKind::Caution => Color::Red,
    }
}

/// The colour of a highlighted `token`.
pub fn token(token: Token) -> Color {
    match token {
        Token::Comment => Color::DarkGray,
        Token::Keyword
        | Token::Import
        | Token::Return
        | Token::Declaration
        | Token::FunctionKeyword => Color::Magenta,
        Token::String => Color::Green,
        Token::Escape | Token::Regexp | Token::RegexpEscape => Color::Cyan,
        Token::Number | Token::Boolean | Token::Constant => Color::Yellow,
        Token::Type | Token::BuiltinType => Color::Cyan,
        Token::Function | Token::BuiltinFunction | Token::Macro => Color::Blue,
        Token::BuiltinVariable | Token::Tag => Color::Red,
        Token::Attribute | Token::Annotation => Color::Yellow,
        Token::Heading | Token::Bold => Color::Blue,
        Token::ListMarker | Token::DiffRange => Color::Cyan,
        Token::Inserted => Color::Green,
        Token::Deleted | Token::Invalid => Color::Red,
        Token::Changed => Color::Yellow,
        Token::Operator
        | Token::Punctuation
        | Token::TagPunctuation
        | Token::Identifier
        | Token::Variable
        | Token::Parameter
        | Token::Property
        | Token::Key
        | Token::Italic => Color::Reset,
    }
}

/// The nearest of the 16 ANSI colours to `r`, `g`, `b`, by their usual
/// xterm values: how a colour the user wrote (a profile's, a status bar
/// item's) is drawn.
pub fn ansi16(r: u8, g: u8, b: u8) -> Color {
    const PALETTE: [(Color, (u8, u8, u8)); 16] = [
        (Color::Black, (0, 0, 0)),
        (Color::Red, (205, 0, 0)),
        (Color::Green, (0, 205, 0)),
        (Color::Yellow, (205, 205, 0)),
        (Color::Blue, (0, 0, 238)),
        (Color::Magenta, (205, 0, 205)),
        (Color::Cyan, (0, 205, 205)),
        (Color::Gray, (229, 229, 229)),
        (Color::DarkGray, (127, 127, 127)),
        (Color::LightRed, (255, 0, 0)),
        (Color::LightGreen, (0, 255, 0)),
        (Color::LightYellow, (255, 255, 0)),
        (Color::LightBlue, (92, 92, 255)),
        (Color::LightMagenta, (255, 0, 255)),
        (Color::LightCyan, (0, 255, 255)),
        (Color::White, (255, 255, 255)),
    ];
    let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
    PALETTE
        .iter()
        .min_by_key(|(_, (pr, pg, pb))| d(*pr, r) + d(*pg, g) + d(*pb, b))
        .map_or(Color::Reset, |(c, _)| *c)
}

/// `0xRRGGBB` as the nearest ANSI colour.
pub fn hex(rgb: u32) -> Color {
    ansi16((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `color` is one the terminal's palette draws.
    fn palette(color: Color) -> bool {
        !matches!(color, Color::Rgb(..) | Color::Indexed(_))
    }

    #[test]
    fn every_role_is_the_terminal_s_own_colour() {
        let c = COLORS;
        let all = [
            c.text,
            c.text2,
            c.strong,
            c.soft,
            c.muted,
            c.faint,
            c.bg,
            c.panel,
            c.panel2,
            c.wash,
            c.accent,
            c.run,
            c.wait,
            c.fail,
            c.done,
            c.ask,
            c.merged,
            c.draft,
            c.claude,
            c.diff_added,
            c.diff_removed,
        ];
        assert!(all.into_iter().all(palette));
        let s = Styles::default();
        for style in [
            s.base(),
            s.text(),
            s.strong(),
            s.muted(),
            s.faint(),
            s.accent(),
            s.selected(true),
            s.selected(false),
            s.selection(),
            s.found(true),
            s.border(),
            s.key(),
            s.diff_mark(true),
        ] {
            assert!(style.fg.is_none_or(palette), "{style:?}");
            assert!(style.bg.is_none_or(palette), "{style:?}");
        }
    }

    #[test]
    fn a_selection_reads_on_any_background() {
        let s = Styles::default();
        // Reversed: the terminal's own foreground on its background, swapped.
        assert!(s.selected(true).add_modifier.contains(Modifier::REVERSED));
        assert_eq!(s.selected(true).bg, None);
        // Dark text on yellow, whatever the terminal's background.
        assert_eq!(s.found(false).fg, Some(Color::Black));
    }

    #[test]
    fn written_colours_are_drawn_as_the_nearest_ansi_one() {
        assert_eq!(hex(0xfa0a0a), Color::LightRed);
        assert_eq!(hex(0x0a0a0a), Color::Black);
        assert_eq!(hex(0x00c000), Color::Green);
    }
}
