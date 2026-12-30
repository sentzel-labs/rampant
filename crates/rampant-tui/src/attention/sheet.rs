//! A card over everything that lists lines, some of which do something:
//! what the desktop app shows on hover (a peek, a pull request's checks,
//! a worktree's processes, the status bar's cards), here opened by a key
//! and read with the keyboard. ↑ ↓ (or j k) move between the lines that do
//! something, Enter does it, Esc closes.
//!
//! What a sheet lists comes from its [`Source`], asked again at every
//! draw and key, so it follows rampantd's topics as they change.

use rampant_client::JobsWatch;
use rampant_model::ActionId;
use rampant_protocol::{ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, Topic};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::app::Effect;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Makes a sheet to open.
pub type Opens = std::rc::Rc<dyn Fn() -> Box<dyn View>>;

/// What a line does when picked. A sheet holds a few dozen at most, made
/// again at each draw, so the action isn't boxed.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Act {
    /// Sends the action; a rejection's reason shows, after `what`.
    Send { action: Action, what: String },
    /// Opens the item as the sidebar does, closing the sheet.
    Open(Item),
    /// Puts the text on the clipboard and says `what` was copied.
    Copy { text: String, what: String },
    /// Opens another sheet in this one's place.
    Sheet(Opens),
    /// Turns banners on or off.
    Banners(bool),
    /// Lists more to choose from, under a title.
    Choose(String, Vec<Entry>),
    /// Closes the sheet and has the shell do what was picked.
    Pick(crate::shell::Pick),
}

/// A line, with what it does if anything.
#[derive(Clone)]
pub struct Entry {
    pub spans: Vec<Span<'static>>,
    pub act: Option<Act>,
}

impl Entry {
    pub fn text(text: impl Into<String>, style: Style) -> Self {
        Self {
            spans: vec![Span::styled(text.into(), style)],
            act: None,
        }
    }

    pub fn spans(spans: Vec<Span<'static>>) -> Self {
        Self { spans, act: None }
    }

    /// A heading over a group of lines.
    pub fn heading(text: impl Into<String>, ctx: &Ctx) -> Self {
        Self::text(text, ctx.theme.strong())
    }

    pub fn blank() -> Self {
        Self::spans(Vec::new())
    }

    pub fn act(mut self, act: Act) -> Self {
        self.act = Some(act);
        self
    }

    /// The text the line shows.
    pub fn plain(&self) -> String {
        self.spans.iter().map(|s| s.content.as_ref()).collect()
    }
}

/// What a sheet lists.
pub trait Source {
    fn title(&self, ctx: &Ctx) -> String;

    fn entries(&self, ctx: &Ctx) -> Vec<Entry>;

    fn topics(&self) -> Vec<Topic> {
        Vec::new()
    }

    /// What rampantd samples often while the sheet shows.
    fn jobs_watch(&self) -> Option<JobsWatch> {
        None
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        let _ = (ctx, out);
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        let _ = (id, req);
    }

    fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        let _ = (id, body);
    }
}

pub struct Sheet<S> {
    pub source: S,
    /// Which of the lines that do something is chosen.
    cursor: usize,
    /// The actions sent, with what each did, for a failure's message.
    sent: Vec<(ActionId, String)>,
}

impl<S: Source> Sheet<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            cursor: 0,
            sent: Vec::new(),
        }
    }

    /// The indices of the lines that do something.
    fn actionable(entries: &[Entry]) -> Vec<usize> {
        (entries.iter().enumerate())
            .filter(|(_, e)| e.act.is_some())
            .map(|(i, _)| i)
            .collect()
    }
}

/// A sheet listing `entries` as they are, under `title`.
pub struct Fixed {
    pub title: String,
    pub entries: Vec<Entry>,
}

impl Source for Fixed {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn entries(&self, _: &Ctx) -> Vec<Entry> {
        self.entries.clone()
    }
}

/// A sheet of `entries` to choose from.
pub fn choose(title: String, entries: Vec<Entry>) -> Box<dyn View> {
    Box::new(Sheet::new(Fixed { title, entries }))
}

