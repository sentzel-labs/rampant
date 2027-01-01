//! The command palette (`command-palette`, ⌃F `:`): every command with
//! the keys that run it now, to run one by name ([`specs`]). Also [`keys`], the searchable list of
//! every key that `show-keys` opens.
//!
//! While nothing is typed, the commands last run from here come first,
//! then each group's under its name; Tab lists them by menu
//! instead (File, View, Session…), which the TUI has no bar for.
//! Typed, the matches come flat, best first, by title, config name or
//! keywords. The footer line names the selected command as the config
//! file does.
//!
//! Choosing one closes the palette and runs the command as its key would
//! ([`Ui::Command`]): one the TUI doesn't have yet says so.

pub mod available;
pub mod checks;
pub mod keys;
pub mod specs;
pub mod watches;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use rampant_keymap::{Bound, Cmd, Keymap};
use rampant_model::config::Popup;
use rampant_model::config::keys::display_key;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome, ranked};
use crate::views::{Ctx, Key, Out, Ui, View};
use specs::{GROUPS, Group, MENUS, SPECS};

/// How many commands the palette remembers.
pub const RECENT: usize = 5;

/// The commands last run from the palette, by config name, the latest
/// first; the app keeps them between palettes.
#[derive(Clone, Debug, Default)]
pub struct Recent(Rc<RefCell<Vec<String>>>);

impl Recent {
    pub fn names(&self) -> Vec<String> {
        self.0.borrow().clone()
    }

    /// Puts `name` first, keeping [`RECENT`].
    pub fn remember(&self, name: &str) {
        let mut names = self.0.borrow_mut();
        names.retain(|n| n != name);
        names.insert(0, name.to_owned());
        names.truncate(RECENT);
    }
}

/// What a toggle command does now, which its title says, and which
/// commands can't run now and why ([`available`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub sidebar_hidden: bool,
    pub blocked: Vec<(Cmd, String)>,
    /// The worktree "Evaluate worktree" judges, and its label; `None`
    /// outside a worktree other than a main checkout.
    pub worktree: Option<(rampant_protocol::WorktreeRef, String)>,
}

impl State {
    /// The state of `app` now.
    pub fn of(app: &crate::app::App) -> Self {
        let blocked = (SPECS.iter())
            .filter_map(|spec| Cmd::from_name(spec.name))
            .filter_map(|cmd| Some((cmd, available::blocked(app, cmd)?)))
            .collect();
        let worktree = app
            .worktree_target()
            .filter(|w| (app.sidebar.model.worktree(w)).is_some_and(|(_, group)| !group.main));
        Self {
            sidebar_hidden: !app.sidebar_shown,
            blocked,
            worktree: worktree.map(|w| {
                let label = crate::worktree::label(&app.sidebar.model, &w);
                (w, label)
            }),
        }
    }

    fn why(&self, cmd: Cmd) -> Option<String> {
        (self.blocked.iter())
            .find(|(c, _)| *c == cmd)
            .map(|(_, why)| why.clone())
    }
}

/// What choosing an entry runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    Cmd(Cmd),
    /// A popup no key calls without arguments, by name.
    Popup(String),
    /// Lists the profile's watches ([`watches`]).
    Watches,
    /// Lists the chats whose checks need you and the quarantined tests
    /// ([`checks`]).
    Checks,
    /// The worktrees waiting for review ([`crate::review`]).
    Review,
    /// The corrections repeated across sessions, looked for again
    /// ([`crate::review`]).
    SuggestRules,
    /// Starts an independent evaluator of the worktree
    /// ([`rampant_protocol::Action::EvaluateWorktree`]).
    Evaluate(rampant_protocol::WorktreeRef, String),
}

/// A command the palette lists, before it is laid out.
#[derive(Clone, Debug)]
struct Item {
    /// Its name in the config file; a popup's is `popup <name>`.
    name: String,
    title: String,
    group: Group,
    keywords: String,
    run: Run,
    keys: Vec<String>,
    /// Why it can't run now, if it can't.
    dim: Option<String>,
}

/// How the keys of `bound` show: those after the prefix first, as the
/// TUI gets them wherever the terminal is, then the direct ones; two at
/// most.
pub fn keycaps(keymap: &Keymap, bound: &[Bound]) -> Vec<String> {
    let prefix = keymap.prefix_label();
    let after = (bound.iter().filter(|b| !b.direct))
        .filter(|_| !prefix.is_empty())
        .map(|b| format!("{prefix} {}", display_key(&b.key)));
    let direct = (bound.iter().filter(|b| b.direct)).map(|b| display_key(&b.key));
    let mut keys: Vec<String> = Vec::new();
    for key in after.chain(direct) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.truncate(2);
    keys
}

