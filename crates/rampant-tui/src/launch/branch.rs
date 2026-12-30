//! The picker of a project's branches and open pull requests, as the
//! desktop app's "Open branch or PR…": newest first, a pull request with
//! its branch, a branch with a worktree opening that, `#123` or a pull
//! request's link looked up, and a new branch by the name typed. Enter
//! opens it with an agent, ⌃Enter (or ⌥Enter) with just a shell; Tab
//! steps to the next project. The launch sheet embeds it ([`Branches`])
//! to choose where a new agent starts.

use std::time::{Duration, Instant};

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, CheckoutBranch, Created, FetchBody, FetchError, FetchId, FetchReq,
    OpenPullRequest, ProjectId, ProjectKind, Rejection, WorktreeRef,
};
use rampant_view::actions::draft::describe;
use rampant_view::sidebar::model::SidebarModel;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{invalid_name, typed_pull};
use crate::app::App;
use crate::keys::is;
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::shell::Pick;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};
use crate::worktree::{Do, fetch_error};

/// How long the remotes' branches and the pull requests are good for.
const STALE: Duration = Duration::from_secs(30);

/// The most rows listed.
const SHOWN: usize = 100;

/// What a row of the picker opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// A branch with a worktree: that worktree.
    Worktree(WorktreeRef),
    /// A branch without one, checked out as it is.
    Branch {
        /// As the create takes it: `search`, or `origin/search`.
        name: String,
        remote: bool,
        author: String,
        at_ms: Option<i64>,
        pull: Option<u64>,
    },
    Pull {
        number: u64,
        url: String,
        title: String,
    },
    /// A new branch of this name, from the base.
    New(String),
}

impl Picked {
    /// What it is called in messages: the branch, or `#N`.
    pub fn label(&self, model: &SidebarModel) -> String {
        match self {
            Self::Worktree(at) => crate::worktree::label(model, at),
            Self::Branch { name, .. } | Self::New(name) => name.clone(),
            Self::Pull { number, .. } => format!("#{number}"),
        }
    }
}

/// What the picker asked for.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Branches { remotes: bool },
    Pulls,
}

/// A project's open pull requests: its repository, the remote they are
/// on, and the pulls.
type Pulls = (String, String, Vec<OpenPullRequest>);

/// What a key did in the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Keyed {
    Nothing,
    /// A row picked, with whether it opens an agent there.
    Picked(Picked, bool),
    Cancel,
}

/// The rows of the picker for a project, and what it asked for them.
pub struct Branches {
    pub project: ProjectId,
    /// The projects Tab steps through, this one first.
    ring: Vec<ProjectId>,
    pub list: FuzzyList<Picked>,
    branches: Option<Result<Vec<CheckoutBranch>, String>>,
    pulls: Option<Result<Pulls, String>>,
    github: bool,
    pub base: Option<String>,
    unreachable: Vec<String>,
    remotes_at: Option<Instant>,
    asking: Vec<(FetchReq, Ask)>,
    asked: Vec<(FetchId, Ask)>,
    /// It returns what is picked to the launch sheet, which starts the
    /// agent itself.
    form: bool,
}

impl Branches {
    pub fn new(
        project: ProjectId,
        ring: Vec<ProjectId>,
        model: &SidebarModel,
        form: bool,
        out: &mut Out,
    ) -> Self {
        let placeholder = match form {
            true => "From branch or PR…  name, author, title, #123 or a link",
            false => "Open branch or PR…  name, author, title, #123 or a link",
        };
        let list = FuzzyList::new("› ", placeholder).filter(Filter::AsGiven);
        let github = (model.projects.iter()).any(|p| p.id == project && p.github.is_some());
        let mut picker = Self {
            project,
            ring,
            list,
            branches: None,
            pulls: None,
            github,
            base: None,
            unreachable: Vec::new(),
            remotes_at: None,
            asking: Vec::new(),
            asked: Vec::new(),
            form,
        };
        picker.ask_all(out);
        picker.refill(model);
        picker
    }

    fn ask(&mut self, req: FetchReq, ask: Ask, out: &mut Out) {
        self.asking.push((req.clone(), ask));
        out.fetch(req);
    }