/// Does `act`.
fn run(act: Act, sent: &mut Vec<(ActionId, String)>, out: &mut Out) {
    match act {
        Act::Send { action, what } => {
            let id = out.act(action);
            sent.push((id, what));
        }
        Act::Open(item) => {
            out.ui(Ui::Close);
            out.ui(Ui::Select(item));
        }
        Act::Copy { text, what } => {
            out.effect(Effect::Copy(text));
            out.message(Tone::Good, format!("Copied {what}"));
        }
        Act::Sheet(opens) => out.ui(Ui::Overlay(opens())),
        Act::Banners(on) => out.ui(Ui::Banners(on)),
        Act::Choose(title, entries) => out.ui(Ui::Overlay(choose(title, entries))),
        Act::Pick(pick) => {
            out.ui(Ui::Close);
            out.ui(Ui::Shell(pick));
        }
    }
}

impl<S: Source> View for Sheet<S> {
    fn title(&self, ctx: &Ctx) -> String {
        self.source.title(ctx)
    }

    fn topics(&self) -> Vec<Topic> {
        self.source.topics()
    }

    fn jobs_watch(&self) -> Option<JobsWatch> {
        self.source.jobs_watch()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        self.source.opened(ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let entries = self.source.entries(ctx);
        let actionable = Self::actionable(&entries);
        let chosen = actionable.get(self.cursor.min(actionable.len().saturating_sub(1)));
        // Keeps the chosen line in view.
        let height = usize::from(area.height);
        let top = chosen.map_or(0, |&at| (at + 1).saturating_sub(height));
        let lines: Vec<Line> = (entries.into_iter().enumerate().skip(top))
            .map(|(i, e)| {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(e.spans);
                let mut line = Line::from(spans);
                if Some(&i) == chosen {
                    line = line.style(theme.selected(true));
                }
                line
            })
            .collect();
        Paragraph::new(lines).render(area, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let is = |k| crate::keys::is(key.pressed, k);
        let entries = self.source.entries(ctx);
        let actionable = Self::actionable(&entries);
        if is("up") || is("k") {
            self.cursor = self.cursor.min(actionable.len()).saturating_sub(1);
        } else if is("down") || is("j") {
            self.cursor = (self.cursor + 1).min(actionable.len().saturating_sub(1));
        } else if is("enter") {
            let at = actionable.get(self.cursor).copied();
            let act = at.and_then(|at| entries.into_iter().nth(at)?.act);
            if let Some(act) = act {
                run(act, &mut self.sent, out);
            }
        } else {
            return false;
        }
        true
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(at) = self.sent.iter().position(|(sent, _)| *sent == id) else {
            return;
        };
        let (_, what) = self.sent.remove(at);
        match result {
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Bad, format!("{what}: {why}"));
            }
            _ => out.message(Tone::Good, what),
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.source.fetch_sent(id, req);
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        self.source.fetched(id, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Two;

    impl Source for Two {
        fn title(&self, _: &Ctx) -> String {
            "Two".into()
        }

        fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
            vec![
                Entry::heading("Things", ctx),
                Entry::text("first", ctx.theme.text()).act(Act::Copy {
                    text: "1".into(),
                    what: "the first".into(),
                }),
                Entry::text("second", ctx.theme.text()).act(Act::Copy {
                    text: "2".into(),
                    what: "the second".into(),
                }),
            ]
        }
    }

    #[test]
    fn arrows_move_between_what_does_something_and_enter_does_it() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let ctx = app.ctx(true, std::time::Instant::now());
        let mut sheet = Sheet::new(Two);
        let press = |sheet: &mut Sheet<Two>, code| {
            let event = crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
            let pressed = crate::keys::pressed(&event).unwrap();
            let mut out = Out::default();
            sheet.key(
                &ctx,
                &Key {
                    event: &event,
                    pressed: &pressed,
                },
                &mut out,
            );
            out
        };
        press(&mut sheet, crossterm::event::KeyCode::Down);
        press(&mut sheet, crossterm::event::KeyCode::Down);
        let out = press(&mut sheet, crossterm::event::KeyCode::Enter);
        assert_eq!(out.effects, [Effect::Copy("2".into())]);
        press(&mut sheet, crossterm::event::KeyCode::Up);
        let out = press(&mut sheet, crossterm::event::KeyCode::Enter);
        assert_eq!(out.effects, [Effect::Copy("1".into())]);
    }
}
