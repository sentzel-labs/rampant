//! Tool calls as the transcript shows them: a call's header line, what a
//! run of calls did in a sentence, and an open call's card (its input
//! well, its output cut short, an edit as a diff with its changed words
//! marked).

use rampant_model::{Hunk, ItemBody, ItemStatus, ToolKind, ToolOutcome};
use rampant_protocol::TimelineRow;
use rampant_view::chat::diff::words;
use rampant_view::chat::patch::Patch;
use rampant_view::chat::rows::thought::{agent_names, agents_call};
use rampant_view::chat::rows::tool::input::{
    TOOL_SEARCH, input_fields, input_json, input_well_shown, no_input, question_lines,
    questions_summary, tool_questions,
};
use rampant_view::chat::rows::tool::{ToolState, tool_state};
use rampant_view::paths::{shown_path, tilde_in, without_cd};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::lines::{Lines, Piece};
use crate::theme::Theme;

/// The lines of output an open card shows before it says how many more
/// there are, which the pager shows.
pub const OUTPUT_LINES: usize = 12;
/// The lines of a diff an open card shows.
pub const DIFF_LINES: usize = 40;

/// A tool's name as a card's header has it.
pub fn title(tool: ToolKind, name: &str) -> String {
    match tool {
        ToolKind::Bash => "Bash".to_owned(),
        ToolKind::Read => "Read".to_owned(),
        ToolKind::Edit => "Edit".to_owned(),
        ToolKind::Write => "Write".to_owned(),
        ToolKind::Glob if matches!(name, "ls" | "List") => "List".to_owned(),
        ToolKind::Glob => "Glob".to_owned(),
        ToolKind::Grep => "Grep".to_owned(),
        ToolKind::WebFetch => "WebFetch".to_owned(),
        ToolKind::WebSearch => "WebSearch".to_owned(),
        _ if name == TOOL_SEARCH => "tool search".to_owned(),
        _ => rampant_model::mcp_title(name).unwrap_or_else(|| name.to_owned()),
    }
}

