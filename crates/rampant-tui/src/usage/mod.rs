//! Usage (`show-usage`): what used up the plans, in the main pane. A tab
//! for each agent and one for all of them, each with the weekly limit, the
//! tokens by day, week or month split by agent, project or model, and the
//! chats that used the most with the workers they led. The desktop app's
//! usage page is the model.
//!
//! The page asks rampantd for a [`UsageReport`] as the tab or range
//! changes and every while it is open; a report asked for before shows
//! until the newer one comes. What it adds up to is worked out in
//! [`rampant_view::usage::figures`] and drawn in [`draw`].
//!
//! Keys: ← → change tabs, `r` picks the range, `s` steps what the bars are
//! split by, `w` shows workers with their lead or by themselves, ↑ ↓ move
//! among the chats, Space shows a lead's workers, Enter opens the chat
//! (a past session outside rampant in History), PageUp and PageDown
//! scroll, Esc gives the sidebar the keyboard.

mod draw;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{Datelike as _, Local};
use rampant_model::SessionMention;
use rampant_protocol::{
    FetchBody, FetchError, FetchId, FetchReq, Harness, HarnessUsage, Key as IndexKey, Row,
    UsageQuery, UsageRange, UsageReport,
};
use rampant_view::usage::figures::{ChatKey, Figures, Opens, Split, figures};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::history::popup::{Entry as PopEntry, Picked, Popup};
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// How often the figures are asked for again, and while older sessions are
/// still being read.
const REFRESH: Duration = Duration::from_secs(15);
const READING: Duration = Duration::from_secs(2);
/// The days whose starts a report gets.
const DAYS: u32 = 90;
/// How many months back the chart of all time can go.
const MONTHS: u32 = 120;
/// Chats shown at first, and with each "Show more".
const CHATS: usize = 10;
const MORE_CHATS: usize = 30;
/// Workers shown under a lead until all are asked for.
const WORKERS: usize = 5;

/// The agents' tabs, in order.
pub const TABS: [Harness; 5] = [
    Harness::Claude,
    Harness::Codex,
    Harness::Agy,
    Harness::Pi,
    Harness::OpenCode,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Range {
    Week,
    LastWeek,
    SevenDays,
    ThirtyDays,
    NinetyDays,
    All,
}

/// How long a bar of the chart is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Day,
    Week,
    Month,
}

impl Range {
    pub const ALL: [Range; 6] = [
        Range::Week,
        Range::LastWeek,
        Range::SevenDays,
        Range::ThirtyDays,
        Range::NinetyDays,
        Range::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "This limit week",
            Self::LastWeek => "Last limit week",
            Self::SevenDays => "Last 7 days",
            Self::ThirtyDays => "Last 30 days",
            Self::NinetyDays => "Last 90 days",
            Self::All => "All time",
        }
    }

    fn request(self) -> UsageRange {
        match self {
            Self::Week => UsageRange::LimitWeek {},
            Self::LastWeek => UsageRange::LastLimitWeek {},
            Self::SevenDays => UsageRange::Days { days: 7 },
            Self::ThirtyDays => UsageRange::Days { days: 30 },
            Self::NinetyDays => UsageRange::Days { days: DAYS },
            Self::All => UsageRange::All {},
        }
    }

    fn is_week(self) -> bool {
        matches!(self, Self::Week | Self::LastWeek | Self::SevenDays)
    }

    pub fn bar(self) -> Bar {
        match self {
            Self::NinetyDays => Bar::Week,
            Self::All => Bar::Month,
            _ => Bar::Day,
        }
    }
}

/// What a report was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Asked {
    pub tab: Option<Harness>,
    pub range: Range,
}

/// A report shown, with its figures.
pub struct Drawn {
    pub asked: Asked,
    pub split: Split,
    pub report: Rc<UsageReport>,
    pub figures: Figures,
}

/// A line of the chats' list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Chat(ChatKey),
    /// What the lead used itself, over its workers.
    Own(ChatKey),
    Worker(ChatKey, ChatKey),
    MoreWorkers(ChatKey),
    MoreChats,
}

