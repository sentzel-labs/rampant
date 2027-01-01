//! The chat's transcript: [`ChatModel`]'s rows, each laid out once to the
//! pane's width and kept while its version holds, in a list that sits at
//! its bottom and follows new rows, or stays where the reader scrolled to.
//!
//! - **Updates.** Each change of the session's topics projects the rows
//!   anew ([`Timeline::project`]); [`diff`] says which rows came, went or
//!   changed, and only those are laid out again. A streaming reply is cut
//!   into a row per Markdown block, so a token redraws its last block only.
//! - **Scrolling.** The view follows the end until the reader scrolls up;
//!   then the row at its top keeps its place as rows change above or
//!   below it. Scrolling to the "earlier messages" row at the top asks for
//!   the page before ([`Effect::LoadOlder`]).
//! - **Keys.** With the transcript focused a cursor picks a row: ↑↓ (j k)
//!   move it, ↵ or Space opens or closes it, `o` shows a call's whole
//!   output ([`pager`]), `y` copies it (`v` selects a range), `>` quotes it
//!   into the draft, `[` `]` go to the prompt before or after, `/` finds
//!   ([`find`]), `f` labels the links in view to open one, `P` lists every
//!   prompt to go to ([`crate::chat::prompts`]).
//! - **The mouse.** The wheel scrolls, a click opens a link, a drag
//!   selects text ([`select`]); pills go back to the end or up to what is
//!   new ([`follow`]). Replies link the files and commits they name
//!   ([`cites`]).

pub mod acts;
pub mod cites;
pub mod find;
pub mod follow;
pub mod lines;
pub mod markdown;
pub mod notice;
pub mod pager;
pub mod rows;
pub mod select;
pub mod thumbs;
pub mod tool;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rampant_model::{CommandKind, ItemBody, ItemId, ItemStatus, ScopeId, SessionId, TurnState};
use rampant_protocol::{Action, Topic};
use rampant_view::chat::markdown::{MarkdownCache, Parsed};
use rampant_view::chat::model::{self, ChatModel, Row, RowKey, Tail, diff};
use rampant_view::chat::{findings, status_items};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;

use self::find::Find;
use self::lines::{Lines, text_of};
use self::rows::Scene;
use super::Data;
use crate::app::Effect;
use crate::keys::is;
use crate::style::Styles;
use crate::views::{Key, Out};

/// Where the view is in the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// At the end, following what comes.
    Follow,
    /// Row `key`'s line `line` at the top.
    At { key: RowKey, line: usize },
}

/// A part of a row shown: its lines `from..to` at screen row `y` of the
/// list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    pub ix: usize,
    pub from: usize,
    pub to: usize,
    pub y: usize,
}

/// The columns left of the rows: the cursor's mark and a space.
pub const GUTTER: u16 = 2;

/// Link labels, in the order links are labelled.
const LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

pub struct Timeline {
    session: SessionId,
    /// The transcript shown: the lead's, or a subagent's own in the agent
    /// pane ([`crate::chat::agents`]).
    pub scope: ScopeId,
    /// The subagent shown works: its last run shows its latest call.
    pub working: bool,
    pub model: ChatModel,
    markdown: MarkdownCache,
    parsed: HashMap<ItemId, Parsed>,
    pub rows: Vec<Row>,
    /// Each row's lines at [`Self::width`], `None` until laid out.
    cache: RefCell<Vec<Option<Rc<Lines>>>>,
    /// The width the rows are laid out to, and the height of the list,
    /// as last drawn.
    width: Cell<usize>,
    height: Cell<usize>,
    pub scroll: Scroll,
    /// The row the keys act on, while the transcript has them.
    pub cursor: Option<RowKey>,
    /// Where a selection of rows started, from `v`.
    anchor: Option<RowKey>,
    pub find: Option<Find>,
    /// Link hints: the links in view, by label.
    hints: Option<Vec<(char, String)>>,
    dirs: Vec<String>,
    /// Rows laid out, which tests count.
    pub laid_out: Cell<usize>,
    /// The items in view at the end as the reader scrolled up from it.
    left_with: Option<HashSet<ItemId>>,
    /// The "New" mark: where what came since the reader left begins.
    away: Option<rampant_view::chat::away::Boundary>,
    away_row: Option<usize>,
    /// The "New" mark has been in view.
    new_seen: Cell<bool>,
    /// The rows' area and the pills', as last drawn, for the mouse.
    area: Cell<Rect>,
    pills: Cell<follow::Pills>,
    gesture: select::Gesture,
    /// Text the mouse selected.
    pub selection: Option<select::Selection>,
    pub linker: cites::Linker,
    /// Whether notices offer what they do ([`acts`]): not in a past
    /// session's transcript, which can't act.
    pub offers: bool,
    /// The status items removed from their cards.
    pub removals: acts::Removals,
    /// The finding cards opened to show every item.
    pub expanded: acts::Expanded,
    /// The pictures shown in the transcript.
    pub thumbs: RefCell<thumbs::Thumbs>,
}