    fn ask_all(&mut self, out: &mut Out) {
        let project = self.project.clone();
        self.ask(
            FetchReq::CheckoutBranches {
                project: project.clone(),
                ask_remotes: false,
            },
            Ask::Branches { remotes: false },
            out,
        );
        if !self.form {
            self.ask(
                FetchReq::CheckoutBranches {
                    project: project.clone(),
                    ask_remotes: true,
                },
                Ask::Branches { remotes: true },
                out,
            );
        }
        if self.github {
            self.ask(FetchReq::PullRequests { project }, Ask::Pulls, out);
        }
    }

    /// Steps to the next project of the ring.
    fn next_project(&mut self, model: &SidebarModel, out: &mut Out) {
        if self.ring.len() < 2 {
            return;
        }
        let at = self
            .ring
            .iter()
            .position(|p| *p == self.project)
            .unwrap_or(0);
        self.project = self.ring[(at + 1) % self.ring.len()].clone();
        self.github = (model.projects.iter()).any(|p| p.id == self.project && p.github.is_some());
        self.branches = None;
        self.pulls = None;
        self.base = None;
        self.unreachable.clear();
        self.remotes_at = None;
        self.asking.clear();
        self.asked.clear();
        self.ask_all(out);
        self.refill(model);
    }

    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asking.iter().position(|(r, _)| r == req) {
            let (_, ask) = self.asking.remove(at);
            self.asked.push((id, ask));
        }
    }

    /// Takes a fetch's answer; whether it was the picker's.
    pub fn fetched(
        &mut self,
        model: &SidebarModel,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) -> bool {
        let Some(at) = self.asked.iter().position(|(i, _)| *i == id) else {
            return false;
        };
        let (_, ask) = self.asked.remove(at);
        match (ask, body) {
            (
                Ask::Branches { remotes },
                Ok(FetchBody::CheckoutBranches {
                    github,
                    base,
                    branches,
                    unreachable,
                }),
            ) => {
                let had_remotes = self.remotes_at.is_some();
                if remotes {
                    self.remotes_at = Some(Instant::now());
                    self.unreachable = unreachable.clone();
                    self.branches = Some(Ok(branches.clone()));
                } else if !had_remotes {
                    // Keeps the remotes' branches never fetched.
                    let mut list = branches.clone();
                    if let Some(Ok(old)) = &self.branches {
                        list.extend(
                            (old.iter())
                                .filter(|b| b.remote.is_some() && b.at_ms.is_none())
                                .filter(|b| !branches.iter().any(|n| n.name == b.name))
                                .cloned(),
                        );
                    }
                    self.branches = Some(Ok(list));
                }
                self.base = base.clone().or(self.base.take());
                if *github && !self.github {
                    self.github = true;
                    let project = self.project.clone();
                    self.ask(FetchReq::PullRequests { project }, Ask::Pulls, out);
                }
            }
            (Ask::Branches { .. }, Ok(_)) => {}
            (Ask::Branches { .. }, Err(e)) => {
                if self.branches.is_none() {
                    self.branches = Some(Err(fetch_error(e)));
                }
            }
            (
                Ask::Pulls,
                Ok(FetchBody::PullRequests {
                    repo,
                    remote,
                    pulls,
                }),
            ) => {
                self.pulls = Some(Ok((repo.clone(), remote.clone(), pulls.clone())));
            }
            (Ask::Pulls, Ok(_)) => {}
            (Ask::Pulls, Err(e)) => {
                if !matches!(self.pulls, Some(Ok(_))) {
                    self.pulls = Some(Err(fetch_error(e)));
                }
            }
        }
        self.refill(model);
        true
    }

    /// The rows for what is known and typed.
    pub fn refill(&mut self, model: &SidebarModel) {
        let query = self.list.query().trim().to_owned();
        let (rows, more) = rows(model, &self.project, self, &query);
        let mut entries: Vec<Entry<Picked>> = rows;
        if more > 0 {
            self.list.status = Some(format!("{more} more: type to narrow them"));
        } else {
            self.list.status = self.reach();
        }
        let named = entries
            .iter()
            .any(|e| e.text == query || stripped(&e.text) == query);
        let loaded = matches!(self.branches, Some(Ok(_)));
        if !query.is_empty()
            && !named
            && !invalid_name(&query)
            && typed_pull(&query).is_none()
            && loaded
        {
            let base = self.base.clone().unwrap_or_else(|| "main".into());
            entries.push(
                Entry::new(Picked::New(query.clone()), "Create new branch")
                    .detail(format!("{query} from {base}")),
            );
        }
        self.list.empty = self.nothing(&query);
        let selected = self.list.selected().cloned();
        self.list.set_entries(entries);
        match selected {
            Some(s) if !matches!(s, Picked::New(_)) => self.list.select_where(|p| *p == s),
            _ => {}
        }
    }

    /// What the heading says of the remotes.
    fn reach(&self) -> Option<String> {
        if !self.unreachable.is_empty() {
            return Some(format!(
                "Newest first · Can't reach {}",
                self.unreachable.join(", ")
            ));
        }
        if let Some(Err(why)) = &self.pulls {
            return Some(format!("Pull requests aren't listed: {why}"));
        }
        match self.remotes_at {
            None if !self.form => Some("Newest first · checking the remotes…".into()),
            None => Some("Newest first".into()),
            Some(at) if at.elapsed() < Duration::from_secs(60) => {
                Some("Newest first · checked just now".into())
            }
            Some(at) => Some(format!(
                "Newest first · checked {}m ago",
                at.elapsed().as_secs() / 60
            )),
        }
    }

    fn nothing(&self, query: &str) -> String {
        let what = match self.github {
            true => "branch or PR",
            false => "branch",
        };
        match &self.branches {
            None => "Loading branches…".into(),
            Some(Err(why)) => why.clone(),
            Some(Ok(b)) if b.is_empty() && query.is_empty() => "No branches yet.".into(),
            Some(Ok(_)) => {
                if let Some(typed) = typed_pull(query) {
                    return match &self.pulls {
                        None if self.github => format!("Looking for #{}…", typed.number),
                        None => "This project has no GitHub remote to look for it on.".into(),
                        Some(Err(why)) => format!("Couldn't look for #{}: {why}.", typed.number),
                        Some(Ok((repo, ..))) => match &typed.repo {
                            Some(other) if other != repo => format!(
                                "That pull request is in {other}; this project's are in {repo}."
                            ),
                            _ => format!("{repo} has no open pull request #{}.", typed.number),
                        },
                    };
                }
                match (self.remotes_at, self.unreachable.is_empty()) {
                    (None, _) if !self.form => {
                        format!("No {what} matches yet. Checking the remotes…")
                    }
                    (_, false) => format!(
                        "No {what} matches. Can't reach {}, so a newer branch may be missing.",
                        self.unreachable.join(", ")
                    ),
                    _ => format!("No {what} matches."),
                }
            }
        }
    }

    /// Whether the remotes' answer is old enough to ask again.
    pub fn stale(&self) -> bool {
        self.remotes_at.is_none_or(|at| at.elapsed() >= STALE)
    }

    /// A key; what it picked, with whether it opens an agent there.
    pub fn key(
        &mut self,
        model: &SidebarModel,
        pressed: &rampant_keymap::Pressed,
        out: &mut Out,
    ) -> Keyed {
        if is(pressed, "tab") && !self.form {
            self.next_project(model, out);
            return Keyed::Nothing;
        }
        let shell = is(pressed, "ctrl-enter") || is(pressed, "alt-enter");
        if shell && !self.form {
            return (self.list.selected().cloned())
                .map_or(Keyed::Nothing, |p| Keyed::Picked(p, false));
        }
        match self.list.key(pressed) {
            Outcome::Chose => {
                (self.list.selected().cloned()).map_or(Keyed::Nothing, |p| Keyed::Picked(p, true))
            }
            Outcome::Typed => {
                self.refill(model);
                Keyed::Nothing
            }
            Outcome::Cancel => Keyed::Cancel,
            _ => Keyed::Nothing,
        }
    }

    /// What the footer says the keys do for the selected row.
    pub fn hints(&self) -> String {
        let row = self.list.selected();
        let (enter, other) = match (row, self.form) {
            (Some(Picked::Worktree(_)), true) => ("start an agent there", None),
            (_, true) => ("use", None),
            (Some(Picked::Worktree(_)), false) => ("go to it", Some("new shell there")),
            (Some(Picked::New(_)), false) => ("create and open", Some("create, just a shell")),
            (_, false) => ("open", Some("just a shell")),
        };
        let mut hints = vec![format!("Enter {enter}")];
        if let Some(other) = other {
            hints.push(format!("Ctrl+Enter {other}"));
        }
        if self.ring.len() > 1 && !self.form {
            hints.push("Tab project".into());
        }
        hints.push(match self.form {
            true => "Esc back".into(),
            false => "Esc close".into(),
        });
        hints.join(" · ")
    }
}

