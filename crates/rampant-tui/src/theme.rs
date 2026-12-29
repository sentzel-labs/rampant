//! The configured colour scheme as ratatui colours.
//!
//! The scheme is `rampant_theme`'s, as the app's config picks it
//! (`ui.theme`, or `ui.light_theme` / `ui.dark_theme` for `system`). Its
//! colours are drawn as 24-bit `Color::Rgb` where the terminal says it
//! takes them (`COLORTERM`), else as the nearest of the 256 or 16 colour
//! palettes. Translucent colours are mixed over the scheme's background
//! first, since a terminal cell has no alpha.

use rampant_model::config::{DEFAULT_DARK_THEME, ThemeId, ThemeSetting};
use rampant_protocol::AppConfig;
use rampant_theme::{ColorScheme, Rgba};
use ratatui::style::{Color, Modifier, Style};

/// How many colours the terminal draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Depth {
    #[default]
    TrueColor,
    Ansi256,
    Ansi16,
}

impl Depth {
    /// What the environment says the terminal draws: `COLORTERM` of
    /// `truecolor` or `24bit` for 24-bit colour, else a `TERM` naming
    /// 256 colours, else the 16 of the basic palette.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        let colorterm = var("COLORTERM").unwrap_or_default().to_ascii_lowercase();
        if colorterm.contains("truecolor") || colorterm.contains("24bit") {
            return Self::TrueColor;
        }
        if var("TERM").is_some_and(|t| t.contains("256")) {
            return Self::Ansi256;
        }
        Self::Ansi16
    }
}

/// The scheme to draw with and how to draw its colours.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub scheme: &'static ColorScheme,
    pub depth: Depth,
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(ThemeId::Default, Depth::TrueColor)
    }
}

impl Theme {
    pub fn new(id: ThemeId, depth: Depth) -> Self {
        Self {
            scheme: rampant_theme::get(id),
            depth,
        }
    }

    pub fn id(&self) -> ThemeId {
        self.scheme.id
    }

    /// `rgba` in the terminal's colours, mixed over the background if it
    /// is translucent.
    pub fn color(&self, rgba: Rgba) -> Color {
        let rgba = if rgba.a < 1. {
            rampant_theme::mix(Rgba { a: 1., ..rgba }, rgba.a, self.scheme.bg)
        } else {
            rgba
        };
        let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u8;
        let (r, g, b) = (byte(rgba.r), byte(rgba.g), byte(rgba.b));
        match self.depth {
            Depth::TrueColor => Color::Rgb(r, g, b),
            Depth::Ansi256 => Color::Indexed(ansi256(r, g, b)),
            Depth::Ansi16 => ansi16(r, g, b),
        }
    }

    /// The window's background and its body text.
    pub fn base(&self) -> Style {
        Style::new()
            .fg(self.color(self.scheme.text))
            .bg(self.color(self.scheme.bg))
    }

    /// The sidebar's surface.
    pub fn panel(&self) -> Style {
        Style::new()
            .fg(self.color(self.scheme.text))
            .bg(self.color(self.scheme.panel))
    }

    /// Text in `rgba` on whatever is behind it.
    pub fn fg(&self, rgba: Rgba) -> Style {
        Style::new().fg(self.color(rgba))
    }

    pub fn text(&self) -> Style {
        self.fg(self.scheme.text)
    }

    pub fn strong(&self) -> Style {
        self.fg(self.scheme.strong).add_modifier(Modifier::BOLD)
    }

    pub fn muted(&self) -> Style {
        self.fg(self.scheme.muted)
    }

    pub fn faint(&self) -> Style {
        self.fg(self.scheme.faint)
    }

    pub fn accent(&self) -> Style {
        self.fg(self.scheme.accent)
    }

    /// A selected line, as the list under the keyboard shows it.
    pub fn selected(&self, focused: bool) -> Style {
        let bg = if focused {
            self.scheme.sel
        } else {
            self.scheme.hover
        };
        Style::new().bg(self.color(bg))
    }

    /// A border or rule.
    pub fn border(&self) -> Style {
        self.fg(self.scheme.border)
    }

    /// The footer's surface.
    pub fn bar(&self) -> Style {
        Style::new()
            .fg(self.color(self.scheme.soft))
            .bg(self.color(self.scheme.panel_low))
    }

    /// A keycap, as the help card and the footer show keys.
    pub fn key(&self) -> Style {
        Style::new()
            .fg(self.color(self.scheme.strong))
            .bg(self.color(self.scheme.panel2))
            .add_modifier(Modifier::BOLD)
    }
}

