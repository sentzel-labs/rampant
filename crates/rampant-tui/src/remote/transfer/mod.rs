//! Moving work between this machine and a server, as the desktop app's
//! transfer sheet does, over everything:
//!
//! - **Copy a project to a server** ([`SeedMachine`]): pick one of this
//!   machine's Git projects, where it goes on the server, then its history
//!   is bundled here, sent over SSH and imported there.
//! - **Start an agent there on this worktree's files**
//!   ([`UseCurrentFilesMachine`]): the shown worktree's files, committed
//!   or not, go to the server's checkout of the same repository (or a copy
//!   made first) on a new branch, and an agent starts there on the prompt.
//! - **Bring changes back** ([`BringBackMachine`]): a server's worktree
//!   comes back to this machine's checkout as a new worktree.
//!
//! The machines are rampant-remote's, without I/O; [`runner::Runner`]
//! carries out what they ask. The sheet shows where each stands, its
//! progress and what failed, and takes the few fields each asks for.
//! Esc cancels a transfer under way, or closes.

pub mod runner;

use rampant_keymap::Pressed;
use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, FetchBody, FetchError, FetchId, FetchReq, LaunchRequestId, ProjectId, TransferMode,
    TransferPreview, WorktreeRef,
};
use rampant_remote::hosts::{HostId, local_display_name};
use rampant_remote::transfer::machine::{
    BringBackContext, BringBackEvent, BringBackMachine, BringBackState, Effect, Load,
    LocalGitProject, PairingStatus, RunnerReply, SeedContext, SeedEvent, SeedMachine, SeedState,
    UseCurrentFilesContext, UseCurrentFilesEvent, UseCurrentFilesMachine, UseCurrentFilesState,
    local_git_projects,
};
use rampant_remote::transfer::origin::{TransferOriginStore, read_local_origin_url};
use rampant_remote::transfer::runner::new_transfer_id;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use self::runner::{Done, On, Runner};
use super::{News, Request, ServerId};
use crate::keys::is;
use crate::pickers::input::{Edit, Input};
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// An agent to start on a server on this machine's worktree's files: what
/// the new agent sheet hands the transfer sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct UseFiles {
    pub server: ServerId,
    pub worktree: WorktreeRef,
    pub prompt: String,
    /// The draft's attachments, as this machine has them.
    pub attachments: Vec<rampant_model::Attachment>,
    pub agent: rampant_protocol::LaunchAgent,
    /// The chat whose draft it is.
    pub origin: Option<rampant_model::SessionId>,
    /// The server's project and what was sent there by the launch this
    /// one tries again.
    pub again: Option<(ProjectId, rampant_remote::launch::CurrentFiles)>,
}

/// The key that goes back from a copy's confirmation to the projects.
pub const BACK_KEY: &str = "ctrl-b";

/// Which of the three it is.
enum Flow {
    Seed(Box<SeedMachine>),
    Use(Box<UseCurrentFilesMachine>),
    Back(Box<BringBackMachine>),
}

/// What a list in the sheet picks.
#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Project(ProjectId),
    Suggestion(ProjectId, String),
    /// No checkout there: copy the project first.
    CopyFirst,
}

/// The field typed into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Dest,
    Branch,
    Prompt,
}

pub struct Sheet {
    flow: Flow,
    runner: Runner,
    list: FuzzyList<Pick>,
    /// The state shown last, to set the fields up again when it changes.
    shown: &'static str,
    field: Field,
    dest: Input,
    branch: Input,
    prompt: Input,
    /// What the machine asks first, run once it opens.
    first: Vec<Effect>,
}

/// The names a sheet of `server`'s goes by: this machine's and its.
fn names(ctx: &Ctx, server: &ServerId) -> Result<(String, String), String> {
    let info = (ctx.env.hosts.get(server)).ok_or("That server isn't registered")?;
    Ok((local_display_name().to_owned(), info.name().to_owned()))
}

/// This machine's store, which a pairing names.
fn source_store(ctx: &Ctx) -> String {
    ctx.sync.state().store_id().unwrap_or_default().to_owned()
}

fn local_projects(ctx: &Ctx) -> Vec<LocalGitProject> {
    (ctx.sync.index())
        .map(|index| local_git_projects(index.values()))
        .unwrap_or_default()
}

