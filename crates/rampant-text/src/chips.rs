//! The plain-data side of chips: ranges of the text the caret, selection
//! and deletion treat as one unit, and where they are in text laid out
//! with labels in their place. How a chip looks is up to the view.

use std::ops::Range;

use crate::buffer::Selection;

/// Where each chip's text is in the buffer and in the laid-out text,
/// which shows each chip's label in place of its text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayMap {
    /// In order, not overlapping.
    pub spans: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub buffer: Range<usize>,
    pub display: Range<usize>,
}

impl DisplayMap {
    /// The laid-out offset of buffer `offset`. One inside a chip goes to
    /// its start, or its end with `end`.
    pub fn to_display(&self, offset: usize, end: bool) -> usize {
        let mut delta: isize = 0;
        for span in &self.spans {
            if offset <= span.buffer.start {
                break;
            }
            if offset < span.buffer.end {
                return if end {
                    span.display.end
                } else {
                    span.display.start
                };
            }
            delta = span.display.end as isize - span.buffer.end as isize;
        }
        (offset as isize + delta) as usize
    }

    /// The buffer offset of laid-out `offset`; one inside a chip goes to
    /// its nearer edge.
    pub fn to_buffer(&self, offset: usize) -> usize {
        let mut delta: isize = 0;
        for span in &self.spans {
            if offset <= span.display.start {
                break;
            }
            if offset < span.display.end {
                let nearer_start = offset - span.display.start < span.display.end - offset;
                return if nearer_start {
                    span.buffer.start
                } else {
                    span.buffer.end
                };
            }
            delta = span.buffer.end as isize - span.display.end as isize;
        }
        (offset as isize + delta) as usize
    }
}

fn inside(range: &Range<usize>, offset: usize) -> bool {
    range.start < offset && offset < range.end
}

/// `selection` with no end inside a chip of `ranges`: a caret that moved
/// there from `from` goes on past the chip, one placed in it goes to the
/// nearer edge, and a selection grows to take in the chips it reaches.
pub fn snap(ranges: &[Range<usize>], selection: Selection, from: usize) -> Selection {
    let empty = selection.anchor == selection.head;
    let mut head = selection.head;
    let mut anchor = selection.anchor;
    for range in ranges {
        if inside(range, head) {
            head = if empty {
                match head.cmp(&from) {
                    std::cmp::Ordering::Greater => range.end,
                    std::cmp::Ordering::Less => range.start,
                    std::cmp::Ordering::Equal if head - range.start < range.end - head => {
                        range.start
                    }
                    std::cmp::Ordering::Equal => range.end,
                }
            } else if head > anchor {
                range.end
            } else {
                range.start
            };
        }
        if !empty && inside(range, anchor) {
            anchor = if head >= anchor {
                range.start
            } else {
                range.end
            };
        }
    }
    if empty {
        anchor = head;
    }
    Selection {
        anchor,
        head,
        ..selection
    }
}

/// The chip of `ranges` a deletion at caret `head` takes whole: the one
/// before it going back, the one after it going forward.
pub fn deleted(ranges: &[Range<usize>], head: usize, forward: bool) -> Option<Range<usize>> {
    ranges
        .iter()
        .find(|r| {
            if forward {
                r.start == head
            } else {
                r.end == head
            }
        })
        .cloned()
}

/// Where the chips at `ranges` are after an edit put `new` bytes in place
/// of `edit`; one it reached into is gone.
pub fn follow(ranges: &mut Vec<Range<usize>>, edit: &Range<usize>, new: usize) {
    ranges.retain_mut(|r| {
        if edit.end <= r.start {
            *r = r.start - edit.len() + new..r.end - edit.len() + new;
            return true;
        }
        r.end <= edit.start
    });
}

/// `range` grown to take in the chips of `ranges` it reaches into.
pub fn widen(ranges: &[Range<usize>], range: Range<usize>) -> Range<usize> {
    let mut out = range;
    for r in ranges {
        if inside(r, out.start) {
            out.start = r.start;
        }
        if inside(r, out.end) {
            out.end = r.end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Affinity;

    fn map() -> DisplayMap {
        // "ab[chip 4..10]cd": buffer 2..8 shows as display 2..5.
        DisplayMap {
            spans: vec![Span {
                buffer: 2..8,
                display: 2..5,
            }],
        }
    }

    #[test]
    fn offsets_map_around_a_chip() {
        let m = map();
        assert_eq!(m.to_display(1, false), 1);
        assert_eq!(m.to_display(2, false), 2);
        assert_eq!(m.to_display(4, false), 2);
        assert_eq!(m.to_display(4, true), 5);
        assert_eq!(m.to_display(8, false), 5);
        assert_eq!(m.to_display(10, false), 7);
        assert_eq!(m.to_buffer(2), 2);
        assert_eq!(m.to_buffer(3), 2);
        assert_eq!(m.to_buffer(4), 8);
        assert_eq!(m.to_buffer(5), 8);
        assert_eq!(m.to_buffer(7), 10);
    }

    fn caret(at: usize) -> Selection {
        Selection {
            anchor: at,
            head: at,
            affinity: Affinity::Downstream,
        }
    }

    #[test]
    fn a_caret_steps_over_a_chip() {
        let chip = 3..9;
        let chips = std::slice::from_ref(&chip);
        // Moving right from its start lands past it; left from its end
        // lands before it.
        assert_eq!(snap(chips, caret(4), 3).head, 9);
        assert_eq!(snap(chips, caret(8), 9).head, 3);
        // Placed inside, it goes to the nearer edge.
        assert_eq!(snap(chips, caret(4), 4).head, 3);
        assert_eq!(snap(chips, caret(8), 8).head, 9);
        assert_eq!(snap(chips, caret(8), 8).anchor, 9);
        // Outside, it stays.
        assert_eq!(snap(chips, caret(2), 1), caret(2));
    }

    #[test]
    fn a_selection_takes_in_the_chips_it_reaches() {
        let chip = 3..9;
        let chips = std::slice::from_ref(&chip);
        let sel = Selection {
            anchor: 0,
            head: 5,
            affinity: Affinity::Downstream,
        };
        assert_eq!(snap(chips, sel, 4).range(), 0..9);
        let back = Selection {
            anchor: 12,
            head: 5,
            affinity: Affinity::Downstream,
        };
        assert_eq!(snap(chips, back, 6).range(), 3..12);
        let from_inside = Selection {
            anchor: 5,
            head: 12,
            affinity: Affinity::Downstream,
        };
        assert_eq!(snap(chips, from_inside, 11).range(), 3..12);
    }

    #[test]
    fn deleting_next_to_a_chip_takes_it_whole() {
        let chips = [3..9, 12..14];
        assert_eq!(deleted(&chips, 9, false), Some(3..9));
        assert_eq!(deleted(&chips, 3, true), Some(3..9));
        assert_eq!(deleted(&chips, 10, false), None);
        assert_eq!(widen(&chips, 5..13), 3..14);
        assert_eq!(widen(&chips, 0..3), 0..3);
    }
}
