//! Each kind of projected row ([`Row`]) as lines: prompts, replies by
//! their Markdown parts, thoughts, tool calls and runs of them, subagents
//! and their reports, task lists, plans, requests, notices, CI notices,
//! watches and their findings, and the status of the latest turn. A row
//! is laid out to a width once and kept while its version holds.

use std::collections::HashMap;

use markup::quote::Part;
use rampant_client::TimelineView;
use rampant_model::{
    ItemBody, ItemId, ItemStatus, Request, Resolution, ScopeId, SubagentOutcome, TodoStatus,
};
use rampant_protocol::{Key, LiveSnapshot, Row as IndexRow, TimelineRow};
use rampant_view::chat::agent_report::AgentReport;
use rampant_view::chat::markdown::Parsed;
use rampant_view::chat::model::{ChatModel, Gap, Outcome, Row, RowKey, Status};
use rampant_view::chat::sender::{self, Sender};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::lines::{Lines, Piece, ellipsis};
use super::markdown::Md;
use super::notice::{self, Tone};
use super::thumbs::{Of, Spot};
use super::tool;
use crate::chat::dock::asked::AsyncState;
use crate::theme::Theme;

/// What a row is drawn from, besides itself.
pub struct Scene<'a> {
    pub theme: &'a Theme,
    pub main: Option<&'a TimelineView>,
    pub live: Option<&'a LiveSnapshot>,
    pub index: Option<&'a HashMap<Key, IndexRow>>,
    pub model: &'a ChatModel,
    /// Each reply's Markdown, as the projection parsed it.
    pub parsed: &'a HashMap<ItemId, Parsed>,
    /// The session's directories, which paths are shown within.
    pub dirs: &'a [String],
    /// Where each async question stands.
    pub asked: &'a HashMap<String, AsyncState>,
    /// The prompts sent that the transcript doesn't have yet.
    pub pending: &'a [rampant_view::actions::prompts::Pending],
    pub now_ms: i64,
    /// Links the files and commits replies name.
    pub linker: &'a super::cites::Linker,
    /// Whether notices offer what they do ([`super::acts`]).
    pub offers: bool,
    /// The user's status bar items, once rampantd listed them.
    pub status_bar: Option<&'a std::collections::BTreeMap<String, rampant_protocol::StatusItemRow>>,
    /// The status items removed from their cards.
    pub removals: &'a super::acts::Removals,
    /// The finding cards opened to show every item.
    pub expanded: &'a super::acts::Expanded,
    /// The terminal draws pictures: rows leave room for thumbnails
    /// ([`super::thumbs`]).
    pub graphics: bool,
    pub now: std::time::Instant,
}

impl Scene<'_> {
    /// Item `id` of `scope`: `main` is the view of the scope shown, the
    /// lead's transcript or a subagent's own.
    fn get(&self, _scope: &ScopeId, id: &ItemId) -> Option<&TimelineRow> {
        self.main?.get(id)
    }

    fn members<'s>(&'s self, row: &Row, scope: &ScopeId) -> Vec<&'s TimelineRow> {
        (row.members.iter())
            .filter_map(|m| self.get(scope, m))
            .collect()
    }
}

