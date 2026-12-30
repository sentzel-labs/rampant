//! Reading a conflict's sides off rows prepared as the panel prepares them.

use rampant_view::changes::conflict::*;

use crate::chat::diff::{Prepared, patch_hunks};

fn parts(lines: &[&str]) -> Vec<Option<Part>> {
    let hunk = rampant_model::Hunk {
        old_start: 1,
        new_start: 1,
        lines: lines.iter().map(|l| l.to_string()).collect(),
    };
    let rows = Prepared::new("a.rs", &patch_hunks(&[hunk]));
    (0..lines.len()).map(|row| part(&rows, row)).collect()
}

#[test]
fn the_markers_split_a_conflict_into_its_versions() {
    use Version::*;
    let (label, line) = (|v| Some(Part::Label(v)), |v| Some(Part::Line(v)));
    let read = parts(&[
        " above",
        "+<<<<<<< HEAD",
        " theirs",
        "-gone",
        "+=======",
        "+ours",
        "+>>>>>>> 7027ad0 (wait)",
        " below",
    ]);
    let end = Some(Part::End);
    let want = [
        None,
        label(Head),
        line(Head),
        None,
        label(Commit),
        line(Commit),
        end,
        None,
    ];
    assert_eq!(read, want);

    let read = parts(&[
        "+<<<<<<< HEAD",
        "+||||||| 1a2b3c4",
        "+old",
        "+=======",
        "+>>>>>>> x",
    ]);
    let want = [label(Head), label(Before), line(Before), label(Commit), end];
    assert_eq!(read, want);
}

#[test]
fn a_rule_in_a_file_is_no_marker() {
    assert_eq!(
        parts(&["+Title", "+=======", "+>>>>>>>>>> more"]),
        [None; 3]
    );
}