/// A branch's name without its remote.
fn stripped(name: &str) -> &str {
    name.split_once('/').map_or(name, |(_, rest)| rest)
}

/// The rows of `project`'s branches and pull requests matching `query`,
/// and how many more there are than shown.
fn rows(
    model: &SidebarModel,
    project: &ProjectId,
    picker: &Branches,
    query: &str,
) -> (Vec<Entry<Picked>>, usize) {
    let group = model.projects.iter().find(|p| p.id == *project);
    let worktrees: Vec<(String, String, Option<String>)> = (group.into_iter())
        .flat_map(|g| g.worktrees.iter())
        .filter(|w| !w.detached)
        .map(|w| {
            (
                w.path.clone(),
                w.label.clone(),
                w.pr.as_ref().map(|p| p.url.clone()),
            )
        })
        .collect();
    let worktree_of = |branch: &str| {
        (worktrees.iter())
            .find(|(_, label, _)| label == branch)
            .map(|(path, ..)| WorktreeRef {
                project: project.clone(),
                path: path.clone(),
            })
    };
    let empty = Vec::new();
    let branches = match &picker.branches {
        Some(Ok(b)) => b,
        _ => &empty,
    };
    let (pulls, pulls_remote) = match &picker.pulls {
        Some(Ok((_, remote, pulls))) => (pulls.as_slice(), remote.as_str()),
        _ => (&[][..], ""),
    };
    let mut used = vec![false; pulls.len()];
    // (row, time, keywords)
    let mut found: Vec<(Entry<Picked>, Option<i64>)> = Vec::new();
    for b in branches {
        let short = stripped(&b.name);
        let pull = (0..pulls.len()).find(|i| {
            let p = &pulls[*i];
            !used[*i]
                && ((b.remote.is_none() && p.local.as_deref() == Some(b.name.as_str()))
                    || (p.fork.is_empty()
                        && b.remote.as_deref() == Some(pulls_remote)
                        && short == p.branch))
        });
        if let Some(i) = pull {
            used[i] = true;
        }
        let pr = pull.map(|i| &pulls[i]);
        let picked = match (b.remote.is_none()).then(|| worktree_of(&b.name)).flatten() {
            Some(at) => Picked::Worktree(at),
            None => Picked::Branch {
                name: b.name.clone(),
                remote: b.remote.is_some(),
                author: b.author.clone(),
                at_ms: b.at_ms,
                pull: pr.map(|p| p.number),
            },
        };
        let author = match b.author.is_empty() {
            true => pr.map(|p| p.author.clone()).unwrap_or_default(),
            false => b.author.clone(),
        };
        let at_ms = b.at_ms.or(pr.and_then(|p| p.updated_ms));
        found.push((row(picked, &b.name, pr, &author, at_ms), at_ms));
    }
    for (i, p) in pulls.iter().enumerate() {
        if used[i] {
            continue;
        }
        let at = (p.local.as_deref().and_then(worktree_of)).or_else(|| {
            (worktrees.iter())
                .find(|(_, _, url)| url.as_deref() == Some(p.url.as_str()))
                .map(|(path, ..)| WorktreeRef {
                    project: project.clone(),
                    path: path.clone(),
                })
        });
        let picked = match at {
            Some(at) => Picked::Worktree(at),
            None => Picked::Pull {
                number: p.number,
                url: p.url.clone(),
                title: p.title.clone(),
            },
        };
        let name = match (p.branch.is_empty(), p.fork.is_empty()) {
            (true, _) => format!("pull/{}", p.number),
            (false, true) => format!("{pulls_remote}/{}", p.branch),
            (false, false) => format!("{}:{}", p.fork, p.branch),
        };
        found.push((
            row(picked, &name, Some(p), &p.author, p.updated_ms),
            p.updated_ms,
        ));
    }
    // Newest first, those never fetched before them.
    found.sort_by_key(|(_, at)| std::cmp::Reverse(at.unwrap_or(i64::MAX)));
    let typed = typed_pull(query);
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut matched: Vec<(bool, Entry<Picked>)> = (found.into_iter())
        .map(|(e, _)| e)
        .filter(|e| match &typed {
            Some(t) => pr_number(e).is_some_and(|n| match t.repo {
                Some(_) => n == t.number,
                None => n.to_string().starts_with(&t.number.to_string()),
            }),
            None => {
                let hay = format!("{} {} {}", e.text, e.detail, e.keywords).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            }
        })
        .map(|e| {
            let exact = e.text == query
                || stripped(&e.text) == query
                || typed
                    .as_ref()
                    .is_some_and(|t| pr_number(&e) == Some(t.number));
            (exact, e)
        })
        .collect();
    matched.sort_by_key(|(exact, _)| !exact);
    if let Some(t) = &typed
        && matched.is_empty()
        && pulls.len() >= 50
    {
        matched.push((
            true,
            Entry::new(
                Picked::Pull {
                    number: t.number,
                    url: format!("#{}", t.number),
                    title: String::new(),
                },
                format!("pull/{}", t.number),
            ),
        ));
    }
    let more = matched.len().saturating_sub(SHOWN);
    (
        matched.into_iter().take(SHOWN).map(|(_, e)| e).collect(),
        more,
    )
}