pub struct UsageView {
    profile: Option<String>,
    pub tab: Option<Harness>,
    pub range: Range,
    pub split: Split,
    pub workers_with_lead: bool,
    /// A tab was chosen, by the user or for them.
    chosen: bool,
    reports: HashMap<Asked, Rc<UsageReport>>,
    pub drawn: Option<Drawn>,
    waiting: Option<Asked>,
    asked: Option<(FetchId, Asked)>,
    pub error: Option<String>,
    refresh_at: Option<Instant>,
    pub selected: Option<Line>,
    /// Leads whose workers show: all of them, or the first few.
    open: HashMap<ChatKey, bool>,
    chats: usize,
    /// The first line of the page shown.
    scroll: Cell<usize>,
    /// The line of the selected chat at the last draw, to keep in view.
    pub(crate) selected_y: Cell<Option<usize>>,
    menu: Option<Popup<Range>>,
    /// A past session asked for, to show in History.
    finding: Option<Option<FetchId>>,
}

impl UsageView {
    pub fn new(profile: Option<String>) -> Self {
        Self {
            profile,
            tab: None,
            range: Range::SevenDays,
            split: Split::Agent,
            workers_with_lead: true,
            chosen: false,
            reports: HashMap::new(),
            drawn: None,
            waiting: None,
            asked: None,
            error: None,
            refresh_at: None,
            selected: None,
            open: HashMap::new(),
            chats: CHATS,
            scroll: Cell::new(0),
            selected_y: Cell::new(None),
            menu: None,
            finding: None,
        }
    }

    /// The agents that have a tab, in order.
    pub fn tabs(&self, ctx: &Ctx) -> Vec<Harness> {
        let limits = limits(ctx);
        (TABS.into_iter())
            .filter(|h| {
                self.tab == Some(*h)
                    || rampant_view::chat::harness::availability(&ctx.sidebar.harnesses, *h).ready()
                    || limits.iter().any(|u| u.harness == *h)
            })
            .collect()
    }

    fn pick_tab(&mut self, ctx: &Ctx, tab: Option<Harness>, out: &mut Out) {
        self.chosen = true;
        if self.tab != tab {
            self.tab = tab;
            if self.range.is_week() {
                self.range = first_range(tab);
            }
            self.split = match (tab, self.split) {
                (None, _) => Split::Agent,
                (_, Split::Agent) => Split::Project,
                (_, split) => split,
            };
            self.selected = None;
            self.chats = CHATS;
            self.scroll.set(0);
        }
        self.ask(ctx, out);
    }

    fn step_tab(&mut self, ctx: &Ctx, by: isize, out: &mut Out) {
        let tabs: Vec<Option<Harness>> = (self.tabs(ctx).into_iter().map(Some))
            .chain([None])
            .collect();
        let at = tabs.iter().position(|t| *t == self.tab).unwrap_or(0) as isize;
        let to = (at + by).clamp(0, tabs.len() as isize - 1);
        if to != at {
            self.pick_tab(ctx, tabs[to as usize], out);
        }
    }

    fn pick_range(&mut self, ctx: &Ctx, range: Range, out: &mut Out) {
        self.range = range;
        self.chats = CHATS;
        self.ask(ctx, out);
    }

    fn shown(&self) -> Option<Asked> {
        self.drawn.as_ref().map(|d| d.asked)
    }

    /// Asks for what the tab and range say, showing the last report of the
    /// same until it comes.
    pub fn ask(&mut self, ctx: &Ctx, out: &mut Out) {
        self.refresh_at = None;
        let asked = Asked {
            tab: self.tab,
            range: self.range,
        };
        if self.shown() != Some(asked)
            && let Some(report) = self.reports.get(&asked).cloned()
        {
            self.draw(ctx, asked, report);
        }
        let now = Local::now();
        let query = UsageQuery {
            profile: self.profile.clone(),
            harness: self.tab,
            range: self.range.request(),
            midnights: midnights(now),
            bars: match self.range.bar() {
                Bar::Day => Vec::new(),
                Bar::Week => weeks(now),
                Bar::Month => months(now),
            },
        };
        out.fetch(FetchReq::Usage { query });
        self.waiting = Some(asked);
    }

    fn draw(&mut self, ctx: &Ctx, asked: Asked, report: Rc<UsageReport>) {
        self.drawn = Some(Drawn {
            asked,
            split: self.split,
            report,
            figures: Figures::default(),
        });
        self.work_out(ctx);
    }

    /// Works out the figures of the report shown.
    fn work_out(&mut self, ctx: &Ctx) {
        let Some(drawn) = &mut self.drawn else {
            return;
        };
        drawn.split = self.split;
        let model = ctx.sidebar;
        let title = |title: &str| {
            rampant_model::with_session_titles(title, |id| model.agent(id).map(|a| a.title.clone()))
        };
        drawn.figures = figures(
            &drawn.report,
            model,
            drawn.split,
            self.workers_with_lead,
            title,
        );
        if let Some(line) = &self.selected
            && !self.lines().contains(line)
        {
            self.selected = None;
        }
    }

