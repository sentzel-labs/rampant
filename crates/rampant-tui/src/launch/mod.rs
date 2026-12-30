//! The new agent flow, as the desktop app's launch sheet over a new agent
//! tab's blank session: which agent (with why one can't run and how to
//! set it up), where it works (here, a new worktree from a branch name and
//! a base, an existing branch or pull request, another worktree, or a
//! server's project), the prompt in the composer, the line about `.env`
//! files a new worktree starts without, and the new worktree's setup as it
//! goes. A new agent tab's blank session gets the sheet once rampantd made
//! it ([`crate::worktree::acked`]); the agent started elsewhere takes the
//! blank tab's place.
//!
//! The keymap's commands about new agents and moving a session on
//! ([`command`]) come here too: fork, hand over, move, rewind.

pub mod branch;
pub mod moving;
pub mod rewind;

#[cfg(test)]
mod tests;

use crate::remote::ServerId;
use rampant_keymap::Cmd;
use rampant_model::{ActionId, Attachment, Harness, SessionId};
use rampant_protocol::{
    ActResult, Action, Availability, CheckoutBranch, Created, FetchBody, FetchError, FetchId,
    FetchReq, LaunchAgent, ProjectId, SendMode, WorktreeRef,
};
use rampant_remote::launch::{LaunchChoice, LaunchPlace};
use rampant_view::actions::draft::describe;
use rampant_view::chat::facts::{Facts, Place};
use rampant_view::chat::harness::{availability, unavailable};
use rampant_view::intent::Prefill;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::app::App;
use crate::chat::composer::Composer;
use crate::keys::is;
use crate::pickers::input::{Edit, Input};
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::shell::Pick;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};
use crate::worktree::sheet::Kind;
use crate::worktree::{Do, Launching, fetch_error};

pub use branch::Picked;

/// A pull request typed: `#123`, or a GitHub pull request's URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedPull {
    pub number: u64,
    /// `owner/name`, in a URL.
    pub repo: Option<String>,
}

pub fn typed_pull(text: &str) -> Option<TypedPull> {
    let text = text.trim();
    if let Some(number) = text.strip_prefix('#') {
        let number = number.parse().ok()?;
        return Some(TypedPull { number, repo: None });
    }
    // `host/owner/name/pull/45` on github.com or an Enterprise host, then
    // perhaps `/files`, `?w=1` or `#issuecomment-2`.
    let rest = text.split_once("://").map_or(text, |(_, rest)| rest);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let parts: Vec<&str> = rest.split('/').collect();
    let [host, owner, name, "pull", number, ..] = parts[..] else {
        return None;
    };
    if !host.contains('.') || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(TypedPull {
        number: number.parse().ok()?,
        repo: Some(format!("{owner}/{name}")),
    })
}

/// Whether git would refuse the name for a branch.
pub fn invalid_name(name: &str) -> bool {
    name.is_empty()
        || name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name.starts_with(['-', '/'])
        || name.ends_with(['/', '.'])
        || name.ends_with(".lock")
        || name == "@"
        || name.starts_with('.')
        || name.contains("/.")
        || name.contains(".lock/")
}

/// `text` with a capital and a full stop.
pub fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let mut said: String = chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect());
    if !said.ends_with(['.', '!', '?']) {
        said.push('.');
    }
    said
}

/// The command its maker gives to install `harness` on macOS and Linux.
pub fn install_command(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
        Harness::Codex => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        Harness::Pi => "curl -fsSL https://pi.dev/install.sh | sh",
        Harness::Agy => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        Harness::OpenCode => "curl -fsSL https://opencode.ai/v2/install | bash",
    }
}

/// The mode a launch starts the agent in: the blank session's, with its
/// approvals leading where the harness has an approvals mode.
pub fn chosen_mode(facts: &Facts) -> Option<rampant_model::AgentMode> {
    use rampant_model::{AgentMode, ApprovalMode};
    if !facts.caps().approvals_mode {
        return facts.mode;
    }
    match (facts.approvals, facts.mode) {
        (ApprovalMode::Skip, None) => None,
        (ApprovalMode::Skip, Some(_)) => Some(AgentMode::Bypass),
        (ApprovalMode::Ask, None | Some(AgentMode::Bypass)) => Some(AgentMode::Default),
        (ApprovalMode::Ask, mode) => mode,
    }
}

fn launch_agent(facts: &Facts) -> LaunchAgent {
    LaunchAgent {
        harness: facts.harness,
        profile: None,
        model: facts.model.clone(),
        effort: facts.effort.clone(),
        mode: chosen_mode(facts),
        approvals: Some(facts.approvals),
        tier: None,
        confirm_tier: false,
    }
}

/// Where the blank session works, in a sentence.
pub fn caption(facts: &Facts) -> String {
    let path = || rampant_view::paths::tilde(&facts.cwd);
    match facts.place {
        Some(Place::Main) => "The agent works in the main checkout.".to_owned(),
        Some(Place::Worktree) => "The agent works in this branch's worktree.".to_owned(),
        Some(Place::Folder) => {
            format!(
                "The agent works in {}, which isn't a git repository.",
                path()
            )
        }
        Some(Place::Home) => "The agent works in your home folder.".to_owned(),
        None => format!("The agent works in {}.", path()),
    }
}

/// What brings an agent that can't run nearer to running, as the
/// desktop app's first-run note says it; `None` for one that can run.
pub fn setup_step(availability: &Availability) -> Option<String> {
    Some(match availability {
        Availability::Ready {} => return None,
        Availability::Missing { .. } => "install".to_owned(),
        Availability::SignedOut {} => "sign in".to_owned(),
        Availability::Unavailable { reason } => reason.clone(),
    })
}

/// Whether no agent can run where the session is: a first agent is to be
/// set up.
pub fn none_ready(facts: &Facts) -> bool {
    !(Harness::ALL.into_iter()).any(|h| facts.availability(h).ready())
}

/// The agents in the order the config lists them, else every one.
fn agent_order(ctx: &Ctx) -> Vec<Harness> {
    (ctx.sync.workspace().and_then(|w| w.config.as_ref()))
        .and_then(|c| c.agent_order.clone())
        .unwrap_or_else(|| Harness::ALL.to_vec())
}