fn pr_number(e: &Entry<Picked>) -> Option<u64> {
    match &e.value {
        Picked::Pull { number, .. } => Some(*number),
        Picked::Branch { pull, .. } => *pull,
        _ => e
            .keywords
            .split_whitespace()
            .find_map(|w| w.strip_prefix('#')?.parse().ok()),
    }
}

fn row(
    picked: Picked,
    name: &str,
    pr: Option<&OpenPullRequest>,
    author: &str,
    at_ms: Option<i64>,
) -> Entry<Picked> {
    let mut detail = Vec::new();
    if let Some(p) = pr {
        let mut tag = format!("#{}", p.number);
        if p.review_requested {
            tag.push_str(" Review");
        }
        if p.draft {
            tag.push_str(" draft");
        }
        detail.push(tag);
    }
    if matches!(picked, Picked::Worktree(_)) {
        detail.push("open".into());
    }
    if let Some(p) = pr {
        detail.push(p.title.clone());
    }
    if !author.is_empty() {
        detail.push(author.to_owned());
    }
    detail.push(match at_ms {
        Some(at) => rampant_view::sidebar::ago(at, rampant_view::sidebar::now_ms()),
        None => "new".into(),
    });
    let keywords = pr.map_or(String::new(), |p| format!("#{} {}", p.number, p.author));
    Entry::new(picked, name)
        .detail(detail.join("  "))
        .keywords(keywords)
}

