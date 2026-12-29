//! Chips: ranges of the text drawn as a label in a rounded box, which the
//! caret, selection and deletion treat as one unit. The text under a chip
//! is unchanged; only its display is.

use std::ops::Range;

use gpui::{Hsla, SharedString};

pub(crate) use rampant_text::chips::{DisplayMap, Span, deleted, follow, snap, widen};

/// A range of the text shown as a chip; see [`crate::Editor::set_chips`].
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    /// The text the chip stands for, in UTF-8 bytes.
    pub range: Range<usize>,
    /// An SVG asset drawn before the label.
    pub icon: Option<SharedString>,
    pub icon_color: Hsla,
    /// The label's parts and their colors, in order. Spaces in them don't
    /// break the line: a chip wraps as one word.
    pub label: Vec<(SharedString, Hsla)>,
    pub background: Hsla,
    pub border: Option<Hsla>,
    /// Shown on hover.
    pub tooltip: Option<SharedString>,
    /// It stays a chip whatever is typed against it; see
    /// [`crate::Editor::set_chip_spacing`].
    pub held: bool,
}

/// Room at either end of a chip's label, inside its box.
pub(crate) const PAD: char = '\u{202F}';
/// Stands in for a chip's icon and the gap after it: two figure spaces,
/// about an em, which don't break the line.
pub(crate) const ICON: &str = "\u{2007}\u{2007}";

/// What a chip shows in the laid-out text, in parts: its padding, its
/// icon's place if it has one, and its label's parts in their colors.
pub(crate) fn display_parts(chip: &Chip) -> Vec<(String, Option<Hsla>)> {
    let mut out = vec![(PAD.to_string(), None)];
    if chip.icon.is_some() {
        out.push((ICON.to_owned(), None));
    }
    for (part, color) in &chip.label {
        let part = part.chars().map(|c| if c == ' ' { '\u{00A0}' } else { c });
        out.push((part.collect(), Some(*color)));
    }
    out.push((PAD.to_string(), None));
    out
}

/// The chips of `chips` that fit `text`: in order, not overlapping, on
/// char boundaries and not empty.
pub(crate) fn valid(text: &str, chips: Vec<Chip>) -> Vec<Chip> {
    let mut chips: Vec<Chip> = chips
        .into_iter()
        .filter(|c| {
            c.range.start < c.range.end
                && c.range.end <= text.len()
                && text.is_char_boundary(c.range.start)
                && text.is_char_boundary(c.range.end)
        })
        .collect();
    chips.sort_by_key(|c| c.range.start);
    let mut end = 0;
    chips.retain(|c| {
        let fits = c.range.start >= end;
        if fits {
            end = c.range.end;
        }
        fits
    });
    chips
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_that_dont_fit_the_text_are_dropped() {
        let chip = |range: Range<usize>| Chip {
            range,
            icon: None,
            icon_color: gpui::black(),
            label: vec![],
            background: gpui::black(),
            border: None,
            tooltip: None,
            held: false,
        };
        let text = "é abc def";
        let kept = valid(
            text,
            vec![chip(7..10), chip(1..3), chip(3..6), chip(4..8), chip(9..20)],
        );
        let ranges: Vec<_> = kept.iter().map(|c| c.range.clone()).collect();
        // 1 is inside é; 4..8 overlaps 3..6; 9..20 runs past the end.
        assert_eq!(ranges, [3..6, 7..10]);
    }

    #[test]
    fn a_label_keeps_its_spaces_from_breaking() {
        let chip = Chip {
            range: 0..1,
            icon: Some("icons/file.svg".into()),
            icon_color: gpui::black(),
            label: vec![("a b".into(), gpui::black()), (" c".into(), gpui::black())],
            background: gpui::black(),
            border: None,
            tooltip: None,
            held: false,
        };
        let shown: String = display_parts(&chip).into_iter().map(|(t, _)| t).collect();
        assert_eq!(shown, "\u{202F}\u{2007}\u{2007}a\u{a0}b\u{a0}c\u{202F}");
    }
}