/// What a call works on, on one line.
pub fn arg(tool: ToolKind, input: &serde_json::Value, dirs: &[String]) -> String {
    let field = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let arg = match tool {
        ToolKind::Bash => field("command").map(|c| without_cd(&c, dirs).trim().to_owned()),
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => field("file_path")
            .map(|path| shown_path(&path, dirs))
            .or_else(|| {
                let paths = input["file_paths"].as_array()?;
                Some(
                    (paths.iter().filter_map(|p| p.as_str()))
                        .map(|p| shown_path(p, dirs))
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            }),
        ToolKind::Glob | ToolKind::Grep => {
            field("pattern").or_else(|| field("path").map(|p| shown_path(&p, dirs)))
        }
        ToolKind::WebFetch => field("url"),
        ToolKind::WebSearch => field("query"),
        ToolKind::Skill => field("skill").map(|skill| match field("args") {
            Some(args) if !args.trim().is_empty() => format!("{skill} {args}"),
            _ => skill,
        }),
        ToolKind::Agents => Some(agent_names(input).join(", ")),
        ToolKind::Mcp | ToolKind::Other => tool_questions(input)
            .map(|qs| questions_summary(qs.iter().map(|q| q.text.as_str())))
            .or_else(|| main_arg(input)),
    };
    let arg = arg.unwrap_or_else(|| {
        if no_input(input) {
            return String::new();
        }
        let json = input.to_string();
        if json.len() > 200 {
            format!("{}…", &json[..json.floor_char_boundary(200)])
        } else {
            json
        }
    });
    tilde_in(arg.lines().next().unwrap_or(""))
}

/// The argument that says most of what an unknown tool's call works on.
fn main_arg(input: &serde_json::Value) -> Option<String> {
    const KEYS: &[&str] = &[
        "query",
        "url",
        "path",
        "file_path",
        "command",
        "commands",
        "title",
        "name",
    ];
    let map = input.as_object()?;
    let first_line = |s: &str| s.lines().find(|l| !l.trim().is_empty()).map(str::to_owned);
    if map.len() == 1 {
        let value = map.values().next()?;
        return match value {
            serde_json::Value::String(s) => first_line(s),
            serde_json::Value::Null => None,
            value => Some(value.to_string()),
        };
    }
    KEYS.iter()
        .find_map(|k| map.get(*k).and_then(|v| v.as_str()).and_then(first_line))
}

/// What a call does while it runs, or did once it ended.
pub fn verb(tool: ToolKind, name: &str, state: ToolState) -> &'static str {
    let failed = matches!(state, ToolState::Failed | ToolState::Interrupted);
    if state == ToolState::Running {
        return match tool {
            ToolKind::Bash => "Running",
            ToolKind::Read => "Reading",
            ToolKind::Edit => "Editing",
            ToolKind::Write => "Writing",
            ToolKind::Glob | ToolKind::Grep | ToolKind::WebSearch => "Searching",
            ToolKind::WebFetch => "Fetching",
            ToolKind::Skill => "Loading",
            ToolKind::Mcp => "Calling",
            ToolKind::Agents => "Managing",
            ToolKind::Other => "Working on",
        };
    }
    match tool {
        ToolKind::Agents => "Managed",
        ToolKind::Other if name == TOOL_SEARCH => "Looked up",
        ToolKind::Bash => "Ran",
        ToolKind::Read => "Read",
        ToolKind::Edit | ToolKind::Write if failed => "Tried to edit",
        ToolKind::Edit | ToolKind::Write => "Edited",
        ToolKind::Glob | ToolKind::Grep | ToolKind::WebSearch => "Searched",
        ToolKind::WebFetch => "Fetched",
        ToolKind::Skill => "Used",
        ToolKind::Mcp | ToolKind::Other => "Called",
    }
}

/// The state of a call's row.
pub fn state(row: &TimelineRow) -> ToolState {
    match &row.item.body {
        ItemBody::ToolCall { result, .. } => tool_state(row.item.status, result.as_ref()),
        ItemBody::Subagent { result, .. } => tool_state(row.item.status, result.as_ref()),
        _ => ToolState::Done,
    }
}

/// The glyph of a call in `state`.
pub fn glyph(state: ToolState) -> &'static str {
    match state {
        ToolState::Running => "◌",
        ToolState::Done => "●",
        ToolState::Failed => "✗",
        ToolState::Interrupted => "◍",
    }
}

/// The style of a call's glyph in `state`.
pub fn glyph_style(theme: &Theme, state: ToolState) -> Style {
    let s = theme.scheme;
    theme.fg(match state {
        ToolState::Running => s.run,
        ToolState::Done => s.done,
        ToolState::Failed => s.fail,
        ToolState::Interrupted => s.wait,
    })
}