/// The git projects in the sidebar's order, `first` first.
pub fn ring(model: &SidebarModel, first: &ProjectId) -> Vec<ProjectId> {
    let mut ring: Vec<ProjectId> = (model.projects.iter())
        .filter(|p| p.kind == ProjectKind::Git)
        .map(|p| p.id.clone())
        .collect();
    if let Some(at) = ring.iter().position(|p| p == first) {
        ring.rotate_left(at);
    }
    ring
}

/// Opens the picker of `project`'s branches, else of the project of what
/// commands act on.
pub fn open_picker(app: &mut App, project: Option<ProjectId>, out: &mut Out) {
    let project = (project)
        .or_else(|| app.worktree_target().map(|w| w.project))
        .or_else(|| {
            (app.sidebar.model.projects.iter())
                .find(|p| p.kind == ProjectKind::Git)
                .map(|p| p.id.clone())
        });
    let Some(project) = project else {
        return out.message(Tone::Plain, "Open a git project first");
    };
    let ring = ring(&app.sidebar.model, &project);
    let picker = Branches::new(project, ring, &app.sidebar.model, false, out);
    out.ui(Ui::Overlay(Box::new(OpenBranch { picker })));
}

/// The harness a new session of `project` starts with.
pub fn new_harness(
    model: &SidebarModel,
    project: &ProjectId,
    order: Option<&[rampant_model::Harness]>,
) -> rampant_model::Harness {
    let last = (model.projects.iter())
        .find(|p| p.id == *project)
        .and_then(|p| p.last_harness);
    let ready = |h| rampant_view::chat::harness::availability(&model.harnesses, h).ready();
    rampant_protocol::pane::ready_harness(last, order, ready)
        .unwrap_or(rampant_model::Harness::Claude)
}