/// The theme the config picks: `ui.theme`, or for `system` the light or
/// dark one as the terminal's background is ([`light_background`]); the
/// default dark theme before rampantd sent the config.
pub fn configured(config: Option<&AppConfig>, light: bool) -> ThemeId {
    let Some(config) = config else {
        return DEFAULT_DARK_THEME;
    };
    match config.theme {
        ThemeSetting::Fixed(id) => id,
        ThemeSetting::System if light => config.light_theme,
        ThemeSetting::System => config.dark_theme,
    }
}

/// Whether `COLORFGBG` (`fg;bg`, as rxvt, Konsole and iTerm2 set it)
/// names a light background: white or light grey. Dark when it says
/// nothing.
pub fn light_background(var: impl Fn(&str) -> Option<String>) -> bool {
    let Some(value) = var("COLORFGBG") else {
        return false;
    };
    let bg = value.rsplit(';').next().unwrap_or_default();
    matches!(bg, "7" | "15")
}

/// The nearest colour of the xterm 256 palette: its 6×6×6 cube or its
/// grey ramp, whichever is closer.
pub fn ansi256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let level = |c: u8| -> usize {
        (0..6)
            .min_by_key(|&i| (i32::from(STEPS[i]) - i32::from(c)).abs())
            .unwrap_or(0)
    };
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = (STEPS[ri], STEPS[gi], STEPS[bi]);
    let cube_index = 16 + 36 * ri + 6 * gi + bi;
    let avg = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let grey_step = (avg.saturating_sub(8) / 10).min(23) as u8;
    let grey = 8 + 10 * grey_step;
    let dist = |(cr, cg, cb): (u8, u8, u8)| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(cr, r) + d(cg, g) + d(cb, b)
    };
    if dist((grey, grey, grey)) < dist(cube) {
        232 + grey_step
    } else {
        cube_index as u8
    }
}

/// The nearest of the 16 basic colours, by their usual xterm values.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            (vars.iter())
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn colorterm_says_truecolor_and_term_says_256() {
        assert_eq!(
            Depth::detect(env(&[("COLORTERM", "truecolor")])),
            Depth::TrueColor
        );
        assert_eq!(
            Depth::detect(env(&[("COLORTERM", "24bit"), ("TERM", "xterm")])),
            Depth::TrueColor
        );
        assert_eq!(
            Depth::detect(env(&[("TERM", "xterm-256color")])),
            Depth::Ansi256
        );
        assert_eq!(Depth::detect(env(&[("TERM", "vt100")])), Depth::Ansi16);
    }

    #[test]
    fn opaque_colours_are_drawn_as_they_are() {
        let theme = Theme::default();
        let white = Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        };
        assert_eq!(theme.color(white), Color::Rgb(255, 255, 255));
    }

    #[test]
    fn translucent_colours_mix_over_the_background() {
        let theme = Theme::default();
        let bg = theme.color(theme.scheme.bg);
        let clear = Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 0.,
        };
        assert_eq!(theme.color(clear), bg);
    }

    #[test]
    fn the_palettes_find_the_nearest_colour() {
        assert_eq!(ansi256(0, 0, 0), 16);
        assert_eq!(ansi256(255, 255, 255), 231);
        assert_eq!(ansi256(255, 0, 0), 196);
        assert_eq!(ansi256(128, 128, 128), 244);
        assert_eq!(ansi16(250, 10, 10), Color::LightRed);
        assert_eq!(ansi16(10, 10, 10), Color::Black);
    }

    #[test]
    fn system_follows_the_terminal_background() {
        let config = AppConfig {
            theme: ThemeSetting::System,
            ..test_config()
        };
        assert!(light_background(env(&[("COLORFGBG", "0;15")])));
        assert!(!light_background(env(&[("COLORFGBG", "15;0")])));
        assert!(!light_background(env(&[])));
        assert_eq!(configured(Some(&config), true), config.light_theme);
        assert_eq!(configured(Some(&config), false), config.dark_theme);
        let fixed = AppConfig {
            theme: ThemeSetting::Fixed(ThemeId::Nord),
            ..test_config()
        };
        assert_eq!(configured(Some(&fixed), true), ThemeId::Nord);
        assert_eq!(configured(None, true), DEFAULT_DARK_THEME);
    }

    fn test_config() -> AppConfig {
        crate::testing::app_config()
    }
}