    /// The lines of the chats, as they show.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let Some(drawn) = &self.drawn else {
            return out;
        };
        let chats = &drawn.figures.chats;
        for led in chats.iter().take(self.chats) {
            let key = &led.chat.key;
            out.push(Line::Chat(key.clone()));
            let Some(all) = self.open.get(key).filter(|_| !led.workers.is_empty()) else {
                continue;
            };
            if !led.chat.sum.is_empty() {
                out.push(Line::Own(key.clone()));
            }
            let shown = if *all { led.workers.len() } else { WORKERS };
            let workers = led.workers.iter().take(shown);
            out.extend(workers.map(|w| Line::Worker(key.clone(), w.key.clone())));
            if led.workers.len() > shown {
                out.push(Line::MoreWorkers(key.clone()));
            }
        }
        if chats.len() > self.chats {
            out.push(Line::MoreChats);
        }
        out
    }

    fn step(&mut self, by: isize) {
        let lines = self.lines();
        let at = (self.selected.as_ref()).and_then(|s| lines.iter().position(|l| l == s));
        let to = match (at, by > 0) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(0), false) => None,
            (Some(at), _) => Some((at as isize + by).clamp(0, lines.len() as isize - 1) as usize),
        };
        match to {
            Some(to) => self.selected = lines.get(to).cloned(),
            None => {
                self.selected = None;
                self.scroll.set(0);
            }
        }
    }

    /// The chat shown as `key`, and whether it can be opened.
    fn opens(&self, key: &ChatKey) -> bool {
        (self.drawn.iter())
            .flat_map(|d| &d.figures.chats)
            .flat_map(|led| std::iter::once(&led.chat).chain(&led.workers))
            .any(|chat| chat.key == *key && chat.opens == Opens::Yes)
    }

    fn act(&mut self, ctx: &Ctx, line: Line, out: &mut Out) {
        match line {
            Line::Chat(key) | Line::Own(key) | Line::Worker(_, key) => {
                if self.opens(&key) {
                    self.open_chat(ctx, &key, out);
                }
            }
            Line::MoreWorkers(lead) => {
                self.keep_place(&Line::MoreWorkers(lead.clone()), |this| {
                    this.open.insert(lead, true);
                });
            }
            Line::MoreChats => {
                self.keep_place(&Line::MoreChats, |this| this.chats += MORE_CHATS);
            }
        }
    }

    fn open_chat(&mut self, ctx: &Ctx, key: &ChatKey, out: &mut Out) {
        match key {
            ChatKey::Rampant(session) => {
                let mention = SessionMention {
                    session: *session,
                    turn: None,
                };
                match crate::history::archive::show(ctx, mention) {
                    Ok(uis) => uis.into_iter().for_each(|ui| out.ui(ui)),
                    Err(why) => out.message(Tone::Plain, why),
                }
            }
            ChatKey::Together(_) => {}
            ChatKey::Outside(harness, native_id) => {
                out.fetch(FetchReq::HistorySession {
                    harness: *harness,
                    native_id: native_id.clone(),
                });
                self.finding = Some(None);
            }
        }
    }

    fn keep_place(&mut self, line: &Line, change: impl FnOnce(&mut Self)) {
        let at = self.lines().iter().position(|l| l == line);
        change(self);
        if self.selected.as_ref() == Some(line)
            && let Some(at) = at
        {
            self.selected = self.lines().get(at).cloned();
        }
    }

    /// Shows or hides the workers of the lead `line` is of.
    fn toggle(&mut self, line: &Line) {
        let (Line::Chat(lead) | Line::Own(lead) | Line::Worker(lead, _) | Line::MoreWorkers(lead)) =
            line
        else {
            return;
        };
        let leads = (self.drawn.iter())
            .flat_map(|d| &d.figures.chats)
            .any(|l| l.chat.key == *lead && !l.workers.is_empty());
        if !leads {
            return;
        }
        if self.open.remove(lead).is_none() {
            self.open.insert(lead.clone(), false);
        }
        if self.selected.is_some() {
            self.selected = Some(Line::Chat(lead.clone()));
        }
    }

    fn range_menu(&self) -> Popup<Range> {
        let last_week = (self.drawn.as_ref()).is_some_and(|d| d.report.last_week);
        let entries = (Range::ALL.into_iter())
            .filter(|r| self.tab == Some(Harness::Claude) || !matches!(r, Range::Week))
            .map(|r| {
                let off = (r == Range::LastWeek && !last_week).then(|| "not known yet".to_owned());
                let label = match r == self.range {
                    true => format!("{} ✓", r.label()),
                    false => r.label().to_owned(),
                };
                PopEntry::new(label, r).disabled(off)
            })
            .collect();
        Popup::new("Range", entries)
    }
}