/// A call's header line: its glyph, what it did and what on.
pub fn header(row: &TimelineRow, dirs: &[String], theme: &Theme) -> Vec<Span<'static>> {
    let state = state(row);
    let mut spans = vec![Span::styled(
        format!("{} ", glyph(state)),
        glyph_style(theme, state),
    )];
    match &row.item.body {
        ItemBody::ToolCall {
            tool, name, input, ..
        } => {
            if *tool == ToolKind::Agents {
                let text = agents_call(name, input, state == ToolState::Running);
                spans.push(Span::styled(text, theme.text()));
                return spans;
            }
            if let Some(patch) = Patch::of(&row.item.body) {
                spans.push(Span::styled(patch.summary(state), theme.text()));
                return spans;
            }
            let verb = verb(*tool, name, state);
            let what = match tool {
                ToolKind::Mcp => title(*tool, name),
                ToolKind::Other if name != TOOL_SEARCH => name.clone(),
                _ => arg(*tool, input, dirs),
            };
            spans.push(Span::styled(format!("{verb} "), theme.text()));
            spans.push(Span::styled(what, theme.muted()));
            if matches!(tool, ToolKind::Mcp | ToolKind::Other)
                && name != TOOL_SEARCH
                && let a = arg(*tool, input, dirs)
                && !a.is_empty()
            {
                spans.push(Span::styled(format!("  {a}"), theme.faint()));
            }
        }
        ItemBody::Subagent { description, .. } => {
            let verb = if state == ToolState::Running {
                "Subagent working on"
            } else {
                "Subagent"
            };
            spans.push(Span::styled(format!("{verb} "), theme.text()));
            spans.push(Span::styled(description.clone(), theme.muted()));
        }
        ItemBody::Reasoning { text } => {
            spans[0] = Span::styled("∴ ", theme.faint());
            spans.push(Span::styled(
                rampant_view::chat::rows::thought::thought_line(text),
                theme.faint().add_modifier(Modifier::ITALIC),
            ));
        }
        _ => {}
    }
    spans
}

