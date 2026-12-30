//! The window chooser (`choose-window`, ⌃F w), as tmux's choose-tree: every
//! project's worktrees with their agents and shells, to jump to one. The
//! desktop app lists each worktree's tabs; the TUI shows one thing at a
//! time, so it lists what the sidebar does, wherever it is folded.

use rampant_keymap::Cmd;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::list::{Entry, FuzzyList, Outcome};
use crate::sidebar::{Item, SidebarModel};
use crate::views::{Ctx, Key, Out, Ui, View};
use rampant_view::sidebar::model::AgentRow;

pub struct Chooser {
    list: FuzzyList<Choice>,
    /// Listing every profile's windows, after the profile shown's.
    everywhere: bool,
    /// Every profile's model, as the chooser opened.
    all: SidebarModel,
}

/// What the chooser lists by: the profile's ID with each window.
type Choice = (Option<String>, Item);

fn session(s: &AgentRow, group: &str, place: &str) -> Entry<Item> {
    let (glyph, state) = crate::sidebar::agent_state(s);
    let detail = format!("{} · {state} · {place}", s.harness.display_name());
    Entry::new(Item::Session(s.id), format!("{glyph} {}", s.title))
        .detail(detail)
        .group(group)
}

/// Every worktree, agent and shell of `model`, under its project's name.
pub fn entries(model: &SidebarModel) -> Vec<Entry<Item>> {
    let mut out = Vec::new();
    for p in &model.projects {
        for w in &p.worktrees {
            let kind = if w.main { "main checkout" } else { "worktree" };
            let at = crate::sidebar::worktree_at(p, w);
            out.push(
                Entry::new(Item::Worktree(at), format!("▸ {}", w.label))
                    .detail(kind)
                    .keywords(&w.path)
                    .group(&p.name),
            );
            for s in &w.agents {
                out.push(session(s, &p.name, &w.label));
            }
            for sh in &w.shells {
                out.push(
                    Entry::new(Item::Shell(sh.id), format!("$ {}", sh.name()))
                        .detail(format!("shell · {}", w.label))
                        .group(&p.name),
                );
            }
        }
        for s in &p.loose {
            out.push(session(s, &p.name, &p.name));
        }
    }
    for s in &model.other {
        out.push(session(s, "Other", "outside every project"));
    }
    out
}

/// The profile shown's windows, then with `everywhere` each other
/// profile's in config order, under its project's name and the profile's.
fn listed(ctx_model: &SidebarModel, all: &SidebarModel, everywhere: bool) -> Vec<Entry<Choice>> {
    let mine = |e: Entry<Item>| with(e, None, None);
    let mut out: Vec<Entry<Choice>> = entries(ctx_model).into_iter().map(mine).collect();
    if !everywhere {
        return out;
    }
    let shown = ctx_model.scope.as_deref();
    for profile in all.profiles.iter().filter(|p| Some(p.id.as_str()) != shown) {
        let theirs = all.scoped_with(&profile.id, None);
        let id = profile.id.clone();
        out.extend(
            (entries(&theirs).into_iter())
                .filter(|e| e.group.as_deref() != Some("Other"))
                .map(|e| with(e, Some(id.clone()), Some(&profile.label))),
        );
    }
    out
}

/// `e`, of `profile` if another's, its heading naming that profile.
fn with(e: Entry<Item>, profile: Option<String>, label: Option<&str>) -> Entry<Choice> {
    let group = match (&e.group, label) {
        (Some(group), Some(label)) => Some(format!("{group} · {label}")),
        (group, _) => group.clone(),
    };
    Entry {
        value: (profile, e.value),
        text: e.text,
        detail: e.detail,
        keywords: e.keywords,
        group,
        keys: e.keys,
        dim: e.dim,
        hits: e.hits,
    }
}

impl Chooser {
    /// The chooser over `model`, `current` selected if it lists it; `all`
    /// is every profile's, which a second press lists.
    pub fn new(model: &SidebarModel, all: &SidebarModel, current: Option<&Item>) -> Self {
        let mut list = FuzzyList::new("› ", "Choose a window…");
        list.set_entries(listed(model, all, false));
        list.empty = "No worktrees or agents".into();
        if let Some(current) = current {
            list.select_where(|(_, item)| item == current);
        }
        Self {
            list,
            everywhere: false,
            all: all.clone(),
        }
    }

