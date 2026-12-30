//! The gist of a report an agent wrote: its first paragraph as plain text.

/// The most of a report its gist shows, in bytes.
const GIST_MAX: usize = 280;

/// The gist of report `text`: its first paragraph that isn't a heading,
/// with the list it leads into when it ends in a colon, as plain text,
/// cut to [`GIST_MAX`]; and whether that is all it says. A list in it
/// loses its shape, so a gist with one is never all.
pub fn gist(text: &str) -> (String, bool) {
    let text = text.replace("\r\n", "\n");
    let mut paragraphs = text
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .peekable();
    let mut skipped = false;
    while paragraphs.next_if(|p| is_heading(p)).is_some() {
        skipped = true;
    }
    let (flat, whole) = match paragraphs.next() {
        Some(first) => {
            // A list may follow its lead-in on the next line.
            let (lead, list) = match first.split_once("\n") {
                Some((lead, rest))
                    if lead.trim_end().ends_with(':')
                        && rest.lines().next().is_some_and(is_item) =>
                {
                    (lead, Some(rest))
                }
                _ => (first, None),
            };
            let mut flat = plain(lead);
            let mut lists = list.into_iter().collect::<Vec<_>>();
            if list.is_none() && flat.ends_with(':') {
                // A loose list's items are paragraphs of their own.
                while let Some(list) = paragraphs.next_if(|p| is_list(p)) {
                    lists.push(list);
                }
            }
            let items = lists
                .iter()
                .flat_map(|list| items(list))
                .collect::<Vec<_>>();
            if !items.is_empty() {
                flat = format!("{flat} {}", join_items(&items));
            }
            (flat, lists.is_empty() && paragraphs.next().is_none())
        }
        None => (plain(&text), true),
    };
    if flat.len() <= GIST_MAX {
        return (flat, !skipped && whole);
    }
    let end = flat.floor_char_boundary(GIST_MAX);
    let end = flat[..end].rfind(char::is_whitespace).unwrap_or(end);
    (format!("{}…", flat[..end].trim_end()), false)
}

/// A paragraph that only heads what follows: a heading, a rule or a
/// fence.
fn is_heading(p: &str) -> bool {
    let first = p.lines().next().unwrap_or_default().trim_start();
    !p.contains('\n')
        && (first.starts_with('#')
            || first.starts_with("```")
            || first.chars().all(|c| matches!(c, '-' | '*' | '_' | ' ')))
}

/// What follows the list marker `line` opens with, after an indent of
/// at most one space: `- `, `* `, `+ `, `1. `, `1) `.
fn after_marker(line: &str) -> Option<&str> {
    let line = line.strip_prefix(' ').unwrap_or(line);
    strip_bullet(line).or_else(|| {
        let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = line.len() - number.len();
        ((1..=9).contains(&digits))
            .then(|| number.strip_prefix(". ").or(number.strip_prefix(") ")))
            .flatten()
    })
}

/// What follows a `- `, `* ` or `+ ` that `line` opens with.
fn strip_bullet(line: &str) -> Option<&str> {
    match line.as_bytes() {
        [b'-' | b'*' | b'+', b' ', ..] => Some(&line[2..]),
        _ => None,
    }
}

/// A line that opens a list item, not a rule such as `* * *`.
fn is_item(line: &str) -> bool {
    after_marker(line).is_some() && !is_heading(line)
}

/// A paragraph that is a list: its first line opens an item.
fn is_list(p: &str) -> bool {
    p.lines().next().is_some_and(is_item)
}

/// The items of list paragraph `list`, without their markers. An
/// indented line goes on with the item above it, without the bullet of
/// an item nested in it.
fn items(list: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        if let Some(item) = after_marker(line) {
            items.push(item.trim().to_owned());
            continue;
        }
        let line = line.trim();
        let line = strip_bullet(line).unwrap_or(line);
        match items.last_mut() {
            Some(item) => {
                item.push(' ');
                item.push_str(line);
            }
            None => items.push(line.to_owned()),
        }
    }
    items
}

/// `items` as one line of plain text: a sentence followed by the next, a
/// phrase by a semicolon.
fn join_items(items: &[String]) -> String {
    let mut out = String::new();
    for item in items.iter().map(|item| plain(item)) {
        if item.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(if out.ends_with(['.', '!', '?', ':', ';']) {
                " "
            } else {
                "; "
            });
        }
        out.push_str(&item);
    }
    out
}

/// Markdown `text` as one line of plain text: its lines joined, without
/// code marks, and without bold marks outside code.
fn plain(text: &str) -> String {
    let line = (text.lines().map(str::trim))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (line.split('`').enumerate())
        .map(|(i, part)| match i % 2 {
            0 => part.replace("**", ""),
            _ => part.to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gist_is_the_reports_first_paragraph_as_plain_text() {
        assert_eq!(gist("Done."), ("Done.".into(), true));
        assert_eq!(
            gist("## Summary\n\nPorted **all** `nine` tests\nto the harness.\n\n- one"),
            ("Ported all nine tests to the harness.".into(), false)
        );
        // Code keeps what it says; only its marks go.
        assert_eq!(
            gist("Renamed `__init__.py` and **kept** `a ** b`."),
            ("Renamed __init__.py and kept a ** b.".into(), true)
        );
        // A lead-in that ends in a colon brings the list it leads into.
        assert_eq!(
            gist(
                "`parse` has two callers:\n\n- `main.rs` parses the file.\n- `repl.rs` parses\n  each line.\n\nOnly the REPL."
            ),
            (
                "parse has two callers: main.rs parses the file. repl.rs parses each line.".into(),
                false
            )
        );
        assert_eq!(
            gist("Changed:\n\n1. `a.rs`\n2. `b.rs`"),
            ("Changed: a.rs; b.rs".into(), false)
        );
        // A list right under its lead-in, and one item per paragraph.
        assert_eq!(
            gist("Changed:\n- `a.rs`\n- `b.rs`"),
            ("Changed: a.rs; b.rs".into(), false)
        );
        assert_eq!(
            gist("Changed:\r\n\r\n- a.rs\r\n\r\n- b.rs"),
            ("Changed: a.rs; b.rs".into(), false)
        );
        // An indented line goes on with its item, a nested bullet included.
        assert_eq!(
            gist("Found:\n\n- one fixed in\n  2024. Still open.\n- Backend:\n  - Passed"),
            (
                "Found: one fixed in 2024. Still open. Backend: Passed".into(),
                false
            )
        );
        // A rule is not a list, and an empty item adds nothing.
        assert_eq!(gist("Done:\n\n* * *\n\nMore."), ("Done:".into(), false));
        assert_eq!(gist("Done:\n\n1. \n2. a.rs"), ("Done: a.rs".into(), false));
        // A list that no colon leads into stays out of the gist.
        assert_eq!(gist("Done.\n\n- one"), ("Done.".into(), false));
        // A report of only headings is still cut to size.
        let (cut, whole) = gist(&format!("# {}", "word ".repeat(100)));
        assert!(!whole && cut.ends_with('…'), "{cut}");
        let long = "word ".repeat(100);
        let (cut, whole) = gist(&long);
        assert!(!whole);
        assert!(cut.ends_with("word…"), "{cut}");
        assert!(cut.len() <= GIST_MAX + "…".len());
    }
}