/// Every command to list: each of [`SPECS`], then the popups and the
/// scripts, with their keys now.
fn items(keymap: &Keymap, popups: &BTreeMap<String, Popup>, state: &State) -> Vec<Item> {
    let commands = SPECS.iter().filter_map(|spec| {
        let cmd = Cmd::from_name(spec.name)?;
        let on = match spec.name {
            "toggle-sidebar" => state.sidebar_hidden,
            _ => false,
        };
        let title = match spec.on_title {
            Some(title) if on => title,
            _ => spec.title,
        };
        Some(Item {
            name: spec.name.to_owned(),
            title: title.to_owned(),
            group: spec.group,
            keywords: spec.keywords.to_owned(),
            run: Run::Cmd(cmd),
            keys: keycaps(keymap, &keymap.bound_to(cmd)),
            dim: state.why(cmd),
        })
    });
    let popups = popups.iter().map(|(name, popup)| {
        let call = (keymap.calls.iter()).position(|c| c.name == *name && c.args.is_empty());
        let run = match call.and_then(|n| u16::try_from(n).ok()) {
            Some(n) => Run::Cmd(Cmd::Popup(n)),
            None => Run::Popup(name.clone()),
        };
        Item {
            name: format!("popup {name}"),
            title: popup.title.clone().unwrap_or_else(|| name.clone()),
            group: Group::Popups,
            keywords: format!("popup {name}"),
            dim: None,
            run,
            keys: keycaps(keymap, &keymap.bound_to_popup(name)),
        }
    });
    let scripts = keymap
        .scripts
        .iter()
        .enumerate()
        .map(|(i, (name, script))| Item {
            name: format!("script {name}"),
            title: script.title.clone(),
            group: Group::Scripts,
            keywords: "script".to_owned(),
            run: Run::Cmd(Cmd::Script(i)),
            keys: keycaps(keymap, &keymap.bound_to(Cmd::Script(i))),
            dim: None,
        });
    // The profile's watches, which no key opens.
    let watches = Item {
        name: "watches".to_owned(),
        title: "Watches…".to_owned(),
        group: Group::Agents,
        keywords: "background checks monitor search paused alerts".to_owned(),
        run: Run::Watches,
        keys: Vec::new(),
        dim: None,
    };
    let checks = Item {
        name: "checks".to_owned(),
        title: "Checks…".to_owned(),
        group: Group::Agents,
        keywords: "check ladder rounds needs human retry dismiss flaky quarantine release tests"
            .to_owned(),
        run: Run::Checks,
        keys: Vec::new(),
        dim: None,
    };
    let review = Item {
        name: "review".to_owned(),
        title: "Review…".to_owned(),
        group: Group::Agents,
        keywords: "review queue evidence approve reject merge signals checks".to_owned(),
        run: Run::Review,
        keys: Vec::new(),
        dim: None,
    };
    let suggest_rules = Item {
        name: "suggest-rules".to_owned(),
        title: "Suggest rules from repeated corrections…".to_owned(),
        group: Group::Agents,
        keywords: "corrections rules lint test history repeated".to_owned(),
        run: Run::SuggestRules,
        keys: Vec::new(),
        dim: None,
    };
    let evaluate = Item {
        name: "evaluate-worktree".to_owned(),
        title: "Evaluate worktree".to_owned(),
        group: Group::Worktrees,
        keywords: "review evaluator grade judge verdict independent agent check change".to_owned(),
        dim: match &state.worktree {
            Some(_) => None,
            None => Some("Not in a worktree with a base.".to_owned()),
        },
        run: match &state.worktree {
            Some((w, label)) => Run::Evaluate(w.clone(), label.clone()),
            None => Run::Checks,
        },
        keys: Vec::new(),
    };
    (commands
        .chain([watches, checks, review, suggest_rules, evaluate])
        .chain(popups)
        .chain(scripts))
    .collect()
}

/// How the palette lists the commands while nothing is typed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum By {
    /// The palette's groups, the recent commands first.
    #[default]
    Group,
    /// By menu, as a menu bar would list them.
    Menu,
}

pub struct Palette {
    items: Vec<Item>,
    list: FuzzyList<usize>,
    recent: Recent,
    by: By,
    /// The watches' fetch, for how many are paused beside "Watches…".
    watches: (
        Option<rampant_protocol::FetchReq>,
        Option<rampant_protocol::FetchId>,
    ),
}