/// `row` laid out `width` cells wide.
pub fn render(scene: &Scene, row: &Row, width: usize) -> Lines {
    let mut out = Lines::new(width);
    if matches!(row.gap, Gap::Normal | Gap::Turn) {
        out.blank();
    }
    let indent = usize::from(row.depth) * 2;
    let pad = vec![Span::raw(" ".repeat(indent))];
    let theme = scene.theme;
    let open = scene.model.is_open(&row.key);
    match &row.key {
        RowKey::Older(_) => out.line(vec![Span::styled(
            "↑ Loading earlier messages…",
            theme.faint(),
        )]),
        RowKey::Pending(_) => out.line(vec![Span::styled("Loading messages…", theme.faint())]),
        RowKey::Skill(..) => {
            // Drawn with its prompt; a gap alone is no row.
            out.lines.clear();
        }
        RowKey::Status => status(&mut out, scene, row),
        RowKey::Ci(_, text) => {
            out.text(text, theme.muted(), &[Span::styled("· ", theme.faint())]);
        }
        RowKey::Finding(id) => finding(&mut out, scene, *id),
        RowKey::Watch(id) => watch(&mut out, scene, id),
        RowKey::Files(_) => {
            let members = scene.members(row, &ScopeId::Main {});
            files(&mut out, scene, &members, open);
        }
        RowKey::Part(scope, id, n) => {
            if let Some(item) = scene.get(scope, id) {
                reply_part(&mut out, scene, item, *n, &pad);
            }
        }
        RowKey::Item(scope, id) => match scene.get(scope, id) {
            Some(item) => self::item(&mut out, scene, row, item, open, &pad),
            None => match (scene.pending.iter()).find(|p| ItemId::for_action(p.id) == *id) {
                // A prompt sent from here, until the transcript has it.
                Some(p) => {
                    let mut first = pad.to_vec();
                    first.push(Span::styled(
                        "› ",
                        theme.accent().add_modifier(Modifier::BOLD),
                    ));
                    let mut rest = pad.to_vec();
                    rest.push(Span::styled("  ", theme.accent()));
                    out.wrap(
                        &[Piece::new(p.text.trim_end(), theme.strong())],
                        &first,
                        &rest,
                    );
                    for a in &p.attachments {
                        out.line(vec![
                            Span::raw("  "),
                            Span::styled(format!("[{}]", a.label()), theme.muted()),
                        ]);
                    }
                }
                None => out.line(vec![Span::styled("Sending…", theme.faint())]),
            },
        },
        RowKey::Run(scope, _) | RowKey::Explored(scope, _) => {
            let members = scene.members(row, scope);
            run(&mut out, scene, row, &members, open, &pad);
        }
        RowKey::Live(scope, _) => {
            let members = scene.members(row, scope);
            live(&mut out, scene, &members, &pad);
        }
    }
    // The images a call showed the agent, by their size.
    for image in &row.images {
        let Some(item) = row_scope(&row.key).and_then(|s| scene.get(s, image)) else {
            continue;
        };
        for (n, img) in rampant_view::chat::model::images(item).iter().enumerate() {
            let size = img
                .size
                .map_or("image".to_owned(), |(w, h)| format!("image {w}×{h}"));
            let mut spans = pad.clone();
            spans.push(Span::styled(format!("  [{size}]"), theme.faint()));
            spans.push(Span::styled("  i", theme.key()));
            spans.push(Span::styled(" opens it", theme.faint()));
            out.line(spans);
            if scene.graphics {
                thumb(&mut out, &pad, Of::Tool(image.clone(), n as u32));
            }
        }
    }
    out
}

fn row_scope(key: &RowKey) -> Option<&ScopeId> {
    match key {
        RowKey::Item(s, _)
        | RowKey::Part(s, ..)
        | RowKey::Run(s, _)
        | RowKey::Explored(s, _)
        | RowKey::Live(s, _) => Some(s),
        _ => None,
    }
}

