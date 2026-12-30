//! The project switcher (`switch-project`, ⌃F ⌃J) and `last-project`
//! (⌃F ⌃L): back to where the user was in a project, by the visits the
//! desktop app keeps in the workspace's `ui_state`
//! ([`rampant_view::visits`]): the latest visited first, the one shown now
//! last.
//!
//! Where a project is gone back to: the worktree or the agent or shell the
//! visit names, if the sidebar still lists it; else the project's first
//! agent; else its main checkout.

use rampant_client::WorkspaceView;
use rampant_keymap::Cmd;
use rampant_protocol::ProjectId;
use rampant_view::visits::Visits;
use rampant_view::workspace::Selection;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::list::{Entry, FuzzyList, Outcome};
use crate::sidebar::{Item, SidebarModel};
use crate::views::{Ctx, Key, Out, Ui, View};

/// The visits the workspace's blob holds.
pub fn visits(workspace: Option<&WorkspaceView>) -> Visits {
    Visits::parse(workspace.and_then(WorkspaceView::as_deref))
}

/// The project `item` is in, if it is in one.
pub fn project_of(model: &SidebarModel, item: &Item) -> Option<ProjectId> {
    match item {
        Item::Project(id) => Some(id.clone()),
        Item::Worktree(at) => Some(at.project.clone()),
        Item::Session(id) => {
            let entry = model.agent(*id)?;
            if let Some(at) = &entry.worktree {
                return Some(at.project.clone());
            }
            (model.projects.iter())
                .find(|p| p.loose.iter().any(|s| s.id == *id))
                .map(|p| p.id.clone())
        }
        Item::Shell(id) => model.any_shell(*id).map(|s| s.worktree.project.clone()),
        Item::Other => None,
    }
}

/// The projects, the latest visited first, then the rest in the
/// sidebar's order; `here` last.
pub fn order(model: &SidebarModel, visits: &Visits, here: Option<&ProjectId>) -> Vec<ProjectId> {
    let mut ids: Vec<(usize, &ProjectId)> =
        model.projects.iter().map(|p| &p.id).enumerate().collect();
    ids.sort_by_key(|(at, id)| {
        let visited = visits.get(id).map(|v| v.at_ms);
        (Some(*id) == here, std::cmp::Reverse(visited), *at)
    });
    ids.into_iter().map(|(_, id)| id.clone()).collect()
}

/// Where going back to `project` goes: see the [module](self).
pub fn destination(model: &SidebarModel, visits: &Visits, project: &ProjectId) -> Option<Item> {
    let entry = crate::sidebar::project(model, project)?;
    if let Some(visit) = visits.get(project) {
        match visit.shows {
            Some(Selection::Agent(id)) if model.agent(id).is_some() => {
                return Some(Item::Session(id));
            }
            Some(Selection::Terminal(id)) if model.any_shell(id).is_some() => {
                return Some(Item::Shell(id));
            }
            _ => {}
        }
        if let Some(path) = &visit.worktree
            && let Some(w) = entry.worktrees.iter().find(|w| w.path == *path)
        {
            return Some(Item::Worktree(crate::sidebar::worktree_at(entry, w)));
        }
    }
    let sessions = (entry.worktrees.iter()).flat_map(|w| &w.agents);
    if let Some(s) = sessions.chain(&entry.loose).next() {
        return Some(Item::Session(s.id));
    }
    (entry.worktrees.first())
        .map(|w| Item::Worktree(crate::sidebar::worktree_at(entry, w)))
        .or(Some(Item::Project(project.clone())))
}

