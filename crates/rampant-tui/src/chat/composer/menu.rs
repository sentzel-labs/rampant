//! The completion menu over the composer, as the desktop app's: the
//! agent's commands after a `/` that starts the prompt, the worktree's
//! files and folders and then chats and worktrees after an `@`, and pull
//! requests and issues after a `#` ([`rampant_view::chat::completion`]
//! and [`rampant_view::chat::references`] find them).
//!
//! ↑ and ↓ (⌃P ⌃N) move, ⇞ and ⇟ by a page; Enter puts the choice in
//! place of the word, unless it is a command typed in full, which Enter
//! sends; Tab does too, going on into a folder; Esc closes the menu until
//! the caret leaves the word. A `#` is often no reference: nothing is
//! chosen until the user moves to a row, and a list without matches
//! doesn't show.

use std::ops::Range;

use rampant_core::files::Listing;
use rampant_model::{AgentCommand, Harness};
use rampant_view::chat::completion::{self, Choice, Entry, Kind, Trigger};
use rampant_view::chat::references::{self, Known};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use crate::theme::Theme;

/// The most rows the menu shows before it scrolls.
pub const ROWS: usize = 8;

#[derive(Default)]
pub struct Menu {
    /// The word being completed, while the menu is open.
    pub trigger: Option<Trigger>,
    pub entries: Vec<Entry>,
    pub selected: usize,
    /// The user moved to the selected row, which a `#`'s menu needs for
    /// Enter to choose it.
    pub moved: bool,
    /// The kind and query the entries answer.
    pub answered: Option<(Kind, String)>,
    /// The chats, worktrees, pull requests and issues, read as the mark
    /// was typed.
    pub known: Option<Known>,
    /// The word whose menu Esc closed, by its kind and start.
    pub dismissed: Option<(Kind, usize)>,
}

/// What the menu lists from, as the composer knows it now.
pub struct Sources<'a> {
    pub commands: &'a [AgentCommand],
    pub listing: Option<&'a Listing>,
    /// The session's directory relative to its worktree.
    pub inside: &'a str,
    pub now_ms: i64,
}

impl Menu {
    /// Whether the menu shows: with entries, or, but for a `#`, once it is
    /// known there are none.
    pub fn showing(&self) -> bool {
        self.trigger.is_some()
            && (!self.entries.is_empty() || (self.current() && self.kind() != Some(Kind::Item)))
    }

    pub fn kind(&self) -> Option<Kind> {
        self.trigger.as_ref().map(|t| t.kind)
    }

    /// Whether the entries answer the word being completed.
    pub fn current(&self) -> bool {
        self.trigger.as_ref().is_some_and(|t| {
            (self.answered.as_ref()).is_some_and(|(k, q)| *k == t.kind && *q == t.query)
        })
    }

    /// The row Enter chooses, if any.
    pub fn chosen(&self) -> Option<usize> {
        (self.moved || self.kind() != Some(Kind::Item))
            .then_some(self.selected)
            .filter(|i| *i < self.entries.len())
    }

    pub fn close(&mut self) {
        self.trigger = None;
        self.entries.clear();
        self.answered = None;
        self.known = None;
    }

    /// Closes the menu by Esc: it stays closed for the word.
    pub fn dismiss(&mut self) {
        if let Some(t) = &self.trigger {
            self.dismissed = Some((t.kind, t.range.start));
        }
        self.close();
    }

    /// Opens or updates the menu for `found`, the word at the caret, with
    /// the entries `sources` give. `known` is made on the first need.
    pub fn follow(
        &mut self,
        found: Option<Trigger>,
        sources: &Sources,
        known: impl FnOnce() -> Option<Known>,
    ) {
        let Some(found) = found else {
            self.dismissed = None;
            self.close();
            return;
        };
        if self.dismissed == Some((found.kind, found.range.start)) {
            self.close();
            return;
        }
        self.dismissed = None;
        let same =
            (self.trigger.as_ref()).is_some_and(|t| t.kind == found.kind && t.query == found.query);
        if !same {
            self.selected = 0;
            self.moved = false;
        }
        if self.kind() != Some(found.kind) {
            self.entries.clear();
            self.answered = None;
            self.known = None;
        }
        let query = found.query.clone();
        let kind = found.kind;
        self.trigger = Some(found);
        let entries = match kind {
            Kind::Command => completion::commands(sources.commands, &query),
            Kind::Mention => {
                if self.known.is_none() {
                    self.known = known();
                }
                let files = sources.listing.map_or_else(Vec::new, |listing| {
                    completion::files(listing, &completion::resolve(&query, sources.inside))
                });
                let chats = (self.known.as_ref())
                    .map(|k| k.chats(&query, sources.now_ms))
                    .unwrap_or_default();
                references::after_files(files, chats)
            }
            Kind::Item => {
                if self.known.is_none() {
                    self.known = known();
                }
                (self.known.as_ref())
                    .map(|k| k.items(&query))
                    .unwrap_or_default()
            }
        };
        self.show((kind, query), entries);
    }