/// The context of copying a project of this machine's to `server`.
fn seed_context(
    ctx: &Ctx,
    server: &ServerId,
    continuation: Option<Box<UseCurrentFilesContext>>,
) -> Result<SeedContext, String> {
    let info = (ctx.env.hosts.get(server)).ok_or("That server isn't registered")?;
    Ok(SeedContext {
        server_id: server.clone(),
        host_name: info.name().to_owned(),
        dest_store_id: info.record.store_id.clone(),
        dest_channel: info.record.channel.clone(),
        source_store_id: source_store(ctx),
        local_projects: local_projects(ctx),
        continuation,
    })
}

impl Sheet {
    fn new(flow: Flow, first: Vec<Effect>, runner: Runner) -> Self {
        let mut list = FuzzyList::new("› ", "").filter(Filter::Fuzzy).ungrouped();
        list.empty = "Nothing to choose".into();
        let mut sheet = Self {
            flow,
            runner,
            list,
            shown: "",
            field: Field::Dest,
            dest: Input::default(),
            branch: Input::default(),
            prompt: Input::default(),
            first,
        };
        sheet.sync();
        sheet
    }

    /// Copying one of this machine's projects to `server`.
    pub fn copy_to(ctx: &Ctx, server: &ServerId) -> Result<Self, String> {
        let machine = SeedMachine::new(seed_context(ctx, server, None)?);
        let runner = Runner::new(server.clone(), names(ctx, server)?);
        Ok(Self::new(Flow::Seed(Box::new(machine)), Vec::new(), runner))
    }

    /// Starting an agent on `server` on the files of this machine's
    /// `worktree`, with no prompt yet.
    pub fn use_files(ctx: &Ctx, server: &ServerId, worktree: &WorktreeRef) -> Result<Self, String> {
        Self::start_on_files(
            ctx,
            UseFiles {
                server: server.clone(),
                worktree: worktree.clone(),
                prompt: String::new(),
                attachments: Vec::new(),
                agent: rampant_protocol::LaunchAgent {
                    harness: rampant_model::Harness::Claude,
                    profile: None,
                    model: None,
                    effort: None,
                    mode: None,
                    approvals: None,
                    tier: None,
                    confirm_tier: false,
                },
                origin: None,
                again: None,
            },
        )
    }

    /// Starting an agent as `with` says on the files of this machine's
    /// worktree, as the new agent sheet does with its prompt and agent.
    pub fn start_on_files(ctx: &Ctx, with: UseFiles) -> Result<Self, String> {
        let UseFiles {
            server,
            worktree,
            prompt,
            attachments,
            agent,
            origin,
            again,
        } = with;
        let (server, worktree) = (&server, &worktree);
        let info = (ctx.env.hosts.get(server)).ok_or("That server isn't registered")?;
        let (project, w) =
            (ctx.sidebar.worktree(worktree)).ok_or("That worktree isn't listed here")?;
        if project.kind != rampant_protocol::ProjectKind::Git {
            return Err(format!("{} isn't a Git project", project.name));
        }
        let context = UseCurrentFilesContext {
            server_id: server.clone(),
            host_name: info.name().to_owned(),
            dest_store_id: info.record.store_id.clone(),
            dest_channel: info.record.channel.clone(),
            source_store_id: source_store(ctx),
            local_project: project.id.clone(),
            local_project_name: project.name.clone(),
            local_worktree: worktree.clone(),
            local_branch: (!w.detached).then(|| w.label.clone()),
            base: w.base.clone(),
            origin_url: read_local_origin_url(std::path::Path::new(&worktree.path)),
            origin_session: origin,
            prompt,
            attachments,
            agent,
            again,
        };
        let (machine, first) = UseCurrentFilesMachine::new(context);
        let runner = Runner::new(server.clone(), names(ctx, server)?);
        Ok(Self::new(Flow::Use(Box::new(machine)), first, runner))
    }