impl Timeline {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            scope: ScopeId::Main {},
            working: false,
            model: ChatModel::default(),
            markdown: MarkdownCache::default(),
            parsed: HashMap::new(),
            rows: Vec::new(),
            cache: RefCell::new(Vec::new()),
            width: Cell::new(0),
            height: Cell::new(0),
            scroll: Scroll::Follow,
            cursor: None,
            anchor: None,
            find: None,
            hints: None,
            dirs: Vec::new(),
            laid_out: Cell::new(0),
            left_with: None,
            away: None,
            away_row: None,
            new_seen: Cell::new(false),
            area: Cell::new(Rect::default()),
            pills: Cell::new(follow::Pills::default()),
            gesture: select::Gesture::None,
            selection: None,
            linker: cites::Linker::default(),
            offers: true,
            removals: acts::Removals::default(),
            expanded: acts::Expanded::default(),
            thumbs: RefCell::default(),
        }
    }

    pub fn topic(session: SessionId) -> Topic {
        Self::scope_topic(session, ScopeId::Main {})
    }

    /// The topic of `scope`'s transcript: the lead's, or a subagent's.
    pub fn scope_topic(session: SessionId, scope: ScopeId) -> Topic {
        Topic::Timeline {
            session,
            scope,
            tail: super::TAIL,
        }
    }

    /// Projects the rows anew from what the topics say, laying out again
    /// only the rows that changed.
    pub fn project(&mut self, data: &Data, out: &mut Out) {
        self.note_leave();
        let cwd = data.dirs.first().map(String::as_str);
        (self.linker).place(data.worktree.as_ref(), cwd, data.remote);
        if self.scope == (ScopeId::Main {})
            && let Some(req) = self.linker.ask(data.main)
        {
            out.fetch(req);
        }
        let live = data.live;
        let running = live.and_then(|l| match l.state.turn {
            TurnState::Running { turn, .. } => Some(turn),
            TurnState::Idle {} => None,
        });
        self.model.set_running(running);
        let harness = data.harness;
        let skills: HashSet<String> = (live.iter())
            .flat_map(|l| &l.state.commands)
            .filter(|c| c.kind == CommandKind::Skill)
            .map(|c| c.invocation(harness))
            .collect();
        self.model.set_skills(skills);
        self.dirs = data.dirs.clone();
        let main = data.main;
        let rows = match self.scope.clone() {
            ScopeId::Main {} => self.main_rows(data),
            scope => self.model.project_scope(&scope, main, self.working),
        };
        // Each reply cut into a row per part.
        let (markdown, parsed) = (&mut self.markdown, &mut self.parsed);
        let mut seen = HashSet::new();
        markdown.begin_projection();
        // The view shown is the scope's, the lead's or a subagent's.
        let rows = model::split(rows, |_, _, id| {
            let Some(row) = main.and_then(|v| v.get(id)) else {
                return Vec::new();
            };
            let ItemBody::AssistantText { text, .. } = &row.item.body else {
                return Vec::new();
            };
            let streaming = row.item.status == ItemStatus::Streaming;
            let got = markdown.get_rev(id, row.rev, text, streaming);
            let mut vers = got.vers.to_vec();
            if vers.is_empty() {
                vers.push(0);
            }
            if let Some(last) = vers.last_mut() {
                let mut h = DefaultHasher::new();
                (*last, streaming, format!("{:?}", row.item.status)).hash(&mut h);
                row.text_total.hash(&mut h);
                *last = h.finish();
            }
            seen.insert(id.clone());
            parsed.insert(id.clone(), got);
            vers
        });
        markdown.end_projection();
        parsed.retain(|id, _| seen.contains(id));
        // A reader at the "earlier messages" row stays at the row below
        // it as the page arrives above that.
        if let Scroll::At {
            key: RowKey::Older(_),
            ..
        } = &self.scroll
            && let Some(next) = self.rows.get(1)
        {
            self.scroll = Scroll::At {
                key: next.key.clone(),
                line: 0,
            };
        }
        let patch = diff(&self.rows, &rows);
        {
            let mut cache = self.cache.borrow_mut();
            cache.resize(self.rows.len(), None);
            for splice in &patch.splices {
                cache.splice(splice.old.clone(), std::iter::repeat_n(None, splice.count));
            }
            for range in &patch.remeasure {
                for ix in range.clone() {
                    if let Some(slot) = cache.get_mut(ix) {
                        *slot = None;
                    }
                }
            }
            cache.resize(rows.len(), None);
        }
        self.rows = rows;
        // The pictures the calls showed, asked where they are once their
        // rows are there, where the terminal draws them.
        if data.pictures.has_graphics() && self.offers {
            let thumbs = self.thumbs.get_mut();
            for row in &self.rows {
                for image in &row.images {
                    let shown = (main.and_then(|v| v.get(image)))
                        .map_or(0, |r| rampant_view::chat::model::images(r).len());
                    for n in 0..shown as u32 {
                        if let Some(req) = thumbs.want(self.session, image, n) {
                            out.fetch(req);
                        }
                    }
                }
            }
        }
        if self
            .cursor
            .as_ref()
            .is_some_and(|c| !self.rows.iter().any(|r| r.key == *c))
        {
            self.cursor = None;
        }
        if let Some(find) = &mut self.find {
            find.stale = true;
        }
        self.place_away();
        self.load_older_in_view(data, out);
    }

    /// The lead's transcript's rows: its items, the prompts on their way,
    /// the latest turn's status, CI notices and the watches' cards.
    fn main_rows(&mut self, data: &Data) -> Vec<Row> {
        let live = data.live;
        let sent_ms = data.pending.first().map(|p| p.sent_ms);
        let mut status = live.and_then(|l| model::status(&l.state, sent_ms));
        let quiet = (live.and_then(|l| l.state.last_turn))
            .zip(data.main)
            .is_some_and(|(turn, view)| model::context_only(view, turn));
        if quiet && data.pending.is_empty() {
            status = None;
        }
        let prompts = (data.pending.iter())
            .map(|p| {
                let mut h = DefaultHasher::new();
                p.text.hash(&mut h);
                for a in &p.attachments {
                    a.label().hash(&mut h);
                }
                (ItemId::for_action(p.id), h.finish())
            })
            .collect();
        let tail = Tail { prompts, status };
        let main = data.main;
        let mut rows = self.model.project(main, &tail);
        // A wake-up's row says where its heartbeat stands, which changes
        // without its call.
        if let (Some(view), Some(live)) = (main, live) {
            for row in &mut rows {
                let RowKey::Item(ScopeId::Main {}, id) = &row.key else {
                    continue;
                };
                let Some(item) = view.get(id) else {
                    continue;
                };
                let Some(beat) = rampant_view::chat::heartbeats::wake_up_set(&item.item.body)
                else {
                    continue;
                };
                let beat = live.heartbeats.iter().find(|h| h.id == beat);
                row.ver = model::rehash(row.ver, format!("{beat:?}"));
            }
        }
        // What a notice offers changes without it ([`acts`]).
        if let Some(view) = main {
            let sending = !data.pending.is_empty();
            for row in &mut rows {
                if let RowKey::Item(ScopeId::Main {}, id) = &row.key
                    && self.offers
                    && let Some(offer) = acts::offer(view, live, sending, id)
                {
                    row.ver = model::rehash(row.ver, format!("{offer:?}"));
                }
                // A status item's card follows the item.
                if let RowKey::Item(ScopeId::Main {}, id) = &row.key
                    && self.model.is_item_card(id)
                    && let Some(file) =
                        (view.get(id)).and_then(|r| status_items::item_checked(&r.item.body))
                {
                    let removal = self.removals.of(file, data.now);
                    let item = data.status_bar.and_then(|items| items.get(file));
                    let state = item.map(|i| (&i.state, &i.picture));
                    row.ver = model::rehash(row.ver, format!("{removal:?}{state:?}"));
                }
            }
        }
        // CI notices and running watches go by time among the items.
        let footer_at = match status {
            Some(model::Status::Ended { .. }) => (live
                .and_then(|l| l.state.last_turn_end.as_ref()))
            .map_or(i64::MIN, |end| end.at_ms),
            _ => i64::MAX,
        };
        let main_at = |key: &RowKey| match key {
            RowKey::Item(ScopeId::Main {}, item)
            | RowKey::Run(ScopeId::Main {}, item)
            | RowKey::Explored(ScopeId::Main {}, item) => {
                main.and_then(|m| m.get(item)).map(|r| r.item.at_ms)
            }
            _ => None,
        };
        if main.is_some()
            && let Some(live) = live
        {
            let notices = (live.ci_notices.iter())
                .map(|(id, at, text)| (*at, model::ci_notice(*id, text.clone())));
            let cards = live.findings.iter().map(|card| {
                let offers = findings::offers(card, &live.watches);
                (card.at_ms, model::finding_card(card, offers, false))
            });
            let watches = (live.watches.iter())
                .filter(|w| findings::runs(w))
                .map(|w| {
                    let paused = match &w.state {
                        rampant_protocol::WatchState::Paused { reason, .. } => Some(reason.text()),
                        _ => None,
                    };
                    (
                        w.created_ms,
                        model::watch_card(w, rampant_view::chat::watches::Loaded::Not, paused),
                    )
                });
            findings::place(
                &mut rows,
                notices.chain(cards).chain(watches),
                main_at,
                footer_at,
            );
        }
        rows
    }

    /// Reply `id`'s Markdown, as the projection parsed it.
    pub fn parsed(&self, id: &ItemId) -> Option<rampant_view::chat::markdown::Parsed> {
        self.parsed.get(id).cloned()
    }

    /// Opens the cursor's finding card to show the items past its first
    /// few, fetching its full copy if the snapshot holds fewer. Whether it
    /// did.
    fn expand_finding(&mut self, data: &Data, out: &mut Out) -> bool {
        let Some(RowKey::Finding(id)) = self.cursor_ix().map(|ix| self.rows[ix].key.clone()) else {
            return false;
        };
        let Some(card) = data
            .live
            .and_then(|l| l.findings.iter().find(|c| c.id == id))
        else {
            return false;
        };
        let (_, open) = self.expanded.card(card);
        if open || findings::found(card) <= findings::shown_items(card, false) {
            return false;
        }
        if let Some(req) = self.expanded.expand(self.session, card) {
            out.fetch(req);
        }
        self.forget_all();
        true
    }

    /// A finding card's full copy came: it shows. Whether it was one.
    pub fn finding_fetched(
        &mut self,
        id: rampant_protocol::FetchId,
        body: &Result<rampant_protocol::FetchBody, rampant_protocol::FetchError>,
    ) -> bool {
        let took = self.expanded.fetched(id, body);
        if took {
            self.forget_all();
        }
        took
    }

    /// Lays out every row again on its next draw.
    pub fn forget_all(&self) {
        self.cache
            .borrow_mut()
            .iter_mut()
            .for_each(|slot| *slot = None);
    }

    /// Lays out row `ix` again on its next draw.
    pub fn forget(&self, ix: usize) {
        if let Some(slot) = self.cache.borrow_mut().get_mut(ix) {
            *slot = None;
        }
    }

    pub fn scene<'a>(&'a self, data: &'a Data<'a>, styles: &'a Styles) -> Scene<'a> {
        Scene {
            styles,
            main: data.main,
            live: data.live,
            index: data.index,
            model: &self.model,
            parsed: &self.parsed,
            dirs: &self.dirs,
            asked: data.asked,
            pending: &data.pending,
            now_ms: data.now_ms,
            linker: &self.linker,
            offers: self.offers,
            status_bar: data.status_bar,
            removals: &self.removals,
            expanded: &self.expanded,
            graphics: data.pictures.has_graphics(),
            now: data.now,
        }
    }

    /// Sets the width rows are laid out to; another drops every layout.
    fn set_width(&self, width: usize) {
        if self.width.get() != width {
            self.width.set(width);
            let mut cache = self.cache.borrow_mut();
            cache.clear();
            cache.resize(self.rows.len(), None);
        }
    }

    /// Row `ix`'s lines, laid out if they aren't.
    pub fn lines(&self, scene: &Scene, ix: usize) -> Rc<Lines> {
        if let Some(Some(lines)) = self.cache.borrow().get(ix) {
            return lines.clone();
        }
        let width = self.width.get().max(1);
        let mut lines = rows::render(scene, &self.rows[ix], width);
        if self.away_row == Some(ix) {
            lines = follow::with_rule(lines, scene.styles, width);
        }
        let lines = Rc::new(lines);
        self.laid_out.set(self.laid_out.get() + 1);
        let mut cache = self.cache.borrow_mut();
        cache.resize(self.rows.len(), None);
        cache[ix] = Some(lines.clone());
        lines
    }

    fn height_of(&self, scene: &Scene, ix: usize) -> usize {
        self.lines(scene, ix).len()
    }

    /// What shows of the rows in a list `height` rows high.
    pub fn layout(&self, scene: &Scene, height: usize) -> Vec<Slice> {
        if self.rows.is_empty() || height == 0 {
            return Vec::new();
        }
        if let Scroll::At { key, line } = &self.scroll
            && let Some(ix) = self.rows.iter().position(|r| r.key == *key)
        {
            // From the anchor down, unless that leaves room at the bottom.
            let mut slices = Vec::new();
            let mut y = 0;
            let mut from = (*line).min(self.height_of(scene, ix));
            for i in ix..self.rows.len() {
                let h = self.height_of(scene, i);
                let take = (h - from).min(height - y);
                if take > 0 {
                    slices.push(Slice {
                        ix: i,
                        from,
                        to: from + take,
                        y,
                    });
                }
                y += take;
                from = 0;
                if y >= height {
                    return slices;
                }
            }
        }
        // At the end.
        let mut slices = Vec::new();
        let mut room = height;
        for ix in (0..self.rows.len()).rev() {
            let h = self.height_of(scene, ix);
            if h == 0 {
                continue;
            }
            let take = h.min(room);
            slices.push(Slice {
                ix,
                from: h - take,
                to: h,
                y: 0,
            });
            room -= take;
            if room == 0 {
                break;
            }
        }
        slices.reverse();
        // Bottom-aligned: what doesn't fill the list sits at its bottom.
        let mut y = room;
        for s in &mut slices {
            s.y = y;
            y += s.to - s.from;
        }
        slices
    }

    /// The row and line at the top of the view.
    fn top(&self, scene: &Scene) -> Option<(usize, usize)> {
        self.layout(scene, self.height.get().max(1))
            .first()
            .map(|s| (s.ix, s.from))
    }

    /// Scrolls `lines` up (negative: down).
    pub fn scroll_by(&mut self, data: &Data, styles: &Styles, lines: i64, out: &mut Out) {
        let scene = self.scene(data, styles);
        let Some((mut ix, mut line)) = self.top(&scene) else {
            return;
        };
        if lines > 0 {
            let mut n = lines as usize;
            while n > 0 {
                if line > 0 {
                    let take = line.min(n);
                    line -= take;
                    n -= take;
                } else if ix > 0 {
                    ix -= 1;
                    line = self.height_of(&scene, ix);
                } else {
                    break;
                }
            }
        } else {
            let mut n = (-lines) as usize;
            while n > 0 && ix < self.rows.len() {
                let h = self.height_of(&scene, ix);
                let take = (h - line.min(h)).min(n);
                line += take;
                n -= take;
                if line >= h {
                    ix += 1;
                    line = 0;
                }
            }
        }
        let key = self.rows.get(ix).map(|r| r.key.clone());
        self.scroll = match key {
            Some(key) => Scroll::At { key, line },
            None => Scroll::Follow,
        };
        self.settle_scroll(data, styles);
        self.load_older_in_view(data, out);
    }

    /// Back to following the end once the end is in view.
    pub fn settle(&mut self, data: &Data, styles: &Styles) {
        self.settle_scroll(data, styles);
    }

    /// Back to following the end once the end is in view.
    fn settle_scroll(&mut self, data: &Data, styles: &Styles) {
        let Scroll::At { key, line } = &self.scroll else {
            return;
        };
        let scene = self.scene(data, styles);
        let Some(ix) = self.rows.iter().position(|r| r.key == *key) else {
            self.scroll = Scroll::Follow;
            return;
        };
        let height = self.height.get().max(1);
        let below: usize = (ix..self.rows.len())
            .map(|i| self.height_of(&scene, i))
            .sum::<usize>()
            .saturating_sub(*line);
        if below <= height {
            self.scroll = Scroll::Follow;
        }
    }

    pub fn page(&self) -> i64 {
        (self.height.get().max(2) - 1) as i64
    }

    pub fn to_top(&mut self, data: &Data, out: &mut Out) {
        if let Some(first) = self.rows.first() {
            self.scroll = Scroll::At {
                key: first.key.clone(),
                line: 0,
            };
        }
        self.load_older_in_view(data, out);
    }

    pub fn to_bottom(&mut self) {
        self.scroll = Scroll::Follow;
    }

    /// Asks for the page above the shown rows if the row that stands for
    /// it is in view.
    pub fn load_older_in_view(&mut self, data: &Data, out: &mut Out) {
        let Some(Row {
            key: RowKey::Older(scope),
            ..
        }) = self.rows.first()
        else {
            return;
        };
        let topic = Self::scope_topic(self.session, scope.clone());
        if self.width.get() == 0 {
            return;
        }
        let styles = Styles::default();
        let scene = self.scene(data, &styles);
        let in_view = self
            .layout(&scene, self.height.get().max(1))
            .first()
            .is_some_and(|s| s.ix == 0);
        // The store asks for one page at a time.
        if in_view {
            out.effect(Effect::LoadOlder(topic));
        }
    }

    fn cursor_ix(&self) -> Option<usize> {
        let key = self.cursor.as_ref()?;
        self.rows.iter().position(|r| r.key == *key)
    }

    /// The rows that draw something.
    fn shown(&self, scene: &Scene, ix: usize) -> bool {
        self.height_of(scene, ix) > 0
    }

    /// Moves the cursor `by` rows that show something, from the bottom
    /// row in view if there is none.
    pub fn step(&mut self, data: &Data, styles: &Styles, by: i64, out: &mut Out) {
        let scene = self.scene(data, styles);
        let start = self.cursor_ix().unwrap_or_else(|| {
            let layout = self.layout(&scene, self.height.get().max(1));
            layout.last().map_or(0, |s| s.ix + usize::from(by < 0))
        });
        let mut ix = start as i64;
        let mut left = by.abs();
        let dir = by.signum();
        let mut last = start;
        while left > 0 {
            ix += dir;
            if ix < 0 || ix as usize >= self.rows.len() {
                break;
            }
            if self.shown(&scene, ix as usize) {
                last = ix as usize;
                left -= 1;
            }
        }
        let key = self.rows.get(last).map(|r| r.key.clone());
        self.cursor = key;
        self.reveal(data, styles, last, out);
    }

    /// Scrolls row `ix` into view: its top at the top if it is above the
    /// view, its bottom at the bottom if below.
    pub fn reveal(&mut self, data: &Data, styles: &Styles, ix: usize, out: &mut Out) {
        let scene = self.scene(data, styles);
        let height = self.height.get().max(1);
        let layout = self.layout(&scene, height);
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        let h = self.height_of(&scene, ix);
        let (first, last) = match (layout.first(), layout.last()) {
            (Some(f), Some(l)) => (f, l),
            _ => return,
        };
        let above = ix < first.ix || (ix == first.ix && first.from > 0);
        let below = ix > last.ix || (ix == last.ix && last.to < h);
        let mut next = None;
        if above || h > height {
            next = Some(Scroll::At {
                key: row.key.clone(),
                line: 0,
            });
        } else if below {
            // The row's end at the bottom: count back from it.
            let mut room = height;
            let mut i = ix;
            let mut line;
            loop {
                let hi = self.height_of(&scene, i);
                if hi >= room {
                    line = hi - room;
                    break;
                }
                room -= hi;
                if i == 0 {
                    line = 0;
                    break;
                }
                i -= 1;
            }
            if line > self.height_of(&scene, i) {
                line = 0;
            }
            next = Some(Scroll::At {
                key: self.rows[i].key.clone(),
                line,
            });
        }
        if let Some(next) = next {
            self.scroll = next;
        }
        self.settle_scroll(data, styles);
        self.load_older_in_view(data, out);
    }

    /// The rows of the main transcript's prompts, in order.
    pub fn prompts(&self, data: &Data) -> Vec<usize> {
        (self.rows.iter().enumerate())
            .filter(|(_, r)| match &r.key {
                RowKey::Item(ScopeId::Main {}, id) => data
                    .main
                    .and_then(|m| m.get(id))
                    .is_some_and(|row| matches!(row.item.body, ItemBody::UserMessage { .. })),
                _ => false,
            })
            .map(|(ix, _)| ix)
            .collect()
    }

    /// Goes to the prompt after the cursor, or before it, with it at the
    /// top of the view.
    pub fn step_prompt(
        &mut self,
        data: &Data,
        styles: &Styles,
        forward: bool,
        out: &mut Out,
    ) -> bool {
        let prompts = self.prompts(data);
        let here = self.cursor_ix().unwrap_or_else(|| match self.scroll {
            // From the end, the latest prompt is the one before.
            Scroll::Follow => self.rows.len(),
            Scroll::At { .. } => {
                let scene = self.scene(data, styles);
                self.top(&scene).map_or(self.rows.len(), |(ix, _)| ix)
            }
        });
        let target = if forward {
            prompts.iter().find(|&&p| p > here).copied()
        } else {
            prompts.iter().rev().find(|&&p| p < here).copied()
        };
        let Some(ix) = target else {
            if !forward {
                // The earlier prompts are on the page before.
                self.to_top(data, out);
            }
            return false;
        };
        self.cursor = Some(self.rows[ix].key.clone());
        self.scroll = Scroll::At {
            key: self.rows[ix].key.clone(),
            line: 0,
        };
        self.settle_scroll(data, styles);
        self.load_older_in_view(data, out);
        true
    }

    /// The text of row `ix` as copied: a reply's or a prompt's own text,
    /// else what the row shows.
    pub fn row_text(&self, data: &Data, styles: &Styles, ix: usize) -> String {
        let row = &self.rows[ix];
        let item = match &row.key {
            RowKey::Item(ScopeId::Main {}, id) | RowKey::Part(ScopeId::Main {}, id, _) => {
                data.main.and_then(|m| m.get(id))
            }
            _ => None,
        };
        match item.map(|i| &i.item.body) {
            Some(ItemBody::AssistantText { text, .. }) => return text.clone(),
            Some(ItemBody::UserMessage { text, .. }) => return text.clone(),
            Some(ItemBody::Notice {
                notice: rampant_model::Notice::Error { message },
            }) => return message.clone(),
            _ => {}
        }
        let scene = self.scene(data, styles);
        let lines = self.lines(&scene, ix);
        let text: Vec<String> = lines
            .lines
            .iter()
            .map(|l| text_of(l).trim_end().to_owned())
            .collect();
        text.join("\n").trim_matches('\n').to_owned()
    }

    /// The text of the rows the cursor selects, a reply once however many
    /// of its parts are in it.
    pub fn selected_text(&self, data: &Data, styles: &Styles) -> Option<String> {
        let cursor = self.cursor_ix()?;
        let anchor = (self.anchor.as_ref())
            .and_then(|a| self.rows.iter().position(|r| r.key == *a))
            .unwrap_or(cursor);
        let (a, b) = (cursor.min(anchor), cursor.max(anchor));
        let mut texts: Vec<String> = Vec::new();
        let mut items: HashSet<ItemId> = HashSet::new();
        for ix in a..=b {
            if let RowKey::Item(_, id) | RowKey::Part(_, id, _) = &self.rows[ix].key
                && !items.insert(id.clone())
            {
                continue;
            }
            let text = self.row_text(data, styles, ix);
            if !text.is_empty() {
                texts.push(text);
            }
        }
        Some(texts.join("\n\n"))
    }

    /// The item of the cursor's row, and of a run's, its last call.
    pub fn cursor_item(&self) -> Option<(ScopeId, ItemId)> {
        let row = &self.rows[self.cursor_ix()?];
        match &row.key {
            RowKey::Item(s, id) | RowKey::Part(s, id, _) => Some((s.clone(), id.clone())),
            RowKey::Run(s, _) | RowKey::Explored(s, _) | RowKey::Live(s, _) => {
                Some((s.clone(), row.members.last()?.clone()))
            }
            _ => None,
        }
    }

    /// Opens or closes the cursor's row.
    /// The subagent the cursor's row hands off to or reports from, in the
    /// lead's transcript.
    fn cursor_agent(&self, data: &Data) -> Option<rampant_model::TaskId> {
        if self.scope != (ScopeId::Main {}) {
            return None;
        }
        let (_, id) = self.cursor_item()?;
        match &data.main?.get(&id)?.item.body {
            ItemBody::Subagent { task, .. } => task.clone(),
            ItemBody::SubagentReport { task, .. } => Some(task.clone()),
            _ => None,
        }
    }

    /// What `x` (`stop`) or `p` does to the cursor's row: stops, pauses or
    /// resumes a watch, cancels a wake-up the agent set, removes the
    /// status bar item it made.
    fn cursor_act(&self, data: &Data, stop: bool) -> Option<Action> {
        use rampant_protocol::WatchState;
        let session = self.session;
        let live = data.live?;
        if let RowKey::Watch(watch) = &self.rows[self.cursor_ix()?].key {
            let w = live.watches.iter().find(|w| w.id == *watch)?;
            let watch = watch.clone();
            return match (&w.state, stop) {
                (WatchState::Ended { .. }, _) => None,
                (_, true) => Some(Action::StopWatch { session, watch }),
                (WatchState::Paused { .. }, false) => Some(Action::ResumeWatch { session, watch }),
                (_, false) => Some(Action::PauseWatch { session, watch }),
            };
        }
        if !stop || self.scope != (ScopeId::Main {}) {
            return None;
        }
        let (_, id) = self.cursor_item()?;
        let body = &data.main?.get(&id)?.item.body;
        if self.model.is_item_card(&id) {
            let file = rampant_view::chat::status_items::item_checked(body)?;
            let removal = self.removals.of(file, data.now);
            let (_, removes, _) = acts::status_card(file, data.status_bar, removal.as_ref());
            if !removes || !self.offers {
                return None;
            }
            return Some(Action::StatusItem {
                file: file.to_owned(),
                act: rampant_protocol::StatusItemAct::Remove {},
            });
        }
        let beat = rampant_view::chat::heartbeats::wake_up_set(body)?;
        (live.heartbeats.iter())
            .any(|h| h.id == beat && h.ended.is_none())
            .then(|| Action::RemoveHeartbeat {
                session,
                heartbeat: beat.to_owned(),
            })
    }

    /// What the cursor's notice offers ([`acts`]).
    fn cursor_offer(&self, data: &Data) -> Option<acts::Offer> {
        if self.scope != (ScopeId::Main {}) || !self.offers {
            return None;
        }
        let (_, id) = self.cursor_item()?;
        acts::offer(data.main?, data.live, !data.pending.is_empty(), &id)
    }

    pub fn toggle(&mut self) {
        let Some(ix) = self.cursor_ix() else {
            return;
        };
        let key = match &self.rows[ix].key {
            // A reply's parts open as their item.
            RowKey::Part(s, id, _) => RowKey::Item(s.clone(), id.clone()),
            key => key.clone(),
        };
        self.model.toggle(key);
        self.forget(ix);
    }

    /// `y`, `v`, `>`, `o`, `f` and the moves, while the transcript has the
    /// keys. Returns whether it took `key`.
    pub fn key(&mut self, data: &Data, styles: &Styles, key: &Key, out: &mut Out) -> Option<Taken> {
        let p = key.pressed;
        if let Some(hints) = &self.hints {
            if let Some(text) = &p.typed
                && let Some((_, url)) = hints.iter().find(|(c, _)| text == &c.to_string())
            {
                let url = url.clone();
                self.hints = None;
                return Some(Taken::Link(url));
            }
            self.hints = None;
            return Some(Taken::Done);
        }
        if self.find.is_some() {
            return self.find_key(data, styles, key, out).then_some(Taken::Done);
        }
        let k = |name: &str| is(p, name);
        if k("up") || k("k") {
            self.step(data, styles, -1, out);
        } else if k("down") || k("j") {
            self.step(data, styles, 1, out);
        } else if k("pageup") || k("ctrl-b") {
            let page = self.page();
            self.scroll_by(data, styles, page, out);
        } else if k("pagedown") || k("ctrl-f") {
            let page = self.page();
            self.scroll_by(data, styles, -page, out);
        } else if k("ctrl-u") {
            let page = self.page() / 2;
            self.scroll_by(data, styles, page, out);
        } else if k("ctrl-d") {
            let page = self.page() / 2;
            self.scroll_by(data, styles, -page, out);
        } else if k("home") || k("g") {
            self.cursor = self.rows.first().map(|r| r.key.clone());
            self.to_top(data, out);
        } else if k("end") || k("shift-g") {
            self.cursor = self.rows.last().map(|r| r.key.clone());
            self.to_bottom();
        } else if k("enter")
            && let Some(task) = self.cursor_agent(data)
        {
            return Some(Taken::Agent(task));
        } else if k("enter") && self.expand_finding(data, out) {
        } else if k("enter") || k("space") {
            self.toggle();
        } else if k("[") {
            self.step_prompt(data, styles, false, out);
        } else if k("]") {
            self.step_prompt(data, styles, true, out);
        } else if k("v") {
            self.anchor = match self.anchor {
                Some(_) => None,
                None => self.cursor.clone(),
            };
        } else if k("n") && self.to_new(data, styles) {
        } else if k("shift-p") {
            return Some(Taken::Prompts);
        } else if k("y")
            && let Some(text) = self.selection_text(data, styles)
        {
            out.effect(Effect::Copy(text));
            out.message(crate::status::Tone::Plain, "Copied");
        } else if k(">")
            && let Some(text) = self.selection_text(data, styles)
        {
            self.selection = None;
            return Some(Taken::Quote(text));
        } else if k("y") {
            let text = self.selected_text(data, styles);
            self.anchor = None;
            if let Some(text) = text {
                out.effect(Effect::Copy(text));
                out.message(crate::status::Tone::Plain, "Copied");
            }
        } else if k(">") {
            let text = self.selected_text(data, styles);
            self.anchor = None;
            if let Some(text) = text {
                return Some(Taken::Quote(text));
            }
        } else if k("o") {
            return Some(match self.cursor_item() {
                Some((_, id)) => Taken::Output(id),
                None => Taken::Done,
            });
        } else if (k("x") || k("p"))
            && let Some(action) = self.cursor_act(data, k("x"))
        {
            let removes = match &action {
                Action::StatusItem { file, .. } => Some(file.clone()),
                _ => None,
            };
            let id = out.act(action);
            if let Some(file) = removes {
                self.removals.asked(id, file);
                self.forget_all();
            }
        } else if (k("r") || k("u"))
            && let Some(offer) = self.cursor_offer(data)
            && offer.key().0 == p.typed.as_deref().unwrap_or_default()
        {
            match offer {
                acts::Offer::Retry(text, attachments) => {
                    return Some(Taken::Retry(text, attachments));
                }
                acts::Offer::Undo(rewind) => {
                    let session = self.session;
                    out.act(Action::UndoRewind { session, rewind });
                }
            }
        } else if k("i") {
            let row = self.cursor_ix().map(|ix| &self.rows[ix]);
            match row.and_then(|r| r.images.first()) {
                Some(item) => return Some(Taken::Image(item.clone())),
                None => out.message(crate::status::Tone::Plain, "No image on this row"),
            }
        } else if k("/") {
            self.find = Some(Find::default());
        } else if k("f") {
            self.hints = Some(Vec::new());
            return Some(Taken::Hints);
        } else if k("escape")
            && (self.anchor.is_some() || self.cursor.is_some() || self.selection.is_some())
        {
            self.selection = None;
            self.anchor = None;
            self.cursor = None;
        } else {
            return None;
        }
        Some(Taken::Done)
    }

    fn find_key(&mut self, data: &Data, styles: &Styles, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let Some(find) = &mut self.find else {
            return false;
        };
        if is(p, "escape") {
            self.find = None;
            return true;
        }
        let step = if is(p, "enter") || is(p, "down") {
            Some(true)
        } else if is(p, "shift-enter") || is(p, "up") {
            Some(false)
        } else if is(p, "backspace") {
            find.query.pop();
            find.stale = true;
            None
        } else if let Some(text) = &p.typed {
            find.query.push_str(text);
            find.stale = true;
            None
        } else {
            return true;
        };
        self.search(data, styles);
        if let Some(forward) = step
            && let Some(find) = &mut self.find
        {
            find.step(forward);
        }
        self.reveal_match(data, styles, out);
        true
    }

    /// Steps to the next match, or the one before.
    pub fn find_step(&mut self, data: &Data, styles: &Styles, forward: bool, out: &mut Out) {
        self.search(data, styles);
        if let Some(find) = &mut self.find {
            find.step(forward);
        }
        self.reveal_match(data, styles, out);
    }

    /// Opens find on `query` at its first match from row `ix` on, and
    /// shows it, as the chat opens at a message a search found.
    pub fn find_from(
        &mut self,
        data: &Data,
        styles: &Styles,
        query: &str,
        ix: usize,
        out: &mut Out,
    ) {
        let mut find = Find::default();
        find.query = query.to_owned();
        find.stale = true;
        self.find = Some(find);
        self.search(data, styles);
        if let Some(find) = &mut self.find {
            find.first_from(ix);
        }
        self.reveal_match(data, styles, out);
    }

    /// Finds the query among every row's lines, if they changed since.
    pub fn search(&mut self, data: &Data, styles: &Styles) {
        let Some(find) = &self.find else {
            return;
        };
        if !find.stale {
            return;
        }
        let query = find.query.clone();
        let scene = self.scene(data, styles);
        let all: Vec<Rc<Lines>> = (0..self.rows.len())
            .map(|ix| self.lines(&scene, ix))
            .collect();
        if let Some(find) = &mut self.find {
            find.search(&query, &all);
        }
    }

    fn reveal_match(&mut self, data: &Data, styles: &Styles, _out: &mut Out) {
        let Some(m) = self.find.as_ref().and_then(Find::current) else {
            return;
        };
        let scene = self.scene(data, styles);
        let height = self.height.get().max(1);
        let layout = self.layout(&scene, height);
        let shown = layout
            .iter()
            .any(|s| s.ix == m.row && (s.from..s.to).contains(&m.line));
        if !shown {
            // A few lines above it, for its context.
            self.scroll = Scroll::At {
                key: self.rows[m.row].key.clone(),
                line: m.line.saturating_sub(2),
            };
            self.settle_scroll(data, styles);
        }
        self.cursor = Some(self.rows[m.row].key.clone());
    }

    /// Draws the rows in `area`, with the cursor's mark, find's matches
    /// and link labels.
    pub fn render(
        &self,
        data: &Data,
        styles: &Styles,
        focused: bool,
        area: Rect,
        buf: &mut Buffer,
    ) {
        let width = area.width.saturating_sub(GUTTER) as usize;
        self.set_width(width.max(1));
        let bar = u16::from(self.find.is_some());
        let height = area.height.saturating_sub(bar) as usize;
        self.height.set(height);
        self.area
            .set(Rect::new(area.x, area.y, area.width, height as u16));
        let scene = self.scene(data, styles);
        let layout = self.layout(&scene, height);
        let cursor = self.cursor_ix();
        let anchor =
            (self.anchor.as_ref()).and_then(|a| self.rows.iter().position(|r| r.key == *a));
        let picked = |ix: usize| match (cursor, anchor) {
            (Some(c), Some(a)) => (c.min(a)..=c.max(a)).contains(&ix),
            (Some(c), None) => c == ix,
            _ => false,
        };
        let found = styles.found(false);
        let current = styles.found(true);
        let mut hints = Vec::new();
        for slice in &layout {
            let lines = self.lines(&scene, slice.ix);
            for (n, line_ix) in (slice.from..slice.to).enumerate() {
                let y = area.y + (slice.y + n) as u16;
                if y >= area.y + area.height.saturating_sub(bar) {
                    break;
                }
                if picked(slice.ix) && focused {
                    buf.set_string(area.x, y, "▎", styles.accent());
                }
                let x = area.x + GUTTER;
                buf.set_line(x, y, &lines.lines[line_ix], width as u16);
                let at = Rect::new(x, y, width as u16, 1);
                self.draw_selection(slice.ix, line_ix, at, styles, buf);
                if let Some(find) = &self.find {
                    for m in find.on(slice.ix, line_ix) {
                        let style = if find.current() == Some(m) {
                            current
                        } else {
                            found
                        };
                        let r = Rect::new(
                            x + m.col as u16,
                            y,
                            (m.width as u16).min((width as u16).saturating_sub(m.col as u16)),
                            1,
                        );
                        buf.set_style(r, style);
                    }
                }
                if self.hints.is_some() {
                    for link in lines.links.iter().filter(|l| l.line == line_ix) {
                        hints.push((x + link.col, y, link.url.clone()));
                    }
                }
            }
            // A thumbnail shows once all its lines are in view.
            for spot in &lines.pictures {
                let end = spot.line + thumbs::HEIGHT;
                if spot.line < slice.from || end > slice.to {
                    continue;
                }
                let y = area.y + (slice.y + spot.line - slice.from) as u16;
                let x = area.x + GUTTER + spot.indent;
                let w = (width as u16)
                    .saturating_sub(spot.indent)
                    .min(thumbs::WIDTH);
                let at = Rect::new(x, y, w, thumbs::HEIGHT as u16).intersection(area);
                (self.thumbs.borrow_mut()).draw(&spot.of, data.pictures, data.store, at, buf);
            }
        }
        let new_above = self.note_new(&layout);
        let rows = Rect::new(area.x, area.y, area.width, height as u16);
        self.pills(data, styles, rows, new_above, buf);
        // The labels go over each link's start.
        for (n, (x, y, _)) in hints.iter().enumerate().take(LABELS.len()) {
            let label = LABELS.as_bytes()[n] as char;
            buf.set_string(*x, *y, label.to_string(), styles.key());
        }
        if let Some(find) = &self.find {
            let y = area.y + area.height.saturating_sub(1);
            let line = ratatui::text::Line::from(vec![
                Span::styled(" Find ", styles.key()),
                Span::styled(format!(" {}", find.query), styles.strong()),
                Span::styled("▏", styles.accent()),
                Span::styled(format!(" {} ", find.summary()), styles.text()),
                Span::styled(" ↵ next  ⇧↵ previous  Esc closes", styles.muted()),
            ]);
            buf.set_line(area.x, y, &line, area.width);
        }
    }

    /// The links in view as [`Self::render`] labels them, to pick from.
    pub fn take_hints(&mut self, data: &Data, styles: &Styles) {
        let scene = self.scene(data, styles);
        let layout = self.layout(&scene, self.height.get().max(1));
        let mut hints = Vec::new();
        for slice in &layout {
            let lines = self.lines(&scene, slice.ix);
            for link in lines
                .links
                .iter()
                .filter(|l| (slice.from..slice.to).contains(&l.line))
            {
                if hints.len() < LABELS.len() {
                    let label = LABELS.as_bytes()[hints.len()] as char;
                    hints.push((label, link.url.clone()));
                }
            }
        }
        self.hints = if hints.is_empty() { None } else { Some(hints) };
    }

    pub fn hinting(&self) -> bool {
        self.hints.is_some()
    }

    /// What the transcript shows, for an action on the session.
    pub fn quote_action(&self, data: &Data, text: &str) -> Option<Action> {
        let draft = &data.live?.draft;
        let (range, put) = markup::quote::append(&draft.text, &markup::quote::blockquote(text));
        let mut new = draft.text.clone();
        new.replace_range(range, &put);
        Some(Action::SetDraft {
            session: self.session,
            text: new,
            attachments: draft.attachments.clone(),
            base_rev: draft.rev,
        })
    }
}

/// What a key did that the chat carries on with.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    Done,
    /// Opens the output pager of this item.
    Output(ItemId),
    /// Quotes this into the draft.
    Quote(String),
    /// Opens this link.
    Link(String),
    /// Labels the links in view.
    Hints,
    /// Opens this subagent's own transcript, from its handoff or report.
    Agent(rampant_model::TaskId),
    /// Opens the first image this call showed the agent.
    Image(ItemId),
    /// Lists every prompt to go to one.
    Prompts,
    /// Sends this prompt again, as a failed turn's error offers.
    Retry(String, Vec<rampant_model::Attachment>),
}