impl Palette {
    pub fn new(
        keymap: &Keymap,
        popups: &BTreeMap<String, Popup>,
        recent: Recent,
        state: State,
    ) -> Self {
        let mut palette = Self {
            items: items(keymap, popups, &state),
            list: FuzzyList::new("› ", "Run a command…").filter(Filter::AsGiven),
            recent,
            by: By::Group,
            watches: (None, None),
        };
        palette.fill();
        palette
    }

    /// The list's entries for the query and the grouping as they are.
    fn fill(&mut self) {
        let entry = |at: usize, group: &str, title: Option<&str>| {
            let item = &self.items[at];
            let keywords = format!("{} {}", item.name, item.keywords);
            Entry::new(at, title.unwrap_or(&item.title))
                .group(group)
                .keywords(keywords)
                .keys(item.keys.clone())
                .dim(item.dim.clone())
        };
        let typed = !self.list.query().trim().is_empty();
        let mut entries = Vec::new();
        match self.by {
            _ if typed => {
                entries.extend((0..self.items.len()).map(|at| {
                    let mut e = entry(at, self.items[at].group.label(), None);
                    if let Some(menu) = menu_of(&self.items[at].name) {
                        e.keywords.push(' ');
                        e.keywords.push_str(menu);
                    }
                    e
                }));
            }
            By::Group => {
                let recent: Vec<usize> = (self.recent.names().iter())
                    .filter_map(|name| self.items.iter().position(|i| i.name == *name))
                    .collect();
                entries.extend(recent.iter().map(|at| entry(*at, "Recent", None)));
                for group in GROUPS {
                    entries.extend(
                        (0..self.items.len())
                            .filter(|at| self.items[*at].group == group && !recent.contains(at))
                            .map(|at| entry(at, group.label(), None)),
                    );
                }
            }
            By::Menu => {
                let mut listed = Vec::new();
                for (menu, commands) in MENUS {
                    for (title, name) in *commands {
                        if let Some(at) = self.items.iter().position(|i| i.name == *name) {
                            entries.push(entry(at, menu, Some(title)));
                            listed.push(at);
                        }
                    }
                }
                entries.extend(
                    (0..self.items.len())
                        .filter(|at| !listed.contains(at))
                        .map(|at| entry(at, "Not in a menu", None)),
                );
            }
        }
        if typed {
            entries = self.rank(entries);
        }
        self.list.set_entries(entries);
        self.describe();
    }

    /// `entries` that match the query, best first by title, then config
    /// name, keywords and menu; the command the query names exactly
    /// first of all, those that can't run last.
    fn rank(&self, entries: Vec<Entry<usize>>) -> Vec<Entry<usize>> {
        let query = self.list.query().trim().to_owned();
        let mut ranked = ranked(
            &query,
            entries,
            usize::MAX,
            |e| vec![e.text.as_str(), e.keywords.as_str()],
            |_| None,
        );
        ranked.sort_by_key(|e| (self.items[e.value].name != query, e.dim.is_some()));
        ranked
    }

    /// The status line: the selected command's config name, and what Tab
    /// does.
    fn describe(&mut self) {
        let by = match self.by {
            By::Group => "Tab: by menu",
            By::Menu => "Tab: by group",
        };
        let name = (self.list.selected()).map(|at| self.items[*at].name.as_str());
        self.list.status = Some(match name {
            Some(name) => format!("{name} · {by}"),
            None => by.to_owned(),
        });
    }

    /// The query, for tests.
    #[cfg(test)]
    fn list(&self) -> &FuzzyList<usize> {
        &self.list
    }
}

/// The menu that lists the command `name`, if one does.
fn menu_of(name: &str) -> Option<&'static str> {
    (MENUS.iter())
        .find(|(_, commands)| commands.iter().any(|(_, n)| *n == name))
        .map(|(menu, _)| *menu)
}

impl View for Palette {
    fn title(&self, _: &Ctx) -> String {
        "Commands".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.styles, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        // How many watches are paused shows beside "Watches…".
        let req = watches::request(ctx);
        self.watches = (Some(req.clone()), None);
        out.fetch(req);
    }

