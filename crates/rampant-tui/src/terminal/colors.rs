//! The shim's symbolic colours as the TUI draws them. The default colours
//! and the 16 ANSI ones are drawn as the host terminal's own (`Reset` and
//! its palette indexes), so a pane looks as the same program would outside
//! Rampant; the program's changes to its palette (`Screen::palette`,
//! `Screen::default_colors`) and its 24-bit colours are drawn as it set them.

use std::collections::BTreeMap;

use rampant_shim_protocol::{Color, DefaultColors, NamedColor, Rgb};
use ratatui::style::Color as Tui;

/// How much dim text and the `Dim*` named colours keep of their colour.
const DIM: f32 = 0.66;

/// What the TUI takes the host terminal's colours to be where it must
/// name them (answering a program that asks, dimming a colour the program
/// set): xterm's.
pub const FOREGROUND: [u8; 3] = [0xe5, 0xe5, 0xe5];
pub const BACKGROUND: [u8; 3] = [0x00, 0x00, 0x00];
pub const ANSI: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x00],
    [0xcd, 0x00, 0x00],
    [0x00, 0xcd, 0x00],
    [0xcd, 0xcd, 0x00],
    [0x00, 0x00, 0xee],
    [0xcd, 0x00, 0xcd],
    [0x00, 0xcd, 0xcd],
    [0xe5, 0xe5, 0xe5],
    [0x7f, 0x7f, 0x7f],
    [0xff, 0x00, 0x00],
    [0x00, 0xff, 0x00],
    [0xff, 0xff, 0x00],
    [0x5c, 0x5c, 0xff],
    [0xff, 0x00, 0xff],
    [0x00, 0xff, 0xff],
    [0xff, 0xff, 0xff],
];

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

