//! A tool call's whole output over everything, its lines numbered, read
//! from rampantd a chunk at a time as the desktop's output view does: ↑↓ (j k) and the
//! page keys scroll, `g` `G` go to its start and end, `y` copies it, Esc
//! or `q` closes it.

use rampant_model::{ItemId, SessionId};
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// A chunk, as the desktop asks.
pub const CHUNK: u32 = 256 * 1024;

/// How much of an output it reads at most.
const LIMIT: u64 = 8 * 1024 * 1024;

pub struct Pager {
    session: SessionId,
    item: ItemId,
    title: String,
    text: String,
    total: Option<u64>,
    /// The chunk on its way.
    asked: Option<FetchId>,
    failed: Option<String>,
    /// The first line shown, and the lines there are.
    top: usize,
    lines: Vec<String>,
    height: std::cell::Cell<usize>,
}

impl Pager {
    pub fn new(session: SessionId, item: ItemId, title: String) -> Self {
        Self {
            session,
            item,
            title,
            text: String::new(),
            total: None,
            asked: None,
            failed: None,
            top: 0,
            lines: Vec::new(),
            height: std::cell::Cell::new(1),
        }
    }

    pub fn req(&self, offset: u64) -> FetchReq {
        FetchReq::ItemContent {
            session: self.session,
            item: self.item.clone(),
            offset,
            max: CHUNK,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    fn max_top(&self) -> usize {
        self.lines.len().saturating_sub(self.height.get())
    }

    fn scroll(&mut self, by: i64) {
        let top = (self.top as i64 + by).max(0) as usize;
        self.top = top.min(self.max_top());
    }
}

impl View for Pager {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        out.fetch(self.req(0));
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let height = area.height.saturating_sub(1) as usize;
        self.height.set(height.max(1));
        // Numbered, as the desktop's output view: the numbers as wide as
        // the last one.
        let digits = self.lines.len().max(1).to_string().len();
        for (n, line) in self.lines.iter().skip(self.top).take(height).enumerate() {
            let y = area.y + n as u16;
            let number = format!("{:>digits$} ", self.top + n + 1);
            let line = Line::from(vec![
                Span::styled(number, styles.faint()),
                Span::styled(line.clone(), styles.text()),
            ]);
            buf.set_line(area.x, y, &line, area.width);
        }
        let state = if let Some(why) = &self.failed {
            format!("Couldn't read the output: {why}")
        } else if self.asked.is_some() || self.total.is_none() {
            "Reading…".to_owned()
        } else if self.total.is_some_and(|t| t > self.text.len() as u64) {
            format!("The first {} KB", self.text.len() / 1024)
        } else {
            format!("{} lines", self.lines.len())
        };
        let foot = Line::from(vec![
            Span::styled(format!(" {state} "), styles.muted()),
            Span::styled(" ↑↓ scroll  y copies  Esc closes", styles.faint()),
        ]);
        buf.set_line(
            area.x,
            area.y + area.height.saturating_sub(1),
            &foot,
            area.width,
        );
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let k = |name: &str| is(key.pressed, name);
        let page = self.height.get().max(2) as i64 - 1;
        if k("up") || k("k") {
            self.scroll(-1);
        } else if k("down") || k("j") {
            self.scroll(1);
        } else if k("pageup") || k("ctrl-b") || k("ctrl-u") {
            self.scroll(-page);
        } else if k("pagedown") || k("ctrl-f") || k("ctrl-d") || k("space") {
            self.scroll(page);
        } else if k("home") || k("g") {
            self.top = 0;
        } else if k("end") || k("shift-g") {
            self.top = self.max_top();
        } else if k("y") {
            out.effect(Effect::Copy(self.text.clone()));
            out.message(Tone::Plain, "Copied the output");
        } else if k("escape") || k("q") {
            out.ui(Ui::Close);
        } else {
            return false;
        }
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let FetchReq::ItemContent { session, item, .. } = req
            && *session == self.session
            && *item == self.item
        {
            self.asked = Some(id);
        }
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        match body {
            Ok(FetchBody::ItemContent {
                text,
                offset,
                total,
            }) => {
                self.text.push_str(text);
                self.total = Some(*total);
                let read = offset + text.len() as u64;
                if !text.is_empty() && read < *total && read < LIMIT {
                    out.fetch(self.req(read));
                }
                self.lines = markup::terminal::plain_output(&self.text)
                    .lines()
                    .map(|l| l.replace('\t', "    "))
                    .collect();
            }
            Ok(_) => self.failed = Some("unexpected reply".into()),
            Err(e) => self.failed = Some(format!("{e:?}")),
        }
    }
}