/// What the calls of a run did, in one sentence: "Read 2 files and ran 3
/// commands".
pub fn run_sentence(members: &[&TimelineRow]) -> String {
    struct Group {
        verb: &'static str,
        noun: &'static str,
        args: Vec<String>,
        calls: usize,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut agents = 0;
    let mut thoughts = 0;
    for m in members {
        let (tool, name, input, result) = match &m.item.body {
            ItemBody::ToolCall {
                tool,
                name,
                input,
                result,
                ..
            } => (*tool, name.as_str(), input, result.as_ref()),
            ItemBody::Subagent { .. } => {
                agents += 1;
                continue;
            }
            ItemBody::Reasoning { .. } => {
                thoughts += 1;
                continue;
            }
            _ => continue,
        };
        let failed = m.item.status == ItemStatus::Interrupted
            || result.is_some_and(|r| r.outcome != ToolOutcome::Success);
        let (verb, noun) = match tool {
            ToolKind::Agents => ("managed", "subagent"),
            ToolKind::Other if name == TOOL_SEARCH => ("looked up", "tool"),
            ToolKind::Read => ("read", "file"),
            ToolKind::Grep | ToolKind::Glob | ToolKind::WebSearch => ("searched", "time"),
            ToolKind::Edit | ToolKind::Write if failed => ("tried to edit", "file"),
            ToolKind::Edit | ToolKind::Write => ("edited", "file"),
            ToolKind::Bash => ("ran", "command"),
            ToolKind::WebFetch => ("fetched", "page"),
            ToolKind::Skill => ("used", "skill"),
            ToolKind::Mcp => ("called", "MCP tool"),
            ToolKind::Other => ("performed", "other action"),
        };
        let arg = match tool {
            ToolKind::Read | ToolKind::Edit | ToolKind::Write => {
                input["file_path"].as_str().unwrap_or_default().to_owned()
            }
            _ => arg(tool, input, &[]),
        };
        match groups.iter_mut().find(|g| g.verb == verb && g.noun == noun) {
            Some(g) => {
                g.calls += 1;
                if !g.args.contains(&arg) {
                    g.args.push(arg);
                }
            }
            None => groups.push(Group {
                verb,
                noun,
                args: vec![arg],
                calls: 1,
            }),
        }
    }
    let mut parts: Vec<String> = groups
        .iter()
        .map(|g| {
            // A file read or edited in parts counts once.
            let n = match g.noun {
                "file" => g.args.len(),
                _ => g.calls,
            };
            match (g.noun, n) {
                ("time", 1) => format!("{} once", g.verb),
                ("time", n) => format!("{} {n} times", g.verb),
                (noun, 1) => format!("{} 1 {noun}", g.verb),
                (noun, n) => format!("{} {n} {noun}s", g.verb),
            }
        })
        .collect();
    match agents {
        0 => {}
        1 => parts.push("ran 1 agent".to_owned()),
        n => parts.push(format!("ran {n} agents")),
    }
    if parts.is_empty() {
        return match thoughts {
            0 => "Worked".to_owned(),
            1 => "Thought".to_owned(),
            n => format!("Thought {n} times"),
        };
    }
    let sentence = match parts.as_slice() {
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
        [] => String::new(),
    };
    rampant_view::fmt::capitalised(&sentence)
}

/// An open call's card under its header: its input, as a well, and its
/// output, cut short to [`OUTPUT_LINES`].
pub fn card(out: &mut Lines, row: &TimelineRow, dirs: &[String], theme: &Theme, indent: usize) {
    let pad = vec![Span::raw(" ".repeat(indent))];
    let well = theme.text().bg(theme.color(theme.scheme.well));
    let label = |text: &str| {
        let mut spans = pad.clone();
        spans.push(Span::styled(text.to_owned(), theme.faint()));
        spans
    };
    match &row.item.body {
        ItemBody::ToolCall {
            tool,
            name,
            input,
            result,
            live_tail,
            ..
        } => {
            let edit = edit_of(*tool, input);
            if let Some(patch) = Patch::of(&row.item.body) {
                out.verbatim(&patch.text(dirs), well, &pad);
            } else if let Some(hunks) = result.as_ref().map(|r| &r.patch).filter(|h| !h.is_empty())
            {
                if let Some((path, ..)) = &edit {
                    out.line(label(&shown_path(path, dirs)));
                }
                diff_hunks(out, hunks, theme, &pad);
            } else if let Some((path, old, new)) = &edit {
                out.line(label(&shown_path(path, dirs)));
                diff_text(out, old, new, theme, &pad);
            } else if let Some(questions) = tool_questions(input) {
                for (text, options) in question_lines(&questions) {
                    out.text(&text, theme.text(), &pad);
                    if !options.is_empty() {
                        out.text(&options, theme.muted(), &pad);
                    }
                }
            } else if *tool == ToolKind::Bash {
                let command = input["command"].as_str().unwrap_or_default();
                let mut first = pad.clone();
                first.push(Span::styled("$ ", theme.faint()));
                let mut rest = pad.clone();
                rest.push(Span::raw("  "));
                out.wrap(&[Piece::new(command, theme.strong())], &first, &rest);
            } else if input_well_shown(*tool, name, input) {
                match input_fields(input) {
                    Some(fields) => {
                        for (key, value) in fields {
                            let mut first = pad.clone();
                            first.push(Span::styled(format!("{key}: "), theme.muted()));
                            out.wrap(&[Piece::new(value, theme.text())], &first, &pad);
                        }
                    }
                    None => out.verbatim(&input_json(input), well, &pad),
                }
            }
            let output = match result {
                Some(r) if edit.is_some() && r.outcome == ToolOutcome::Success => None,
                Some(r) => Some((r.preview.as_str(), r.full.is_some(), r.exit_code)),
                None => live_tail.as_deref().map(|t| (t, true, None)),
            };
            if let Some((text, cut, exit)) = output {
                let text = markup::terminal::plain_output(text);
                output_lines(out, &text, cut, theme, &pad);
                if let Some(code) = exit.filter(|c| *c != 0) {
                    out.line(label(&format!("exit {code}")));
                }
            }
        }
        ItemBody::Subagent { prompt, result, .. } => {
            out.text(
                prompt.lines().next().unwrap_or_default(),
                theme.muted(),
                &pad,
            );
            if let Some(r) = result {
                output_lines(out, &r.preview, r.full.is_some(), theme, &pad);
            }
        }
        _ => {}
    }
}

/// An edit's path and what it replaced with what, for the calls that say.
pub fn edit_of(tool: ToolKind, input: &serde_json::Value) -> Option<(String, String, String)> {
    let path = input["file_path"].as_str()?.to_owned();
    match tool {
        ToolKind::Edit => Some((
            path,
            input["old_string"].as_str()?.to_owned(),
            input["new_string"].as_str()?.to_owned(),
        )),
        ToolKind::Write => Some((path, String::new(), input["content"].as_str()?.to_owned())),
        _ => None,
    }
}

/// `text` as output, its first [`OUTPUT_LINES`] lines and how many more
/// there are; `cut`, when the preview is not the whole output.
fn output_lines(out: &mut Lines, text: &str, cut: bool, theme: &Theme, pad: &[Span<'static>]) {
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        return;
    }
    let lines: Vec<&str> = text.lines().collect();
    let shown = lines.len().min(OUTPUT_LINES);
    let mut prefix = pad.to_vec();
    prefix.push(Span::styled("│ ", theme.border()));
    for line in &lines[..shown] {
        out.verbatim(line, theme.muted(), &prefix);
    }
    let more = lines.len() - shown;
    if more > 0 || cut {
        let what = match (more, cut) {
            (0, _) => "more output".to_owned(),
            (1, false) => "1 more line".to_owned(),
            (n, false) => format!("{n} more lines"),
            (n, true) => format!("{n}+ more lines"),
        };
        let mut spans = pad.to_vec();
        spans.push(Span::styled(
            format!("… {what} · o shows it all"),
            theme.faint(),
        ));
        out.line(spans);
    }
}

/// An edit's hunks as a diff with line numbers, its changed words marked.
pub fn diff_hunks(out: &mut Lines, hunks: &[Hunk], theme: &Theme, pad: &[Span<'static>]) {
    let mut shown = 0;
    for (n, hunk) in hunks.iter().enumerate() {
        if n > 0 {
            let mut gap = pad.to_vec();
            gap.push(Span::styled("  ⋯", theme.faint()));
            out.line(gap);
        }
        let (mut old_no, mut new_no) = (hunk.old_start, hunk.new_start);
        // Runs of removed lines and the added ones after them, which the
        // words mark against each other.
        let mut i = 0;
        while i < hunk.lines.len() {
            if shown >= DIFF_LINES {
                more(out, theme, pad);
                return;
            }
            let line = &hunk.lines[i];
            if line.starts_with('-') || line.starts_with('+') {
                let start = i;
                while i < hunk.lines.len() && hunk.lines[i].starts_with('-') {
                    i += 1;
                }
                let mid = i;
                while i < hunk.lines.len() && hunk.lines[i].starts_with('+') {
                    i += 1;
                }
                let old: Vec<&str> = hunk.lines[start..mid].iter().map(|l| &l[1..]).collect();
                let new: Vec<&str> = hunk.lines[mid..i].iter().map(|l| &l[1..]).collect();
                let ([old_marks, new_marks], _) = words::changed(&old, &new);
                for (text, marks) in old.iter().zip(&old_marks) {
                    diff_line(out, Some(old_no), '-', text, marks, theme, pad);
                    old_no += 1;
                    shown += 1;
                }
                for (text, marks) in new.iter().zip(&new_marks) {
                    diff_line(out, Some(new_no), '+', text, marks, theme, pad);
                    new_no += 1;
                    shown += 1;
                }
                continue;
            }
            let text = line.strip_prefix(' ').unwrap_or(line);
            diff_line(out, Some(new_no), ' ', text, &[], theme, pad);
            old_no += 1;
            new_no += 1;
            shown += 1;
            i += 1;
        }
    }
}

/// `old` replaced by `new`, as a diff of its lines: what the two have in
/// common at their ends stands as context.
pub fn diff_text(out: &mut Lines, old: &str, new: &str, theme: &Theme, pad: &[Span<'static>]) {
    let old: Vec<&str> = if old.is_empty() {
        Vec::new()
    } else {
        old.lines().collect()
    };
    let new: Vec<&str> = new.lines().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = (old[head..].iter().rev())
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = &old[head..old.len() - tail];
    let added = &new[head..new.len() - tail];
    let ([old_marks, new_marks], _) = words::changed(removed, added);
    let mut shown = 0;
    let context = head.saturating_sub(2)..head;
    for text in &old[context] {
        diff_line(out, None, ' ', text, &[], theme, pad);
    }
    for (text, marks) in removed.iter().zip(&old_marks) {
        if shown >= DIFF_LINES {
            return more(out, theme, pad);
        }
        diff_line(out, None, '-', text, marks, theme, pad);
        shown += 1;
    }
    for (text, marks) in added.iter().zip(&new_marks) {
        if shown >= DIFF_LINES {
            return more(out, theme, pad);
        }
        diff_line(out, None, '+', text, marks, theme, pad);
        shown += 1;
    }
    for text in old[old.len() - tail..].iter().take(2) {
        diff_line(out, None, ' ', text, &[], theme, pad);
    }
}

fn more(out: &mut Lines, theme: &Theme, pad: &[Span<'static>]) {
    let mut spans = pad.to_vec();
    spans.push(Span::styled("… more of the diff", theme.faint()));
    out.line(spans);
}

/// A line of a diff: its number, its sign and its text, the words in
/// `marks` set off.
fn diff_line(
    out: &mut Lines,
    number: Option<u32>,
    sign: char,
    text: &str,
    marks: &[std::ops::Range<usize>],
    theme: &Theme,
    pad: &[Span<'static>],
) {
    let s = theme.scheme;
    let (fg, mark) = match sign {
        '-' => (s.diff_removed, s.diff_removed_mark),
        '+' => (s.diff_added, s.diff_added_mark),
        _ => (s.muted, s.well),
    };
    let base = theme.fg(fg);
    let marked = base.bg(theme.color(mark));
    let mut spans = pad.to_vec();
    if let Some(n) = number {
        spans.push(Span::styled(format!("{n:>4} "), theme.faint()));
    }
    spans.push(Span::styled(format!("{sign} "), base));
    let text = text.replace('\t', "    ");
    let mut at = 0;
    for range in marks {
        // Marks are in the line as written; tabs widen it.
        let (start, end) = (range.start.min(text.len()), range.end.min(text.len()));
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) || start < at {
            continue;
        }
        spans.push(Span::styled(text[at..start].to_owned(), base));
        spans.push(Span::styled(text[start..end].to_owned(), marked));
        at = end;
    }
    spans.push(Span::styled(text[at..].to_owned(), base));
    out.line(spans);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::timeline::lines::text_of;

    #[test]
    fn an_edit_shows_its_lines_and_marks_the_words_that_changed() {
        let theme = Theme::default();
        let mut out = Lines::new(60);
        diff_text(
            &mut out,
            "let a = 1;\nkeep\n",
            "let a = 2;\nkeep\n",
            &theme,
            &[],
        );
        let text: Vec<String> = out.lines.iter().map(text_of).collect();
        assert_eq!(text, ["- let a = 1;", "+ let a = 2;", "  keep"]);
        // The changed word is a span of its own, on the mark's colour.
        let added = &out.lines[1];
        let mark = theme.color(theme.scheme.diff_added_mark);
        assert!(
            added
                .spans
                .iter()
                .any(|s| s.content == "2" && s.style.bg == Some(mark)),
            "{added:?}"
        );
    }

    #[test]
    fn hunks_number_their_lines() {
        let theme = Theme::default();
        let mut out = Lines::new(60);
        let hunk = Hunk {
            old_start: 10,
            new_start: 10,
            lines: vec![" a".into(), "-b".into(), "+c".into()],
        };
        diff_hunks(&mut out, &[hunk], &theme, &[]);
        let text: Vec<String> = out.lines.iter().map(text_of).collect();
        assert_eq!(text, ["  10   a", "  11 - b", "  11 + c"]);
    }
}
