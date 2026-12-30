//! The review's reading of rows, on rows prepared as the panel prepares
//! them: side by side needs their blocks of changed words.

use rampant_view::changes::review::*;

use crate::chat::diff::{Prepared, patch_hunks};

/// A modified file's estimate is the rows its patch prepares to when
/// its hunks hold `LINES_PER_HUNK` (16) changed lines each.
#[test]
fn estimate_matches_a_patch_of_typical_hunks() {
    let hunk: Vec<String> = (0..16)
        .map(|i| match i {
            3..8 => format!("-old {i}"),
            8..13 => format!("+new {i}"),
            _ => format!(" same {i}"),
        })
        .collect();
    let hunk: Vec<&str> = hunk.iter().map(String::as_str).collect();
    let patch = rows(&[((10, 10), &hunk), ((200, 200), &hunk)]);
    // And the unchanged lines before the first and after the last.
    assert_eq!(estimated_rows('M', (10, 10), false), patch.rows.len() + 2);
}

/// A diff of hunks, each its old and new start and its lines as a
/// patch prints them, read as rampantd's patches are.
fn rows(hunks: &[((u32, u32), &[&str])]) -> Prepared {
    let hunks: Vec<rampant_model::Hunk> = (hunks.iter())
        .map(|((old_start, new_start), lines)| rampant_model::Hunk {
            old_start: *old_start,
            new_start: *new_start,
            lines: lines.iter().map(|l| l.to_string()).collect(),
        })
        .collect();
    Prepared::new("a.rs", &patch_hunks(&hunks))
}

/// Two hunks, so a gap at row 5.
fn sample() -> Prepared {
    rows(&[
        (
            (10, 10),
            &[
                " fn a() {",
                "-    old();",
                "-    older();",
                "+    new();",
                " }",
            ],
        ),
        ((40, 41), &[" fn b() {", "+    b();", " }"]),
    ])
}

#[test]
fn a_range_cites_new_numbers_and_counts_the_removed_lines_in_it() {
    let rows = sample();
    let one = anchor(&rows, 3, 3, None).unwrap();
    assert_eq!(one.range, "11");
    assert_eq!(one.excerpt, ["+    new();"]);
    let mixed = anchor(&rows, 0, 4, None).unwrap();
    assert_eq!(mixed.range, "10-12 (+2 removed)");
    assert_eq!(mixed.first, (Some(10), Some(10)));
    assert_eq!(mixed.last, (Some(13), Some(12)));
}

#[test]
fn removed_lines_alone_cite_old_numbers_as_does_the_old_column() {
    let rows = sample();
    assert_eq!(anchor(&rows, 1, 2, None).unwrap().range, "11-12 (removed)");
    let old = anchor(&rows, 0, 2, Some(Side::Old)).unwrap();
    assert_eq!(old.range, "10-12 (old file)");
    // The added line isn't in the old column.
    let skipped = anchor(&rows, 2, 4, Some(Side::Old)).unwrap();
    assert_eq!(skipped.lines, ["    older();", "}"]);
    assert_eq!(
        anchor(&rows, 1, 2, Some(Side::Old)).unwrap().range,
        "11-12 (removed)"
    );
    assert_eq!(anchor(&rows, 3, 3, Some(Side::Old)), None);
}

#[test]
fn a_long_range_quotes_seven_lines_then_an_ellipsis() {
    let lines = ["+a", "+b", "+c", "+d", "+e", "+f", "+g", "+h", "+i"];
    let rows = rows(&[((1, 1), &lines)]);
    let long = anchor(&rows, 0, 8, None).unwrap();
    assert_eq!(long.range, "1-9");
    assert_eq!(long.excerpt.len(), 8);
    assert_eq!(long.excerpt[7], "…");
    assert_eq!(anchor(&rows, 0, 7, None).unwrap().excerpt.len(), 8);
}

#[test]
fn an_anchor_finds_its_lines_wherever_they_are_and_goes_stale_when_they_change() {
    let rows = sample();
    let on = anchor(&rows, 6, 7, None).unwrap();
    // The same lines with another hunk shown before them, and its gap.
    let more = self::rows(&[
        ((2, 2), &[" x"]),
        (
            (10, 10),
            &[
                " fn a() {",
                "-    old();",
                "-    older();",
                "+    new();",
                " }",
            ],
        ),
        ((40, 41), &[" fn b() {", "+    b();", " }"]),
    ]);
    assert_eq!(
        place(&more, &on),
        Some(Placed {
            a: 8,
            b: 9,
            stale: false
        })
    );
    // Their text changed.
    let edited = self::rows(&[((40, 41), &[" fn b() {", "+    c();"])]);
    assert_eq!(
        place(&edited, &on),
        Some(Placed {
            a: 0,
            b: 1,
            stale: true
        })
    );
    // Not in the diff.
    let other = self::rows(&[((1, 1), &[" x", "+y"])]);
    assert_eq!(place(&other, &on), None);
}

#[test]
fn a_comment_covers_its_lines_in_its_column_only() {
    let rows = sample();
    let on = anchor(&rows, 2, 4, Some(Side::Old)).unwrap();
    let placed = place(&rows, &on).unwrap();
    assert!(covers(&rows, placed, on.side, 2, Some(Side::Old)));
    assert!(!covers(&rows, placed, on.side, 3, None));
    assert!(covers(&rows, placed, on.side, 4, Some(Side::Old)));
    assert!(!covers(&rows, placed, on.side, 4, Some(Side::New)));
    assert!(!covers(&rows, placed, on.side, 5, None));
}

#[test]
fn a_pick_stays_in_the_hunk_it_started_in() {
    let rows = sample();
    assert_eq!(reach(&rows, 1, 3), 3);
    assert_eq!(reach(&rows, 1, 8), 4);
    assert_eq!(reach(&rows, 7, 0), 6);
    assert_eq!(reach(&rows, 7, 99), 8);
}

#[test]
fn side_by_side_pairs_each_removed_run_with_the_added_run_after_it() {
    let rows = sample();
    let pair = |old, new| Pair { old, new };
    assert_eq!(
        pairs(&rows),
        [
            pair(Some(0), Some(0)),
            pair(Some(1), Some(3)),
            pair(Some(2), None),
            pair(Some(4), Some(4)),
            pair(Some(5), Some(5)),
            pair(Some(6), Some(6)),
            pair(None, Some(7)),
            pair(Some(8), Some(8)),
        ]
    );
}
