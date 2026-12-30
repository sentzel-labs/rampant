//! A Markdown file shown rendered in file mode, as the chat renders a
//! reply: whether a file is Markdown, and its top-level blocks, each with
//! the line of the source it starts on, front matter a block of its own.

use markup::Block;

/// Whether the file at `path` is Markdown, which shows rendered.
pub fn is_markdown(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// The blocks of `lines`, a Markdown file's, each with the line it
/// starts on from 1, and whether the first is the file's front matter.
pub fn parse(lines: &[String]) -> (Vec<(u32, Block)>, bool) {
    let Some(close) = front_matter_end(lines) else {
        return (markup::github::parse_file_lines(&lines.join("\n")), false);
    };
    let front = Block::Code {
        lang: None,
        filename: None,
        text: lines[1..close].join("\n"),
        trailing_blank_lines: String::new(),
    };
    let after = close + 1;
    let body = markup::github::parse_file_lines(&lines[after..].join("\n"));
    let body = (body.into_iter()).map(|(line, block)| (line + after as u32, block));
    (std::iter::once((1, front)).chain(body).collect(), true)
}

/// The index of the line that closes the front matter `lines` start with:
/// YAML between `---` lines or TOML between `+++` lines.
///
/// `---` is also a horizontal line, so what is between two of them must
/// read as YAML keys: a key right after the first, and every line that
/// isn't indented a key, a list item, a comment or a closing bracket.
fn front_matter_end(lines: &[String]) -> Option<usize> {
    let fence = lines.first()?.trim_start_matches('\u{feff}').trim_end();
    if fence != "---" && fence != "+++" {
        return None;
    }
    let close = 1 + lines[1..].iter().position(|l| l.trim_end() == fence)?;
    let inside = &lines[1..close];
    let key = |line: &str| line.ends_with(':') || line.contains(": ");
    let yaml = |line: &String| {
        let line = line.trim_end();
        line.is_empty()
            || line.starts_with([' ', '\t', '#', ']', '}'])
            || line == "-"
            || line.starts_with("- ")
            || key(line)
    };
    let holds = match fence {
        "+++" => inside.iter().any(|line| !line.trim().is_empty()),
        _ => {
            let first = inside.iter().find(|line| !line.starts_with('#'));
            first.is_some_and(|line| !line.starts_with([' ', '\t', '-']) && key(line.trim_end()))
                && inside.iter().all(yaml)
        }
    };
    holds.then_some(close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn front_matter_is_a_block_of_its_own_and_blocks_know_their_lines() {
        let (blocks, front) = parse(&lines("---\ntitle: x\n---\n# Title\n\ntext"));
        assert!(front);
        assert_eq!(
            blocks.iter().map(|(l, _)| *l).collect::<Vec<_>>(),
            [1, 4, 6]
        );
        // A horizontal line between paragraphs isn't front matter.
        let (_, front) = parse(&lines("---\nsome prose\n---"));
        assert!(!front);
        assert!(is_markdown(std::path::Path::new("README.MD")));
        assert!(!is_markdown(std::path::Path::new("main.rs")));
    }
}
