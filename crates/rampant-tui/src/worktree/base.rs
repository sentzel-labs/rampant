//! The small worktree commands: change a worktree's base (a list of the
//! project's branches), copy its branch's name, set git up in a folder
//! project, and open an agent asked to set up the project's worktrees.
//! Also the entries they and the other worktree operations add to the
//! sidebar's menus.

use rampant_protocol::{
    Action, FetchBody, FetchError, FetchReq, ProjectId, ProjectKind, WorktreeRef,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Asked, Do, Pending};
use crate::app::{App, Effect};
use crate::pickers::list::{Entry as ListEntry, FuzzyList, Outcome};
use crate::shell::Pick;
use crate::shell::menu::Entry;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The prompt an agent asked to set up the project's worktrees starts
/// with, not sent.
pub const SET_UP_WORKTREES: &str = include_str!("set_up_worktrees.md");

fn entry(label: impl Into<String>, what: Do, disabled: Option<&str>) -> Entry {
    Entry {
        label: label.into(),
        disabled: disabled.map(str::to_owned),
        pick: Pick::Work(Box::new(what)),
    }
}

/// What the worktree operations add to a worktree's menu.
pub fn worktree_entries(app: &App, at: &WorktreeRef) -> Vec<Entry> {
    let Some((_, group)) = app.sidebar.model.worktree(at) else {
        return Vec::new();
    };
    if group.folder {
        return Vec::new();
    }
    let why = |main: &'static str| match (group.main, group.detached) {
        (true, _) => Some(main),
        (_, true) => Some("detached"),
        _ => None,
    };
    let w = || at.clone();
    let mut entries = vec![
        entry("Rebase onto its base", Do::Rebase(w()), why("main")),
        entry(
            "Merge into its base",
            Do::Merge {
                worktree: w(),
                rebase_busy: false,
                allow_flagged: false,
            },
            why("main"),
        ),
    ];
    entries.push(entry("Change base…", Do::Bases(w()), why("main")));
    let detached = group.detached.then_some("detached");
    entries.push(entry(
        "Copy branch name",
        Do::CopyBranch(group.label.clone()),
        detached,
    ));
    if let Some(op) = app.sidebar.model.setup_in(at) {
        entries.push(entry("Setup…", Do::Setup(op.id), None));
    }
    if !group.main {
        entries.push(entry(
            "Remove worktree…",
            Do::Remove {
                worktree: w(),
                merge: false,
            },
            None,
        ));
        entries.push(entry(
            "Merge and remove…",
            Do::Remove {
                worktree: w(),
                merge: true,
            },
            why("main"),
        ));
    }
    entries
}

/// What the worktree operations add to a project's menu.
pub fn project_entries(app: &App, id: &ProjectId) -> Vec<Entry> {
    let Some(group) = app.sidebar.model.projects.iter().find(|p| p.id == *id) else {
        return Vec::new();
    };
    match group.kind {
        ProjectKind::Git => vec![
            entry("Open branch or PR…", Do::OpenBranch(id.clone()), None),
            entry("Set up worktrees…", Do::SetUpWorktrees(id.clone()), None),
            entry("Recently removed…", Do::Removed(id.clone()), None),
        ],
        _ => vec![entry("Set up git…", Do::SetUpGit(id.clone()), None)],
    }
}

/// Copies the branch name of the worktree commands act on.
pub fn copy_branch_name(app: &mut App, out: &mut Out) {
    let Some(at) = app.worktree_target() else {
        return out.message(Tone::Plain, "Not in a git worktree.");
    };
    let Some((_, group)) = app.sidebar.model.worktree(&at) else {
        return out.message(Tone::Plain, "The selected worktree is no longer listed.");
    };
    if group.folder {
        return out.message(
            Tone::Plain,
            "A folder isn't a git repository: it has no branch to copy.",
        );
    }
    if group.detached {
        return out.message(Tone::Plain, "HEAD is detached: no branch to copy.");
    }
    copy(group.label.clone(), out);
}

pub(super) fn copy(text: String, out: &mut Out) {
    out.message(Tone::Good, format!("Copied {text}"));
    out.effect(Effect::Copy(text));
}

/// Sets git up in the folder project commands act on.
pub fn set_up_git(app: &mut App, out: &mut Out) {
    match app.project_target() {
        Some(id) => set_up_git_in(app, id, out),
        None => out.message(Tone::Plain, "No folder project is selected."),
    }
}

