use gpui::{Hsla, Rgba};
use rampant_config::ThemeId;

use super::{DEFAULT, LATTE, MOCHA, get};
use crate::tokens::color;

fn bits(c: Rgba) -> [u32; 4] {
    [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()]
}

fn bytes_to_rgba([r, g, b]: [u8; 3]) -> Rgba {
    Rgba {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a: 1.,
    }
}

#[test]
fn every_scheme_is_the_theme_crates_in_gpui_colours() {
    for &id in ThemeId::ALL {
        let s = get(id);
        assert_eq!(s.id, id);
        assert!(std::ptr::eq(s, get(id)));
        assert_eq!(s.to_theme(), *rampant_theme::get(id), "{id}");
    }
    assert!(std::ptr::eq(get(ThemeId::Default), &DEFAULT));
    assert!(std::ptr::eq(get(ThemeId::CatppuccinLatte), &LATTE));
}

/// Colours as the app drew them before the schemes moved to
/// `rampant_theme`, plain and derived for contrast, to the bit.
#[test]
fn schemes_keep_the_colours_they_had_in_gpui() {
    let nord = get(ThemeId::Nord);
    for (name, color, expected) in [
        (
            "default bg",
            DEFAULT.bg,
            [1033410713, 1033937057, 1035516089, 1065353216],
        ),
        (
            "default accent",
            DEFAULT.accent,
            [1056240885, 1059234467, 1064826872, 1065353216],
        ),
        (
            "default well comment",
            DEFAULT.well_syntax.comment,
            [1057655435, 1057918607, 1058642330, 1065353216],
        ),
        (
            "latte keyword",
            LATTE.syntax.keyword,
            [1057523849, 1046799589, 1064300528, 1065353216],
        ),
        (
            "latte selection",
            LATTE.highlights.selection,
            [1051536685, 1057803469, 1064859768, 1047904911],
        ),
        (
            "latte added mark",
            LATTE.diff_added_mark,
            [1061221797, 1064394328, 1060263501, 1065353216],
        ),
        (
            "nord text",
            nord.text,
            [1062787289, 1063182047, 1063905770, 1065353216],
        ),
        (
            "nord well string",
            nord.well_syntax.string,
            [1059300260, 1061076671, 1057787021, 1065353216],
        ),
        (
            "nord removed mark",
            nord.diff_removed_mark,
            [1053742541, 1042722580, 1044983532, 1065353216],
        ),
        (
            "nord chart rest",
            nord.chart.rest,
            [1052161719, 1052688063, 1054003923, 1065353216],
        ),
    ] {
        assert_eq!(bits(color), expected, "{name}");
    }
}

#[test]
fn colour_tokens_follow_every_scheme() {
    for &id in ThemeId::ALL {
        let s = get(id);
        color::with_scheme(id, || {
            assert_eq!(color::current().id, id);
            assert_eq!(color::bg(), s.bg);
            assert_eq!(color::accent(), s.accent);
            assert_eq!(
                bits(color::terminal_bg()),
                bits(bytes_to_rgba(s.terminal.background)),
                "{id}: terminal_bg() must match terminal.background"
            );
        });
    }
}

#[test]
fn with_scheme_restores_on_return_panic_and_isolates_threads() {
    assert_eq!(color::current().id, ThemeId::Default);

    color::with_scheme(ThemeId::CatppuccinLatte, || {
        assert_eq!(color::current().id, ThemeId::CatppuccinLatte);
        assert_eq!(color::bg(), LATTE.bg);
        assert_eq!(
            crate::theme::Palette::current().editor_text,
            Hsla::from(LATTE.text)
        );
        assert_eq!(
            crate::theme::Palette::dark().editor_text,
            Hsla::from(DEFAULT.text)
        );

        // Another thread still sees DEFAULT.
        let other = std::thread::spawn(|| color::current().id).join().unwrap();
        assert_eq!(other, ThemeId::Default);

        // Nested scope restores outer scope.
        color::with_scheme(ThemeId::CatppuccinMocha, || {
            assert_eq!(color::current().id, ThemeId::CatppuccinMocha);
            assert_eq!(color::bg(), MOCHA.bg);
        });
        assert_eq!(color::current().id, ThemeId::CatppuccinLatte);

        // Panic inside nested scope restores outer scope.
        let res = std::panic::catch_unwind(|| {
            color::with_scheme(ThemeId::CatppuccinFrappe, || {
                assert_eq!(color::current().id, ThemeId::CatppuccinFrappe);
                panic!("boom");
            });
        });
        assert!(res.is_err());
        assert_eq!(color::current().id, ThemeId::CatppuccinLatte);
    });

    assert_eq!(color::current().id, ThemeId::Default);
    assert_eq!(color::bg(), DEFAULT.bg);
}