/// While no agent can run, the first-run note: every agent in `order`
/// with its step, the one chosen marked, and the keys that take a step.
pub fn setup_lines(facts: &Facts, order: &[Harness]) -> Option<Vec<(Kind, String)>> {
    if !none_ready(facts) {
        return None;
    }
    let steps: Vec<(Harness, String, bool)> = (order.iter())
        .filter_map(|h| {
            let availability = facts.availability(*h);
            let blocked = matches!(availability, Availability::Unavailable { .. });
            Some((*h, setup_step(&availability)?, blocked))
        })
        .collect();
    let can_set_up = steps.iter().any(|(_, _, blocked)| !blocked);
    let title = match can_set_up {
        true => "Choose an agent to set up",
        false => "No agent can run here",
    };
    let mut lines = vec![(Kind::Wait, format!("⚠ {title}"))];
    for (harness, step, blocked) in steps {
        let mark = if harness == facts.harness { "›" } else { " " };
        let kind = if blocked { Kind::Faint } else { Kind::Text };
        lines.push((kind, format!("{mark} {} · {step}", harness.display_name())));
    }
    let act = match facts.worktree.is_some() {
        true => "",
        false => " (copies the command)",
    };
    lines.push((
        Kind::Faint,
        format!("alt-a choose · alt-i install · alt-s sign in{act} · alt-r check again"),
    ));
    Some(lines)
}

/// Why the session's own agent can't start, and what to do.
pub fn own_note(facts: &Facts) -> Option<String> {
    let (reason, fix) = facts.unavailable()?;
    let then = match fix.is_empty() {
        true => String::new(),
        false => format!(" {fix}, or choose another agent."),
    };
    Some(format!("{reason}, so this session can't start.{then}"))
}

/// The project's last agent can't run, so the session starts another.
pub fn fallback_note(facts: &Facts) -> Option<String> {
    let last = facts.last_harness.filter(|l| *l != facts.harness)?;
    let (reason, fix) = unavailable(last, &facts.availability(last))?;
    let name = last.as_str();
    let fix = match fix.is_empty() {
        true => String::new(),
        false => format!(" {fix} to use {name}."),
    };
    Some(format!(
        "{name} was last used here, but {reason}, so this starts {}.{fix}",
        facts.harness.display_name()
    ))
}

/// "a, b and 2 more won't be copied to the new worktree."
pub fn env_line(files: &[String]) -> String {
    let named = &files[..files.len().min(2)];
    let more = files.len() - named.len();
    let names = match (named, more) {
        ([a, b], 0) => format!("{a} and {b}"),
        (named, 0) => named.join(", "),
        (named, n) => format!("{} and {n} more", named.join(", ")),
    };
    format!("{names} won't be copied to the new worktree.")
}

/// The session commands act on: the one shown, else the sidebar's.
fn session_here(app: &App) -> Option<SessionId> {
    match app.here() {
        Some(Item::Session(id)) => Some(id),
        _ => None,
    }
}

/// Runs the keymap's new-agent and session commands. Returns whether it
/// handled `cmd`.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    match cmd {
        Cmd::NewWorktree => {
            let at = (app.worktree_target())
                .and_then(|w| crate::worktree::main_of(&app.sidebar.model, &w.project));
            match at {
                Some(main) => crate::worktree::new_agent(app, main, true, out),
                None => out.message(Tone::Plain, "Open a git project first"),
            }
        }
        Cmd::OpenBranch => branch::open_picker(app, None, out),
        Cmd::NewAgentIn => {
            let entries: Vec<crate::shell::menu::Entry> = (app.sidebar.model.projects.iter())
                .flat_map(|p| {
                    p.worktrees.iter().map(move |w| crate::shell::menu::Entry {
                        label: format!("{} · {}", p.name, w.label),
                        disabled: None,
                        pick: Pick::Work(Box::new(Do::NewAgent {
                            worktree: WorktreeRef {
                                project: p.id.clone(),
                                path: w.path.clone(),
                            },
                            form: false,
                        })),
                    })
                })
                .collect();
            if entries.is_empty() {
                out.message(Tone::Plain, "Open a project first");
            } else {
                let menu = crate::shell::menu::Menu::new("New agent in…", entries);
                out.ui(Ui::Overlay(Box::new(menu)));
            }
        }
        Cmd::ForkSession => match session_here(app) {
            Some(session) => match moving::fork_blocked(app, session) {
                Some(why) => out.message(Tone::Plain, format!("Can't fork: {why}")),
                None => crate::worktree::run(app, Do::Fork(session), out),
            },
            None => out.message(Tone::Plain, "No agent to fork"),
        },
        Cmd::HandOver => match session_here(app).and_then(|s| moving::handover_menu(app, s)) {
            Some(menu) => out.ui(Ui::Overlay(Box::new(menu))),
            None => out.message(Tone::Plain, "No agent to hand over"),
        },
        Cmd::MoveToWorktree => match session_here(app) {
            Some(session) => moving::move_command(app, session, out),
            None => out.message(Tone::Plain, "No agent to move"),
        },
        Cmd::EditLastPrompt => match session_here(app) {
            Some(session) => rewind_command(app, session, out),
            None => out.message(Tone::Plain, "No agent to rewind"),
        },
        Cmd::ChooseAgent => match session_here(app) {
            Some(session) if is_blank(app, session) => {
                let sheet = Launch::new(session, false);
                out.ui(Ui::Overlay(Box::new(sheet)));
            }
            Some(_) => return false,
            None => out.message(Tone::Plain, "No new agent to choose for"),
        },
        _ => return false,
    }
    true
}

/// Opens the rewind sheet of `session`.
pub fn rewind_command(app: &App, session: SessionId, out: &mut Out) {
    let agent = (app.sidebar.model.agent(session))
        .map_or("The agent", |a| a.harness.display_name())
        .to_owned();
    let sheet = rewind::Rewind::new(session, agent, out);
    out.ui(Ui::Overlay(Box::new(sheet)));
}

/// The agent menu's entries for carrying the session on: fork, hand
/// over, move and rewind.
pub fn agent_entries(app: &App, session: SessionId) -> Vec<crate::shell::menu::Entry> {
    let work = |what| Pick::Work(Box::new(what));
    let move_blocked = moving::move_blocked(app, session).filter(|_| {
        // A move that waits is called off from the same entry.
        app.sidebar.model.move_of(session).is_none()
    });
    vec![
        crate::shell::menu::Entry {
            label: "Fork".into(),
            disabled: moving::fork_blocked(app, session).map(str::to_owned),
            pick: work(Do::Fork(session)),
        },
        crate::shell::menu::Entry {
            label: "Hand over to…".into(),
            disabled: None,
            pick: work(Do::HandOverMenu(session)),
        },
        crate::shell::menu::Entry {
            label: match app.sidebar.model.move_of(session) {
                Some(_) => "Cancel the move".into(),
                None => "Move to worktree…".into(),
            },
            disabled: move_blocked,
            pick: work(Do::MoveMenu(session)),
        },
        crate::shell::menu::Entry {
            label: "Rewind…".into(),
            disabled: None,
            pick: work(Do::Rewind(session)),
        },
    ]
}

/// Whether `session` is a new agent tab's blank session.
fn is_blank(app: &App, session: SessionId) -> bool {
    (app.sync.index())
        .and_then(|rows| Facts::of(rows, session))
        .is_some_and(|f| f.blank)
}