    /// Bringing `server`'s `worktree` back to this machine.
    pub fn bring_back(
        ctx: &Ctx,
        server: &ServerId,
        worktree: &WorktreeRef,
    ) -> Result<Self, String> {
        let info = (ctx.env.hosts.get(server)).ok_or("That server isn't registered")?;
        let s = (ctx.hosts.get(server)).ok_or("That server isn't registered")?;
        let (project, w) =
            (s.model.worktree(worktree)).ok_or("That worktree isn't listed there")?;
        let host = HostId::Remote(server.clone());
        let origin = (ctx.env.paths.as_ref()).and_then(|p| {
            TransferOriginStore::in_dir(&p.data_dir)
                .get(&host, worktree)
                .cloned()
        });
        let local_projects = local_projects(ctx);
        let verified = (origin.as_ref())
            .and_then(|o| o.local_project.as_ref())
            .and_then(|id| local_projects.iter().find(|p| p.project == *id));
        let (local_project, local_project_name) = match verified {
            Some(p) => (Some(p.project.clone()), p.name.clone()),
            None => (None, String::new()),
        };
        let working = (w.agents.iter())
            .any(|a| matches!(a.status, rampant_protocol::SessionStatus::Working {}));
        let base = (origin.as_ref())
            .and_then(|o| o.departure_tip.clone())
            .or_else(|| w.base.clone());
        let context = BringBackContext {
            server_id: server.clone(),
            host_name: info.name().to_owned(),
            dest_store_id: info.record.store_id.clone(),
            dest_channel: info.record.channel.clone(),
            remote_project: project.id.clone(),
            remote_worktree: worktree.clone(),
            remote_branch: (!w.detached).then(|| w.label.clone()),
            remote_agent_working: working,
            local_project,
            local_project_name,
            local_projects,
            origin,
            base,
        };
        let (machine, first) = BringBackMachine::new(context);
        let runner = Runner::new(server.clone(), names(ctx, server)?);
        Ok(Self::new(Flow::Back(Box::new(machine)), first, runner))
    }

    fn host(&self) -> &str {
        &self.runner.names.1
    }

