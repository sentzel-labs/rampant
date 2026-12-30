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
    list: FuzzyList<Item>,
}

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

impl Chooser {
    /// The chooser over `model`, `current` selected if it lists it.
    pub fn new(model: &SidebarModel, current: Option<&Item>) -> Self {
        let mut list = FuzzyList::new("› ", "Choose a window…");
        list.set_entries(entries(model));
        list.empty = "No worktrees or agents".into();
        if let Some(current) = current {
            list.select_where(|item| item == current);
        }
        Self { list }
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
                if let Some(item) = self.list.selected().cloned() {
                    out.ui(Ui::Close);
                    out.ui(Ui::Select(item));
                    out.ui(Ui::FocusMain);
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
        self.list.update_entries(entries(ctx.sidebar));
    }

    fn command(&mut self, _: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        if cmd == Cmd::ChooseWindow {
            out.ui(Ui::Close);
            return true;
        }
        false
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
}