    /// Shows `entries` as the answer to `answered`.
    pub fn show(&mut self, answered: (Kind, String), entries: Vec<Entry>) {
        self.selected = self.selected.min(entries.len().saturating_sub(1));
        self.entries = entries;
        self.answered = Some(answered);
    }

    /// GitHub told of more pull requests and issues: joined to those
    /// showing without moving the row being chosen.
    pub fn github_told(&mut self) {
        let Some(query) = (self.trigger.as_ref())
            .filter(|t| t.kind == Kind::Item)
            .map(|t| t.query.clone())
        else {
            return;
        };
        let Some(known) = &self.known else { return };
        let found = known.items(&query);
        let entries = references::joined(&self.entries, found, &query, self.moved);
        self.show((Kind::Item, query), entries);
    }

    /// Moves the choice a row, round the ends.
    pub fn step(&mut self, down: bool) {
        let len = self.entries.len();
        if len == 0 {
            return;
        }
        self.selected = match (self.chosen(), down) {
            (None, true) => 0,
            (None, false) => len - 1,
            (Some(at), true) => (at + 1) % len,
            (Some(at), false) => (at + len - 1) % len,
        };
        self.moved = true;
    }

    /// Moves the choice a page, stopping at the ends.
    pub fn page(&mut self, down: bool) {
        let len = self.entries.len();
        if len == 0 {
            return;
        }
        self.selected = match down {
            true => (self.selected + ROWS).min(len - 1),
            false => self.selected.saturating_sub(ROWS),
        };
        self.moved = true;
    }

    /// Whether the selected choice is a command already typed in full, so
    /// Enter sends rather than chooses.
    pub fn typed_in_full(&self, text: &str, harness: Harness) -> bool {
        let (Some(trigger), Some(entry)) = (&self.trigger, self.entries.get(self.selected)) else {
            return false;
        };
        matches!(entry.choice, Choice::Command(_))
            && self.current()
            && text.get(trigger.range.clone()) == Some(entry.choice.insert("", harness).as_str())
    }

    /// The edit choosing the row `ix` makes to `text`: the range, what
    /// goes there and where the caret goes after; with `open`, a folder
    /// goes on to what it holds.
    pub fn accept(
        &self,
        ix: usize,
        text: &str,
        inside: &str,
        open: bool,
        harness: Harness,
    ) -> Option<(Range<usize>, String, usize)> {
        let trigger = self.trigger.as_ref().filter(|_| self.current())?;
        let entry = self.entries.get(ix)?;
        Some(entry.choice.accept(text, trigger, inside, open, harness))
    }

    /// How many rows the menu takes, its title included.
    pub fn height(&self) -> u16 {
        if !self.showing() {
            return 0;
        }
        let rows = self.lines().len().clamp(1, ROWS);
        rows as u16 + 1
    }

    /// Its rows: headings and entries, with the entry's index.
    fn lines(&self) -> Vec<(Option<usize>, String, String)> {
        let mut out = Vec::new();
        for (i, entry) in self.entries.iter().enumerate() {
            if let Some(h) = &entry.heading {
                out.push((None, h.text.clone(), String::new()));
            }
            let (name, about) = describe(&entry.choice);
            out.push((Some(i), name, about));
        }
        out
    }

    /// Draws the menu at the bottom of `area`, above the composer.
    pub fn render(&self, theme: &Theme, area: Rect, buf: &mut Buffer) {
        let height = self.height().min(area.height);
        if height == 0 || area.width < 4 {
            return;
        }
        let area = Rect::new(area.x, area.bottom() - height, area.width, height);
        Clear.render(area, buf);
        buf.set_style(area, theme.panel());
        let title = match self.kind() {
            Some(Kind::Command) => "Commands",
            Some(Kind::Mention) => "Files, chats and worktrees",
            Some(Kind::Item) => "Pull requests and issues",
            None => "",
        };
        let hint = "↑↓ move · Tab/Enter choose · Esc close";
        let line = Line::from(vec![
            Span::styled(format!(" {title} "), theme.strong()),
            Span::styled(hint, theme.faint()),
        ]);
        Paragraph::new(line).render(Rect { height: 1, ..area }, buf);
        let lines = self.lines();
        if lines.is_empty() {
            let empty = match self.kind() {
                Some(Kind::Command) => " No commands match",
                _ => " Nothing matches",
            };
            buf.set_stringn(
                area.x,
                area.y + 1,
                empty,
                usize::from(area.width),
                theme.muted(),
            );
            return;
        }
        let shown = usize::from(height - 1);
        let at = lines
            .iter()
            .position(|(i, ..)| *i == Some(self.selected))
            .unwrap_or(0);
        let first = at.saturating_sub(shown - 1);
        let chosen = self.chosen();
        for (y, (i, name, about)) in lines.iter().skip(first).take(shown).enumerate() {
            let row = Rect::new(area.x, area.y + 1 + y as u16, area.width, 1);
            let line = match i {
                None => Line::from(Span::styled(format!(" {name}"), theme.muted())),
                Some(i) => {
                    let lit = Some(*i) == chosen || (*i == self.selected && self.moved);
                    let mut spans = vec![
                        Span::styled(if lit { "› " } else { "  " }, theme.accent()),
                        Span::styled(name.clone(), theme.text()),
                    ];
                    if !about.is_empty() {
                        spans.push(Span::styled(format!("  {about}"), theme.faint()));
                    }
                    let line = Line::from(spans);
                    if lit {
                        line.style(theme.selected(true))
                    } else {
                        line
                    }
                }
            };
            Paragraph::new(line).render(row, buf);
        }
    }
}