    /// The name of the state shown.
    fn state(&self) -> &'static str {
        match &self.flow {
            Flow::Seed(m) => match &m.state {
                SeedState::PickingLocalRepo { .. } => "seed-pick",
                SeedState::Confirming { .. } => "seed-confirm",
                SeedState::Running { .. } => "seed-run",
                SeedState::Failed { .. } => "seed-failed",
                SeedState::Done { .. } => "seed-done",
            },
            Flow::Use(m) => match &m.state {
                UseCurrentFilesState::ResolvingPairing { .. } => "use-pair",
                UseCurrentFilesState::Previewing { .. } => "use-preview",
                UseCurrentFilesState::Sending { .. } => "use-send",
                UseCurrentFilesState::HandedOff { .. } => "use-done",
            },
            Flow::Back(m) => match &m.state {
                BringBackState::PickingLocalRepo { .. } => "back-pick",
                BringBackState::Inspecting { .. } => "back-inspect",
                BringBackState::Returning { .. } => "back-run",
                BringBackState::Done { .. } => "back-done",
            },
        }
    }

    /// Sets the list and the fields up for the state the machine is in.
    fn sync(&mut self) {
        let state = self.state();
        let entered = state != self.shown;
        self.shown = state;
        let host = self.host().to_owned();
        let entries: Option<Vec<Entry<Pick>>> = match &self.flow {
            Flow::Seed(m) => match &m.state {
                SeedState::PickingLocalRepo { .. } => Some(projects(&m.ctx.local_projects)),
                SeedState::Confirming {
                    dest_path,
                    dest_edited,
                    ..
                } => {
                    if entered || (!dest_edited && self.dest.text() != dest_path) {
                        self.dest.set(dest_path.clone());
                    }
                    if entered {
                        self.field = Field::Dest;
                    }
                    None
                }
                _ => None,
            },
            Flow::Use(m) => match &m.state {
                UseCurrentFilesState::ResolvingPairing { status, .. } => Some(match status {
                    PairingStatus::Loading => Vec::new(),
                    PairingStatus::Suggestions { items, .. } => (items.iter())
                        .map(|s| {
                            Entry::new(
                                Pick::Suggestion(s.project_id.clone(), s.root.clone()),
                                s.root.clone(),
                            )
                            .detail(s.origin_url.clone().unwrap_or_default())
                        })
                        .collect(),
                    PairingStatus::NoMatch => {
                        vec![Entry::new(
                            Pick::CopyFirst,
                            format!("Create a copy on {host}…"),
                        )]
                    }
                }),
                UseCurrentFilesState::Previewing { branch, prompt, .. } => {
                    if entered {
                        self.branch.set(branch.name.clone());
                        self.prompt.set(prompt.clone());
                        self.field = Field::Prompt;
                    } else if self.branch.text() != branch.name && self.field != Field::Branch {
                        self.branch.set(branch.name.clone());
                    }
                    None
                }
                _ => None,
            },
            Flow::Back(m) => match &m.state {
                BringBackState::PickingLocalRepo { .. } => Some(projects(
                    &m.filtered_projects()
                        .into_iter()
                        .cloned()
                        .collect::<Vec<_>>(),
                )),
                BringBackState::Inspecting { branch, .. } => {
                    if entered || (self.branch.text() != branch.name && self.field != Field::Branch)
                    {
                        self.branch.set(branch.name.clone());
                        self.field = Field::Branch;
                    }
                    None
                }
                _ => None,
            },
        };
        if let Some(entries) = entries {
            match entered {
                true => self.list.set_entries(entries),
                false => self.list.update_entries(entries),
            }
        }
    }

    /// Takes in replies until there are none, running what each brings.
    fn reply(&mut self, reply: RunnerReply, ctx: &Ctx, out: &mut Out) {
        let effects = match &mut self.flow {
            Flow::Seed(m) => m.handle_reply(reply),
            Flow::Use(m) => m.handle_reply(reply),
            Flow::Back(m) => m.handle_reply(reply),
        };
        self.run(effects, ctx, out);
    }

    fn run(&mut self, effects: Vec<Effect>, ctx: &Ctx, out: &mut Out) {
        for done in self.runner.run(effects, ctx, out) {
            match done {
                Done::Reply(reply) => self.reply(*reply, ctx, out),
                Done::Other(effect) => self.other(*effect, ctx, out),
            }
        }
        // Use-current-files sends again by itself once its files are
        // checked again.
        if let Flow::Use(m) = &self.flow
            && m.sends_again()
            && m.can_send()
        {
            self.send(ctx, out);
        }
        self.sync();
    }

    /// What the sheet does itself of the machine's effects.
    fn other(&mut self, effect: Effect, ctx: &Ctx, out: &mut Out) {
        match effect {
            Effect::Toast(text) => out.message(Tone::Plain, text),
            Effect::OpenRemoteProject {
                server_id,
                worktree,
            } => out.ui(Ui::Remote(Request::Open(
                server_id,
                Item::Worktree(worktree),
            ))),
            Effect::OpenLocalWorktree(worktree) => out.ui(Ui::Select(Item::Worktree(worktree))),
            Effect::Close => out.ui(Ui::Close),
            Effect::RecordOrigin {
                host,
                worktree,
                origin,
            } => {
                if let Some(paths) = &ctx.env.paths {
                    TransferOriginStore::in_dir(&paths.data_dir).record(&host, &worktree, origin);
                }
            }
            Effect::SubmitRemoteLaunch {
                server_id,
                launch,
                origin_host,
                origin_session,
                label,
                choice,
                origin,
                ..
            } => out.ui(Ui::Remote(Request::Submit(Box::new(
                super::launch::Submit {
                    server: server_id,
                    launch: *launch,
                    origin: origin_session.map(|s| (origin_host, s)),
                    label,
                    choice,
                    transfer: Some(origin),
                },
            )))),
            Effect::SeedFinishedForLaunch { worktree, context } => {
                // The copy is listed in the server's sidebar and shown, as
                // the desktop app opens it in the server's window.
                out.effect(crate::app::Effect::Remote(super::Effect::Act {
                    server: context.server_id.clone(),
                    id: rampant_client::new_action_id(),
                    action: rampant_protocol::Action::ListSidebarProject {
                        project: worktree.project.clone(),
                    },
                }));
                out.ui(Ui::Remote(Request::Open(
                    context.server_id.clone(),
                    Item::Worktree(worktree),
                )));
                let (machine, first) = UseCurrentFilesMachine::new(*context);
                self.flow = Flow::Use(Box::new(machine));
                self.run(first, ctx, out);
            }
            // The runner carries the rest out.
            _ => {}
        }
    }

    fn send(&mut self, ctx: &Ctx, out: &mut Out) {
        let Flow::Use(m) = &mut self.flow else {
            return;
        };
        let effects = m.apply(UseCurrentFilesEvent::Send {
            transfer_id: new_transfer_id(),
            request_id: LaunchRequestId(rampant_client::new_action_id()),
        });
        self.run(effects, ctx, out);
    }

    /// Whether a transfer is under way, which Esc cancels.
    fn under_way(&self) -> bool {
        matches!(self.state(), "seed-run" | "use-send" | "back-run")
    }

    fn cancel(&mut self, ctx: &Ctx, out: &mut Out) {
        let effects = match &mut self.flow {
            Flow::Seed(m) => m.apply(SeedEvent::Cancel),
            Flow::Use(m) => m.apply(UseCurrentFilesEvent::Cancel),
            Flow::Back(m) => m.apply(BringBackEvent::Cancel),
        };
        self.run(effects, ctx, out);
        out.ui(Ui::Close);
    }

    /// Enter: chooses in a list, confirms a step.
    fn enter(&mut self, ctx: &Ctx, out: &mut Out) {
        let pick = self.list.selected().cloned();
        let effects = match (&mut self.flow, self.shown) {
            (Flow::Seed(m), "seed-pick") => match pick {
                Some(Pick::Project(project)) => m.apply(SeedEvent::SelectRepo { project }),
                _ => Vec::new(),
            },
            (Flow::Seed(m), "seed-confirm") if m.can_confirm() => m.apply(SeedEvent::Confirm {
                transfer_id: new_transfer_id(),
            }),
            (Flow::Seed(_), "seed-done") => vec![Effect::Close],
            (Flow::Use(m), "use-pair") => match pick {
                Some(Pick::Suggestion(project, root)) => {
                    m.apply(UseCurrentFilesEvent::ConfirmSuggestion { project, root })
                }
                Some(Pick::CopyFirst) => {
                    let continuation = Some(Box::new(m.ctx.clone()));
                    let server = m.ctx.server_id.clone();
                    match seed_context(ctx, &server, continuation) {
                        Ok(context) => {
                            self.flow = Flow::Seed(Box::new(SeedMachine::new(context)));
                            self.sync();
                        }
                        Err(why) => out.message(Tone::Bad, why),
                    }
                    Vec::new()
                }
                _ => Vec::new(),
            },
            (Flow::Use(m), "use-preview") => {
                if m.can_send() {
                    self.send(ctx, out);
                }
                return;
            }
            (Flow::Back(m), "back-pick") => match pick {
                Some(Pick::Project(project)) => {
                    m.apply(BringBackEvent::SelectLocalRepo { project })
                }
                _ => Vec::new(),
            },
            (Flow::Back(m), "back-inspect") if m.can_confirm() => {
                m.apply(BringBackEvent::Confirm {
                    transfer_id: new_transfer_id(),
                })
            }
            (Flow::Back(_), "back-done") => vec![Effect::Close],
            _ => Vec::new(),
        };
        self.run(effects, ctx, out);
    }

    /// A key on a field; whether it took it.
    fn type_into(&mut self, ctx: &Ctx, pressed: &Pressed, out: &mut Out) -> bool {
        let input = match self.field {
            Field::Dest => &mut self.dest,
            Field::Branch => &mut self.branch,
            Field::Prompt => &mut self.prompt,
        };
        if input.key(pressed) != Edit::Changed {
            return false;
        }
        let text = input.text().to_owned();
        let effects = match (&mut self.flow, self.field) {
            (Flow::Seed(m), Field::Dest) => m.apply(SeedEvent::SetDestPath(text)),
            (Flow::Use(m), Field::Branch) => m.apply(UseCurrentFilesEvent::SetBranch(text)),
            (Flow::Use(m), Field::Prompt) => m.apply(UseCurrentFilesEvent::SetPrompt(text)),
            (Flow::Back(m), Field::Branch) => m.apply(BringBackEvent::SetBranch(text)),
            _ => Vec::new(),
        };
        self.run(effects, ctx, out);
        true
    }

    /// The field shown, if the state has one.
    fn editing(&self) -> Option<(&'static str, &Input)> {
        match (self.shown, self.field) {
            ("seed-confirm", _) => Some(("Folder there: ", &self.dest)),
            ("use-preview", Field::Branch) | ("back-inspect", _) => {
                Some(("Branch: ", &self.branch))
            }
            ("use-preview", _) => Some(("Prompt: ", &self.prompt)),
            _ => None,
        }
    }

    /// What the sheet says, above its list or field.
    fn lines(&self) -> Vec<(Tone, String)> {
        let host = self.host();
        let mut lines = Vec::new();
        let mut say = |tone, text: String| lines.push((tone, text));
        match &self.flow {
            Flow::Seed(m) => match &m.state {
                SeedState::PickingLocalRepo { .. } => {
                    say(
                        Tone::Plain,
                        format!("Which project of this machine's goes to {host}?"),
                    );
                }
                SeedState::Confirming {
                    repo,
                    dest_error,
                    dest_note,
                    preview,
                    repo_bytes,
                    error,
                    ..
                } => {
                    say(
                        Tone::Plain,
                        format!("{} ({}) goes to {host}.", repo.name, repo.main_root),
                    );
                    if let Some(bytes) = repo_bytes {
                        say(
                            Tone::Plain,
                            format!("Its history is about {}.", fmt_bytes(*bytes)),
                        );
                    }
                    preview_lines(preview, &mut say);
                    for why in [dest_error, error].into_iter().flatten() {
                        say(Tone::Bad, why.clone());
                    }
                    if let Some(note) = dest_note {
                        say(Tone::Plain, note.clone());
                    }
                    let back = rampant_model::config::keys::display_key(BACK_KEY);
                    say(
                        Tone::Plain,
                        format!("Enter copies it; {back} picks another project; Esc cancels."),
                    );
                }
                SeedState::Running { phase, .. } => {
                    say(Tone::Busy, phase.stage().label(host));
                    if let Some(p) = phase.progress() {
                        say(Tone::Plain, progress(p));
                    }
                    say(Tone::Plain, "Esc cancels.".into());
                }
                SeedState::Failed { error, .. } => {
                    say(Tone::Bad, error.clone());
                    say(Tone::Plain, "r tries that step again; Esc closes.".into());
                }
                SeedState::Done { dest_path, .. } => {
                    say(Tone::Good, format!("{host} has it now, at {dest_path}."));
                    say(Tone::Plain, "Enter closes.".into());
                }
            },
            Flow::Use(m) => match &m.state {
                UseCurrentFilesState::ResolvingPairing { status, error } => {
                    let name = &m.ctx.local_project_name;
                    say(
                        Tone::Plain,
                        match status {
                            PairingStatus::Loading => format!("Looking for {name} on {host}…"),
                            PairingStatus::Suggestions {
                                ambiguous: true, ..
                            } => {
                                format!("Which checkout on {host} is {name}?")
                            }
                            PairingStatus::Suggestions { .. } => {
                                format!("Is this {name} on {host}?")
                            }
                            PairingStatus::NoMatch => format!("{host} has no checkout of {name}."),
                        },
                    );
                    if let Some(why) = error {
                        say(Tone::Bad, why.clone());
                    }
                }
                UseCurrentFilesState::Previewing {
                    dest_root,
                    mode,
                    preview,
                    branch,
                    trust_setup,
                    stale_error,
                    error,
                    ..
                } => {
                    say(
                        Tone::Plain,
                        format!(
                            "{}'s files go to {dest_root} on {host}, and an agent starts there.",
                            m.ctx.local_worktree.path
                        ),
                    );
                    preview_lines(preview, &mut say);
                    let committed = matches!(mode, TransferMode::CommittedOnly {});
                    say(
                        Tone::Plain,
                        format!(
                            "[{}] only what is committed (⌃O)   [{}] run its setup there (⌃T)",
                            mark(committed),
                            mark(*trust_setup)
                        ),
                    );
                    for why in [&branch.error, stale_error, error].into_iter().flatten() {
                        say(Tone::Bad, why.clone());
                    }
                    say(
                        Tone::Plain,
                        "Tab: branch or prompt. Enter sends; Esc cancels.".into(),
                    );
                }
                UseCurrentFilesState::Sending { phase, .. } => {
                    say(Tone::Busy, phase.stage().label(host));
                    if let Some(p) = phase.progress() {
                        say(Tone::Plain, progress(p));
                    }
                    say(Tone::Plain, "Esc cancels.".into());
                }
                UseCurrentFilesState::HandedOff { .. } => {
                    say(Tone::Good, format!("The agent starts on {host}."));
                }
            },
            Flow::Back(m) => match &m.state {
                BringBackState::PickingLocalRepo {
                    pairings_loading,
                    error,
                    ..
                } => {
                    say(
                        Tone::Plain,
                        "Which project of this machine's do the changes go to?".into(),
                    );
                    if *pairings_loading {
                        say(Tone::Busy, "Looking for it…".into());
                    }
                    if let Some(why) = error {
                        say(Tone::Bad, why.clone());
                    }
                }
                BringBackState::Inspecting {
                    mode,
                    preview,
                    branch,
                    error,
                } => {
                    let from = (m.ctx.remote_branch.clone())
                        .unwrap_or_else(|| m.ctx.remote_worktree.path.clone());
                    say(
                        Tone::Plain,
                        format!("{from} on {host} comes back here as a new worktree."),
                    );
                    if m.ctx.remote_agent_working {
                        say(Tone::Busy, format!("An agent still works in it on {host}."));
                    }
                    preview_lines(preview, &mut say);
                    if let Load::Ready(p) = preview
                        && m.nothing_new(p)
                    {
                        say(Tone::Plain, "Nothing new to bring back.".into());
                    }
                    if m.had_uncommitted {
                        let uncommitted = matches!(mode, TransferMode::WorkingTree {});
                        say(
                            Tone::Plain,
                            format!("[{}] with what isn't committed (⌃U)", mark(uncommitted)),
                        );
                    }
                    for why in [&branch.error, error].into_iter().flatten() {
                        say(Tone::Bad, why.clone());
                    }
                    say(Tone::Plain, "Enter brings it back; Esc cancels.".into());
                }
                BringBackState::Returning { phase, .. } => {
                    say(Tone::Busy, phase.stage().label(host));
                    if let Some(p) = phase.progress() {
                        say(Tone::Plain, progress(p));
                    }
                    say(Tone::Plain, "Esc cancels.".into());
                }
                BringBackState::Done { branch, .. } => {
                    say(Tone::Good, format!("It is back here, on {branch}."));
                    say(Tone::Plain, "Enter closes.".into());
                }
            },
        }
        lines
    }

    fn has_list(&self) -> bool {
        matches!(self.shown, "seed-pick" | "use-pair" | "back-pick")
    }

    /// Answers to fetches and actions of its own, from either host.
    fn answered(&mut self, reply: Option<RunnerReply>, ctx: &Ctx, out: &mut Out) {
        if let Some(reply) = reply {
            self.reply(reply, ctx, out);
        }
    }
}