    fn refill(&mut self, ctx: &Ctx) {
        let kept = self.list.selected().cloned();
        self.list
            .update_entries(listed(ctx.sidebar, &self.all, self.everywhere));
        if let Some(kept) = kept {
            self.list.select_where(|c| *c == kept);
        }
        self.list.status = self
            .everywhere
            .then(|| "Every profile's · press again for this one's".to_owned());
    }
}

impl View for Chooser {
    fn title(&self, _: &Ctx) -> String {
        "Choose a window".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                match self.list.selected().cloned() {
                    Some((None, item)) => {
                        out.ui(Ui::Close);
                        out.ui(Ui::Select(item));
                        out.ui(Ui::FocusMain);
                    }
                    // Another profile's: it becomes the active one first.
                    Some((Some(profile), item)) => {
                        out.ui(Ui::Close);
                        out.ui(Ui::Shell(crate::shell::Pick::JumpTo(profile, item)));
                    }
                    None => {}
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }

    fn changed(&mut self, ctx: &Ctx, _: &[rampant_protocol::Topic], _: &mut Out) {
        self.refill(ctx);
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        if cmd != Cmd::ChooseWindow {
            return false;
        }
        // Pressed again, it lists every profile's windows, and back;
        // without profiles, it closes.
        match self.all.multi() {
            true => {
                self.everywhere = !self.everywhere;
                self.refill(ctx);
            }
            false => out.ui(Ui::Close),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::pickers::testing::{press, type_text};
    use crate::sidebar::Item;
    use crate::testing::sid;
    use crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn it_lists_the_tree_and_jumps_to_what_is_chosen() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Char('w'), KeyModifiers::NONE);
        let text = crate::screen(&app, 120, 30);
        assert!(text.contains("Choose a window"), "{text}");
        assert!(text.contains("▸ main  main checkout"), "{text}");
        assert!(text.contains("write docs  Claude Code · working"), "{text}");
        type_text(&mut app, "docs");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.overlay.is_none());
        assert_eq!(app.opened, Some(Item::Session(sid(2))));
        assert_eq!(app.focus, crate::app::Focus::Main);
    }

    #[test]
    fn a_second_press_lists_every_profile_s_windows_and_opens_one_there() {
        use rampant_protocol::{Action, ProfileRow, Row};
        let mut rows = crate::app::tests::rows();
        rows.push(crate::testing::project("p2", "beta"));
        rows.push(crate::testing::worktree("p2", "/b", Some("main"), true));
        rows.push(crate::testing::session(
            7,
            Some(("p2", "/b")),
            "elsewhere work",
            rampant_protocol::SessionStatus::Idle {},
        ));
        for row in &mut rows {
            if let Row::Project(p) = row {
                p.profile = Some(if p.id.0 == "p2" { "work" } else { "home" }.into());
            }
        }
        let profile = |id: &str, label: &str| ProfileRow {
            id: id.into(),
            label: label.into(),
            color: "#888888".into(),
            roots: Vec::new(),
            default: false,
            harnesses: Vec::new(),
        };
        let mut app = crate::app::tests::connected(rows);
        app.sidebar.all = app.sidebar.model.clone();
        app.sidebar.all.profiles = vec![profile("home", "Home"), profile("work", "Work")];
        app.sidebar.model = app.sidebar.all.scoped_with("home", None);
        let mut h = crate::worktree::tests::Harness::of_app(app);
        h.command(rampant_keymap::Cmd::ChooseWindow);
        h.command(rampant_keymap::Cmd::ChooseWindow);
        let text = h.screen();
        assert!(text.contains("beta · Work"), "{text}");
        assert!(text.contains("Every profile"), "{text}");
        // The profile shown's come first; another's after them.
        h.typed("elsewhere");
        h.key(KeyCode::Down, KeyModifiers::NONE);
        h.enter();
        // It switches to that profile, then opens the chat there.
        assert!(h.app.overlay.is_none());
        assert_eq!(
            h.app.sidebar.jump,
            Some(("work".into(), Item::Session(sid(7))))
        );
        assert!(
            h.acts.iter().any(
                |(_, a)| matches!(a, Action::SetActiveProfile { profile } if profile == "work")
            )
        );
    }
}