/// Opens `picked`, with an agent or just a shell.
pub fn open(app: &mut App, project: ProjectId, picked: Picked, agent: bool, out: &mut Out) {
    if !app.sync.state().can_act() {
        return out.message(
            Tone::Plain,
            "rampantd isn't connected; the layout can't change now.",
        );
    }
    let label = picked.label(&app.sidebar.model);
    let (name, pr) = match picked {
        Picked::Worktree(at) => {
            return match agent {
                true => app.select_worktree(at, out),
                false => app.pick(Pick::NewShell(at), Instant::now(), out),
            };
        }
        Picked::Branch { name, .. } | Picked::New(name) => (name, None),
        Picked::Pull { number, url, .. } => {
            out.message(Tone::Busy, format!("Looking up #{number}…"));
            (String::new(), Some(url))
        }
    };
    let order =
        (app.sync.workspace().and_then(|w| w.config.as_ref())).and_then(|c| c.agent_order.clone());
    let harness = new_harness(&app.sidebar.model, &project, order.as_deref());
    let action = Action::CreateWorktree {
        start: None,
        harness,
        project: project.clone(),
        name,
        base: None,
        pr,
        prompt: None,
        attachments: Vec::new(),
        agent,
        from: None,
        issue: None,
        issue_title: None,
        model: None,
        effort: None,
        mode: None,
        last_picked: agent,
    };
    let id = out.act(action);
    app.shell.work.track_open(id, label, agent, project);
}

/// What became of an open: the agent or the worktree shown, or why not.
pub fn opened(
    app: &mut App,
    label: &str,
    agent: bool,
    project: ProjectId,
    id: ActionId,
    result: &ActResult,
    out: &mut Out,
) {
    match result {
        ActResult::Done {
            created: Some(Created::Worktree { path, session, .. }),
            ..
        } => {
            let at = WorktreeRef {
                project,
                path: path.clone(),
            };
            match (agent, session) {
                (true, Some(session)) => {
                    app.select_and_show(rampant_view::workspace::Selection::Agent(*session), out)
                }
                (true, None) => app.select_worktree(at, out),
                (false, _) => app.pick(Pick::NewShell(at), Instant::now(), out),
            }
        }
        ActResult::Done { .. } => {}
        ActResult::Rejected { reason } => {
            let row = (app.sync.index()).and_then(|rows| {
                match rows.get(&rampant_protocol::Key::WorktreeOp { id })? {
                    rampant_protocol::Row::WorktreeOp(op) => Some(op.attempt),
                    _ => None,
                }
            });
            if let Some(attempt) = row {
                out.act(Action::DismissWorktreeOp { op: id, attempt });
            }
            let why = match reason {
                Rejection::WorktreeFailed(f) => f.message.clone(),
                other => describe(other),
            };
            out.message(Tone::Bad, format!("Couldn't open {label}: {why}"));
        }
    }
}

/// The picker by itself, over everything.
pub struct OpenBranch {
    pub picker: Branches,
}

impl View for OpenBranch {
    fn title(&self, ctx: &Ctx) -> String {
        let name = (ctx.sidebar.projects.iter())
            .find(|p| p.id == self.picker.project)
            .map_or_else(String::new, |p| p.name.clone());
        format!("Open branch or PR · {name}")
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let list = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        self.picker.list.render(ctx.theme, list, buf, None);
        if area.height > 1 {
            let row = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            ratatui::widgets::Widget::render(
                ratatui::widgets::Paragraph::new(ratatui::text::Span::styled(
                    format!(" {}", self.picker.hints()),
                    ctx.theme.faint(),
                )),
                row,
                buf,
            );
        }
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.picker.list.cursor(area))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.picker.key(ctx.sidebar, key.pressed, out) {
            Keyed::Picked(picked, agent) => {
                out.ui(Ui::Close);
                let what = Do::Open {
                    project: self.picker.project.clone(),
                    picked,
                    agent,
                };
                out.ui(Ui::Shell(Pick::Work(Box::new(what))));
            }
            Keyed::Nothing => {}
            Keyed::Cancel => out.ui(Ui::Close),
        }
        true
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, _: &mut Out) -> bool {
        self.picker.list.paste(text);
        self.picker.refill(ctx.sidebar);
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.picker.fetch_sent(id, req);
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        self.picker.fetched(ctx.sidebar, id, body, out);
    }
}