/// Where the new agent works.
#[derive(Clone, Debug, PartialEq)]
pub enum Spot {
    /// Where the blank session is.
    Here,
    /// A new worktree, its branch named in the form.
    New,
    /// An existing branch or a pull request, in a new worktree.
    Picked(Picked),
    /// Another of the project's worktrees.
    Worktree { path: String, label: String },
    /// A server's project.
    Remote {
        server: ServerId,
        server_name: String,
        project: ProjectId,
        project_name: String,
        /// One of its worktrees, else a new one.
        existing: Option<(String, String)>,
    },
    /// A server, on this worktree's files, which go there first.
    Files {
        server: ServerId,
        server_name: String,
    },
}

impl Spot {
    fn label(&self, facts: &Facts) -> String {
        match self {
            Spot::Here => match &facts.worktree {
                Some((_, Some(branch))) => format!("here · {branch}"),
                _ => format!("here · {}", rampant_view::paths::basename(&facts.cwd)),
            },
            Spot::New => "a new worktree".into(),
            Spot::Picked(Picked::Branch { name, .. }) => format!("a new worktree of {name}"),
            Spot::Picked(Picked::Pull { number, .. }) => format!("a new worktree of #{number}"),
            Spot::Picked(Picked::New(name)) => format!("a new worktree, {name}"),
            Spot::Picked(Picked::Worktree(at)) => rampant_view::paths::basename(&at.path).into(),
            Spot::Worktree { label, .. } => label.clone(),
            Spot::Remote {
                server_name,
                project_name,
                existing,
                ..
            } => match existing {
                Some((_, branch)) => format!("{branch} · {project_name} on {server_name}"),
                None => format!("a new worktree of {project_name} on {server_name}"),
            },
            Spot::Files { server_name, .. } => format!("these files on {server_name}"),
        }
    }

    /// It starts somewhere other than the blank session: the composer's
    /// prompt comes to the sheet.
    fn elsewhere(&self) -> bool {
        *self != Spot::Here
    }
}

/// What a chooser of the sheet picks.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    Agent(Harness),
    Spot(Spot),
    FromBranch,
}

/// Which line has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Prompt,
    Branch,
    Base,
}

/// What the sheet waits on.
#[derive(Clone, Debug, PartialEq)]
enum Going {
    /// A `CreateWorktree`, its op's row telling how it goes.
    Create {
        id: ActionId,
        naming: bool,
    },
    /// A `NewSession` in an existing worktree, then the prompt's `Send`.
    Session(ActionId),
    Send {
        id: ActionId,
        session: SessionId,
    },
    /// The sheet's own `SetHarness` and other small actions.
    Act(ActionId),
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Env,
    Branches,
}

/// The launch sheet over a blank session: see the [module](self).
pub struct Launch {
    pub session: SessionId,
    pub composer: Composer,
    pub spot: Spot,
    pub field: Field,
    pub branch: Input,
    pub base: Input,
    chooser: Option<FuzzyList<Choice>>,
    picker: Option<branch::Branches>,
    /// The prompt the form starts with, put in the composer once it is
    /// open.
    prompt: Option<String>,
    /// What the composer handed over, kept to give back on a failure.
    held: Option<(String, Vec<Attachment>)>,
    going: Vec<Going>,
    env: Option<Vec<String>>,
    env_hidden: bool,
    branches: Option<Vec<CheckoutBranch>>,
    asking: Vec<(FetchReq, Ask)>,
    asked: Vec<(FetchId, Ask)>,
    pub problem: Option<String>,
    stopping: bool,
    /// The sheet is done with: the agent started or the session went.
    done: bool,
    /// What fills the sheet in once the blank session's facts are there
    /// and actions can go ([`Self::prefill`]).
    prefill: Option<Prefill>,
    /// What filled it in: the model, effort and issue the agent starts
    /// with.
    prefilled: Option<Prefill>,
    /// The prompt goes once rampantd took the prefill's model and effort.
    send_after: bool,
    /// No agent could run: once one can, the session starts it.
    awaits_agent: bool,
}

impl Launch {
    pub fn new(session: SessionId, form: bool) -> Self {
        Self::with(
            session,
            Launching {
                form,
                prompt: None,
                prefill: None,
            },
        )
    }

    pub fn with(session: SessionId, launching: Launching) -> Self {
        // A new worktree's fields left by the session's last sheet.
        let kept = crate::kept::take_form(session);
        let form = launching.form || kept.is_some();
        let kept = kept.unwrap_or_default();
        let mut composer = Composer::new(session);
        composer.hold_sends(form);
        Self {
            session,
            composer,
            spot: match form {
                true => Spot::New,
                false => Spot::Here,
            },
            field: Field::Prompt,
            branch: Input::new(kept.branch),
            base: Input::new(kept.base),
            chooser: None,
            picker: None,
            prompt: launching.prompt,
            held: None,
            going: Vec::new(),
            env: None,
            env_hidden: false,
            branches: None,
            asking: Vec::new(),
            asked: Vec::new(),
            problem: None,
            stopping: false,
            done: false,
            prefill: launching.prefill,
            prefilled: None,
            send_after: false,
            awaits_agent: false,
        }
    }

    /// Fills the sheet in as its prefill says, once the blank session's
    /// facts are there and actions can go, as the desktop app's chat does:
    /// a new worktree for the issue or checking out the pull request, the
    /// model and effort, and the prompt, sent if it says so.
    fn apply_prefill(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(facts) = self.facts(ctx) else {
            return;
        };
        if self.prefill.is_none() || !ctx.sync.state().can_act() {
            return;
        }
        let Some(prefill) = self.prefill.take() else {
            return;
        };
        // A session that ran meanwhile isn't the sheet's to fill in.
        if !facts.blank {
            return;
        }
        if prefill.worktree && self.project(ctx).is_some() {
            let spot = match &prefill.pull {
                Some(pull) => Spot::Picked(Picked::Pull {
                    number: pull.number,
                    url: pull.url.clone(),
                    title: pull.title.clone(),
                }),
                None => Spot::New,
            };
            self.go_to(ctx, spot, out);
        }
        // The model first: it decides which efforts there are.
        let session = self.session;
        if let Some(model) = &prefill.model {
            let id = out.act(Action::SetModel {
                session,
                model: model.clone(),
                picked: false,
            });
            self.going.push(Going::Act(id));
        }
        if let Some(effort) = &prefill.effort {
            let id = out.act(Action::SetEffort {
                session,
                effort: effort.clone(),
                picked: false,
            });
            self.going.push(Going::Act(id));
        }
        self.composer.set_text(ctx, &prefill.prompt, out);
        let (send, chooses) = (prefill.send, prefill.chooses());
        self.prefilled = Some(prefill);
        match (send, self.spot.elsewhere()) {
            (false, _) => {}
            // A new worktree's create carries the choices.
            (true, true) => {
                let prompt = self.composer.text().to_owned();
                self.composer.set_text(ctx, "", out);
                self.submit(ctx, prompt, Vec::new(), out);
            }
            (true, false) if chooses => self.send_after = true,
            (true, false) => self.send_here(ctx, out),
        }
    }

