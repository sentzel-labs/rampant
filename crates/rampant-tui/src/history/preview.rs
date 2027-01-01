//! History's preview of the selected session's conversation: its newest
//! messages ([`FetchReq::HistoryMessages`]), earlier ones as it scrolls to
//! the top, each run of tool calls between prompts and replies on one
//! line as the chat folds them. A session found by a message opens at
//! that message. `/` finds text in what is loaded, `n` and `N` step
//! through the matches.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rampant_model::ItemStatus;
use rampant_protocol::{
    FetchBody, FetchError, FetchId, FetchReq, Harness, HistoryHit, HistoryMessage,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::chat::timeline::lines::{Lines, text_of};
use crate::chat::timeline::markdown::Md;
use crate::chat::timeline::{notice, tool};
use crate::keys::is;
use crate::pickers::input::{Edit, Input};
use crate::style::Styles;
use crate::views::{Key, Out};

/// Messages asked for at a time, tool calls among them.
pub const MESSAGES: u32 = 100;

/// One line of the preview's messages: a prompt, reply or notice by its
/// index, or tool calls one after another as one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Message(usize),
    Calls(std::ops::Range<usize>),
}

/// The lines `messages` show, oldest first.
pub fn shown(messages: &[HistoryMessage]) -> Vec<Shown> {
    let mut rows = Vec::new();
    let mut at = 0;
    while at < messages.len() {
        let start = at;
        while at < messages.len() && messages[at].tool.is_some() {
            at += 1;
        }
        if at > start {
            rows.push(Shown::Calls(start..at));
        } else {
            rows.push(Shown::Message(at));
            at += 1;
        }
    }
    rows
}

