//! The two sides of a conflict git left in a file, read off its markers.

use super::diff::{DiffRows, Sign};
use super::review;

/// Rows looked back over for the marker that opened a conflict.
const LOOK_BACK: usize = 2000;

/// The version of the lines in conflict a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// What HEAD has: in a rebase, the base with the commits moved so far.
    Head,
    /// What both came from, which git writes only when set to.
    Before,
    /// What the commit being applied has.
    Commit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The marker above a version.
    Label(Version),
    Line(Version),
    /// The marker that closes the conflict.
    End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Open,
    Before,
    Middle,
    Close,
}

fn marker(text: &str) -> Option<Marker> {
    let first = text.chars().next()?;
    let rest = text.get(7..)?;
    if !text.starts_with(&first.to_string().repeat(7)) {
        return None;
    }
    match first {
        '=' if rest.trim_end().is_empty() => Some(Marker::Middle),
        _ if !(rest.trim_end().is_empty() || rest.starts_with(' ')) => None,
        '<' => Some(Marker::Open),
        '|' => Some(Marker::Before),
        '>' => Some(Marker::Close),
        _ => None,
    }
}

/// What row `row` of a file in conflict is; none outside a conflict.
pub fn part(rows: &impl DiffRows, row: usize) -> Option<Part> {
    // A line that is gone from the file is in neither version.
    let read = |row: usize| review::line(rows, row).filter(|line| line.sign != Sign::Removed);
    let here = read(row)?;
    let this = marker(here.text);
    if this == Some(Marker::Open) {
        return Some(Part::Label(Version::Head));
    }
    // A gap between hunks can cut the lines both have, but never a marker.
    let mut above = (row.saturating_sub(LOOK_BACK)..row)
        .rev()
        .filter_map(|row| marker(read(row)?.text));
    let within = above.next()?;
    // A rule under a heading looks like the middle of one never opened.
    if within != Marker::Open
        && above.find(|m| matches!(m, Marker::Open | Marker::Close)) != Some(Marker::Open)
    {
        return None;
    }
    match (within, this) {
        (Marker::Close, _) => None,
        (_, Some(Marker::Close)) => Some(Part::End),
        (Marker::Open, Some(Marker::Before)) => Some(Part::Label(Version::Before)),
        (Marker::Open | Marker::Before, Some(Marker::Middle)) => Some(Part::Label(Version::Commit)),
        (Marker::Open, _) => Some(Part::Line(Version::Head)),
        (Marker::Before, _) => Some(Part::Line(Version::Before)),
        (Marker::Middle, _) => Some(Part::Line(Version::Commit)),
    }
}