    /// Once a first agent can run, has the session that waited for one
    /// start it, as the desktop app does: until then it was set to one
    /// that can't.
    fn follow_setup(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(facts) = self.facts(ctx).filter(|f| f.blank) else {
            return;
        };
        if none_ready(&facts) {
            self.awaits_agent = true;
            return;
        }
        if !std::mem::take(&mut self.awaits_agent)
            || facts.availability(facts.harness).ready()
            || !ctx.sync.state().can_act()
        {
            return;
        }
        let order = agent_order(ctx);
        let ready = |h: Harness| facts.availability(h).ready();
        let next = rampant_protocol::pane::ready_harness(facts.last_harness, Some(&order), ready);
        if let Some(harness) = next {
            let session = self.session;
            let id = out.act(Action::SetHarness { session, harness });
            self.going.push(Going::Act(id));
        }
    }

    /// Sends the composer's prompt in the blank session itself.
    fn send_here(&mut self, ctx: &Ctx, out: &mut Out) {
        self.composer.send_now(ctx, out);
        if !self.composer.take_sent().is_empty() {
            self.done = true;
            out.ui(Ui::Close);
            out.ui(Ui::FocusMain);
        }
    }

    /// The model the agent starts with: the prefill's, else the session's.
    fn model(&self, facts: &Facts) -> Option<String> {
        let chosen = self.prefilled.as_ref().and_then(|p| p.model.clone());
        chosen.or_else(|| facts.model.clone())
    }

    fn effort(&self, facts: &Facts) -> Option<String> {
        let chosen = self.prefilled.as_ref().and_then(|p| p.effort.clone());
        chosen.or_else(|| facts.effort.clone())
    }

    fn facts(&self, ctx: &Ctx) -> Option<Facts> {
        Facts::of(ctx.sync.index()?, self.session)
    }

    fn ask(&mut self, req: FetchReq, ask: Ask, out: &mut Out) {
        self.asking.push((req.clone(), ask));
        out.fetch(req);
    }

    /// The local project a new worktree is made in.
    fn project(&self, ctx: &Ctx) -> Option<ProjectId> {
        let facts = self.facts(ctx)?;
        matches!(facts.place, Some(Place::Main | Place::Worktree))
            .then_some(facts.project)
            .flatten()
    }

    /// Goes to `spot`, asking what its form needs.
    pub fn go_to(&mut self, ctx: &Ctx, spot: Spot, out: &mut Out) {
        self.problem = None;
        let local_new = matches!(spot, Spot::New | Spot::Picked(_));
        if let Spot::Picked(Picked::New(name)) = &spot {
            self.branch.set(name.clone());
        }
        let spot = match spot {
            Spot::Picked(Picked::New(_)) => Spot::New,
            Spot::Picked(Picked::Worktree(at)) => Spot::Worktree {
                label: crate::worktree::label(ctx.sidebar, &at),
                path: at.path,
            },
            spot => spot,
        };
        self.composer.hold_sends(spot.elsewhere());
        self.spot = spot;
        if self.spot != Spot::New {
            self.field = Field::Prompt;
        }
        if local_new && let Some(project) = self.project(ctx) {
            if self.env.is_none() && !self.env_hidden {
                self.env = Some(Vec::new());
                self.ask(
                    FetchReq::MissingEnv {
                        project: project.clone(),
                    },
                    Ask::Env,
                    out,
                );
            }
            if self.branches.is_none() {
                self.branches = Some(Vec::new());
                let req = FetchReq::CheckoutBranches {
                    project,
                    ask_remotes: false,
                };
                self.ask(req, Ask::Branches, out);
            }
        }
    }

    fn open_agents(&mut self, ctx: &Ctx) {
        let Some(facts) = self.facts(ctx) else {
            return;
        };
        let order = (ctx.sync.workspace().and_then(|w| w.config.as_ref()))
            .and_then(|c| c.agent_order.clone())
            .unwrap_or_else(|| Harness::ALL.to_vec());
        let entries = (order.into_iter())
            .map(|h| {
                let why = unavailable(h, &availability(&facts.harnesses, h)).map(|(w, _)| w);
                let entry = Entry::new(Choice::Agent(h), h.display_name());
                let entry = match h == facts.harness {
                    true => entry.detail("✓"),
                    false => entry,
                };
                match why {
                    Some(why) => entry.detail(why),
                    None => entry,
                }
            })
            .collect();
        let mut list = FuzzyList::new("› ", "Choose an agent").filter(Filter::AsGiven);
        list.set_entries(entries);
        list.select_where(|c| *c == Choice::Agent(facts.harness));
        self.chooser = Some(list);
    }

    fn open_spots(&mut self, ctx: &Ctx) {
        let Some(facts) = self.facts(ctx) else {
            return;
        };
        let git = matches!(facts.place, Some(Place::Main | Place::Worktree));
        let mut entries =
            vec![Entry::new(Choice::Spot(Spot::Here), "Here").detail(caption(&facts))];
        if git {
            entries
                .push(Entry::new(Choice::Spot(Spot::New), "New worktree").detail("a new branch"));
            entries.push(
                Entry::new(Choice::FromBranch, "From a branch or PR…")
                    .detail("checked out in a new worktree"),
            );
        }
        let here = facts.worktree.as_ref().map(|(w, _)| w.path.clone());
        for w in &facts.worktrees {
            if Some(&w.at.path) == here.as_ref() {
                continue;
            }
            let label = (w.branch.clone())
                .unwrap_or_else(|| rampant_view::paths::basename(&w.at.path).to_owned());
            let spot = Spot::Worktree {
                path: w.at.path.clone(),
                label: label.clone(),
            };
            let entry = Entry::new(Choice::Spot(spot), label).group("Worktrees");
            entries.push(match w.main {
                true => entry.detail("main checkout"),
                false => entry,
            });
        }
        for server in ctx.env.hosts.servers() {
            if server.status != rampant_remote::hosts::HostStatus::Ready {
                continue;
            }
            let group = format!("On {}", server.name());
            // This worktree's files, committed or not, go there first.
            if git && facts.worktree.is_some() {
                let spot = Spot::Files {
                    server: server.id().clone(),
                    server_name: server.name().to_owned(),
                };
                entries.push(
                    Entry::new(Choice::Spot(spot), "Use current files")
                        .detail("this worktree's files, sent there first")
                        .group(group.clone()),
                );
            }
            for p in &server.projects {
                let spot = |existing| Spot::Remote {
                    server: server.id().clone(),
                    server_name: server.name().to_owned(),
                    project: p.id.clone(),
                    project_name: p.name.clone(),
                    existing,
                };
                entries.push(
                    Entry::new(
                        Choice::Spot(spot(None)),
                        format!("{} · new worktree", p.name),
                    )
                    .group(group.clone()),
                );
                for (path, branch) in &p.worktrees {
                    let what = Choice::Spot(spot(Some((path.clone(), branch.clone()))));
                    entries.push(
                        Entry::new(what, format!("{} · {branch}", p.name)).group(group.clone()),
                    );
                }
            }
        }
        let mut list = FuzzyList::new("› ", "Where the agent works").filter(Filter::AsGiven);
        list.set_entries(entries);
        let spot = self.spot.clone();
        list.select_where(|c| *c == Choice::Spot(spot.clone()));
        self.chooser = Some(list);
    }