    fn fetch_sent(&mut self, id: rampant_protocol::FetchId, req: &rampant_protocol::FetchReq) {
        if self.watches.0.as_ref() == Some(req) {
            self.watches = (None, Some(id));
        }
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: rampant_protocol::FetchId,
        body: &Result<rampant_protocol::FetchBody, rampant_protocol::FetchError>,
        _: &mut Out,
    ) {
        if self.watches.1 != Some(id) {
            return;
        }
        self.watches.1 = None;
        let Ok(rampant_protocol::FetchBody::Watches { watches }) = body else {
            return;
        };
        let paused = watches::paused(watches);
        if let Some(item) = self.items.iter_mut().find(|i| i.run == Run::Watches) {
            item.keys = (paused > 0)
                .then(|| format!("{paused} paused"))
                .into_iter()
                .collect();
        }
        let kept = self.list.selected().copied();
        self.fill();
        if let Some(kept) = kept {
            self.list.select_where(|at| *at == kept);
        }
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                let Some(at) = self.list.selected().copied() else {
                    return true;
                };
                let item = &self.items[at];
                // One that can't run says why, the palette left open.
                if let Some(why) = &item.dim {
                    out.message(crate::status::Tone::Plain, why.clone());
                    return true;
                }
                self.recent.remember(&item.name);
                out.ui(Ui::Close);
                match item.run.clone() {
                    Run::Cmd(cmd) => out.ui(Ui::Command(cmd)),
                    Run::Popup(name) => {
                        out.ui(Ui::Shell(crate::shell::Pick::Popup(name, String::new())))
                    }
                    Run::Watches => out.ui(Ui::Overlay(Box::new(watches::Watches::new()))),
                    Run::Checks => out.ui(Ui::Overlay(Box::new(checks::Checks::new()))),
                    Run::Review => out.ui(Ui::Overlay(crate::review::open())),
                    Run::SuggestRules => out.ui(Ui::Overlay(crate::review::suggest_rules())),
                    Run::Evaluate(worktree, label) => {
                        out.message(
                            crate::status::Tone::Plain,
                            format!("Starting an evaluator of {label}…"),
                        );
                        out.act(rampant_protocol::Action::EvaluateWorktree { worktree });
                    }
                }
            }
            Outcome::Complete if self.list.query().trim().is_empty() => {
                self.by = match self.by {
                    By::Group => By::Menu,
                    By::Menu => By::Group,
                };
                self.fill();
            }
            Outcome::Typed => {
                let query = self.list.query().to_owned();
                self.fill();
                debug_assert_eq!(self.list.query(), query);
            }
            Outcome::Moved | Outcome::Complete => self.describe(),
            Outcome::Ignored => return false,
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        self.fill();
        true
    }

    fn command(&mut self, _: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        // Its own key again closes it.
        if cmd == Cmd::CommandPalette {
            out.ui(Ui::Close);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::list::Shown;
    use crate::pickers::list::tests::{p, type_in};

    fn palette() -> Palette {
        Palette::new(
            &Keymap::default(),
            &BTreeMap::new(),
            Recent::default(),
            State::default(),
        )
    }

    fn texts(list: &FuzzyList<usize>) -> Vec<String> {
        (list.shown().iter())
            .map(|l| match l {
                Shown::Header(h) => format!("# {h}"),
                Shown::Entry { at, .. } => list.entries()[*at].text.clone(),
            })
            .collect()
    }

    #[test]
    fn every_command_is_listed_unless_left_out() {
        let names: Vec<&str> = SPECS.iter().map(|s| s.name).collect();
        for name in rampant_model::config::keys::COMMAND_NAMES {
            let numbered = |prefix: &str| {
                name.strip_prefix(prefix)
                    .is_some_and(|n| n.parse::<u8>().is_ok())
            };
            let unlisted = specs::UNLISTED.iter().any(|(n, _)| n == name)
                || numbered("tab-")
                || numbered("line-");
            assert!(names.contains(name) || unlisted, "{name}");
            assert!(Cmd::from_name(name).is_some(), "{name}");
        }
        for spec in SPECS {
            assert!(
                rampant_model::config::keys::COMMAND_NAMES.contains(&spec.name),
                "{}",
                spec.name
            );
        }
        for (_, commands) in MENUS {
            for (_, name) in *commands {
                assert!(Cmd::from_name(name).is_some(), "{name}");
            }
        }
    }

    #[test]
    fn nothing_typed_lists_the_groups_in_order() {
        let palette = palette();
        let headers: Vec<String> = texts(palette.list())
            .into_iter()
            .filter(|t| t.starts_with('#'))
            .collect();
        assert_eq!(
            headers,
            [
                "# Windows",
                "# Panes",
                "# Agents",
                "# Worktrees",
                "# View",
                "# App"
            ]
        );
    }

    #[test]
    fn typing_finds_by_title_name_and_keywords() {
        let mut palette = palette();
        type_in(&mut palette.list, "tog side");
        palette.fill();
        let first = texts(palette.list())[0].clone();
        assert_eq!(first, "Hide sidebar");
        palette.list.set_query("show-keys");
        palette.fill();
        assert_eq!(
            palette
                .list
                .selected()
                .map(|at| palette.items[*at].name.as_str()),
            Some("show-keys")
        );
        assert!(
            (palette.list.status.as_deref()).is_some_and(|s| s.starts_with("show-keys")),
            "{:?}",
            palette.list.status
        );
    }

    #[test]
    fn evaluate_worktree_runs_in_a_worktree_only() {
        let item = |state: State| {
            let p = Palette::new(
                &Keymap::default(),
                &BTreeMap::new(),
                Recent::default(),
                state,
            );
            (p.items.iter())
                .find(|i| i.name == "evaluate-worktree")
                .cloned()
                .unwrap()
        };
        assert!(item(State::default()).dim.is_some());
        let w = rampant_protocol::WorktreeRef {
            project: rampant_protocol::ProjectId("p".into()),
            path: "/r__worktrees/one".into(),
        };
        let found = item(State {
            worktree: Some((w.clone(), "one".into())),
            ..State::default()
        });
        assert!(found.dim.is_none());
        assert_eq!(found.run, Run::Evaluate(w, "one".into()));
    }

    #[test]
    fn its_keys_show_the_prefix_first() {
        let palette = palette();
        let item = (palette.items.iter())
            .find(|i| i.name == "search-files")
            .unwrap();
        assert_eq!(
            item.keys[0],
            format!("{} /", Keymap::default().prefix_label())
        );
    }

    #[test]
    fn tab_lists_by_menu() {
        let mut palette = palette();
        let ctx_free = |palette: &mut Palette| {
            let outcome = palette.list.key(&p("tab"));
            assert_eq!(outcome, Outcome::Complete);
            palette.by = By::Menu;
            palette.fill();
        };
        ctx_free(&mut palette);
        let lines = texts(palette.list());
        assert_eq!(lines[0], "# Rampant");
        assert!(lines.contains(&"# Session".to_owned()), "{lines:?}");
        assert!(
            lines.contains(&"Search Past Sessions…".to_owned()),
            "{lines:?}"
        );
    }

    #[test]
    fn recent_commands_come_first() {
        let recent = Recent::default();
        recent.remember("open-file");
        recent.remember("toggle-sidebar");
        let palette = Palette::new(
            &Keymap::default(),
            &BTreeMap::new(),
            recent,
            State {
                sidebar_hidden: true,
                ..State::default()
            },
        );
        let lines = texts(palette.list());
        assert_eq!(lines[..3], ["# Recent", "Show sidebar", "Open file…"]);
    }

    mod in_the_app {
        use crossterm::event::{KeyCode, KeyModifiers};

        use crate::app::App;
        use crate::pickers::testing::{press, type_text};

        fn open_palette(app: &mut App) {
            press(app, KeyCode::Char('f'), KeyModifiers::CONTROL);
            press(app, KeyCode::Char(':'), KeyModifiers::SHIFT);
            assert!(app.overlay.is_some());
        }

        #[test]
        fn a_command_chosen_runs_as_its_key_would() {
            let mut app = crate::app::tests::connected(crate::app::tests::rows());
            open_palette(&mut app);
            let text = crate::screen(&app, 120, 30);
            assert!(text.contains("Commands"), "{text}");
            assert!(text.contains("Windows"), "{text}");
            type_text(&mut app, "hide sideb");
            let text = crate::screen(&app, 120, 30);
            assert!(text.contains("› Hide sidebar"), "{text}");
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            assert!(app.overlay.is_none());
            assert!(!app.sidebar_shown);
            // It is remembered, and titled by what it does now.
            open_palette(&mut app);
            let text = crate::screen(&app, 120, 30);
            assert!(text.contains("Recent"), "{text}");
            assert!(text.contains("› Show sidebar"), "{text}");
            press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            assert!(app.overlay.is_none());
        }

        #[test]
        fn a_terminal_command_with_no_terminal_says_what_to_do() {
            let mut app = crate::app::tests::connected(crate::app::tests::rows());
            open_palette(&mut app);
            type_text(&mut app, "terminal-add-to-chat");
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            let message = app.messages.current().map(|m| m.text.clone());
            assert_eq!(message.as_deref(), Some("Show a terminal first"));
        }

        #[test]
        fn show_keys_lists_every_key() {
            let mut app = crate::app::tests::connected(crate::app::tests::rows());
            open_palette(&mut app);
            type_text(&mut app, "show-keys");
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            let text = crate::screen(&app, 140, 40);
            assert!(text.contains("Keys"), "{text}");
            assert!(text.contains("split right / down"), "{text}");
        }
    }
}