/// What the run of `calls` says on its line: how many, and the tools.
pub fn calls_line(calls: &[HistoryMessage], dirs: &[String]) -> String {
    let mut names: Vec<String> = Vec::new();
    for call in calls {
        if let Some(t) = &call.tool {
            let name = tool::title(t.tool, &t.name);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let n = calls.len();
    let what = match n {
        1 => "1 tool call".to_owned(),
        n => format!("{n} tool calls"),
    };
    let shown = names.len().min(4);
    let mut tools = names[..shown].join(", ");
    if names.len() > shown {
        tools.push_str(", …");
    }
    match calls {
        [one] => {
            let arg =
                (one.tool.as_ref()).map_or_else(String::new, |t| tool::arg(t.tool, &t.input, dirs));
            match arg.is_empty() {
                true => format!("{what} · {tools}"),
                false => format!("{tools} · {arg}"),
            }
        }
        _ => format!("{what} · {tools}"),
    }
}

/// The find bar of the preview.
#[derive(Debug, Default)]
pub struct Finding {
    pub input: Input,
    /// The query is being typed.
    pub typing: bool,
    /// The match stepped to, by its place among the matches.
    pub at: usize,
}

/// The messages laid out to a width.
struct Laid {
    width: u16,
    lines: Vec<Line<'static>>,
    /// The line each message starts on, by its ID.
    starts: Vec<(i64, usize)>,
}

#[derive(Default)]
pub struct Preview {
    /// The session shown: its harness and ID.
    pub key: Option<(Harness, String)>,
    /// A question waiting for its ID, and whether it asks for earlier
    /// messages.
    waiting: Option<bool>,
    asked: Option<(FetchId, bool)>,
    /// Oldest first.
    pub messages: Vec<HistoryMessage>,
    /// Messages before the first are indexed.
    pub earlier: bool,
    pub answered: bool,
    pub error: Option<String>,
    dirs: Vec<String>,
    /// The first line shown; `None` keeps to the end.
    top: Cell<Option<usize>>,
    /// The message to put at the top once it is laid out.
    anchor: Cell<Option<i64>>,
    /// The height of the last draw.
    height: Cell<usize>,
    /// Earlier messages came above the lines laid out, this many of them:
    /// the top moves down by what they add.
    grew_from: Cell<Option<usize>>,
    laid: RefCell<Option<Rc<Laid>>>,
    pub finding: Option<Finding>,
}

impl Preview {
    /// Shows `hit`'s conversation, asking for it unless it shows already.
    pub fn show(&mut self, hit: &HistoryHit, out: &mut Out) {
        let key = (hit.harness, hit.native_id.clone());
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let found = hit.snippet.as_ref().and_then(|s| s.message);
        *self = Self {
            key: Some(key),
            dirs: hit.cwd.iter().cloned().collect(),
            finding: self.finding.take().filter(|f| !f.input.text().is_empty()),
            ..Self::default()
        };
        self.anchor.set(found);
        out.fetch(FetchReq::HistoryMessages {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
            before: None,
            limit: MESSAGES,
            until: found,
        });
        self.waiting = Some(false);
    }

    /// Shows nothing.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Asks for the messages before those loaded, if there are some and
    /// nothing is on its way.
    pub fn ask_earlier(&mut self, out: &mut Out) {
        let (Some((harness, native_id)), Some(first)) = (&self.key, self.messages.first()) else {
            return;
        };
        if !self.earlier || self.waiting.is_some() || self.asked.is_some() {
            return;
        }
        out.fetch(FetchReq::HistoryMessages {
            harness: *harness,
            native_id: native_id.clone(),
            before: Some(first.id),
            limit: MESSAGES,
            until: None,
        });
        self.waiting = Some(true);
    }

    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let (Some(earlier), FetchReq::HistoryMessages { .. }) = (self.waiting, req) {
            self.asked = Some((id, earlier));
            self.waiting = None;
        }
    }

    /// Takes in an answer; returns whether it was this preview's.
    pub fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) -> bool {
        let Some((_, earlier)) = self.asked.take_if(|(asked, _)| *asked == id) else {
            return false;
        };
        self.answered = true;
        match body {
            Ok(FetchBody::HistoryMessages {
                messages,
                earlier: more,
            }) => {
                self.error = None;
                self.earlier = *more;
                if earlier {
                    // What shows stays where it is as lines come above it.
                    let before = self.laid_len();
                    let mut all = messages.clone();
                    all.append(&mut self.messages);
                    self.messages = all;
                    self.laid.take();
                    self.grew_from.set(Some(before));
                } else {
                    self.messages = messages.clone();
                    self.laid.take();
                }
            }
            Err(FetchError::Superseded {}) => {}
            Err(FetchError::NotFound {}) => {
                self.error = Some("The history no longer holds this session.".into())
            }
            Err(e) => self.error = Some(crate::pickers::path::fetch_error(e)),
            Ok(_) => {}
        }
        true
    }

    fn laid_len(&self) -> usize {
        self.laid.borrow().as_ref().map_or(0, |l| l.lines.len())
    }

    /// The messages laid out to `width`, kept until they or the width
    /// change.
    fn laid(&self, styles: &Styles, width: u16) -> Rc<Laid> {
        if let Some(laid) = self.laid.borrow().as_ref().filter(|l| l.width == width) {
            return laid.clone();
        }
        let laid = Rc::new(self.lay_out(styles, width));
        *self.laid.borrow_mut() = Some(laid.clone());
        laid
    }

    fn lay_out(&self, styles: &Styles, width: u16) -> Laid {
        let mut out = Lines::new(width.into());
        let mut starts = Vec::new();
        let md = Md::new(styles);
        let bar = [Span::styled("│ ", styles.accent())];
        for row in shown(&self.messages) {
            let first = match &row {
                Shown::Message(at) => &self.messages[*at],
                Shown::Calls(r) => &self.messages[r.start],
            };
            starts.push((first.id, out.len()));
            match row {
                Shown::Calls(r) => {
                    let line = calls_line(&self.messages[r], &self.dirs);
                    out.line(vec![Span::styled(format!("  ⚙ {line}"), styles.faint())]);
                }
                Shown::Message(at) => {
                    let m = &self.messages[at];
                    if let Some(n) = &m.notice {
                        let (text, _) = notice::text(n, ItemStatus::Complete);
                        out.line(vec![Span::styled(format!("  — {text} —"), styles.faint())]);
                    } else if m.user {
                        out.blank();
                        out.text(&m.text, styles.strong(), &bar);
                    } else {
                        out.blank();
                        let doc = markup::github::parse_reply(&m.text);
                        md.blocks(&doc.blocks, &mut out, &[]);
                    }
                }
            }
        }
        let lines = out.lines;
        Laid {
            width,
            lines,
            starts,
        }
    }

    /// The lines that match the find, in order.
    fn matches(&self, laid: &Laid) -> Vec<usize> {
        let Some(query) = (self.finding.as_ref())
            .map(|f| f.input.text().to_lowercase())
            .filter(|q| !q.is_empty())
        else {
            return Vec::new();
        };
        (laid.lines.iter().enumerate())
            .filter(|(_, l)| text_of(l).to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect()
    }

    /// The first line shown, for `laid` in `height` rows.
    fn top_of(&self, laid: &Laid, height: usize) -> usize {
        let end = laid.lines.len().saturating_sub(height);
        if let Some(before) = self.grew_from.take()
            && let Some(top) = self.top.get()
        {
            self.top
                .set(Some(top + laid.lines.len().saturating_sub(before)));
        }
        if let Some(anchor) = self.anchor.get()
            && let Some((_, line)) = laid.starts.iter().find(|(id, _)| *id >= anchor)
        {
            self.anchor.set(None);
            // A line of what led to it above.
            let top = line.saturating_sub(1).min(end);
            self.top.set(Some(top));
        }
        match self.top.get() {
            Some(top) => top.min(end),
            None => end,
        }
    }

    pub fn render(&self, styles: &Styles, focused: bool, area: Rect, buf: &mut Buffer) {
        if area.height == 0 || area.width == 0 {
            return;
        }
        let find_h = u16::from(self.finding.is_some());
        let body = Rect {
            height: area.height - find_h.min(area.height),
            ..area
        };
        let say = |text: &str, buf: &mut Buffer| {
            Paragraph::new(Span::styled(format!(" {text}"), styles.muted())).render(body, buf);
        };
        if let Some(error) = &self.error {
            return say(error, buf);
        }
        if !self.answered {
            if self.key.is_some() {
                say("Loading the conversation…", buf);
            }
            return;
        }
        if self.messages.is_empty() {
            return say("No messages", buf);
        }
        let laid = self.laid(styles, body.width);
        let height = usize::from(body.height);
        self.height.set(height);
        let top = self.top_of(&laid, height);
        let matches = self.matches(&laid);
        let current = (self.finding.as_ref()).and_then(|f| matches.get(f.at).copied());
        for (row, line) in laid.lines.iter().skip(top).take(height).enumerate() {
            let y = body.y + row as u16;
            let at = Rect::new(body.x, y, body.width, 1);
            let n = top + row;
            if row == 0 && n == 0 && self.earlier {
                let more = match self.waiting.is_some() || self.asked.is_some() {
                    true => "Loading earlier messages…",
                    false => "↑ earlier messages",
                };
                buf.set_string(at.x, y, format!(" {more}"), styles.faint());
                continue;
            }
            Paragraph::new(line.clone()).render(at, buf);
            if Some(n) == current {
                buf.set_style(at, styles.selected(focused));
            } else if matches.contains(&n) {
                buf.set_style(at, styles.accent().add_modifier(Modifier::BOLD));
            }
        }
        if let Some(finding) = &self.finding {
            let y = area.bottom() - 1;
            let bar = Rect::new(area.x, y, area.width, 1);
            let count = match (matches.len(), current) {
                (0, _) => "no matches".to_owned(),
                (n, Some(_)) => format!("{} of {n}", finding.at + 1),
                (n, None) => format!("{n} matches"),
            };
            let text = format!("/{}", finding.input.text());
            Paragraph::new(Line::from(vec![
                Span::styled(text, styles.text()),
                Span::styled(format!("  {count}"), styles.faint()),
            ]))
            .render(bar, buf);
        }
    }

    /// Where the cursor goes while find is typed.
    pub fn cursor(&self, area: Rect) -> Option<(u16, u16)> {
        let finding = self.finding.as_ref().filter(|f| f.typing)?;
        let bar = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
        Some(finding.input.cursor_at("/", bar))
    }

    /// Scrolls by `lines`, asking for earlier messages at the top.
    pub fn scroll(&mut self, styles: &Styles, width: u16, lines: isize, out: &mut Out) {
        let laid = self.laid(styles, width);
        let height = self.height.get().max(1);
        let end = laid.lines.len().saturating_sub(height);
        let top = self.top_of(&laid, height) as isize;
        let to = (top + lines).clamp(0, end as isize) as usize;
        self.top.set(if to >= end { None } else { Some(to) });
        if to == 0 {
            self.ask_earlier(out);
        }
    }

    /// Steps to the next match, or the one before.
    fn find_step(&mut self, styles: &Styles, width: u16, forward: bool) {
        let laid = self.laid(styles, width);
        let matches = self.matches(&laid);
        let Some(finding) = &mut self.finding else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        let n = matches.len();
        finding.at = match forward {
            true => (finding.at + 1) % n,
            false => (finding.at + n - 1) % n,
        };
        let line = matches[finding.at];
        let height = self.height.get().max(1);
        self.top.set(Some(line.saturating_sub(height / 3)));
    }

    /// Goes to the first match from the top of what shows.
    fn find_first(&mut self, styles: &Styles, width: u16) {
        let laid = self.laid(styles, width);
        let matches = self.matches(&laid);
        let height = self.height.get().max(1);
        let top = self.top_of(&laid, height);
        let Some(finding) = &mut self.finding else {
            return;
        };
        finding.at = matches.iter().position(|l| *l >= top).unwrap_or(0);
        if let Some(line) = matches.get(finding.at) {
            self.top.set(Some(line.saturating_sub(height / 3)));
        }
    }

    /// A key while the preview has the keyboard, in `width` columns.
    /// Returns whether it took it.
    pub fn key(&mut self, styles: &Styles, width: u16, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if let Some(finding) = self.finding.as_mut().filter(|f| f.typing) {
            if is(p, "escape") {
                self.finding = None;
            } else if is(p, "enter") {
                finding.typing = false;
                self.find_first(styles, width);
            } else {
                match finding.input.key(p) {
                    Edit::Changed => self.find_first(styles, width),
                    Edit::Moved => {}
                    Edit::Ignored => return false,
                }
            }
            return true;
        }
        let page = self.height.get().max(2) as isize - 1;
        if is(p, "up") || is(p, "k") {
            self.scroll(styles, width, -1, out);
        } else if is(p, "down") || is(p, "j") {
            self.scroll(styles, width, 1, out);
        } else if is(p, "pageup") || is(p, "ctrl-b") {
            self.scroll(styles, width, -page, out);
        } else if is(p, "pagedown") || is(p, "space") {
            self.scroll(styles, width, page, out);
        } else if is(p, "home") || is(p, "g") {
            self.top.set(Some(0));
            self.ask_earlier(out);
        } else if is(p, "end") || is(p, "shift-g") {
            self.top.set(None);
        } else if is(p, "/") {
            self.finding = Some(Finding {
                typing: true,
                ..Finding::default()
            });
        } else if is(p, "n") && self.finding.is_some() {
            self.find_step(styles, width, true);
        } else if is(p, "shift-n") && self.finding.is_some() {
            self.find_step(styles, width, false);
        } else if is(p, "escape") && self.finding.is_some() {
            self.finding = None;
        } else {
            return false;
        }
        true
    }
}