    fn chose(&mut self, ctx: &Ctx, choice: Choice, out: &mut Out) {
        self.chooser = None;
        match choice {
            Choice::Agent(harness) => {
                let session = self.session;
                let id = out.act(Action::SetHarness { session, harness });
                self.going.push(Going::Act(id));
            }
            Choice::Spot(spot) => self.go_to(ctx, spot, out),
            Choice::FromBranch => {
                if let Some(project) = self.project(ctx) {
                    let ring = vec![project.clone()];
                    self.picker =
                        Some(branch::Branches::new(project, ring, ctx.sidebar, true, out));
                }
            }
        }
    }

    /// Why the form can't start the agent now, if it can't.
    fn check(&self, ctx: &Ctx, prompt: &str, attachments: &[Attachment]) -> Option<String> {
        let chosen = matches!(self.spot, Spot::Picked(_));
        if prompt.trim().is_empty() && attachments.is_empty() && !chosen {
            return Some("Write a prompt to start with.".into());
        }
        if self.spot == Spot::New {
            let name = self.branch.text().trim();
            if !name.is_empty() {
                if invalid_name(name) {
                    return Some(format!("{name} isn't a valid branch name."));
                }
                let has = (self.facts(ctx).into_iter().flat_map(|f| f.worktrees)).any(|w| {
                    w.branch
                        .as_deref()
                        .is_some_and(|b| b.eq_ignore_ascii_case(name))
                });
                if has {
                    return Some(format!("{name} already has a worktree."));
                }
                let branch = (self.branches.iter().flatten())
                    .any(|b| b.remote.is_none() && b.name.eq_ignore_ascii_case(name));
                if branch {
                    return Some(format!("{name} exists as a branch with no worktree."));
                }
            }
            let base = self.base.text().trim();
            if !base.is_empty() && invalid_name(base) {
                return Some("That isn't a branch name git takes for a base.".into());
            }
        }
        if !matches!(self.spot, Spot::Remote { .. } | Spot::Files { .. })
            && !ctx.sync.state().connected()
        {
            return Some("rampantd isn't connected.".into());
        }
        None
    }

    /// Starts the agent where the sheet says, with what the composer
    /// handed over.
    fn submit(&mut self, ctx: &Ctx, prompt: String, attachments: Vec<Attachment>, out: &mut Out) {
        let Some(facts) = self.facts(ctx) else {
            return;
        };
        if let Some(problem) = self.check(ctx, &prompt, &attachments) {
            self.problem = Some(problem);
            return;
        }
        self.problem = None;
        let prompt = prompt.trim().to_owned();
        match self.spot.clone() {
            Spot::Here => {}
            Spot::New | Spot::Picked(_) => {
                let Some(project) = self.project(ctx) else {
                    return;
                };
                let (name, base, pr) = match &self.spot {
                    Spot::Picked(Picked::Branch { name, .. }) => (name.clone(), None, None),
                    Spot::Picked(Picked::Pull { url, .. }) => {
                        (String::new(), None, Some(url.clone()))
                    }
                    _ => {
                        let base = self.base.text().trim().to_owned();
                        (
                            self.branch.text().trim().to_owned(),
                            (!base.is_empty()).then_some(base),
                            None,
                        )
                    }
                };
                let naming = name.is_empty() && pr.is_none() && !prompt.is_empty();
                // The issue the worktree is for, kept with it.
                let issue = (self.prefilled.as_ref()).and_then(|p| p.issue.clone());
                let id = out.act(Action::CreateWorktree {
                    start: None,
                    project,
                    name,
                    base,
                    pr,
                    prompt: (!prompt.is_empty()).then(|| prompt.clone()),
                    attachments: attachments.clone(),
                    agent: true,
                    harness: facts.harness,
                    from: None,
                    model: self.model(&facts),
                    effort: self.effort(&facts),
                    mode: chosen_mode(&facts),
                    issue: issue.as_ref().map(|i| i.number),
                    issue_title: issue.map(|i| i.title),
                    last_picked: false,
                });
                self.going.push(Going::Create { id, naming });
                self.held = Some((prompt, attachments));
                self.composer.set_text(ctx, "", out);
            }
            Spot::Worktree { path, .. } => {
                let id = out.act(Action::NewSession {
                    parent: None,
                    cwd: path,
                    harness: facts.harness,
                    resume: None,
                    fork: false,
                    ask_approvals: matches!(facts.approvals, rampant_model::ApprovalMode::Ask),
                    model: self.model(&facts),
                    effort: self.effort(&facts),
                    mode: chosen_mode(&facts),
                    last_picked: false,
                });
                self.going.push(Going::Session(id));
                self.held = Some((prompt, attachments));
                self.composer.set_text(ctx, "", out);
            }
            Spot::Files { server, .. } => {
                let Some((worktree, _)) = facts.worktree.clone() else {
                    return;
                };
                let with = crate::remote::transfer::UseFiles {
                    server,
                    worktree,
                    prompt,
                    attachments,
                    agent: launch_agent(&facts),
                    origin: Some(self.session),
                    again: None,
                };
                self.composer.set_text(ctx, "", out);
                out.ui(Ui::Close);
                out.ui(Ui::Remote(crate::remote::Request::UseFiles(Box::new(with))));
            }
            Spot::Remote {
                server,
                project,
                project_name,
                existing,
                ..
            } => {
                let place = match existing {
                    Some((path, branch)) => LaunchPlace::Existing {
                        path,
                        branch: Some(branch),
                    },
                    None => LaunchPlace::NewWorktree {
                        start: None,
                        base: None,
                        name: None,
                    },
                };
                let label = prompt
                    .lines()
                    .next()
                    .unwrap_or("Agent")
                    .chars()
                    .take(60)
                    .collect();
                let launch = crate::remote::launch::Launch {
                    choice: LaunchChoice {
                        project,
                        project_name,
                        place,
                    },
                    agent: launch_agent(&facts),
                    prompt,
                    attachments,
                    label,
                    origin: None,
                };
                self.composer.set_text(ctx, "", out);
                self.done = true;
                out.ui(Ui::Close);
                let what = Do::RemoteLaunch {
                    server,
                    launch: Box::new(launch),
                    blank: Some(self.session),
                };
                out.ui(Ui::Shell(Pick::Work(Box::new(what))));
            }
        }
    }

