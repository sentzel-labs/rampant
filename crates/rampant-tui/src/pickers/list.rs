//! [`FuzzyList`]: the widget every picker is made of, a query typed over
//! a list that narrows as it is typed, with an optional preview of the
//! selected entry beside it.
//!
//! # Using it
//!
//! A view owns a `FuzzyList<T>`, `T` being what choosing an entry gives it
//! back (a command, a path, a session), and:
//!
//! - fills it with [`Entry`]s ([`FuzzyList::set_entries`]), each with the
//!   text shown and matched, a detail after it, hidden keywords, the
//!   group it is listed under and the keys shown at its right;
//! - hands it the keys it gets ([`FuzzyList::key`]) and acts on the
//!   [`Outcome`]: `Chose` to run the selected entry, `Typed` to ask for
//!   new entries when it filters them itself, `Cancel` to close;
//! - draws it ([`FuzzyList::render`]), with a closure that draws the
//!   preview of the selected entry if it has one, and puts the terminal's
//!   cursor where [`FuzzyList::cursor`] says.
//!
//! With [`Filter::Fuzzy`] the list matches the query against each entry's
//! text, detail and keywords itself ([`rampant_core::fuzzy::rank`]), best
//! first, and highlights the matched characters. With
//! [`Filter::AsGiven`] the entries are shown as given, for a list rampantd
//! or a search thread already matched; the view refills it on `Typed`.
//!
//! While nothing is typed, entries with a [`Entry::group`] are listed
//! under its header, in the order the groups first come; typed, matches
//! are flat, best first, and the group shows as a tag instead. Disabled
//! entries ([`Entry::dim`]) go after the rest and show why.
//!
//! Keys: typing edits the query (see [`Input`]); ↑ ↓, ⌃P ⌃N and ⇧Tab
//! move the selection, PageUp and PageDown by a page; Enter chooses; Tab is [`Outcome::Complete`], for a list that completes the
//! query from the selection (paths); Escape cancels.

use std::cell::Cell;

use rampant_core::fuzzy;
use rampant_keymap::Pressed;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};

use super::input::{Edit, Input};
use crate::keys::is;
use crate::theme::Theme;

/// An entry of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry<T> {
    /// What choosing it gives back.
    pub value: T,
    /// What it shows, matched first.
    pub text: String,
    /// Shown fainter after the text, and matched after it.
    pub detail: String,
    /// Matched last, never shown.
    pub keywords: String,
    /// The heading it is listed under while nothing is typed.
    pub group: Option<String>,
    /// Keycaps shown at its right.
    pub keys: Vec<String>,
    /// Why it can't be chosen now, shown in place of its keys; it is
    /// listed after the rest, dimmed.
    pub dim: Option<String>,
    /// Characters of `text` to highlight, by index, for an entry whose
    /// matches come from elsewhere ([`Filter::AsGiven`]).
    pub hits: Vec<usize>,
}

impl<T> Entry<T> {
    pub fn new(value: T, text: impl Into<String>) -> Self {
        Self {
            value,
            text: text.into(),
            detail: String::new(),
            keywords: String::new(),
            group: None,
            keys: Vec::new(),
            dim: None,
            hits: Vec::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }

    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn keys(mut self, keys: Vec<String>) -> Self {
        self.keys = keys;
        self
    }

    pub fn dim(mut self, why: Option<String>) -> Self {
        self.dim = why;
        self
    }

    pub fn hits(mut self, hits: Vec<usize>) -> Self {
        self.hits = hits;
        self
    }
}

/// What draws the selected entry's preview in the area beside the list.
pub type Preview<'a, T> = &'a dyn Fn(&Entry<T>, Rect, &mut Buffer);

/// Who matches the query against the entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// The list does, fuzzily.
    #[default]
    Fuzzy,
    /// Whoever filled it did: they are shown as they came.
    AsGiven,
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The query changed.
    Typed,
    /// The selection or the query's cursor moved.
    Moved,
    /// Enter, on an entry that can be chosen, or on none.
    Chose,
    /// Tab.
    Complete,
    /// Escape.
    Cancel,
    /// The list doesn't take the key.
    Ignored,
}

/// A line of the list as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Header(String),
    Entry {
        /// The entry, by index.
        at: usize,
        /// The characters of its text the query matched.
        hits: Vec<usize>,
    },
}