/// A choice's name and what its row says beside it.
fn describe(choice: &Choice) -> (String, String) {
    match choice {
        Choice::Command(c) => {
            let mut about = c.description.clone().unwrap_or_default();
            if let Some(hint) = &c.argument_hint {
                about = format!("{hint}  {about}");
            }
            (format!("/{}", c.name), about)
        }
        Choice::File(path) => (path.clone(), String::new()),
        Choice::Reference(listed) => {
            let about = [listed.place.as_str(), listed.age.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            (listed.reference.name.clone(), about)
        }
    }
}

#[cfg(test)]
mod tests {
    use rampant_model::{CommandKind, CommandSource};

    use super::*;

    fn command(name: &str) -> AgentCommand {
        AgentCommand {
            kind: CommandKind::Command,
            name: name.into(),
            description: Some(format!("does {name}")),
            argument_hint: None,
            source: Some(CommandSource::User),
        }
    }

    fn sources<'a>(commands: &'a [AgentCommand], listing: Option<&'a Listing>) -> Sources<'a> {
        Sources {
            commands,
            listing,
            inside: "",
            now_ms: 0,
        }
    }

    #[test]
    fn a_slash_lists_commands_and_enter_chooses_one() {
        let commands = [command("review"), command("release")];
        let mut menu = Menu::default();
        let text = "/rev";
        let found = completion::trigger(text, 4..4);
        menu.follow(found, &sources(&commands, None), || None);
        assert!(menu.showing());
        assert_eq!(menu.chosen(), Some(0));
        let (range, insert, caret) = menu.accept(0, text, "", false, Harness::Claude).unwrap();
        assert_eq!((range, insert.as_str(), caret), (0..4, "/review ", 8));
        // Typed in full, Enter sends.
        let text = "/review";
        menu.follow(
            completion::trigger(text, 7..7),
            &sources(&commands, None),
            || None,
        );
        assert!(menu.typed_in_full(text, Harness::Claude));
    }

    #[test]
    fn an_at_lists_files_and_esc_keeps_it_closed_for_the_word() {
        let listing = Listing::new(vec!["src/main.rs".into(), "README.md".into()], Vec::new());
        let mut menu = Menu::default();
        let text = "see @main";
        let found = completion::trigger(text, 9..9);
        menu.follow(found.clone(), &sources(&[], Some(&listing)), || None);
        assert!(menu.showing());
        assert!(matches!(&menu.entries[0].choice, Choice::File(p) if p == "src/main.rs"));
        let (_, insert, _) = menu.accept(0, text, "", false, Harness::Claude).unwrap();
        assert_eq!(insert, "@src/main.rs ");
        menu.dismiss();
        menu.follow(found, &sources(&[], Some(&listing)), || None);
        assert!(!menu.showing());
        // Another word opens it again.
        menu.follow(None, &sources(&[], Some(&listing)), || None);
        let text = "@READ";
        menu.follow(
            completion::trigger(text, 5..5),
            &sources(&[], Some(&listing)),
            || None,
        );
        assert!(menu.showing());
    }

    #[test]
    fn moving_goes_round_the_ends() {
        let commands = [command("a1"), command("a2"), command("a3")];
        let mut menu = Menu::default();
        menu.follow(
            completion::trigger("/a", 2..2),
            &sources(&commands, None),
            || None,
        );
        menu.step(false);
        assert_eq!(menu.selected, 2);
        menu.step(true);
        assert_eq!(menu.selected, 0);
        menu.page(true);
        assert_eq!(menu.selected, 2);
    }

    #[test]
    fn a_hash_chooses_nothing_until_a_row_is_moved_to() {
        let mut menu = Menu::default();
        menu.follow(
            completion::trigger("#12", 3..3),
            &sources(&[], None),
            || None,
        );
        assert!(!menu.showing(), "no matches for a # doesn't show");
        assert_eq!(menu.chosen(), None);
    }
}