    /// Puts the prompt back after a failure, saying why.
    fn failed(&mut self, ctx: &Ctx, why: String, out: &mut Out) {
        if let Some((text, _)) = self.held.take()
            && self.composer.text().is_empty()
        {
            self.composer.set_text(ctx, &text, out);
        }
        self.stopping = false;
        self.problem = Some(why);
    }

    /// The agent started as `session`: it takes the blank tab's place.
    fn started(&mut self, session: SessionId, out: &mut Out) {
        self.held = None;
        self.done = true;
        out.ui(Ui::Close);
        let what = Do::Started {
            blank: self.session,
            session,
        };
        out.ui(Ui::Shell(Pick::Work(Box::new(what))));
    }

    fn creating(&self) -> Option<(ActionId, bool)> {
        self.going.iter().find_map(|g| match g {
            Going::Create { id, naming } => Some((*id, *naming)),
            _ => None,
        })
    }

    fn busy(&self) -> bool {
        (self.going.iter()).any(|g| !matches!(g, Going::Act(_)))
    }

    /// The lines over the composer.
    fn lines(&self, ctx: &Ctx) -> Vec<(Kind, String)> {
        let mut lines = Vec::new();
        let Some(facts) = self.facts(ctx) else {
            lines.push((Kind::Faint, "Loading…".into()));
            return lines;
        };
        let agent = facts.harness.display_name();
        let alt = |k: &str| format!("alt-{k}");
        lines.push((
            Kind::Text,
            format!(
                "Agent  {agent}  ({})      Where  {}  ({})",
                alt("a"),
                self.spot.label(&facts),
                alt("l")
            ),
        ));
        let what = match &self.spot {
            Spot::Here => caption(&facts),
            Spot::New => "The agent works in a new worktree.".into(),
            Spot::Picked(Picked::Pull { number, title, .. }) => {
                format!("The agent works in a new worktree of #{number}: {title}.")
            }
            Spot::Picked(_) => "The agent works in a new worktree of that branch.".into(),
            Spot::Worktree { label, .. } => format!("The agent works in {label}'s worktree."),
            Spot::Remote { server_name, .. } => format!("The agent works on {server_name}."),
            Spot::Files { server_name, .. } => format!(
                "The agent works on {server_name}, on this worktree's files: they go there first."
            ),
        };
        lines.push((Kind::Muted, what));
        let order = agent_order(ctx);
        if let Some(setup) = setup_lines(&facts, &order) {
            lines.extend(setup);
        } else if let Some(note) = own_note(&facts) {
            lines.push((Kind::Wait, format!("⚠ {note}")));
            let mut keys = Vec::new();
            match facts.availability(facts.harness) {
                Availability::Missing { .. } => keys.push(format!("{} install", alt("i"))),
                Availability::SignedOut { .. } => keys.push(format!("{} sign in", alt("s"))),
                _ => {}
            }
            keys.push(format!("{} check again", alt("r")));
            lines.push((Kind::Faint, keys.join(" · ")));
        } else if let Some(note) = fallback_note(&facts) {
            lines.push((Kind::Wait, format!("⚠ {note}")));
        }
        if let Some(files) = self.env.as_ref().filter(|f| !f.is_empty())
            && !facts.env_hint_hidden
            && !self.env_hidden
            && matches!(self.spot, Spot::New | Spot::Picked(_))
        {
            lines.push((Kind::Wait, format!("⚠ {}", env_line(files))));
            lines.push((
                Kind::Faint,
                format!(
                    "{} set up worktrees… · {} don't show again",
                    alt("e"),
                    alt("h")
                ),
            ));
        }
        if let Some((id, naming)) = self.creating() {
            match crate::worktree::setup::row(ctx, id) {
                Some(row) => {
                    let now = rampant_view::sidebar::now_ms();
                    let step = match row.steps.get(row.step as usize) {
                        Some(label) => {
                            format!("{label} · step {} of {}", row.step + 1, row.steps.len())
                        }
                        None => "Starting the agent…".to_owned(),
                    };
                    let branch = row.branch.clone().unwrap_or_default();
                    lines.push((Kind::Strong, format!("{branch}  {step}")));
                    lines.extend(crate::worktree::setup::lines(row, now));
                }
                None if self.stopping => lines.push((Kind::Faint, "Stopping…".into())),
                None if naming => lines.push((Kind::Faint, "Naming the worktree…".into())),
                None => lines.push((Kind::Faint, "Creating the worktree…".into())),
            }
        } else if self.busy() {
            lines.push((Kind::Faint, "Starting the agent…".into()));
        }
        if let Some(problem) = &self.problem {
            lines.push((Kind::Bad, problem.clone()));
        }
        lines
    }

    /// The footer's keys.
    fn hints(&self) -> String {
        let mut hints = vec!["alt-a agent", "alt-l where"];
        if self.spot == Spot::New {
            hints.push("alt-n branch");
            hints.push("alt-b base");
        }
        hints.push(match self.creating() {
            Some(_) => "Esc stop",
            None => "Esc close",
        });
        hints.join(" · ")
    }