/// Part `n` of a reply's text: a block of its Markdown, or an item of a
/// list.
fn reply_part(out: &mut Lines, scene: &Scene, item: &TimelineRow, n: usize, pad: &[Span<'static>]) {
    let Some(parsed) = scene.parsed.get(&item.item.id) else {
        if let ItemBody::AssistantText { text, .. } = &item.item.body {
            out.text(text, scene.theme.text(), pad);
        }
        return;
    };
    let Some(part) = parsed.parts.get(n) else {
        return;
    };
    let md = Md::new(scene.theme).citing(scene.linker);
    let block = parsed.block(part);
    // A blank line between blocks, but not between a tight list's items.
    let tight_item = matches!(
        (part.part, block),
        (Part::Item(ix), markup::Block::List(list)) if ix > 0 && list.tight
    );
    if n > 0 && !tight_item {
        out.line(pad.to_vec());
    }
    match (part.part, block) {
        (Part::Item(ix), markup::Block::List(list)) => md.list_item(list, ix, out, pad),
        (_, block) => md.block(block, out, pad),
    }
    let last = n + 1 == parsed.parts.len();
    if last {
        match item.item.status {
            ItemStatus::Streaming => {
                if let Some(line) = out.lines.last_mut() {
                    line.spans.push(Span::styled(" ▍", scene.theme.accent()));
                }
            }
            ItemStatus::Interrupted => {
                let mut spans = pad.to_vec();
                spans.push(Span::styled("Cut off", scene.theme.faint()));
                out.line(spans);
            }
            ItemStatus::Complete => {}
        }
        if item.text_total.is_some() {
            let mut spans = pad.to_vec();
            spans.push(Span::styled(
                "… the reply goes on · o shows it all",
                scene.theme.faint(),
            ));
            out.line(spans);
        }
    }
}

fn item(
    out: &mut Lines,
    scene: &Scene,
    row: &Row,
    item: &TimelineRow,
    open: bool,
    pad: &[Span<'static>],
) {
    let theme = scene.theme;
    match &item.item.body {
        ItemBody::UserMessage {
            text,
            attachments,
            source,
            ..
        } => {
            let name = |id| sender::name(scene.index, id);
            let report = AgentReport::folding(text, source.as_ref());
            let (from, body) = sender::of(text, source.as_ref(), name);
            match from {
                Sender::User => {}
                Sender::Agent(name) => {
                    out.line(vec![Span::styled(format!("from {name}"), theme.muted())])
                }
                Sender::Rampant(why) => {
                    out.line(vec![Span::styled(why, theme.muted())]);
                }
            }
            let mut first = pad.to_vec();
            first.push(Span::styled(
                "› ",
                theme.accent().add_modifier(Modifier::BOLD),
            ));
            let mut rest = pad.to_vec();
            rest.push(Span::styled("  ", theme.accent()));
            let style = theme.strong();
            match report {
                Some(report) if !open => {
                    out.wrap(&[Piece::new(report.gist.clone(), style)], &first, &rest);
                    out.line(vec![Span::styled(
                        "  ↵ shows the whole report",
                        theme.faint(),
                    )]);
                }
                _ => out.wrap(&[Piece::new(body.trim_end(), style)], &first, &rest),
            }
            for a in attachments {
                match a {
                    // A link the chat's hints open in the picture viewer.
                    rampant_model::Attachment::Image {
                        width,
                        height,
                        blob,
                        ..
                    } => {
                        let label = format!("[image {width}×{height}] {}", a.label());
                        let url = crate::external::picture::attachment_link(&blob.to_string());
                        let piece = Piece::link(label, theme.muted(), url);
                        out.wrap(&[piece], &[Span::raw("  ")], &[Span::raw("  ")]);
                        if scene.graphics {
                            thumb(out, pad, Of::Blob(blob.to_string()));
                        }
                    }
                    // Its still, which the hints open in the picture viewer.
                    rampant_model::Attachment::Video {
                        poster: Some(poster),
                        ..
                    } => {
                        let label = format!("[{}]", a.label());
                        let blob = poster.blob.to_string();
                        let url = crate::external::picture::attachment_link(&blob);
                        let piece = Piece::link(label, theme.muted(), url);
                        out.wrap(&[piece], &[Span::raw("  ")], &[Span::raw("  ")]);
                        if scene.graphics {
                            thumb(out, pad, Of::Blob(blob));
                        }
                    }
                    // A link the chat's hints open in the pasted text's view.
                    rampant_model::Attachment::Text { blob, .. } => {
                        let label = format!("[{}]", a.label());
                        let url = crate::chat::composer::pasted::link(blob.as_str());
                        let piece = Piece::link(label, theme.muted(), url);
                        out.wrap(&[piece], &[Span::raw("  ")], &[Span::raw("  ")]);
                    }
                    _ => {
                        let label = format!("[{}]", a.label());
                        out.line(vec![Span::raw("  "), Span::styled(label, theme.muted())]);
                    }
                }
            }
        }
        ItemBody::AssistantText { .. } => reply_part(out, scene, item, 0, pad),
        ItemBody::AsyncQuestions { context, questions } => {
            let md = Md::new(theme);
            if !context.is_empty() {
                let doc = markup::github::parse_reply(context);
                md.blocks(&doc.blocks, out, pad);
            }
            for q in questions {
                out.line(pad.to_vec());
                let mut first = pad.to_vec();
                first.push(Span::styled("? ", theme.fg(theme.scheme.ask)));
                out.wrap(&[Piece::new(q.title.clone(), theme.strong())], &first, pad);
                let state = scene.asked.get(&q.id);
                for (n, option) in q.options.iter().enumerate() {
                    let mut spans = pad.to_vec();
                    spans.push(Span::styled(format!("  {}. ", n + 1), theme.muted()));
                    spans.push(Span::styled(option.clone(), theme.text()));
                    out.line(spans);
                }
                let note = match state {
                    Some(AsyncState::Open) | None => {
                        format!("  {}. Your own answer", q.options.len() + 1)
                    }
                    Some(AsyncState::Sending(a)) => format!("  ↳ sending: {a}"),
                    Some(AsyncState::Answered(a)) => format!("  ↳ {a}"),
                    Some(AsyncState::Skipped) => "  Moved on without an answer".to_owned(),
                };
                let mut spans = pad.to_vec();
                spans.push(Span::styled(note, theme.faint()));
                out.line(spans);
            }
        }
        ItemBody::Reasoning { text } => {
            let members = scene.members(row, &ScopeId::Main {});
            thoughts(
                out,
                scene,
                std::iter::once(text.as_str()).chain(members.iter().filter_map(|m| {
                    match &m.item.body {
                        ItemBody::Reasoning { text } => Some(text.as_str()),
                        _ => None,
                    }
                })),
                open,
                pad,
            );
        }
        ItemBody::ToolCall { .. } if scene.model.is_item_card(&item.item.id) => {
            status_card(out, scene, item, pad);
        }
        ItemBody::ToolCall { .. } if wake_up(out, scene, &item.item.body, pad) => {}
        ItemBody::ToolCall { .. } | ItemBody::Subagent { .. } => {
            let mut head = pad.to_vec();
            head.extend(tool::header(item, scene.dirs, theme));
            head.push(Span::styled(
                if open { "  ▾" } else { "  ▸" },
                theme.faint(),
            ));
            out.line(head);
            if open {
                tool::card(out, item, scene.dirs, theme, indent_of(pad) + 2);
            }
        }
        ItemBody::SubagentReport {
            title,
            outcome,
            text,
            ..
        } => {
            let how = match outcome {
                SubagentOutcome::Finished => "finished",
                SubagentOutcome::Failed => "failed",
                SubagentOutcome::Stopped => "was stopped",
            };
            let mut head = pad.to_vec();
            head.push(Span::styled("◆ ", theme.accent()));
            head.push(Span::styled(
                format!("Subagent {title} {how}"),
                theme.text(),
            ));
            out.line(head);
            if let Some(text) = text {
                let mut inner = pad.to_vec();
                inner.push(Span::raw("  "));
                if open {
                    let doc = markup::github::parse_reply(text);
                    Md::new(theme).blocks(&doc.blocks, out, &inner);
                } else {
                    let (gist, _) = rampant_view::chat::gist::gist(text);
                    out.text(&gist, theme.muted(), &inner);
                }
            }
        }
        ItemBody::TodoList { todos } => {
            let done = todos
                .iter()
                .filter(|t| t.status == TodoStatus::Completed)
                .count();
            let mut head = pad.to_vec();
            head.push(Span::styled(
                format!("Tasks {done}/{}", todos.len()),
                theme.strong(),
            ));
            out.line(head);
            for todo in todos {
                let (mark, style) = match todo.status {
                    TodoStatus::Completed => {
                        ("☑ ", theme.muted().add_modifier(Modifier::CROSSED_OUT))
                    }
                    TodoStatus::InProgress => ("▸ ", theme.text().add_modifier(Modifier::BOLD)),
                    TodoStatus::Pending => ("☐ ", theme.text()),
                };
                let mut first = pad.to_vec();
                first.push(Span::styled(format!("  {mark}"), theme.muted()));
                let mut rest = pad.to_vec();
                rest.push(Span::raw("    "));
                out.wrap(&[Piece::new(todo.content.clone(), style)], &first, &rest);
            }
        }
        ItemBody::Plan { markdown } => {
            let mut head = pad.to_vec();
            head.push(Span::styled("Plan", theme.strong()));
            out.line(head);
            let doc = markup::github::parse_reply(markdown);
            let mut inner = pad.to_vec();
            inner.push(Span::styled("│ ", theme.border()));
            Md::new(theme).blocks(&doc.blocks, out, &inner);
        }
        ItemBody::Request {
            req, resolution, ..
        } => request(out, scene, req, resolution.as_ref(), pad),
        ItemBody::Notice { notice } => {
            let (text, tone) = match notice {
                // An error of a known shape by its short label, as the
                // desktop's; `y` copies the whole message.
                rampant_model::Notice::Error { message } => {
                    match rampant_view::notify::error_label::error_label(message) {
                        Some(label) => (format!("Error · {label}"), Tone::Fail),
                        None => notice::text(notice, item.item.status),
                    }
                }
                _ => notice::text(notice, item.item.status),
            };
            divider(out, &text, tone, theme);
            let sending = !scene.pending.is_empty();
            let offer = (scene.main.filter(|_| scene.offers))
                .and_then(|view| super::acts::offer(view, scene.live, sending, &item.item.id));
            if let Some(offer) = offer {
                let (key, what) = offer.key();
                let w = key.len() + what.len() + 1;
                let side = out.width.saturating_sub(w) / 2;
                out.line(vec![
                    Span::raw(" ".repeat(side)),
                    Span::styled(key, theme.key()),
                    Span::styled(format!(" {what}"), theme.faint()),
                ]);
            }
            if open
                && let rampant_model::Notice::Note {
                    detail: Some(detail),
                    ..
                } = notice
            {
                out.text(detail, theme.muted(), &[Span::raw("  ")]);
            }
        }
        ItemBody::Raw { preview, .. } => {
            out.verbatim(&ellipsis(preview, 400), theme.faint(), pad);
        }
        ItemBody::SkillInstructions { .. } | ItemBody::TurnDiff { .. } => {}
    }
}

/// Leaves room under the label for a thumbnail of `of`.
fn thumb(out: &mut Lines, pad: &[Span<'static>], of: Of) {
    let indent = (indent_of(pad) + 2) as u16;
    out.pictures.push(Spot {
        line: out.len(),
        indent,
        of,
    });
    for _ in 0..super::thumbs::HEIGHT {
        out.line(pad.to_vec());
    }
}

fn indent_of(pad: &[Span]) -> usize {
    super::lines::spans_width(pad)
}

fn thoughts<'t>(
    out: &mut Lines,
    scene: &Scene,
    texts: impl Iterator<Item = &'t str>,
    open: bool,
    pad: &[Span<'static>],
) {
    let theme = scene.theme;
    let style = theme.faint().add_modifier(Modifier::ITALIC);
    let texts: Vec<&str> = texts.collect();
    if !open {
        let line = (texts.iter().rev())
            .map(|t| rampant_view::chat::rows::thought::thought_line(t))
            .find(|l| !l.is_empty())
            .unwrap_or_default();
        let mut spans = pad.to_vec();
        spans.push(Span::styled("∴ Thought  ", theme.faint()));
        spans.push(Span::styled(line, style));
        out.line(spans);
        return;
    }
    let mut first = pad.to_vec();
    first.push(Span::styled("∴ ", theme.faint()));
    let mut rest = pad.to_vec();
    rest.push(Span::raw("  "));
    for text in texts {
        out.wrap(&[Piece::new(text.trim(), style)], &first, &rest);
    }
}

fn run(
    out: &mut Lines,
    scene: &Scene,
    row: &Row,
    members: &[&TimelineRow],
    open: bool,
    pad: &[Span<'static>],
) {
    let theme = scene.theme;
    // A lone call reads as its own header; its card opens under it.
    if row.inline_card()
        && let [one] = members
    {
        let mut head = pad.to_vec();
        head.extend(tool::header(one, scene.dirs, theme));
        head.push(Span::styled(
            if open { "  ▾" } else { "  ▸" },
            theme.faint(),
        ));
        out.line(head);
        if open {
            tool::card(out, one, scene.dirs, theme, indent_of(pad) + 2);
        }
        return;
    }
    // Thoughts alone.
    if members
        .iter()
        .all(|m| matches!(m.item.body, ItemBody::Reasoning { .. }))
        && row.fold.is_none()
    {
        let texts = members.iter().filter_map(|m| match &m.item.body {
            ItemBody::Reasoning { text } => Some(text.as_str()),
            _ => None,
        });
        return thoughts(out, scene, texts, open, pad);
    }
    let mut sentence = tool::run_sentence(members);
    if let Some(ms) = row.worked {
        sentence = format!(
            "Worked {} · {sentence}",
            rampant_view::fmt::duration(ms / 1000)
        );
    }
    let running = members
        .iter()
        .any(|m| tool::state(m) == rampant_view::chat::rows::tool::ToolState::Running);
    let mark = if open { "▾ " } else { "▸ " };
    let mut head = pad.to_vec();
    head.push(Span::styled(mark, theme.faint()));
    head.push(Span::styled(
        sentence,
        if running { theme.text() } else { theme.muted() },
    ));
    out.line(head);
    if open {
        let mut inner = pad.to_vec();
        inner.push(Span::raw("  "));
        for m in members {
            let mut line = inner.clone();
            line.extend(tool::header(m, scene.dirs, theme));
            out.line(line);
            if matches!(m.item.body, ItemBody::ToolCall { .. }) {
                tool::card(out, m, scene.dirs, theme, indent_of(&inner) + 2);
            }
        }
    }
}

/// The latest call of a running turn, with the end of what it printed,
/// and the thought after it.
fn live(out: &mut Lines, scene: &Scene, members: &[&TimelineRow], pad: &[Span<'static>]) {
    let theme = scene.theme;
    let Some((call, rest)) = members.split_first() else {
        return;
    };
    let mut head = pad.to_vec();
    head.extend(tool::header(call, scene.dirs, theme));
    out.line(head);
    if let ItemBody::ToolCall {
        live_tail: Some(tail),
        result: None,
        ..
    } = &call.item.body
    {
        let tail = markup::terminal::plain_output(tail);
        let lines: Vec<&str> = tail.trim_end().lines().collect();
        let mut prefix = pad.to_vec();
        prefix.push(Span::styled("  │ ", theme.border()));
        for line in &lines[lines.len().saturating_sub(3)..] {
            out.verbatim(line, theme.faint(), &prefix);
        }
    }
    for thought in rest {
        if let ItemBody::Reasoning { text } = &thought.item.body {
            thoughts(out, scene, std::iter::once(text.as_str()), false, pad);
        }
    }
}

/// The files a finished turn edited, each a line; open, their diffs.
fn files(out: &mut Lines, scene: &Scene, members: &[&TimelineRow], open: bool) {
    let theme = scene.theme;
    let mut paths: Vec<String> = Vec::new();
    for m in members {
        if let ItemBody::ToolCall { input, .. } = &m.item.body {
            let path = rampant_view::chat::model::edit_path(m).to_owned();
            let path = if path.is_empty() {
                input["file_path"].as_str().unwrap_or_default().to_owned()
            } else {
                path
            };
            if !path.is_empty() && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    let n = paths.len();
    let mark = if open { "▾ " } else { "▸ " };
    out.line(vec![
        Span::styled(mark, theme.faint()),
        Span::styled(
            format!("Edited {n} file{}", if n == 1 { "" } else { "s" }),
            theme.text(),
        ),
    ]);
    for path in &paths {
        out.line(vec![
            Span::raw("  "),
            Span::styled(
                rampant_view::paths::shown_path(path, scene.dirs),
                theme.muted(),
            ),
        ]);
    }
    if open {
        for m in members {
            if let ItemBody::ToolCall { .. } = &m.item.body {
                tool::card(out, m, scene.dirs, theme, 2);
            }
        }
    }
}

fn request(
    out: &mut Lines,
    scene: &Scene,
    req: &Request,
    resolution: Option<&Resolution>,
    pad: &[Span<'static>],
) {
    let theme = scene.theme;
    let what = match req {
        Request::Approval { tool, input, .. } => {
            let kind = super::tool::title(rampant_model::ToolKind::Other, tool);
            let arg = super::tool::arg(rampant_model::ToolKind::Other, input, scene.dirs);
            if arg.is_empty() {
                format!("Asked to use {kind}")
            } else {
                format!("Asked to use {kind}: {arg}")
            }
        }
        Request::Question { questions } => match questions.as_slice() {
            [one] => format!("Asked: {}", one.question),
            many => format!("Asked {} questions", many.len()),
        },
        Request::Interactive {} => "Asked for input".to_owned(),
        Request::Unsupported { subtype, .. } => {
            format!("Asked something Rampant can't show ({subtype})")
        }
    };
    let (how, style) = match resolution {
        None => ("waiting for you".to_owned(), theme.fg(theme.scheme.wait)),
        Some(Resolution::Approved { .. }) => ("allowed".to_owned(), theme.fg(theme.scheme.run)),
        Some(Resolution::Denied { message, .. }) => (
            match message {
                Some(m) if !m.is_empty() && m != rampant_model::DENIED_WITHOUT_MESSAGE => {
                    format!("denied: {m}")
                }
                _ => "denied".to_owned(),
            },
            theme.fg(theme.scheme.fail),
        ),
        Some(Resolution::Answered { answers, .. }) => (
            {
                let labels: Vec<String> = answers.to_vec();
                if labels.is_empty() {
                    "answered".to_owned()
                } else {
                    format!("answered: {}", labels.join(", "))
                }
            },
            theme.muted(),
        ),
        Some(Resolution::Refused {}) => ("refused".to_owned(), theme.muted()),
        Some(Resolution::Cancelled {}) => ("cancelled".to_owned(), theme.muted()),
        Some(Resolution::Expired {}) => ("expired".to_owned(), theme.muted()),
    };
    let mut first = pad.to_vec();
    first.push(Span::styled("? ", theme.fg(theme.scheme.ask)));
    out.wrap(
        &[
            Piece::new(what, theme.text()),
            Piece::new(" · ", theme.faint()),
            Piece::new(how, style),
        ],
        &first,
        &[Span::raw("  ")],
    );
}

/// A line across the transcript with `text` at its middle.
fn divider(out: &mut Lines, text: &str, tone: Tone, theme: &Theme) {
    let style = match tone {
        Tone::Faint => theme.faint(),
        Tone::Wait => theme.fg(theme.scheme.wait),
        Tone::Fail => theme.fg(theme.scheme.fail),
    };
    let width = out.width;
    let text = ellipsis(text, width.saturating_sub(6));
    let w = unicode_width::UnicodeWidthStr::width(text.as_str());
    let side = width.saturating_sub(w + 2) / 2;
    out.line(vec![
        Span::styled("─".repeat(side), theme.border()),
        Span::styled(format!(" {text} "), style),
        Span::styled(
            "─".repeat(width.saturating_sub(side + w + 2)),
            theme.border(),
        ),
    ]);
}

fn status(out: &mut Lines, scene: &Scene, row: &Row) {
    let theme = scene.theme;
    let Some(live) = scene.live else {
        return;
    };
    let Some(status) = rampant_view::chat::model::status(&live.state, None) else {
        return;
    };
    let (text, style): (String, Style) = match status {
        Status::Working { since_ms, prior_ms } => {
            let secs = (scene.now_ms - since_ms + prior_ms).max(0) / 1000;
            (
                format!("◌ Working · {}", rampant_view::fmt::duration(secs)),
                theme.fg(theme.scheme.run),
            )
        }
        Status::Waiting => ("◌ Waiting for you".to_owned(), theme.fg(theme.scheme.wait)),
        Status::Ended { outcome, ms, .. } => match outcome {
            Outcome::Completed => (
                match row.worked.or(ms) {
                    Some(ms) if row.worked.is_some() => {
                        format!("Done · {}", rampant_view::fmt::duration(ms / 1000))
                    }
                    _ => "Done".to_owned(),
                },
                theme.faint(),
            ),
            Outcome::Interrupted => ("Interrupted".to_owned(), theme.fg(theme.scheme.wait)),
            Outcome::Failed => (
                match &live.state.last_turn_error {
                    Some(e) => format!("Failed · {e}"),
                    None => "Failed".to_owned(),
                },
                theme.fg(theme.scheme.fail),
            ),
        },
    };
    out.text(&text, style, &[]);
}

fn finding(out: &mut Lines, scene: &Scene, id: rampant_protocol::FindingId) {
    use rampant_view::chat::findings::{found, shown_items};
    let theme = scene.theme;
    let Some(card) = scene
        .live
        .and_then(|l| l.findings.iter().find(|f| f.id == id))
    else {
        return;
    };
    let (card, open) = scene.expanded.card(card);
    let head = match &card.paused {
        Some(_) => format!("◆ {} paused", card.title),
        None if card.changed => format!("◆ {} · changed", card.title),
        None => format!("◆ {} found {}", card.title, found(card)),
    };
    out.line(vec![Span::styled(head, theme.fg(theme.scheme.accent))]);
    let shown = shown_items(card, open);
    for item in card.items.iter().take(shown) {
        let pieces = match &item.link {
            Some(link) => vec![Piece::link(
                item.summary.clone(),
                theme.text(),
                link.clone(),
            )],
            None => vec![Piece::new(item.summary.clone(), theme.text())],
        };
        out.wrap(
            &pieces,
            &[Span::styled("  • ", theme.muted())],
            &[Span::raw("    ")],
        );
        if !item.reason.is_empty() {
            out.text(&item.reason, theme.faint(), &[Span::raw("    ")]);
        }
    }
    let rest = found(card).saturating_sub(shown);
    match (rest, open) {
        (0, _) => {}
        // Opened, its full copy still on its way.
        (rest, true) => out.line(vec![Span::styled(
            format!("  and {rest} more · loading…"),
            theme.faint(),
        )]),
        (rest, false) => out.line(vec![
            Span::styled(format!("  and {rest} more  "), theme.faint()),
            Span::styled("↵", theme.key()),
            Span::styled(" shows them", theme.faint()),
        ]),
    }
}

fn watch(out: &mut Lines, scene: &Scene, id: &rampant_protocol::WatchId) {
    let theme = scene.theme;
    let Some(w) = scene
        .live
        .and_then(|l| l.watches.iter().find(|w| w.id == *id))
    else {
        return;
    };
    let state = match &w.state {
        rampant_protocol::WatchState::Paused { reason, .. } => {
            format!(" · paused: {}", reason.text())
        }
        _ => String::new(),
    };
    let paused_word = match w.state {
        rampant_protocol::WatchState::Paused { .. } => " resume",
        _ => " pause",
    };
    let every = match w.repeat {
        rampant_protocol::Repeat::Every { every_ms } => {
            format!(
                " · every {}",
                rampant_view::fmt::duration((every_ms / 1000) as i64)
            )
        }
        _ => String::new(),
    };
    out.line(vec![
        Span::styled("◎ ", theme.accent()),
        Span::styled(format!("Watching: {}", w.title), theme.text()),
        Span::styled(format!("{every}{state}"), theme.muted()),
        Span::styled("  p", theme.key()),
        Span::styled(paused_word, theme.faint()),
        Span::styled("  x", theme.key()),
        Span::styled(" stop", theme.faint()),
    ]);
}

/// The card where the agent made one of the user's status bar items: the
/// item as it looks now in the bar, where it stands, and how to remove it.
fn status_card(out: &mut Lines, scene: &Scene, item: &TimelineRow, pad: &[Span<'static>]) {
    let theme = scene.theme;
    let Some(file) = rampant_view::chat::status_items::item_checked(&item.item.body) else {
        return;
    };
    let removal = scene.removals.of(file, scene.now);
    let (says, removes, bad) = super::acts::status_card(file, scene.status_bar, removal.as_ref());
    let row = scene.status_bar.and_then(|items| items.get(file));
    // What was seen before a removal says nothing of the item after it.
    let removed = matches!(
        removal,
        Some(
            rampant_view::chat::status_items::Removal::Done
                | rampant_view::chat::status_items::Removal::Over
        )
    );
    let picture = row
        .filter(|row| {
            !removed && !matches!(row.state, rampant_protocol::StatusItemState::Failed { .. })
        })
        .map(|row| crate::status::items::bar(row, theme))
        .filter(|spans| !spans.is_empty());
    let mut line = pad.to_vec();
    line.push(Span::styled("▣ ", theme.accent()));
    line.push(Span::styled(
        rampant_protocol::item_name(file).to_owned(),
        theme.strong(),
    ));
    if let Some(picture) = picture {
        line.push(Span::raw("  "));
        line.extend(picture);
    }
    let style = match bad {
        true => theme.fg(theme.scheme.fail),
        false => theme.muted(),
    };
    line.push(Span::styled(format!(" · {says}"), style));
    if removes && scene.offers {
        line.push(Span::styled("  x", theme.key()));
        line.push(Span::styled(" remove", theme.faint()));
    }
    out.line(line);
}

/// The row where the agent set a wake-up: when it comes, and how to
/// cancel it while it hasn't. False for a call that set none, or one the
/// snapshot doesn't list.
fn wake_up(out: &mut Lines, scene: &Scene, body: &ItemBody, pad: &[Span<'static>]) -> bool {
    use rampant_protocol::{HeartbeatCadence, HeartbeatEnd};
    use rampant_view::fmt::clock;
    let theme = scene.theme;
    let Some(id) = rampant_view::chat::heartbeats::wake_up_set(body) else {
        return false;
    };
    let Some(beat) = (scene.live.into_iter().flat_map(|l| &l.heartbeats)).find(|b| b.id == id)
    else {
        return false;
    };
    let HeartbeatCadence::At { at_ms } = beat.cadence else {
        return false;
    };
    let now = scene.now_ms;
    let state = match beat.ended {
        Some((HeartbeatEnd::Fired {}, at)) => format!("Woke the agent at {}", clock(at, now)),
        Some((HeartbeatEnd::Removed {}, at)) => format!("Cancelled at {}", clock(at, now)),
        Some((_, at)) => format!("Ended at {}", clock(at, now)),
        None => match beat.pending_ms {
            Some(due) => format!("Due at {} · waiting for the current turn", clock(due, now)),
            None => format!(
                "Wakes the agent at {}",
                clock(beat.next_ms.unwrap_or(at_ms), now)
            ),
        },
    };
    let over = beat.ended.is_some();
    let mut line = pad.to_vec();
    line.push(Span::styled(
        "⏰ ",
        if over { theme.faint() } else { theme.accent() },
    ));
    line.push(Span::styled(
        state,
        if over { theme.muted() } else { theme.text() },
    ));
    if !over {
        line.push(Span::styled("  x", theme.key()));
        line.push(Span::styled(" cancel", theme.faint()));
    }
    out.line(line);
    true
}
