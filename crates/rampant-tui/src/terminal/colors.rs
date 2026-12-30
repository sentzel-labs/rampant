//! The shim's symbolic colours as the TUI draws them: through the
//! configured scheme's terminal palette, with the program's changes to it
//! (`Screen::palette`, `Screen::default_colors`), as the desktop
//! terminal's `TerminalTheme` resolves them.

use std::collections::BTreeMap;

use rampant_shim_protocol::{Color, DefaultColors, NamedColor, Rgb};
use rampant_theme::TerminalScheme;
use ratatui::style::Color as Tui;

use crate::theme::{self, Depth};

/// How much dim text and the `Dim*` named colours keep of their colour.
const DIM: f32 = 0.66;

/// What a screen's colours resolve with.
pub struct Palette<'a> {
    pub scheme: &'a TerminalScheme,
    pub depth: Depth,
    /// Palette entries the program set.
    pub changed: &'a BTreeMap<u8, Rgb>,
    /// Default colours the program set.
    pub defaults: DefaultColors,
}

fn rgb([r, g, b]: [u8; 3]) -> Rgb {
    Rgb { r, g, b }
}

impl Palette<'_> {
    pub fn foreground(&self) -> Rgb {
        self.defaults.fg.unwrap_or(rgb(self.scheme.foreground))
    }

    pub fn background(&self) -> Rgb {
        self.defaults.bg.unwrap_or(rgb(self.scheme.background))
    }

    pub fn cursor(&self) -> Rgb {
        self.defaults.cursor.unwrap_or(rgb(self.scheme.cursor))
    }

    /// The colour `color` stands for.
    pub fn resolve(&self, color: Color) -> Rgb {
        match color {
            Color::Rgb(c) => c,
            Color::Indexed(i) => self.indexed(i),
            Color::Named(named) => {
                let dim = |i: u8| self.dim(self.indexed(i));
                match named {
                    NamedColor::Foreground => self.foreground(),
                    NamedColor::Background => self.background(),
                    NamedColor::Cursor => self.cursor(),
                    NamedColor::BrightForeground => rgb(self.scheme.bright_foreground),
                    NamedColor::DimForeground => self.dim(self.foreground()),
                    NamedColor::DimBlack => dim(0),
                    NamedColor::DimRed => dim(1),
                    NamedColor::DimGreen => dim(2),
                    NamedColor::DimYellow => dim(3),
                    NamedColor::DimBlue => dim(4),
                    NamedColor::DimMagenta => dim(5),
                    NamedColor::DimCyan => dim(6),
                    NamedColor::DimWhite => dim(7),
                }
            }
        }
    }

    /// `color` as the terminal the TUI runs in draws it. On a terminal
    /// without 24-bit colour, an unchanged palette entry is drawn as that
    /// terminal's own entry, which is what the program meant.
    pub fn draw(&self, color: Color) -> Tui {
        if let Color::Indexed(i) = color
            && !self.changed.contains_key(&i)
            && (self.depth == Depth::Ansi256 || (self.depth == Depth::Ansi16 && i < 16))
        {
            return Tui::Indexed(i);
        }
        self.draw_rgb(self.resolve(color))
    }

    pub fn draw_rgb(&self, c: Rgb) -> Tui {
        match self.depth {
            Depth::TrueColor => Tui::Rgb(c.r, c.g, c.b),
            Depth::Ansi256 => Tui::Indexed(theme::ansi256(c.r, c.g, c.b)),
            Depth::Ansi16 => theme::ansi16(c.r, c.g, c.b),
        }
    }

    pub fn dim(&self, c: Rgb) -> Rgb {
        if self.scheme.dim_toward_bg {
            mix(self.background(), c, DIM)
        } else {
            let f = |v: u8| (f32::from(v) * DIM).round() as u8;
            Rgb {
                r: f(c.r),
                g: f(c.g),
                b: f(c.b),
            }
        }
    }

    fn indexed(&self, i: u8) -> Rgb {
        if let Some(c) = self.changed.get(&i) {
            return *c;
        }
        match i {
            0..=15 => rgb(self.scheme.ansi[usize::from(i)]),
            16..=231 => {
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                let n = i - 16;
                Rgb {
                    r: level(n / 36),
                    g: level(n / 6 % 6),
                    b: level(n % 6),
                }
            }
            _ => {
                let v = 8 + (i - 232) * 10;
                Rgb { r: v, g: v, b: v }
            }
        }
    }
}