/// The range a tab starts with: only Claude's page goes by weeks of its
/// limit.
fn first_range(tab: Option<Harness>) -> Range {
    match tab {
        Some(Harness::Claude) => Range::Week,
        _ => Range::SevenDays,
    }
}

fn limits(ctx: &Ctx) -> Vec<HarnessUsage> {
    match ctx
        .sync
        .index()
        .and_then(|rows| rows.get(&IndexKey::Daemon {}))
    {
        Some(Row::Daemon(daemon)) => daemon.usage.clone(),
        _ => Vec::new(),
    }
}

/// When each of the last days started where the user is, oldest first.
fn midnights(now: chrono::DateTime<Local>) -> Vec<i64> {
    let today = now.date_naive();
    (0..DAYS)
        .rev()
        .filter_map(|ago| today.checked_sub_days(chrono::Days::new(ago.into())))
        .filter_map(midnight)
        .collect()
}

/// When each week that has one of the last days started, oldest first,
/// Mondays.
fn weeks(now: chrono::DateTime<Local>) -> Vec<i64> {
    let today = now.date_naive();
    let monday = today - chrono::Days::new(today.weekday().num_days_from_monday().into());
    (0..=DAYS.div_ceil(7))
        .rev()
        .filter_map(|ago| monday.checked_sub_days(chrono::Days::new(u64::from(ago) * 7)))
        .filter_map(midnight)
        .collect()
}

/// When each of the last months started, oldest first.
fn months(now: chrono::DateTime<Local>) -> Vec<i64> {
    let first = now.date_naive().with_day(1);
    (0..MONTHS)
        .rev()
        .filter_map(|ago| first?.checked_sub_months(chrono::Months::new(ago)))
        .filter_map(midnight)
        .collect()
}

/// When `day` starts where the user is: a clock change may skip midnight.
fn midnight(day: chrono::NaiveDate) -> Option<i64> {
    (0..4).find_map(|hour| {
        let at = day.and_hms_opt(hour, 0, 0)?.and_local_timezone(Local);
        at.earliest().map(|at| at.timestamp_millis())
    })
}

impl View for UsageView {
    fn shown(&self) -> Option<crate::shell::last_place::Shown> {
        Some(crate::shell::last_place::Shown::Usage)
    }

    fn title(&self, _: &Ctx) -> String {
        "Usage".to_owned()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        // The first tab is Claude's while its limit is known.
        if limits(ctx).iter().any(|u| u.harness == Harness::Claude) {
            self.chosen = true;
            self.tab = Some(Harness::Claude);
            self.range = first_range(self.tab);
            self.split = Split::Project;
        }
        self.ask(ctx, out);
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        draw::render(self, ctx, area, buf);
        if let Some(menu) = &self.menu {
            menu.render(ctx.theme, area, buf);
        }
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if let Some(menu) = &mut self.menu {
            match menu.key(key) {
                Picked::Close => self.menu = None,
                Picked::Act(range, _) => {
                    self.menu = None;
                    self.pick_range(ctx, range, out);
                }
                Picked::Nothing => {}
            }
            return true;
        }
        let p = key.pressed;
        if is(p, "left") || is(p, "h") || is(p, "shift-tab") {
            self.step_tab(ctx, -1, out);
        } else if is(p, "right") || is(p, "l") || is(p, "tab") {
            self.step_tab(ctx, 1, out);
        } else if is(p, "down") || is(p, "j") || is(p, "ctrl-n") {
            self.step(1);
        } else if is(p, "up") || is(p, "k") || is(p, "ctrl-p") {
            self.step(-1);
        } else if is(p, "pagedown") {
            self.scroll.set(self.scroll.get() + 10);
            self.selected_y.set(None);
        } else if is(p, "pageup") {
            self.scroll.set(self.scroll.get().saturating_sub(10));
            self.selected_y.set(None);
        } else if is(p, "r") {
            self.menu = Some(self.range_menu());
        } else if is(p, "s") {
            self.split = match (self.split, self.tab) {
                (Split::Agent, _) => Split::Project,
                (Split::Project, _) => Split::Model,
                (Split::Model, None) => Split::Agent,
                (Split::Model, Some(_)) => Split::Project,
            };
            self.work_out(ctx);
        } else if is(p, "w") {
            self.workers_with_lead = !self.workers_with_lead;
            self.chats = CHATS;
            self.selected = None;
            self.work_out(ctx);
        } else if is(p, "enter") {
            if let Some(line) = self.selected.clone() {
                self.act(ctx, line, out);
            }
        } else if is(p, "space") {
            if let Some(line) = self.selected.clone() {
                self.toggle(&line);
            }
        } else if is(p, "escape") || is(p, "q") {
            if self.selected.take().is_none() {
                out.ui(Ui::FocusSidebar);
            }
        } else {
            return false;
        }
        true
    }