fn projects(projects: &[LocalGitProject]) -> Vec<Entry<Pick>> {
    (projects.iter())
        .map(|p| {
            Entry::new(Pick::Project(p.project.clone()), p.name.clone()).detail(p.main_root.clone())
        })
        .collect()
}

fn mark(on: bool) -> &'static str {
    if on { "x" } else { " " }
}

fn fmt_bytes(bytes: u64) -> String {
    rampant_core::fmt::bytes(bytes)
}

/// A bar of how much of the bundle went.
fn progress((done, total): (u64, u64)) -> String {
    const WIDTH: u64 = 30;
    let filled = (done.min(total) * WIDTH).checked_div(total).unwrap_or(0);
    format!(
        "[{}{}] {} of {}",
        "█".repeat(filled as usize),
        "·".repeat((WIDTH - filled) as usize),
        fmt_bytes(done),
        fmt_bytes(total)
    )
}

/// What a preview says of the files that go.
fn preview_lines(preview: &Load<TransferPreview>, say: &mut impl FnMut(Tone, String)) {
    match preview {
        Load::Loading => say(Tone::Busy, "Looking at what goes…".into()),
        Load::Failed(why) => say(Tone::Bad, why.clone()),
        Load::Ready(p) => {
            let mut parts = vec![format!("{} changed", p.tracked_changes)];
            if p.untracked_count > 0 {
                parts.push(format!("{} new", p.untracked_count));
            }
            if p.deletions > 0 {
                parts.push(format!("{} deleted", p.deletions));
            }
            say(
                Tone::Plain,
                format!("{} · {}", parts.join(", "), fmt_bytes(p.total_bytes)),
            );
            if let Some(notice) = rampant_remote::transfer::machine::publishing_notice(p.unpushed) {
                say(Tone::Plain, notice);
            }
            if !p.sensitive_paths.is_empty() {
                say(
                    Tone::Bad,
                    format!("Looks secret: {}", p.sensitive_paths.join(", ")),
                );
            }
        }
    }
}