/// How long ago `at_ms` was, briefly.
pub fn ago(now_ms: i64, at_ms: i64) -> String {
    let s = (now_ms - at_ms).max(0) / 1000;
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", s / 60),
        3600..86_400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub struct Switcher {
    list: FuzzyList<ProjectId>,
    visits: Visits,
}

impl Switcher {
    pub fn new(
        model: &SidebarModel,
        workspace: Option<&WorkspaceView>,
        here: Option<&ProjectId>,
    ) -> Self {
        let visits = visits(workspace);
        let now = now_ms();
        let entries = (order(model, &visits, here).into_iter())
            .filter_map(|id| {
                let p = crate::sidebar::project(model, &id)?;
                let when = match visits.get(&id) {
                    _ if Some(&id) == here => "here now".to_owned(),
                    Some(v) => ago(now, v.at_ms),
                    None => "not visited".to_owned(),
                };
                let agents: usize =
                    (p.worktrees.iter().map(|w| w.agents.len())).sum::<usize>() + p.loose.len();
                let detail = match agents {
                    0 => when,
                    1 => format!("{when} · 1 agent"),
                    n => format!("{when} · {n} agents"),
                };
                Some(Entry::new(id, &p.name).detail(detail).keywords(&p.root))
            })
            .collect();
        let mut list = FuzzyList::new("› ", "Switch to a project…").ungrouped();
        list.set_entries(entries);
        list.empty = "No projects".into();
        Self { list, visits }
    }
}

impl View for Switcher {
    fn title(&self, _: &Ctx) -> String {
        "Switch project".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(id) = self.list.selected()
                    && let Some(item) = destination(ctx.sidebar, &self.visits, id)
                {
                    out.ui(Ui::Close);
                    out.ui(Ui::Select(item));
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

    fn command(&mut self, _: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        // Pressed again, it goes to the next project, as ⌘⇥ does.
        if cmd == Cmd::SwitchProject {
            self.list.step(1);
            let _ = out;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::testing::{press, type_text};
    use crate::testing::{project, session, sid, worktree};
    use crossterm::event::{KeyCode, KeyModifiers};
    use rampant_protocol::SessionStatus;

    fn two_projects() -> Vec<rampant_protocol::Row> {
        vec![
            project("p1", "alpha"),
            worktree("p1", "/a", Some("main"), true),
            session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
            project("p2", "beta"),
            worktree("p2", "/b", Some("main"), true),
            worktree("p2", "/b-feature", Some("feature"), false),
        ]
    }

    #[test]
    fn the_latest_visited_come_first_and_here_last() {
        let model = SidebarModel::rebuild(two_projects().iter(), None);
        let blob = r#"{"visits":{"p1":{"at":5},"p2":{"at":9,"worktree":"/b-feature"}}}"#;
        let visits = Visits::parse(Some(blob));
        let ids = |here: Option<&str>| -> Vec<String> {
            let here = here.map(|h| ProjectId(h.into()));
            (order(&model, &visits, here.as_ref()).into_iter())
                .map(|p| p.0)
                .collect()
        };
        assert_eq!(ids(None), ["p2", "p1"]);
        assert_eq!(ids(Some("p2")), ["p1", "p2"]);
        let to = destination(&model, &visits, &ProjectId("p2".into()));
        let Some(Item::Worktree(at)) = to else {
            panic!("{to:?}")
        };
        assert_eq!(at.path, "/b-feature");
        // Without a visit, its first agent.
        let to = destination(&model, &Visits::default(), &ProjectId("p1".into()));
        assert_eq!(to, Some(Item::Session(sid(1))));
    }

    #[test]
    fn switching_selects_where_the_user_was() {
        let mut app = crate::app::tests::connected(two_projects());
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Char('j'), KeyModifiers::CONTROL);
        let text = crate::screen(&app, 120, 30);
        assert!(text.contains("Switch project"), "{text}");
        type_text(&mut app, "alp");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.opened, Some(Item::Session(sid(1))));
    }

    #[test]
    fn it_says_how_long_ago() {
        assert_eq!(ago(120_000, 0), "2m ago");
        assert_eq!(ago(10_000, 0), "just now");
        assert_eq!(ago(7_200_000, 0), "2h ago");
    }
}
