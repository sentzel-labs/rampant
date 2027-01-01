//! The project picker (`open-project`): the repositories rampantd knows
//! ([`FetchReq::Repos`]: the projects, and the repositories directly under
//! the project roots), to open one; a typed path, with its folders
//! completed by Tab, to open any; and a name no repository has, to make a
//! new project of it in a root ([`Action::CreateProject`]).
//!
//! A registered project is shown in the sidebar, listed there again if it
//! isn't ([`Action::ListSidebarProject`]); another is registered first
//! ([`Action::OpenProject`]), and listed and shown once rampantd says it
//! is.

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, ProjectId, Repo,
    RepoRoot, RootStatus,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::list::{Entry, Filter, FuzzyList, Outcome, ranked};
use super::path::{Paths, fetch_error, is_path};
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// What an entry opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// A registered project.
    Project(ProjectId),
    /// The repository or folder at this path, registered first.
    Open(String),
    /// A new project made at this path.
    Create(String),
}

pub struct OpenProject {
    list: FuzzyList<Choice>,
    paths: Paths,
    repos: Option<Vec<Repo>>,
    roots: Vec<RepoRoot>,
    repos_asked: Option<FetchId>,
    /// The action sent, while rampantd hasn't answered.
    sent: Option<(ActionId, String)>,
}

impl OpenProject {
    pub fn new(out: &mut Out) -> Self {
        out.fetch(FetchReq::Repos {});
        let mut list =
            FuzzyList::new("› ", "Open a project, or type a path…").filter(Filter::AsGiven);
        list.empty = "Listing repositories…".into();
        let mut picker = Self {
            list,
            paths: Paths::new(out),
            repos: None,
            roots: Vec::new(),
            repos_asked: None,
            sent: None,
        };
        picker.fill(out);
        picker
    }

    fn fill(&mut self, out: &mut Out) {
        let typed = self.list.query().to_owned();
        let query = typed.trim();
        let mut entries = Vec::new();
        if is_path(query) {
            self.paths.want(query, out);
            let path = self.paths.expand(query);
            let path = path.trim_end_matches('/');
            entries.push(
                Entry::new(
                    Choice::Open(path.to_owned()),
                    format!("Open {}", self.paths.shorten(path)),
                )
                .detail("the repository or folder there"),
            );
            entries.extend((self.paths.entries(query).into_iter()).map(|e| {
                Entry::new(Choice::Open(e.value.clone()), e.text)
                    .hits(e.hits)
                    .detail("Tab goes in")
            }));
            self.list.status = (self.paths.error.clone())
                .or_else(|| self.paths.listing(query).then(|| "Listing…".to_owned()));
        } else {
            let repos = self.repos.as_deref().unwrap_or_default();
            let listed: Vec<Entry<Choice>> = (repos.iter())
                .map(|r| {
                    let choice = match &r.project {
                        Some(id) => Choice::Project(id.clone()),
                        None => Choice::Open(r.path.clone()),
                    };
                    let mut detail = self.paths.shorten(&r.path);
                    if r.project.is_none() {
                        detail.push_str(" · not opened yet");
                    }
                    Entry::new(choice, &r.name).detail(detail)
                })
                .collect();
            entries = ranked(
                query,
                listed,
                500,
                |e| vec![e.text.as_str(), e.detail.as_str()],
                |_| None,
            );
            let exact = repos.iter().any(|r| r.name == query);
            if !query.is_empty() && !exact && !query.contains('/') {
                for root in self
                    .roots
                    .iter()
                    .filter(|r| !matches!(r.status, RootStatus::Unreadable { .. }))
                {
                    let path = format!("{}/{query}", root.path.trim_end_matches('/'));
                    let shown = self.paths.shorten(&root.path);
                    entries.push(
                        Entry::new(Choice::Create(path), format!("Create {query} in {shown}"))
                            .detail("a new git repository"),
                    );
                }
            }
            self.list.status = match &self.repos {
                None => Some("Listing repositories…".into()),
                Some(_) => {
                    Some("Type a path (/ or ~) to open any folder · Tab completes it".into())
                }
            };
        }
        if let Some((_, what)) = &self.sent {
            self.list.status = Some(format!("{what}…"));
        }
        self.list.empty = "Nothing matches".into();
        self.list.set_entries(entries);
    }