    fn sheet_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let facts = self.facts(ctx);
        if is(p, "alt-a") {
            self.open_agents(ctx);
        } else if is(p, "alt-l") {
            self.open_spots(ctx);
        } else if is(p, "alt-n") && self.spot == Spot::New {
            self.field = Field::Branch;
        } else if is(p, "alt-b") && self.spot == Spot::New {
            self.field = Field::Base;
        } else if is(p, "alt-r") {
            let id = out.act(Action::RecheckHarnesses {});
            self.going.push(Going::Act(id));
        } else if (is(p, "alt-i") || is(p, "alt-s"))
            && let Some(facts) = &facts
            && facts.worktree.is_none()
        {
            // Without a folder to open a terminal in, the command is
            // copied to run elsewhere.
            let harness = facts.harness;
            let command = match is(p, "alt-i") {
                true => install_command(harness).to_owned(),
                false => (facts.harnesses.iter())
                    .find(|r| r.harness == harness && !r.sign_in.is_empty())
                    .map(|r| r.sign_in.clone())
                    .unwrap_or_else(|| harness.sign_in_command(harness.as_str())),
            };
            out.effect(crate::app::Effect::Copy(command));
            out.message(Tone::Good, "Copied the command");
        } else if (is(p, "alt-i") || is(p, "alt-s"))
            && let Some(facts) = &facts
            && let Some((worktree, _)) = facts.worktree.clone()
        {
            let harness = facts.harness;
            let (command, name) = match is(p, "alt-i") {
                true => (
                    install_command(harness).to_owned(),
                    format!("Install {}", harness.display_name()),
                ),
                false => {
                    let command = (facts.harnesses.iter())
                        .find(|r| r.harness == harness && !r.sign_in.is_empty())
                        .map(|r| r.sign_in.clone())
                        .unwrap_or_else(|| harness.sign_in_command(harness.as_str()));
                    let name = match harness {
                        Harness::Pi => "Pi · type /login to sign in".to_owned(),
                        h => format!("Sign in to {}", h.display_name()),
                    };
                    (command, name)
                }
            };
            let what = Do::Command {
                worktree,
                command,
                name,
            };
            out.ui(Ui::Shell(Pick::Work(Box::new(what))));
        } else if is(p, "alt-e")
            && let Some(project) = self.project(ctx)
        {
            out.ui(Ui::Close);
            out.ui(Ui::Shell(Pick::Work(Box::new(Do::SetUpWorktrees(project)))));
            out.ui(Ui::Shell(Pick::Work(Box::new(Do::Discard(self.session)))));
        } else if is(p, "alt-h")
            && let Some(project) = self.project(ctx)
        {
            self.env_hidden = true;
            let id = out.act(Action::HideEnvHint { project });
            self.going.push(Going::Act(id));
        } else {
            return false;
        }
        true
    }
}

impl View for Launch {
    fn title(&self, _: &Ctx) -> String {
        match self.spot {
            Spot::Here => "New agent".into(),
            _ => "New worktree".into(),
        }
    }

    fn topics(&self) -> Vec<rampant_protocol::Topic> {
        self.composer.topics()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.spot == Spot::New {
            self.go_to(ctx, Spot::New, out);
        }
        if let Some(prompt) = self.prompt.take() {
            self.composer.set_text(ctx, &prompt, out);
        }
        self.apply_prefill(ctx, out);
    }