    fn poll(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        if self.refresh_at.is_some_and(|at| ctx.now >= at) && self.waiting.is_none() {
            self.ask(ctx, out);
        }
        false
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[rampant_protocol::Topic], _: &mut Out) {
        // Titles and projects come from the index.
        if topics.contains(&rampant_protocol::Topic::Index {}) {
            self.work_out(ctx);
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        match req {
            FetchReq::Usage { .. } => {
                if let Some(asked) = self.waiting.take() {
                    self.asked = Some((id, asked));
                }
            }
            FetchReq::HistorySession { .. } => {
                if let Some(None) = self.finding {
                    self.finding = Some(Some(id));
                }
            }
            _ => {}
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.finding == Some(Some(id)) {
            self.finding = None;
            match body {
                Ok(FetchBody::HistorySession { hit }) => {
                    let view = crate::history::HistoryView::with_hit(
                        self.profile.clone(),
                        (**hit).clone(),
                    );
                    out.ui(Ui::Open(Box::new(view)));
                    out.ui(Ui::FocusMain);
                }
                _ => out.message(Tone::Plain, "That session isn't in the history."),
            }
            return;
        }
        let Some((_, asked)) = self.asked.take_if(|(asked, _)| *asked == id) else {
            return;
        };
        match body {
            Ok(FetchBody::Usage { report }) => {
                self.error = None;
                let report = Rc::new((**report).clone());
                // Without a limit known, the first tab is of an agent that
                // was used.
                if !self.chosen {
                    self.chosen = true;
                    if self.tab.is_none()
                        && let Some(first) = TABS
                            .into_iter()
                            .find(|h| report.chats.iter().any(|c| c.harness == *h))
                    {
                        self.range = first_range(Some(first));
                        return self.pick_tab(ctx, Some(first), out);
                    }
                }
                if asked.range == Range::LastWeek && !report.last_week {
                    return self.pick_range(ctx, Range::Week, out);
                }
                self.reports.insert(asked, report.clone());
                if asked
                    == (Asked {
                        tab: self.tab,
                        range: self.range,
                    })
                {
                    self.draw(ctx, asked, report);
                }
            }
            Err(FetchError::Superseded {}) => {}
            Err(FetchError::NotFound {} | FetchError::Unsupported {}) => {
                self.error = Some("rampantd can't tell".into())
            }
            Err(FetchError::Internal { message } | FetchError::InvalidInput { message }) => {
                self.error = Some(message.clone())
            }
            Ok(_) => {}
        }
        let reading = (self.drawn.as_ref()).is_some_and(|d| d.report.reading.is_some());
        let wait = if reading { READING } else { REFRESH };
        self.refresh_at = Some(ctx.now + wait);
    }
}

/// Tokens in thousands, or tenths of millions or billions from one up,
/// rounded: `148k`, `1M`, `1.2M`, `4.1B`; fewer than 500 as they are.
pub fn ktok(n: u64) -> String {
    let tenths = |tenth: u64, unit: &str| {
        let tenths = (n + tenth / 2) / tenth;
        match tenths % 10 {
            0 => format!("{}{unit}", tenths / 10),
            t => format!("{}.{t}{unit}", tenths / 10),
        }
    };
    match n {
        0..500 => n.to_string(),
        500..999_500 => format!("{}k", (n + 500) / 1_000),
        999_500..999_950_000 => tenths(100_000, "M"),
        _ => tenths(100_000_000, "B"),
    }
}

/// `cost` in dollars, without cents from a hundred up.
pub fn cost_amount(cost: f64) -> String {
    if cost < 99.995 {
        return format!("${cost:.2}");
    }
    let whole = format!("{cost:.0}");
    let mut out = String::from("$");
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