/// `from` moved `amount` (0 to 1) of the way to `to`.
fn mix(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let f = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
    Rgb {
        r: f(from.r, to.r),
        g: f(from.g, to.g),
        b: f(from.b, to.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_model::config::ThemeId;

    fn hex(v: u32) -> Rgb {
        Rgb {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        }
    }

    fn palette<'a>(
        scheme: &'a TerminalScheme,
        changed: &'a BTreeMap<u8, Rgb>,
        depth: Depth,
    ) -> Palette<'a> {
        Palette {
            scheme,
            depth,
            changed,
            defaults: DefaultColors::default(),
        }
    }

    #[test]
    fn palette_changes_override_the_theme_and_cube() {
        let scheme = &rampant_theme::get(ThemeId::Default).terminal;
        let mut changed = BTreeMap::new();
        let p = palette(scheme, &changed, Depth::TrueColor);
        assert_eq!(p.resolve(Color::Indexed(1)), rgb(scheme.ansi[1]));
        assert_eq!(p.resolve(Color::Indexed(196)), hex(0xff0000));
        assert_eq!(p.resolve(Color::Indexed(232)), hex(0x080808));
        assert_eq!(p.resolve(Color::Indexed(255)), hex(0xeeeeee));
        assert_eq!(
            p.resolve(Color::Named(NamedColor::DimRed)),
            p.dim(rgb(scheme.ansi[1]))
        );
        changed.insert(196, hex(0x123456));
        let p = palette(scheme, &changed, Depth::TrueColor);
        assert_eq!(p.resolve(Color::Indexed(196)), hex(0x123456));
        assert_eq!(p.draw(Color::Indexed(196)), Tui::Rgb(0x12, 0x34, 0x56));
    }

    #[test]
    fn dim_blends_toward_a_light_background() {
        let latte = &rampant_theme::get(ThemeId::CatppuccinLatte).terminal;
        assert!(latte.dim_toward_bg);
        let changed = BTreeMap::new();
        let p = palette(latte, &changed, Depth::TrueColor);
        let dim = p.resolve(Color::Named(NamedColor::DimForeground));
        assert_eq!(dim, mix(rgb(latte.background), rgb(latte.foreground), DIM));
    }

    #[test]
    fn the_program_s_default_colours_win() {
        let scheme = &rampant_theme::get(ThemeId::Default).terminal;
        let changed = BTreeMap::new();
        let mut p = palette(scheme, &changed, Depth::TrueColor);
        p.defaults.bg = Some(hex(0x010203));
        assert_eq!(p.resolve(Color::bg()), hex(0x010203));
        assert_eq!(p.resolve(Color::fg()), rgb(scheme.foreground));
    }

    #[test]
    fn fewer_colours_keep_the_program_s_palette_entries() {
        let scheme = &rampant_theme::get(ThemeId::Default).terminal;
        let changed = BTreeMap::new();
        let p = palette(scheme, &changed, Depth::Ansi256);
        assert_eq!(p.draw(Color::Indexed(200)), Tui::Indexed(200));
        let p = palette(scheme, &changed, Depth::Ansi16);
        assert_eq!(p.draw(Color::Indexed(3)), Tui::Indexed(3));
        assert!(matches!(
            p.draw(Color::Indexed(200)),
            Tui::LightMagenta | Tui::Magenta
        ));
    }
}
