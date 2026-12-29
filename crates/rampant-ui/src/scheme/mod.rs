//! The colour schemes of [`rampant_theme`], in gpui's colours.
//!
//! Each type here mirrors the one of the same name there field for field,
//! with [`gpui::Rgba`] for its colours, so the app draws with them directly.
//! A conversion copies every channel as it is, so the colours are bit for
//! bit the theme crate's. The schemes themselves, their docs and the
//! contrast rules are in [`rampant_theme`].

use std::collections::HashMap;
use std::sync::Mutex;

use gpui::Rgba;
use rampant_config::{SpinnerColor, ThemeId};

pub use rampant_theme::{DIFF_ADDED_TINT, DIFF_REMOVED_TINT, TerminalScheme};

#[cfg(test)]
mod tests;

pub static DEFAULT: ColorScheme = ColorScheme::from_theme(&rampant_theme::DEFAULT);
pub static LATTE: ColorScheme = ColorScheme::from_theme(&rampant_theme::LATTE);
pub static FRAPPE: ColorScheme = ColorScheme::from_theme(&rampant_theme::FRAPPE);
pub static MACCHIATO: ColorScheme = ColorScheme::from_theme(&rampant_theme::MACCHIATO);
pub static MOCHA: ColorScheme = ColorScheme::from_theme(&rampant_theme::MOCHA);