/// A query over a list: see the [module](self).
#[derive(Debug)]
pub struct FuzzyList<T> {
    pub input: Input,
    prompt: String,
    placeholder: String,
    entries: Vec<Entry<T>>,
    filter: Filter,
    /// Group the entries under their headers while nothing is typed.
    grouped: bool,
    shown: Vec<Shown>,
    /// The selected entry, by its place among the shown entries.
    selected: usize,
    /// The first line shown, kept between draws so the list scrolls only
    /// when the selection leaves it.
    scroll: Cell<usize>,
    /// What the list says while it has no entries, as when nothing
    /// matches or they are on their way.
    pub empty: String,
    /// A line under the query: a count, "searching…", an error.
    pub status: Option<String>,
}

impl<T> FuzzyList<T> {
    pub fn new(prompt: impl Into<String>, placeholder: impl Into<String>) -> Self {
        Self {
            input: Input::default(),
            prompt: prompt.into(),
            placeholder: placeholder.into(),
            entries: Vec::new(),
            filter: Filter::Fuzzy,
            grouped: true,
            shown: Vec::new(),
            selected: 0,
            scroll: Cell::new(0),
            empty: "Nothing matches".to_owned(),
            status: None,
        }
    }

    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = filter;
        self
    }

    /// Lists the entries flat even while nothing is typed.
    pub fn ungrouped(mut self) -> Self {
        self.grouped = false;
        self
    }

    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// What the query line starts with, and says while empty.
    pub fn set_prompt(&mut self, prompt: impl Into<String>, placeholder: impl Into<String>) {
        self.prompt = prompt.into();
        self.placeholder = placeholder.into();
    }

    /// Sets the query and filters again, the selection at the top.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.input.set(query);
        self.refilter();
    }

    pub fn entries(&self) -> &[Entry<T>] {
        &self.entries
    }

    /// Replaces the entries, filtered by the query, the selection at the
    /// top.
    pub fn set_entries(&mut self, entries: Vec<Entry<T>>) {
        self.entries = entries;
        self.refilter();
    }

    /// Replaces the entries as [`Self::set_entries`] does, for the same
    /// query: the selection stays on the entry of the same text if one is
    /// still shown.
    pub fn update_entries(&mut self, entries: Vec<Entry<T>>) {
        let was = self.selected_entry().map(|e| e.text.clone());
        let scroll = self.scroll.get();
        self.set_entries(entries);
        if let Some(was) = was {
            let found = self.rows().position(|at| self.entries[at].text == was);
            if let Some(at) = found {
                self.selected = at;
                self.scroll.set(scroll);
            }
        }
    }

    /// The lines as shown now.
    pub fn shown(&self) -> &[Shown] {
        &self.shown
    }

    /// The shown entries, by index, in order.
    fn rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.shown.iter().filter_map(|line| match line {
            Shown::Entry { at, .. } => Some(*at),
            Shown::Header(_) => None,
        })
    }

    pub fn len(&self) -> usize {
        self.rows().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn selected_entry(&self) -> Option<&Entry<T>> {
        let at = self.rows().nth(self.selected)?;
        self.entries.get(at)
    }

    /// What the selected entry gives back.
    pub fn selected(&self) -> Option<&T> {
        self.selected_entry().map(|e| &e.value)
    }

    /// Moves the selection by `by` entries, stopping at the ends.
    pub fn step(&mut self, by: isize) {
        let len = self.len();
        if len == 0 {
            return;
        }
        let to = (self.selected as isize + by).clamp(0, len as isize - 1);
        self.selected = to as usize;
    }

    /// Selects the first shown entry whose value `is` says.
    pub fn select_where(&mut self, is: impl Fn(&T) -> bool) {
        let found = self.rows().position(|at| is(&self.entries[at].value));
        if let Some(at) = found {
            self.selected = at;
        }
    }

    /// Filters the entries by the query again.
    pub fn refilter(&mut self) {
        self.selected = 0;
        self.scroll.set(0);
        let query = self.input.text().trim();
        if query.is_empty() || self.filter == Filter::AsGiven {
            self.shown = self.listed(query.is_empty());
            return;
        }
        let ranked: Vec<(fuzzy::Rank, usize)> = (self.entries.iter().enumerate())
            .filter_map(|(at, e)| {
                let rank = fuzzy::rank(query, &[&e.text, &e.detail, &e.keywords], None)?;
                Some((rank, at))
            })
            .collect();
        let mut best = fuzzy::best_first(ranked);
        // Those that can't be chosen after the rest; the sort keeps rank.
        best.sort_by_key(|(_, at)| self.entries[*at].dim.is_some());
        self.shown = best
            .into_iter()
            .map(|(_, at)| Shown::Entry {
                at,
                hits: highlight(query, &self.entries[at].text),
            })
            .collect();
    }

    /// Every entry in order: under its group's header while `grouping`,
    /// the dimmed ones last in each group.
    fn listed(&self, grouping: bool) -> Vec<Shown> {
        let entry = |at: usize| Shown::Entry {
            at,
            hits: self.entries[at].hits.clone(),
        };
        if !(grouping && self.grouped) || self.entries.iter().all(|e| e.group.is_none()) {
            return (0..self.entries.len()).map(entry).collect();
        }
        let mut groups: Vec<Option<&str>> = Vec::new();
        for e in &self.entries {
            if !groups.contains(&e.group.as_deref()) {
                groups.push(e.group.as_deref());
            }
        }
        let mut out = Vec::new();
        for group in groups {
            let mut members: Vec<usize> = (0..self.entries.len())
                .filter(|at| self.entries[*at].group.as_deref() == group)
                .collect();
            members.sort_by_key(|at| self.entries[*at].dim.is_some());
            if let Some(name) = group {
                out.push(Shown::Header(name.to_owned()));
            }
            out.extend(members.into_iter().map(entry));
        }
        out
    }

    /// Handles a key: see [`Outcome`].
    pub fn key(&mut self, pressed: &Pressed) -> Outcome {
        let page = 10;
        if is(pressed, "escape") {
            return Outcome::Cancel;
        }
        if is(pressed, "enter") {
            return Outcome::Chose;
        }
        if is(pressed, "tab") {
            return Outcome::Complete;
        }
        let by = if is(pressed, "up") || is(pressed, "ctrl-p") || is(pressed, "shift-tab") {
            -1
        } else if is(pressed, "down") || is(pressed, "ctrl-n") {
            1
        } else if is(pressed, "pageup") {
            -page
        } else if is(pressed, "pagedown") {
            page
        } else {
            0
        };
        if by != 0 {
            self.step(by);
            return Outcome::Moved;
        }
        match self.input.key(pressed) {
            Edit::Changed => {
                self.refilter();
                Outcome::Typed
            }
            Edit::Moved => Outcome::Moved,
            Edit::Ignored => Outcome::Ignored,
        }
    }

    /// Types `text` into the query.
    pub fn paste(&mut self, text: &str) {
        self.input.insert(text);
        self.refilter();
    }

    /// The areas of the query, the status line, the list and the preview,
    /// if there is room for one, in `area`.
    fn areas(&self, area: Rect, preview: bool) -> (Rect, Option<Rect>, Rect, Option<Rect>) {
        let status = self.status.is_some();
        let [query, status_area, rule, rest] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(u16::from(status)),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);
        let _ = rule;
        if preview && rest.width >= 60 {
            let [list, side] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .areas(rest);
            (query, status.then_some(status_area), list, Some(side))
        } else {
            (query, status.then_some(status_area), rest, None)
        }
    }

    /// Where the terminal's cursor goes: in the query.
    pub fn cursor(&self, area: Rect) -> (u16, u16) {
        let (query, ..) = self.areas(area, false);
        self.input.cursor_at(&self.prompt, query)
    }

    /// Draws the query, the list and, if `preview` draws one and there is
    /// room, the selected entry's preview at the right.
    pub fn render(
        &self,
        theme: &Theme,
        area: Rect,
        buf: &mut Buffer,
        preview: Option<Preview<'_, T>>,
    ) {
        let (query, status, list, side) = self.areas(area, preview.is_some());
        self.input
            .render(&self.prompt, &self.placeholder, theme, query, buf);
        if let (Some(at), Some(text)) = (status, &self.status) {
            Paragraph::new(Span::styled(format!(" {text}"), theme.muted())).render(at, buf);
        }
        let rule_y = query.y + 1 + u16::from(status.is_some());
        if rule_y < area.bottom() {
            let rule = Rect::new(area.x, rule_y, area.width, 1);
            Block::new()
                .borders(Borders::TOP)
                .border_style(theme.border())
                .render(rule, buf);
        }
        self.render_list(theme, list, buf);
        if let (Some(side), Some(draw), Some(entry)) = (side, preview, self.selected_entry()) {
            let block = Block::new()
                .borders(Borders::LEFT)
                .border_style(theme.border());
            let inner = block.inner(side);
            block.render(side, buf);
            let inner = Rect {
                x: inner.x + 1,
                width: inner.width.saturating_sub(1),
                ..inner
            };
            draw(entry, inner, buf);
        }
    }

    fn render_list(&self, theme: &Theme, area: Rect, buf: &mut Buffer) {
        if area.height == 0 {
            return;
        }
        if self.is_empty() {
            Paragraph::new(Span::styled(format!(" {}", self.empty), theme.muted()))
                .render(area, buf);
            return;
        }
        let height = usize::from(area.height);
        // The selected entry's line, and the header over it if it is the
        // group's first.
        let mut line_of_selected = 0;
        let mut n = 0;
        for (i, line) in self.shown.iter().enumerate() {
            if let Shown::Entry { .. } = line {
                if n == self.selected {
                    line_of_selected = i;
                    break;
                }
                n += 1;
            }
        }
        let header_above =
            line_of_selected > 0 && matches!(self.shown[line_of_selected - 1], Shown::Header(_));
        let top_wanted = line_of_selected - usize::from(header_above);
        let mut scroll = self.scroll.get();
        if top_wanted < scroll {
            scroll = top_wanted;
        } else if line_of_selected >= scroll + height {
            scroll = line_of_selected + 1 - height;
        }
        self.scroll.set(scroll);
        let typed = !self.input.text().trim().is_empty();
        for (row, line) in self.shown.iter().skip(scroll).take(height).enumerate() {
            let y = area.y + row as u16;
            let at = Rect::new(area.x, y, area.width, 1);
            match line {
                Shown::Header(name) => {
                    Paragraph::new(Span::styled(format!(" {name}"), theme.accent()))
                        .render(at, buf);
                }
                Shown::Entry { at: index, hits } => {
                    let entry = &self.entries[*index];
                    let selected = scroll + row == line_of_selected;
                    self.render_entry(theme, entry, hits, selected, typed, at, buf);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_entry(
        &self,
        theme: &Theme,
        entry: &Entry<T>,
        hits: &[usize],
        selected: bool,
        typed: bool,
        area: Rect,
        buf: &mut Buffer,
    ) {
        let base = if entry.dim.is_some() {
            theme.faint()
        } else {
            theme.text()
        };
        let row_style = if selected {
            theme.selected(true)
        } else {
            Style::default()
        };
        buf.set_style(area, row_style);
        let mark = if selected { "›" } else { " " };
        let mut spans = vec![Span::styled(format!("{mark} "), theme.accent())];
        let hit = base.patch(theme.accent()).add_modifier(Modifier::BOLD);
        for (i, c) in entry.text.chars().enumerate() {
            let style = if hits.contains(&i) { hit } else { base };
            spans.push(Span::styled(c.to_string(), style));
        }
        if !entry.detail.is_empty() {
            spans.push(Span::styled(format!("  {}", entry.detail), theme.muted()));
        }
        // Typed, the group no header names shows as a tag.
        if typed && let Some(group) = &entry.group {
            spans.push(Span::styled(format!("  {group}"), theme.faint()));
        }
        let right: Vec<Span> = match &entry.dim {
            Some(why) => vec![Span::styled(format!("{why} "), theme.faint())],
            None => (entry.keys.iter())
                .flat_map(|k| [Span::styled(k.clone(), theme.key()), Span::raw(" ")])
                .collect(),
        };
        let right_width: usize = right.iter().map(Span::width).sum();
        let left = Line::from(spans);
        Paragraph::new(left).render(area, buf);
        if right_width > 0 && right_width + 8 < usize::from(area.width) {
            let x = area.right() - right_width as u16;
            let at = Rect::new(x, area.y, right_width as u16, 1);
            // Clears what the left part drew under the keys.
            buf.set_style(at, row_style);
            for x in at.x..at.right() {
                buf[(x, area.y)].set_symbol(" ");
            }
            Paragraph::new(Line::from(right)).render(at, buf);
        }
        if selected {
            buf.set_style(area, row_style);
        }
    }
}

/// `entries` that match `query`, best first, each with the characters of
/// its text the query matched, at most `limit`: [`Filter::Fuzzy`]'s
/// ranking, for a view that fills an [`Filter::AsGiven`] list itself.
/// `names` gives the texts an entry is matched by, the weightiest first,
/// and `path` one matched only as runs (see [`fuzzy::rank`]).
pub fn ranked<T>(
    query: &str,
    entries: Vec<Entry<T>>,
    limit: usize,
    names: impl Fn(&Entry<T>) -> Vec<&str>,
    path: impl Fn(&Entry<T>) -> Option<&str>,
) -> Vec<Entry<T>> {
    let query = query.trim();
    if query.is_empty() {
        return entries.into_iter().take(limit).collect();
    }
    let rows: Vec<(fuzzy::Rank, usize)> = (entries.iter().enumerate())
        .filter_map(|(at, e)| Some((fuzzy::rank(query, &names(e), path(e))?, at)))
        .collect();
    let order: Vec<usize> = (fuzzy::best_first(rows).into_iter())
        .map(|(_, at)| at)
        .take(limit)
        .collect();
    let mut slots: Vec<Option<Entry<T>>> = entries.into_iter().map(Some).collect();
    (order.into_iter())
        .filter_map(|at| slots[at].take())
        .map(|mut e| {
            e.hits = highlight(query, &e.text);
            e
        })
        .collect()
}

/// The characters of `text` each word of `query` matched, by index.
pub fn highlight(query: &str, text: &str) -> Vec<usize> {
    let mut hits: Vec<usize> = query
        .split_whitespace()
        .filter_map(|word| fuzzy::find(word, text))
        .flat_map(|found| found.at)
        .collect();
    hits.sort_unstable();
    hits.dedup();
    hits
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::theme::{Depth, Theme};
    use rampant_model::config::ThemeId;

    pub(crate) fn p(key: &str) -> Pressed {
        let mut pressed = Pressed::parse(key).unwrap();
        let k = &pressed.key;
        if !k.ctrl && !k.cmd && !k.alt && k.key.chars().count() == 1 {
            pressed.typed = Some(k.key.clone());
        }
        pressed
    }

    /// Types `text` into `list` a character at a time.
    pub(crate) fn type_in<T>(list: &mut FuzzyList<T>, text: &str) {
        for c in text.chars() {
            let pressed = Pressed {
                typed: Some(c.to_string()),
                ..p("a")
            };
            list.key(&pressed);
        }
    }

    /// `draw` on a `w` by `h` buffer, as text a line per row.
    pub(crate) fn draw(w: u16, h: u16, draw: impl FnOnce(Rect, &mut Buffer)) -> String {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        draw(area, &mut buf);
        let mut text = String::new();
        for y in 0..h {
            for x in 0..w {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    pub(crate) fn theme() -> Theme {
        Theme::new(ThemeId::default(), Depth::default())
    }

    fn fruit() -> FuzzyList<u8> {
        let mut list = FuzzyList::new("> ", "Search");
        list.set_entries(vec![
            Entry::new(1, "apple").group("Fruit").keywords("red"),
            Entry::new(2, "banana").group("Fruit"),
            Entry::new(3, "carrot")
                .group("Vegetables")
                .detail("orange root"),
            Entry::new(4, "grape-apple soda")
                .group("Drinks")
                .dim(Some("sold out".into())),
            Entry::new(5, "pineapple").group("Fruit"),
        ]);
        list
    }

    #[test]
    fn nothing_typed_lists_every_entry_under_its_group() {
        let list = fruit();
        let lines: Vec<String> = (list.shown().iter())
            .map(|l| match l {
                Shown::Header(h) => format!("# {h}"),
                Shown::Entry { at, .. } => list.entries()[*at].text.clone(),
            })
            .collect();
        assert_eq!(
            lines,
            [
                "# Fruit",
                "apple",
                "banana",
                "pineapple",
                "# Vegetables",
                "carrot",
                "# Drinks",
                "grape-apple soda"
            ]
        );
        assert_eq!(list.selected(), Some(&1));
    }

    #[test]
    fn typing_narrows_best_first_and_dimmed_last() {
        let mut list = fruit();
        type_in(&mut list, "apl");
        let order: Vec<u8> = (list.shown().iter())
            .filter_map(|l| match l {
                Shown::Entry { at, .. } => Some(list.entries()[*at].value),
                Shown::Header(_) => None,
            })
            .collect();
        // "apple" starts with it; "pineapple" has it inside; the soda
        // can't be had.
        assert_eq!(order, [1, 5, 4]);
        let Shown::Entry { hits, .. } = &list.shown()[0] else {
            panic!()
        };
        assert_eq!((hits.len(), hits[0], hits[2]), (3, 0, 3));
    }

    #[test]
    fn details_and_keywords_match_too() {
        let mut list = fruit();
        type_in(&mut list, "root");
        assert_eq!(list.selected(), Some(&3));
        list.set_query("red");
        assert_eq!(list.selected(), Some(&1));
        list.set_query("zzz");
        assert!(list.is_empty());
        assert_eq!(list.selected(), None);
    }

    #[test]
    fn keys_move_choose_and_cancel() {
        let mut list = fruit();
        assert_eq!(list.key(&p("down")), Outcome::Moved);
        assert_eq!(list.selected(), Some(&2));
        list.key(&p("ctrl-n"));
        list.key(&p("ctrl-n"));
        assert_eq!(list.selected(), Some(&3));
        list.key(&p("pagedown"));
        assert_eq!(list.selected(), Some(&4));
        list.key(&p("pageup"));
        assert_eq!(list.selected(), Some(&1));
        assert_eq!(list.key(&p("enter")), Outcome::Chose);
        assert_eq!(list.key(&p("tab")), Outcome::Complete);
        assert_eq!(list.key(&p("escape")), Outcome::Cancel);
        assert_eq!(list.key(&p("b")), Outcome::Typed);
        assert_eq!(list.query(), "b");
    }

    #[test]
    fn new_entries_keep_the_selection_on_the_same_text() {
        let mut list = fruit();
        list.step(2);
        assert_eq!(list.selected(), Some(&5));
        list.update_entries(vec![
            Entry::new(9, "kiwi").group("Fruit"),
            Entry::new(5, "pineapple").group("Fruit"),
        ]);
        assert_eq!(list.selected(), Some(&5));
    }

    #[test]
    fn it_draws_the_query_the_list_and_the_preview() {
        let mut list = fruit();
        list.status = Some("5 things".into());
        let preview = |e: &Entry<u8>, area: Rect, buf: &mut Buffer| {
            Paragraph::new(format!("about {}", e.text)).render(area, buf);
        };
        let text = draw(70, 9, |area, buf| {
            list.render(&theme(), area, buf, Some(&preview))
        });
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("> Search"), "{text}");
        assert!(lines[1].contains("5 things"), "{text}");
        assert!(lines[3].contains("Fruit"), "{text}");
        assert!(lines[4].contains("› apple"), "{text}");
        assert!(lines[3].contains("│ about apple"), "{text}");
        type_in(&mut list, "soda");
        let text = draw(70, 9, |area, buf| list.render(&theme(), area, buf, None));
        assert!(text.contains("grape-apple soda  Drinks"), "{text}");
        assert!(text.contains("sold out"), "{text}");
    }

    #[test]
    fn the_list_scrolls_to_keep_the_selection_in_view() {
        let mut list: FuzzyList<usize> = FuzzyList::new("> ", "").ungrouped();
        list.set_entries(
            (0..50)
                .map(|n| Entry::new(n, format!("item {n}")))
                .collect(),
        );
        list.step(30);
        let text = draw(40, 8, |area, buf| list.render(&theme(), area, buf, None));
        assert!(text.contains("› item 30"), "{text}");
        assert!(!text.contains("item 0\n"), "{text}");
        list.step(-30);
        let text = draw(40, 8, |area, buf| list.render(&theme(), area, buf, None));
        assert!(text.contains("› item 0"), "{text}");
    }

    #[test]
    fn as_given_shows_entries_in_order_whatever_is_typed() {
        let mut list: FuzzyList<u8> = FuzzyList::new("> ", "").filter(Filter::AsGiven);
        type_in(&mut list, "zzz");
        list.set_entries(vec![
            Entry::new(1, "found by rampantd").hits(vec![0]),
            Entry::new(2, "and this"),
        ]);
        assert_eq!(list.len(), 2);
        assert_eq!(list.selected(), Some(&1));
    }
}