    fn choose(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(choice) = self.list.selected().cloned() else {
            return;
        };
        match choice {
            Choice::Project(id) => {
                out.ui(Ui::Close);
                let listed =
                    (ctx.sync.workspace()).is_some_and(|w| w.sidebar_projects.contains(&id));
                if !listed {
                    // A project the sidebar left out, or closed, comes back.
                    out.act(Action::ListSidebarProject {
                        project: id.clone(),
                    });
                }
                let project = crate::sidebar::project(ctx.sidebar, &id);
                let item = project.and_then(|p| Some((p, p.worktrees.first()?)));
                out.ui(Ui::Select(match item {
                    Some((p, w)) => Item::Worktree(crate::sidebar::worktree_at(p, w)),
                    None => Item::Project(id),
                }));
            }
            Choice::Open(path) => {
                let id = out.act(Action::OpenProject { path: path.clone() });
                self.sent = Some((id, format!("Opening {}", self.paths.shorten(&path))));
            }
            Choice::Create(path) => {
                let id = out.act(Action::CreateProject {
                    path: path.clone(),
                    init: false,
                });
                self.sent = Some((id, format!("Creating {}", self.paths.shorten(&path))));
            }
        }
        self.fill(out);
    }
}

impl View for OpenProject {
    fn title(&self, _: &Ctx) -> String {
        "Open project".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let preview = |e: &Entry<Choice>, area: Rect, buf: &mut Buffer| {
            let text = match &e.value {
                Choice::Project(_) => "Shows it in the sidebar.".to_owned(),
                Choice::Open(path) => {
                    format!("Opens {path} as a project: its git repository, else the folder.")
                }
                Choice::Create(path) => format!(
                    "Makes {path} a new git repository with an empty first commit, and opens it."
                ),
            };
            Paragraph::new(Line::from(Span::styled(text, ctx.styles.muted())))
                .wrap(Wrap { trim: true })
                .render(area, buf);
        };
        self.list.render(ctx.styles, area, buf, Some(&preview));
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose if self.sent.is_none() => self.choose(ctx, out),
            Outcome::Complete => {
                let query = self.list.query().to_owned();
                if let Some(Choice::Open(path)) = self.list.selected().cloned()
                    && is_path(query.trim())
                    && self
                        .list
                        .selected_entry()
                        .is_some_and(|e| e.text.ends_with('/'))
                {
                    self.list.set_query(self.paths.complete(&query, &path));
                    self.fill(out);
                }
            }
            Outcome::Typed => self.fill(out),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, out: &mut Out) -> bool {
        self.list.paste(text);
        self.fill(out);
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let FetchReq::Repos {} = req {
            self.repos_asked = Some(id);
        }
        self.paths.fetch_sent(id, req);
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.repos_asked == Some(id) {
            self.repos_asked = None;
            match body {
                Ok(FetchBody::Repos { repos, roots, .. }) => {
                    self.repos = Some(repos.clone());
                    self.roots = roots.clone();
                }
                Ok(_) => {}
                Err(e) => {
                    self.repos = Some(Vec::new());
                    out.message(
                        Tone::Plain,
                        format!("Can't list repositories: {}", fetch_error(e)),
                    );
                }
            }
            self.fill(out);
        } else if self.paths.fetched(id, body) {
            self.fill(out);
        }
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((sent, what)) = &self.sent else {
            return;
        };
        if *sent != id {
            return;
        }
        let what = what.clone();
        self.sent = None;
        match result {
            ActResult::Done { created, .. } => {
                out.ui(Ui::Close);
                if let Some(Created::Project { project, .. }) = created {
                    out.act(Action::ListSidebarProject {
                        project: project.clone(),
                    });
                    out.ui(Ui::Select(Item::Project(project.clone())));
                }
            }
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Plain, format!("{what} failed: {why}"));
                self.fill(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Effect;
    use crate::pickers::list::tests::type_in;

    fn repo(name: &str, path: &str, project: Option<&str>) -> Repo {
        Repo {
            path: path.into(),
            name: name.into(),
            kind: Default::default(),
            project: project.map(|p| ProjectId(p.into())),
            root: None,
            last: None,
            profile: None,
        }
    }

    fn picker() -> (OpenProject, Out) {
        let mut out = Out::default();
        let mut picker = OpenProject::new(&mut out);
        for (n, effect) in out.effects.iter().enumerate() {
            if let Effect::Fetch(req) = effect {
                picker.fetch_sent(FetchId(n as u32), req);
            }
        }
        (picker, out)
    }

    fn texts(picker: &OpenProject) -> Vec<String> {
        picker
            .list
            .entries()
            .iter()
            .map(|e| e.text.clone())
            .collect()
    }

    #[test]
    fn it_lists_the_repositories_and_offers_to_create_a_new_one() {
        let (mut picker, out) = picker();
        assert!(out.effects.contains(&Effect::Fetch(FetchReq::Repos {})));
        let parts = crate::pickers::testing::Parts::default();
        let ctx_out = &mut Out::default();
        let repos_id = picker.repos_asked.unwrap();
        let body = Ok(FetchBody::Repos {
            repos: vec![
                repo("alpha", "/code/alpha", Some("p1")),
                repo("beta", "/code/beta", None),
            ],
            roots: vec![RepoRoot {
                path: "/code".into(),
                profile: None,
                of_profile: None,
                status: RootStatus::Scanned { count: 2 },
            }],
            suggestions: Default::default(),
        });
        picker.fetched(&parts.ctx(), repos_id, &body, ctx_out);
        assert_eq!(texts(&picker), ["alpha", "beta"]);
        type_in(&mut picker.list, "gamma");
        picker.fill(ctx_out);
        assert_eq!(texts(&picker), ["Create gamma in /code"]);
        assert_eq!(
            picker.list.selected(),
            Some(&Choice::Create("/code/gamma".into()))
        );
        picker.list.set_query("bet");
        picker.fill(ctx_out);
        assert_eq!(
            picker.list.selected(),
            Some(&Choice::Open("/code/beta".into()))
        );
    }

    #[test]
    fn a_typed_path_lists_its_folders() {
        let (mut picker, _) = picker();
        let mut out = Out::default();
        type_in(&mut picker.list, "/code/a");
        picker.fill(&mut out);
        let asked = out.effects.iter().find_map(|e| match e {
            Effect::Fetch(req @ FetchReq::BrowseDirectory { .. }) => Some(req.clone()),
            _ => None,
        });
        let Some(req) = asked else {
            panic!("{:?}", out.effects)
        };
        picker.fetch_sent(FetchId(77), &req);
        assert!(picker.paths.fetched(
            FetchId(77),
            &Ok(FetchBody::BrowseDirectory {
                path: "/code".into(),
                parent: Some("/".into()),
                entries: vec![rampant_protocol::DirectoryEntry {
                    name: "alpha".into(),
                    path: "/code/alpha".into(),
                }],
                next: None,
            })
        ));
        picker.fill(&mut out);
        assert_eq!(texts(&picker), ["Open /code/a", "alpha/"]);
    }

    #[test]
    fn the_palette_opens_it_and_it_asks_for_the_repositories() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        let effects = crate::pickers::testing::run(&mut app, "open-project");
        assert!(
            effects.contains(&Effect::Fetch(FetchReq::Repos {})),
            "{effects:?}"
        );
        assert!(
            effects.contains(&Effect::Fetch(FetchReq::HostInfo {})),
            "{effects:?}"
        );
        let text = crate::screen(&app, 120, 30);
        assert!(text.contains("Open project"), "{text}");
        assert!(text.contains("Listing repositories…"), "{text}");
    }
}