/// `c` as gpui's colour.
pub const fn to_gpui(c: rampant_theme::Rgba) -> Rgba {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

/// `c` as the theme crate's colour.
pub const fn from_gpui(c: Rgba) -> rampant_theme::Rgba {
    rampant_theme::Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

/// `color` at `alpha` (0 to 1).
pub const fn alpha(color: Rgba, alpha: f32) -> Rgba {
    to_gpui(rampant_theme::alpha(from_gpui(color), alpha))
}

/// `a` mixed into `b` at `weight` (0 to 1), as [`rampant_theme::mix`].
pub const fn mix(a: Rgba, weight: f32, b: Rgba) -> Rgba {
    to_gpui(rampant_theme::mix(from_gpui(a), weight, from_gpui(b)))
}

/// The WCAG contrast ratio of `fg` on `bg`, as [`rampant_theme::contrast`].
pub const fn contrast(fg: Rgba, bg: Rgba) -> f64 {
    rampant_theme::contrast(from_gpui(fg), from_gpui(bg))
}

/// Returns the [`ColorScheme`] for `id`: [`rampant_theme::get`]'s, converted
/// once and kept, as that scheme is.
pub fn get(id: ThemeId) -> &'static ColorScheme {
    static SCHEMES: Mutex<Option<HashMap<ThemeId, &'static ColorScheme>>> = Mutex::new(None);
    match id {
        ThemeId::Default => return &DEFAULT,
        ThemeId::CatppuccinLatte => return &LATTE,
        ThemeId::CatppuccinFrappe => return &FRAPPE,
        ThemeId::CatppuccinMacchiato => return &MACCHIATO,
        ThemeId::CatppuccinMocha => return &MOCHA,
        _ => {}
    }
    let mut schemes = SCHEMES.lock().unwrap_or_else(|e| e.into_inner());
    schemes
        .get_or_insert_default()
        .entry(id)
        .or_insert_with(|| Box::leak(Box::new(ColorScheme::from_theme(rampant_theme::get(id)))))
}

/// Declares the mirror of the `rampant_theme` type of the same name, and
/// conversions both ways. A field is `color` (an [`Rgba`]), `copy` (the same
/// type in both) or `mirror` (a type mirrored here). Building the theme
/// crate's type names every field, so one added there fails to build here.
macro_rules! mirror {
    (@from color $ty:ty, $v:expr) => {
        to_gpui($v)
    };
    (@from copy $ty:ty, $v:expr) => {
        $v
    };
    (@from mirror $ty:ty, $v:expr) => {
        <$ty>::from_theme(&$v)
    };
    (@to color $v:expr) => {
        from_gpui($v)
    };
    (@to copy $v:expr) => {
        $v
    };
    (@to mirror $v:expr) => {
        $v.to_theme()
    };
    ($(#[$attr:meta])* $name:ident { $($field:ident: $kind:ident $ty:ty,)* }) => {
        $(#[$attr])*
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct $name {
            $(pub $field: $ty,)*
        }

        impl $name {
            pub const fn from_theme(s: &rampant_theme::$name) -> Self {
                Self {
                    $($field: mirror!(@from $kind $ty, s.$field),)*
                }
            }

            pub const fn to_theme(&self) -> rampant_theme::$name {
                rampant_theme::$name {
                    $($field: mirror!(@to $kind self.$field),)*
                }
            }
        }
    };
}

mirror! {
    /// [`rampant_theme::ColorScheme`] in gpui's colours.
    ColorScheme {
        id: copy ThemeId,
        is_dark: copy bool,
        bg: color Rgba,
        panel: color Rgba,
        panel_low: color Rgba,
        panel2: color Rgba,
        hover: color Rgba,
        sel: color Rgba,
        border: color Rgba,
        edge: color Rgba,
        edge_hover: color Rgba,
        ring: color Rgba,
        stripe: color Rgba,
        well: color Rgba,
        text: color Rgba,
        text2: color Rgba,
        image_canvas: color Rgba,
        strong: color Rgba,
        soft: color Rgba,
        muted: color Rgba,
        faint: color Rgba,
        run: color Rgba,
        wait: color Rgba,
        fail: color Rgba,
        hot: color Rgba,
        merged: color Rgba,
        draft: color Rgba,
        done: color Rgba,
        accent: color Rgba,
        on_accent: color Rgba,
        ask: color Rgba,
        claude: color Rgba,
        diff_added: color Rgba,
        diff_removed: color Rgba,
        diff_added_mark: color Rgba,
        diff_removed_mark: color Rgba,
        wash: color Rgba,
        wash_dark: color Rgba,
        popup_scrim: color Rgba,
        modal_scrim: color Rgba,
        lightbox_scrim: color Rgba,
        shadow: color Rgba,
        scroll_edge: color Rgba,
        modal_ring: color Rgba,
        modal_shadow: color Rgba,
        popup_ring: color Rgba,
        popup_shadow: color Rgba,
        float_shadow: color Rgba,
        quote_shadow: color Rgba,
        annotate_veil: color Rgba,
        chart: mirror ChartScheme,
        highlights: mirror HighlightScheme,
        syntax: mirror SyntaxScheme,
        well_syntax: mirror SyntaxScheme,
        markup: mirror MarkupScheme,
        terminal: copy TerminalScheme,
    }
}

impl ColorScheme {
    /// Resolves a configured `ui.spinner_color` against this scheme, as
    /// [`rampant_theme::ColorScheme::spinner_color`].
    pub fn spinner_color(&self, color: SpinnerColor) -> Rgba {
        to_gpui(self.to_theme().spinner_color(color))
    }
}

mirror! {
    /// [`rampant_theme::HighlightScheme`] in gpui's colours.
    HighlightScheme {
        selection: color Rgba,
        inactive_selection: color Rgba,
        found: color Rgba,
        found_current: color Rgba,
        find_bar_found: color Rgba,
        find_bar_current: color Rgba,
    }
}

mirror! {
    /// [`rampant_theme::SyntaxScheme`] in gpui's colours.
    SyntaxScheme {
        keyword: color Rgba,
        import: color Rgba,
        return_: color Rgba,
        declaration: color Rgba,
        function_keyword: color Rgba,
        operator: color Rgba,
        punctuation: color Rgba,
        tag_punctuation: color Rgba,
        string: color Rgba,
        escape: color Rgba,
        regexp: color Rgba,
        number: color Rgba,
        boolean: color Rgba,
        constant: color Rgba,
        ty: color Rgba,
        builtin_type: color Rgba,
        function: color Rgba,
        builtin_function: color Rgba,
        macro_: color Rgba,
        identifier: color Rgba,
        variable: color Rgba,
        builtin_variable: color Rgba,
        parameter: color Rgba,
        property: color Rgba,
        key: color Rgba,
        tag: color Rgba,
        attribute: color Rgba,
        annotation: color Rgba,
        comment: color Rgba,
        heading: color Rgba,
        list_marker: color Rgba,
        inserted: color Rgba,
        deleted: color Rgba,
        changed: color Rgba,
        diff_range: color Rgba,
        invalid: color Rgba,
    }
}

mirror! {
    /// [`rampant_theme::MarkupScheme`] in gpui's colours.
    MarkupScheme {
        checkbox_checked: color Rgba,
        checkbox_check: color Rgba,
        checkbox_unchecked_bg: color Rgba,
        checkbox_unchecked_border: color Rgba,
        alert_note: color Rgba,
        alert_tip: color Rgba,
        alert_important: color Rgba,
        alert_warning: color Rgba,
        alert_caution: color Rgba,
    }
}

/// [`rampant_theme::ChartScheme`] in gpui's colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartScheme {
    pub series: [Rgba; ChartScheme::SERIES],
    pub rest: Rgba,
}

impl ChartScheme {
    pub const SERIES: usize = rampant_theme::ChartScheme::SERIES;

    pub const fn from_theme(s: &rampant_theme::ChartScheme) -> Self {
        let mut series = [to_gpui(s.rest); Self::SERIES];
        let mut i = 0;
        while i < Self::SERIES {
            series[i] = to_gpui(s.series[i]);
            i += 1;
        }
        Self {
            series,
            rest: to_gpui(s.rest),
        }
    }

    pub const fn to_theme(&self) -> rampant_theme::ChartScheme {
        let mut series = [from_gpui(self.rest); Self::SERIES];
        let mut i = 0;
        while i < Self::SERIES {
            series[i] = from_gpui(self.series[i]);
            i += 1;
        }
        rampant_theme::ChartScheme {
            series,
            rest: from_gpui(self.rest),
        }
    }
}