pub(super) fn set_up_git_in(app: &mut App, id: ProjectId, out: &mut Out) {
    let Some(group) = app.sidebar.model.projects.iter().find(|p| p.id == id) else {
        return out.message(Tone::Plain, "No folder project is selected.");
    };
    let why = match group.kind {
        ProjectKind::Home => Some("Rampant never sets up git in Home."),
        ProjectKind::Git => Some("The project is a git repository already."),
        _ if !app.sync.state().can_act() => {
            Some("rampantd isn't connected; git can't be set up now.")
        }
        _ => None,
    };
    if let Some(why) = why {
        return out.message(Tone::Plain, why);
    }
    let (name, root) = (group.name.clone(), group.root.clone());
    if (app.shell.work.pending.values()).any(|p| matches!(p, Pending::SetUpGit(_))) {
        return;
    }
    out.message(Tone::Busy, format!("Setting up git in {name}…"));
    let action = Action::CreateProject {
        path: root,
        init: true,
    };
    app.work_act(action, Pending::SetUpGit(name), out);
}

/// Opens an agent in the project's main checkout with a prompt to set up
/// its worktrees, not sent.
pub fn set_up_worktrees(app: &mut App, out: &mut Out) {
    match app.project_target() {
        Some(id) => set_up_worktrees_in(app, id, out),
        None => out.message(Tone::Plain, "No project is selected to set up."),
    }
}

pub(super) fn set_up_worktrees_in(app: &mut App, id: ProjectId, out: &mut Out) {
    let git = (app.sidebar.model.projects.iter()).any(|p| p.id == id && p.kind == ProjectKind::Git);
    if !git {
        return out.message(Tone::Plain, "Worktrees need a git repository.");
    }
    if !app.sync.state().can_act() {
        return out.message(
            Tone::Plain,
            "rampantd isn't connected; no agent can start now.",
        );
    }
    let Some(main) = super::main_of(&app.sidebar.model, &id) else {
        return out.message(
            Tone::Plain,
            "The project has no main checkout to start an agent in.",
        );
    };
    super::new_agent_with(
        app,
        main,
        false,
        Some(SET_UP_WORKTREES.trim_end().to_owned()),
        out,
    );
}

/// Asks for the project's branches, to choose `worktree`'s base from.
pub(super) fn ask_bases(app: &mut App, worktree: WorktreeRef, out: &mut Out) {
    let req = FetchReq::Branches {
        project: worktree.project.clone(),
    };
    app.shell.work.fetch(req, Asked::Bases(worktree), out);
}

pub(super) fn bases_fetched(
    app: &mut App,
    worktree: WorktreeRef,
    body: &Result<FetchBody, FetchError>,
    out: &mut Out,
) {
    let Ok(FetchBody::Branches { branches }) = body else {
        return out.message(Tone::Bad, "Couldn't list the project's branches.");
    };
    let Some((_, group)) = app.sidebar.model.worktree(&worktree) else {
        return;
    };
    let menu = Bases::new(
        worktree.clone(),
        group.label.clone(),
        group.base.clone(),
        branches,
    );
    out.ui(Ui::Overlay(Box::new(menu)));
}

/// The branches to make a worktree's base, its own left out and the
/// current one marked.
pub struct Bases {
    worktree: WorktreeRef,
    branch: String,
    pub list: FuzzyList<String>,
}

impl Bases {
    pub fn new(
        worktree: WorktreeRef,
        branch: String,
        current: Option<String>,
        branches: &[String],
    ) -> Self {
        let mut list = FuzzyList::new("› ", "Filter branches");
        list.empty = "No other branch".to_owned();
        let entries = (branches.iter())
            .filter(|b| **b != branch)
            .map(|b| {
                let detail = match current.as_deref() == Some(b.as_str()) {
                    true => "✓ its base",
                    false => "",
                };
                ListEntry::new(b.clone(), b.clone()).detail(detail)
            })
            .collect();
        list.set_entries(entries);
        Self {
            worktree,
            branch,
            list,
        }
    }
}

impl View for Bases {
    fn title(&self, _: &Ctx) -> String {
        format!("Base of {}", self.branch)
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

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Chose => {
                if let Some(base) = self.list.selected().cloned() {
                    out.ui(Ui::Close);
                    let what = Do::SetBase {
                        worktree: self.worktree.clone(),
                        base,
                    };
                    out.ui(Ui::Shell(Pick::Work(Box::new(what))));
                }
                true
            }
            Outcome::Cancel => {
                out.ui(Ui::Close);
                true
            }
            Outcome::Ignored => false,
            _ => true,
        }
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }
}