/// What a screen's colours resolve with.
pub struct Palette<'a> {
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
    /// The colour `color` stands for, the host's taken to be xterm's.
    pub fn resolve(&self, color: Color) -> Rgb {
        match color {
            Color::Rgb(c) => c,
            Color::Indexed(i) => self.indexed(i),
            Color::Named(named) => {
                let fg = || self.defaults.fg.unwrap_or(rgb(FOREGROUND));
                match named {
                    NamedColor::Foreground | NamedColor::BrightForeground => fg(),
                    NamedColor::Background => self.defaults.bg.unwrap_or(rgb(BACKGROUND)),
                    NamedColor::Cursor => self.defaults.cursor.unwrap_or_else(fg),
                    NamedColor::DimForeground => dim(fg()),
                    _ => dim(self.indexed(dim_index(named).unwrap_or(7))),
                }
            }
        }
    }

    /// `color` as the terminal the TUI runs in draws it: the host's own
    /// default colours and palette entries where the program left them.
    pub fn draw(&self, color: Color) -> Tui {
        match color {
            Color::Indexed(i) if !self.changed.contains_key(&i) => {
                if i < 16 || self.depth != Depth::Ansi16 {
                    Tui::Indexed(i)
                } else {
                    self.draw_rgb(self.resolve(color))
                }
            }
            Color::Named(named) => {
                let own = match named {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.defaults.fg,
                    NamedColor::DimForeground => self.defaults.fg.map(dim),
                    NamedColor::Background => self.defaults.bg,
                    NamedColor::Cursor => self.defaults.cursor,
                    _ => {
                        let i = dim_index(named).unwrap_or(7);
                        match self.changed.get(&i) {
                            Some(c) => Some(dim(*c)),
                            None => return Tui::Indexed(i),
                        }
                    }
                };
                own.map_or(Tui::Reset, |c| self.draw_rgb(c))
            }
            _ => self.draw_rgb(self.resolve(color)),
        }
    }

    pub fn draw_rgb(&self, c: Rgb) -> Tui {
        match self.depth {
            Depth::TrueColor => Tui::Rgb(c.r, c.g, c.b),
            Depth::Ansi256 => Tui::Indexed(ansi256(c.r, c.g, c.b)),
            Depth::Ansi16 => crate::style::ansi16(c.r, c.g, c.b),
        }
    }

    fn indexed(&self, i: u8) -> Rgb {
        if let Some(c) = self.changed.get(&i) {
            return *c;
        }
        match i {
            0..=15 => rgb(ANSI[usize::from(i)]),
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

/// The palette entry a `Dim*` colour dims.
fn dim_index(named: NamedColor) -> Option<u8> {
    Some(match named {
        NamedColor::DimBlack => 0,
        NamedColor::DimRed => 1,
        NamedColor::DimGreen => 2,
        NamedColor::DimYellow => 3,
        NamedColor::DimBlue => 4,
        NamedColor::DimMagenta => 5,
        NamedColor::DimCyan => 6,
        NamedColor::DimWhite => 7,
        _ => return None,
    })
}

fn dim(c: Rgb) -> Rgb {
    let f = |v: u8| (f32::from(v) * DIM).round() as u8;
    Rgb {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(v: u32) -> Rgb {
        Rgb {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        }
    }

    fn palette(changed: &BTreeMap<u8, Rgb>, depth: Depth) -> Palette<'_> {
        Palette {
            depth,
            changed,
            defaults: DefaultColors::default(),
        }
    }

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
    fn the_host_s_own_colours_show_through() {
        let changed = BTreeMap::new();
        let p = palette(&changed, Depth::TrueColor);
        assert_eq!(p.draw(Color::fg()), Tui::Reset);
        assert_eq!(p.draw(Color::bg()), Tui::Reset);
        assert_eq!(p.draw(Color::Indexed(1)), Tui::Indexed(1));
        assert_eq!(p.draw(Color::Indexed(200)), Tui::Indexed(200));
        assert_eq!(p.draw(Color::Named(NamedColor::DimRed)), Tui::Indexed(1));
        assert_eq!(
            p.draw(Color::Rgb(hex(0x123456))),
            Tui::Rgb(0x12, 0x34, 0x56)
        );
    }

    #[test]
    fn palette_changes_and_default_colours_the_program_set_win() {
        let mut changed = BTreeMap::new();
        changed.insert(196, hex(0x123456));
        changed.insert(1, hex(0x800000));
        let mut p = palette(&changed, Depth::TrueColor);
        assert_eq!(p.resolve(Color::Indexed(196)), hex(0x123456));
        assert_eq!(p.draw(Color::Indexed(196)), Tui::Rgb(0x12, 0x34, 0x56));
        assert_eq!(p.resolve(Color::Indexed(232)), hex(0x080808));
        assert_eq!(p.resolve(Color::Indexed(255)), hex(0xeeeeee));
        assert_eq!(
            p.draw(Color::Named(NamedColor::DimRed)),
            Tui::Rgb(0x54, 0, 0)
        );
        p.defaults.bg = Some(hex(0x010203));
        assert_eq!(p.draw(Color::bg()), Tui::Rgb(1, 2, 3));
        assert_eq!(p.draw(Color::fg()), Tui::Reset);
    }

    #[test]
    fn fewer_colours_keep_the_program_s_palette_entries() {
        let changed = BTreeMap::new();
        let p = palette(&changed, Depth::Ansi256);
        assert_eq!(p.draw(Color::Indexed(200)), Tui::Indexed(200));
        let p = palette(&changed, Depth::Ansi16);
        assert_eq!(p.draw(Color::Indexed(3)), Tui::Indexed(3));
        assert!(matches!(
            p.draw(Color::Indexed(200)),
            Tui::LightMagenta | Tui::Magenta
        ));
        assert_eq!(ansi256(0, 0, 0), 16);
        assert_eq!(ansi256(255, 255, 255), 231);
        assert_eq!(ansi256(255, 0, 0), 196);
        assert_eq!(ansi256(128, 128, 128), 244);
    }
}