    fn closed(&mut self, ctx: &Ctx, out: &mut Out) {
        self.composer.flush(ctx, out);
        // The new worktree's fields wait for the sheet to open again,
        // here or after a restart, unless it is done with.
        let started = (self.going.iter()).any(|g| !matches!(g, Going::Act(_)));
        if self.spot == Spot::New && !started && !self.done {
            let form = crate::kept::KeptForm {
                branch: self.branch.text().to_owned(),
                base: self.base.text().to_owned(),
            };
            crate::kept::leave_form(self.session, form);
        }
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        self.composer.woken(ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let hints_at = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
        let body = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        let composer_h = self.composer.height(body.width).min(body.height / 2).max(3);
        let composer = Rect::new(
            body.x,
            body.bottom().saturating_sub(composer_h),
            body.width,
            composer_h,
        );
        let top = Rect {
            height: body.height.saturating_sub(composer_h),
            ..body
        };
        if let Some(picker) = &self.picker {
            let list = Rect {
                height: top.height.saturating_sub(1),
                ..top
            };
            picker.list.render(theme, list, buf, None);
            let at = Rect::new(top.x, top.bottom().saturating_sub(1), top.width, 1);
            buf.set_line(
                at.x,
                at.y,
                &Line::styled(picker.hints(), theme.faint()),
                at.width,
            );
        } else if let Some(chooser) = &self.chooser {
            chooser.render(theme, top, buf, None);
        } else {
            let mut shown: Vec<Line> = Vec::new();
            let lines = self.lines(ctx);
            let (head, rest) = lines.split_at(lines.len().min(2));
            for (kind, text) in head {
                shown.push(Line::styled(text.clone(), kind.style(theme)));
            }
            let form_at = shown.len() as u16;
            if self.spot == Spot::New {
                shown.push(Line::raw(""));
                shown.push(Line::raw(""));
            }
            for (kind, text) in rest {
                shown.push(Line::styled(text.clone(), kind.style(theme)));
            }
            Paragraph::new(shown)
                .wrap(Wrap { trim: false })
                .render(top, buf);
            if self.spot == Spot::New {
                let row = |n: u16| Rect::new(top.x, top.y + form_at + n, top.width, 1);
                if form_at + 1 < top.height {
                    self.branch
                        .render("Branch  › ", "named from the prompt", theme, row(0), buf);
                    self.base
                        .render("Base    › ", "the project's base", theme, row(1), buf);
                }
            }
            self.composer.popup(ctx, top, buf);
        }
        self.composer.render(ctx, composer, buf);
        buf.set_line(
            hints_at.x,
            hints_at.y,
            &Line::from(Span::styled(self.hints(), theme.faint())),
            hints_at.width,
        );
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        if self.picker.is_some() || self.chooser.is_some() {
            return None;
        }
        let body = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        let composer_h = self.composer.height(body.width).min(body.height / 2).max(3);
        let form_at = 2u16;
        let row = |n: u16| Rect::new(area.x, area.y + form_at + n, area.width, 1);
        match self.field {
            Field::Branch => Some(self.branch.cursor_at("Branch  › ", row(0))),
            Field::Base => Some(self.base.cursor_at("Base    › ", row(1))),
            Field::Prompt => {
                let _ = ctx;
                self.composer.cursor(Rect::new(
                    body.x,
                    body.bottom().saturating_sub(composer_h),
                    body.width,
                    composer_h,
                ))
            }
        }
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if let Some(picker) = &mut self.picker {
            match picker.key(ctx.sidebar, p, out) {
                branch::Keyed::Picked(picked, _) => {
                    self.picker = None;
                    self.go_to(ctx, Spot::Picked(picked), out);
                }
                branch::Keyed::Nothing => {}
                branch::Keyed::Cancel => self.picker = None,
            }
            return true;
        }
        if let Some(chooser) = &mut self.chooser {
            match chooser.key(p) {
                Outcome::Chose => {
                    let picked = chooser.selected_entry().filter(|e| e.dim.is_none());
                    if let Some(choice) = picked.map(|e| e.value.clone()) {
                        self.chose(ctx, choice, out);
                    }
                }
                Outcome::Cancel => self.chooser = None,
                _ => {}
            }
            return true;
        }
        if self.sheet_key(ctx, key, out) {
            return true;
        }
        if self.field != Field::Prompt {
            if is(p, "escape") || is(p, "enter") || is(p, "tab") {
                self.field = match (self.field, is(p, "tab")) {
                    (Field::Branch, true) => Field::Base,
                    _ => Field::Prompt,
                };
                return true;
            }
            let input = match self.field {
                Field::Branch => &mut self.branch,
                _ => &mut self.base,
            };
            if input.key(p) == Edit::Changed {
                self.problem = None;
            }
            return true;
        }
        if is(p, "escape") {
            if let Some((id, _)) = self.creating() {
                match crate::worktree::setup::row(ctx, id).cloned() {
                    Some(row) => crate::worktree::setup::undo(&row, out),
                    None if !self.stopping => {
                        self.stopping = true;
                        out.act(Action::StopWorktreeOp {
                            op: id,
                            attempt: id,
                        });
                    }
                    None => {}
                }
                return true;
            }
            if self.composer.key(ctx, key, out) {
                return true;
            }
            out.ui(Ui::Close);
            if self.composer.text().trim().is_empty() && self.composer.attachments().is_empty() {
                self.done = true;
                out.ui(Ui::Shell(Pick::Work(Box::new(Do::Discard(self.session)))));
            } else {
                out.ui(Ui::FocusMain);
            }
            return true;
        }
        if self.busy() {
            return true;
        }
        let took = self.composer.key(ctx, key, out);
        if !self.composer.take_sent().is_empty() {
            // Sent here: the blank session is the agent now.
            self.done = true;
            out.ui(Ui::Close);
            out.ui(Ui::FocusMain);
        }
        if let Some((text, attachments)) = self.composer.take_held() {
            self.submit(ctx, text, attachments, out);
        }
        took || true
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        if let Some(picker) = &mut self.picker {
            picker.list.paste(text);
            picker.refill(ctx.sidebar);
            return true;
        }
        match self.field {
            Field::Branch | Field::Base => {
                let input = match self.field {
                    Field::Branch => &mut self.branch,
                    _ => &mut self.base,
                };
                let line: String = text.split_whitespace().collect();
                input.set(format!("{}{line}", input.text()));
            }
            Field::Prompt => self.composer.paste(ctx, text, out),
        }
        true
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        match cmd {
            // The new agent key again turns the new worktree's form on
            // and off, as the desktop app's does.
            Cmd::NewAgentTab | Cmd::NewWorktree => {
                let spot = match self.spot {
                    Spot::Here => Spot::New,
                    _ => Spot::Here,
                };
                self.go_to(ctx, spot, out);
                true
            }
            Cmd::ChooseAgent => {
                self.open_agents(ctx);
                true
            }
            _ => self.composer.command(ctx, cmd, out),
        }
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[rampant_protocol::Topic], out: &mut Out) {
        self.composer.changed(ctx, topics, out);
        self.apply_prefill(ctx, out);
        self.follow_setup(ctx, out);
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        self.composer.acked(ctx, id, result, out);
        let Some(at) = self.going.iter().position(|g| match g {
            Going::Create { id: i, .. } | Going::Session(i) | Going::Act(i) => *i == id,
            Going::Send { id: i, .. } => *i == id,
        }) else {
            return;
        };
        let going = self.going.remove(at);
        match (going, result) {
            (Going::Act(_), ActResult::Rejected { reason }) => {
                // A choice refused leaves the held prompt for the user.
                self.send_after = false;
                self.problem = Some(sentence(&describe(reason)))
            }
            (Going::Act(_), _) => {
                let answered = !(self.going.iter()).any(|g| matches!(g, Going::Act(_)));
                if answered && std::mem::take(&mut self.send_after) {
                    self.send_here(ctx, out);
                }
            }
            (
                Going::Create { .. },
                ActResult::Done {
                    created: Some(Created::Worktree { session, path, .. }),
                    ..
                },
            ) => match session {
                Some(session) => self.started(*session, out),
                None => {
                    let project = self.project(ctx);
                    self.done = true;
                    out.ui(Ui::Close);
                    if let Some(project) = project {
                        let what = Do::OpenedWorktree {
                            blank: self.session,
                            worktree: WorktreeRef {
                                project,
                                path: path.clone(),
                            },
                        };
                        out.ui(Ui::Shell(Pick::Work(Box::new(what))));
                    }
                }
            },
            (Going::Create { .. }, ActResult::Done { .. }) => {
                self.done = true;
                out.ui(Ui::Close)
            }
            (Going::Create { .. }, ActResult::Rejected { reason }) => {
                let why = match reason {
                    rampant_protocol::Rejection::WorktreeFailed(f) => sentence(&f.message),
                    other => sentence(&describe(other)),
                };
                self.failed(ctx, why, out)
            }
            (
                Going::Session(_),
                ActResult::Done {
                    created: Some(Created::Session { session }),
                    ..
                },
            ) => {
                let (text, attachments) = self.held.clone().unwrap_or_default();
                if text.is_empty() && attachments.is_empty() {
                    return self.started(*session, out);
                }
                let id = out.act(Action::Send {
                    session: *session,
                    text,
                    attachments,
                    mode: SendMode::Queue,
                    consumes_draft_rev: None,
                    from: None,
                    no_report: false,
                });
                self.going.push(Going::Send {
                    id,
                    session: *session,
                });
            }
            (Going::Session(_), ActResult::Done { .. }) => {
                self.failed(ctx, "rampantd made no session.".into(), out)
            }
            (Going::Session(_), ActResult::Rejected { reason }) => {
                self.failed(ctx, sentence(&describe(reason)), out)
            }
            (Going::Send { session, .. }, ActResult::Done { .. }) => self.started(session, out),
            (Going::Send { session, .. }, ActResult::Rejected { reason }) => {
                // The session is there; its prompt goes back to the
                // composer here, to send again.
                self.failed(ctx, sentence(&describe(reason)), out);
                let _ = session;
            }
        }
    }

    fn poll(&mut self, _: &Ctx, _: &mut Out) -> bool {
        // The setup's clock and log move while it runs.
        self.creating().is_some()
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.composer.fetch_sent(id, req);
        if let Some(picker) = &mut self.picker {
            picker.fetch_sent(id, req);
        }
        if let Some(at) = self.asking.iter().position(|(r, _)| r == req) {
            let (_, ask) = self.asking.remove(at);
            self.asked.push((id, ask));
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        self.composer.fetched(ctx, id, body, out);
        if let Some(picker) = &mut self.picker
            && picker.fetched(ctx.sidebar, id, body, out)
        {
            return;
        }
        let Some(at) = self.asked.iter().position(|(i, _)| *i == id) else {
            return;
        };
        let (_, ask) = self.asked.remove(at);
        match (ask, body) {
            (Ask::Env, Ok(FetchBody::MissingEnv { files })) => self.env = Some(files.clone()),
            (Ask::Branches, Ok(FetchBody::CheckoutBranches { branches, .. })) => {
                self.branches = Some(branches.clone())
            }
            (_, Err(e)) => {
                let _ = fetch_error(e);
            }
            _ => {}
        }
    }
}