impl View for Sheet {
    fn title(&self, _: &Ctx) -> String {
        let host = self.host();
        match &self.flow {
            Flow::Seed(_) => format!("Copy a project to {host}"),
            Flow::Use(_) => format!("Start an agent on {host} with these files"),
            Flow::Back(_) => format!("Bring changes back from {host}"),
        }
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        let first = std::mem::take(&mut self.first);
        self.run(first, ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let lines: Vec<Line> = (self.lines().into_iter())
            .map(|(tone, text)| Line::from(Span::styled(format!(" {text}"), tone.style(ctx.theme))))
            .collect();
        let height = (lines.len() as u16 + 1).min(area.height);
        let [top, rest] =
            Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(area);
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(top, buf);
        if self.has_list() {
            self.list.render(ctx.theme, rest, buf, None);
        } else if let Some((prompt, input)) = self.editing() {
            input.render(prompt, "", ctx.theme, rest, buf);
        }
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let height = (self.lines().len() as u16 + 1).min(area.height);
        let [_, rest] =
            Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(area);
        if self.has_list() {
            return Some(self.list.cursor(rest));
        }
        let (prompt, input) = self.editing()?;
        Some(input.cursor_at(prompt, rest))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let pressed = key.pressed;
        if is(pressed, "escape") {
            match self.under_way() || !matches!(self.shown, "seed-done" | "back-done" | "use-done")
            {
                true => self.cancel(ctx, out),
                false => out.ui(Ui::Close),
            }
            return true;
        }
        if is(pressed, "enter") {
            self.enter(ctx, out);
            return true;
        }
        let toggle = |name| is(pressed, name);
        let effects = match (&mut self.flow, self.shown) {
            (Flow::Seed(m), "seed-failed") if is(pressed, "r") => m.apply(SeedEvent::Retry),
            (Flow::Seed(m), "seed-confirm") if is(pressed, BACK_KEY) => {
                m.apply(SeedEvent::BackToPicker)
            }
            (Flow::Use(m), "use-preview") if toggle("ctrl-o") => {
                let on = matches!(
                    &m.state,
                    UseCurrentFilesState::Previewing {
                        mode: TransferMode::CommittedOnly {},
                        ..
                    }
                );
                m.apply(UseCurrentFilesEvent::ToggleCommittedOnly(!on))
            }
            (Flow::Use(m), "use-preview") if toggle("ctrl-t") => {
                let on = matches!(
                    &m.state,
                    UseCurrentFilesState::Previewing {
                        trust_setup: true,
                        ..
                    }
                );
                m.apply(UseCurrentFilesEvent::ToggleTrustSetup(!on))
            }
            (Flow::Use(_), "use-preview") if toggle("tab") => {
                self.field = match self.field {
                    Field::Prompt => Field::Branch,
                    _ => Field::Prompt,
                };
                return true;
            }
            (Flow::Back(m), "back-inspect") if toggle("ctrl-u") && m.had_uncommitted => {
                let on = matches!(
                    &m.state,
                    BringBackState::Inspecting {
                        mode: TransferMode::WorkingTree {},
                        ..
                    }
                );
                m.apply(BringBackEvent::ToggleIncludeUncommitted(!on))
            }
            _ => {
                if self.has_list() {
                    return !matches!(self.list.key(pressed), Outcome::Ignored);
                }
                if self.editing().is_some() {
                    return self.type_into(ctx, pressed, out);
                }
                return false;
            }
        };
        self.run(effects, ctx, out);
        true
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        if self.has_list() {
            self.list.paste(text);
            return true;
        }
        if self.editing().is_none() {
            return false;
        }
        match self.field {
            Field::Dest => self.dest.insert(text),
            Field::Branch => self.branch.insert(text),
            Field::Prompt => self.prompt.insert(text),
        }
        let text = match self.field {
            Field::Dest => self.dest.text(),
            Field::Branch => self.branch.text(),
            Field::Prompt => self.prompt.text(),
        }
        .to_owned();
        let effects = match (&mut self.flow, self.field) {
            (Flow::Seed(m), Field::Dest) => m.apply(SeedEvent::SetDestPath(text)),
            (Flow::Use(m), Field::Branch) => m.apply(UseCurrentFilesEvent::SetBranch(text)),
            (Flow::Use(m), Field::Prompt) => m.apply(UseCurrentFilesEvent::SetPrompt(text)),
            (Flow::Back(m), Field::Branch) => m.apply(BringBackEvent::SetBranch(text)),
            _ => Vec::new(),
        };
        self.run(effects, ctx, out);
        true
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        for reply in self.runner.take() {
            self.reply(reply, ctx, out);
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.runner.sent(On::Here, id, req);
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        let reply = self.runner.fetched(On::Here, id, body);
        self.answered(reply, ctx, out);
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let reply = self.runner.acked(id, result);
        self.answered(reply, ctx, out);
    }

    fn server_news(&mut self, ctx: &Ctx, news: &News, out: &mut Out) {
        if news.server != self.runner.server {
            return;
        }
        match &news.what {
            super::on_server::What::Sent(id, req) => self.runner.sent(On::Server, *id, req),
            super::on_server::What::Fetched(id, body) => {
                let reply = self.runner.fetched(On::Server, *id, body);
                self.answered(reply, ctx, out);
            }
            super::on_server::What::Changed(_) => {}
        }
    }
}
