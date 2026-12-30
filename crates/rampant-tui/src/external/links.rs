//! Rampant links (`rampant://session/<id>[#turn]`,
//! `rampant://open?path=…`, [`rampant_model::link`]) in the TUI, as the
//! desktop app's `shell/open_links.rs` opens them, without the system:
//!
//! - pasted where nothing takes text (the sidebar), or typed into the
//!   link prompt the sidebar's `o` opens ([`Prompt`]);
//! - handed over by `rampant open <link>`, or `rampant-tui <link>`, through
//!   the channel's app socket ([`listen`], [`rampant_core::app_instance`]),
//!   which the TUI holds as the desktop app does.
//!
//! A session's link selects its agent. A folder's selects the worktree
//! that holds it if Rampant knows it, else asks first and opens it as a
//! project ([`OpenFolder`]). Links wait until the sidebar is known.

use std::path::{Path, PathBuf};

use rampant_core::app_instance::{Admission, Listener, Request};
use rampant_core::channel::ChannelPaths;
use rampant_model::ActionId;
use rampant_model::link::{self, Link, LinkError};
use rampant_protocol::{ActResult, Action, Created, ProjectKind, WorktreeRef};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::app::App;
use crate::event::Event;
use crate::pickers::input::Input;
use crate::sidebar::{Item, SidebarModel};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The links of the channel `paths` is of; stable's without a channel.
pub fn scheme(paths: Option<&ChannelPaths>) -> String {
    match paths {
        Some(paths) => link::scheme_for_channel(paths.channel.as_str()),
        None => link::STABLE_SCHEME.to_owned(),
    }
}

/// Whether `text` looks like a Rampant link, of this channel or another.
pub fn looks_like_link(text: &str) -> bool {
    let text = text.trim();
    text.split_once("://").is_some_and(|(scheme, rest)| {
        scheme
            .get(..link::STABLE_SCHEME.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(link::STABLE_SCHEME))
            && !rest.is_empty()
            && !text.contains(char::is_whitespace)
    })
}

/// Links handed to the TUI from outside: they open once the sidebar is
/// known.
pub fn handed(app: &mut App, links: Vec<String>) {
    app.external.waiting.extend(links);
}

/// Opens the links that wait, once rampantd listed what they may name.
pub fn flush(app: &mut App, out: &mut Out) {
    if app.external.waiting.is_empty() || app.sync.index().is_none() {
        return;
    }
    for text in std::mem::take(&mut app.external.waiting) {
        go(&app.sidebar.model, app.env.paths.as_ref(), &text, out);
    }
}

/// `text` pasted where nothing took it: a link goes where it points.
/// Returns whether it was one.
pub fn pasted(app: &mut App, text: &str, out: &mut Out) -> bool {
    if !looks_like_link(text) {
        return false;
    }
    go(&app.sidebar.model, app.env.paths.as_ref(), text.trim(), out);
    true
}

/// Goes where the link `text` points, or says why it can't.
pub fn go(sidebar: &SidebarModel, paths: Option<&ChannelPaths>, text: &str, out: &mut Out) {
    match Link::parse(&scheme(paths), text.trim()) {
        Ok(Link::Session(mention)) => match sidebar.agent(mention.session) {
            // An archived one shows read-only ([`crate::history::archive`]).
            Some(agent) if agent.archived() => {
                let view = crate::history::archive::ArchiveView::new(mention.session);
                out.ui(Ui::Open(Box::new(view)));
                out.ui(Ui::FocusMain);
            }
            Some(agent) => {
                out.ui(Ui::Select(Item::Session(mention.session)));
                out.ui(Ui::FocusMain);
                out.message(Tone::Plain, format!("Opened {}", agent.title));
            }
            None => out.message(Tone::Plain, "That session wasn't found."),
        },
        Ok(Link::Open(path)) => match check_folder(&path, &known_checkouts(sidebar)) {
            Ok(Checked {
                known: Some(worktree),
                ..
            }) => out.ui(Ui::Select(Item::Worktree(worktree))),
            Ok(checked) => out.ui(Ui::Overlay(Box::new(OpenFolder::new(checked)))),
            Err(why) => out.message(Tone::Plain, why),
        },
        Err(e) => out.message(Tone::Plain, link_error(&e)),
    }
}

/// What a link that isn't one this TUI opens says.
pub fn link_error(e: &LinkError) -> String {
    match e {
        LinkError::OtherScheme(scheme) => {
            format!("That {scheme}: link is for another Rampant installation.")
        }
        LinkError::TooLong => "That link is too long to be a Rampant link.".to_owned(),
        LinkError::Malformed(why) | LinkError::Unrepresentable(why) => {
            format!("That isn't a Rampant link this app can open: {why}.")
        }
    }
}

/// Holds the channel's app socket, as the desktop app does, so that
/// `rampant open` hands this TUI its links (and a launch of the desktop
/// app shows this TUI instead). `None` if another app holds it, or there
/// is no socket to be had; the TUI runs regardless.
pub fn listen(
    paths: &ChannelPaths,
    events: std::sync::mpsc::SyncSender<Event>,
) -> Option<Listener> {
    let handle = move |request: Request| {
        if let Request::Open(links) = request {
            let _ = events.send(Event::Links(links));
        }
        Admission::Taken
    };
    Listener::try_bind(paths, handle).ok().flatten()
}

/// A checkout or folder project the sidebar lists.
#[derive(Clone, Debug)]
pub struct Known {
    pub worktree: WorktreeRef,
    pub kind: ProjectKind,
}

/// The checkouts and folder projects the sidebar knows.
pub fn known_checkouts(sidebar: &SidebarModel) -> Vec<Known> {
    (sidebar.projects.iter())
        .flat_map(|p| {
            let known = |path: &str| Known {
                worktree: WorktreeRef {
                    project: p.id.clone(),
                    path: path.to_owned(),
                },
                kind: p.kind,
            };
            (p.worktrees.iter())
                .map(|w| known(&w.path))
                .chain([known(&p.root)])
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A folder as a link resolves it, before anything registers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// Resolved: absolute, without symlinks.
    pub path: PathBuf,
    /// The nearest directory above or at `path` with a `.git`: the
    /// checkout holding it.
    pub checkout: Option<PathBuf>,
    /// The known checkout or folder project that opens for `path`.
    pub known: Option<WorktreeRef>,
}

/// Resolves the folder a link names, and what Rampant knows of it,
/// reading the file system alone, as the desktop app's `check_folder`.
pub fn check_folder(path: &Path, known: &[Known]) -> Result<Checked, String> {
    let shown = rampant_view::paths::tilde(&path.to_string_lossy());
    if !path.is_absolute() {
        return Err(format!("{shown} isn't an absolute path."));
    }
    let resolved = match rampant_core::os::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("{shown} doesn't exist."));
        }
        Err(e) => return Err(format!("Can't open {shown}: {e}.")),
    };
    if !resolved.is_dir() {
        return Err(format!("{shown} isn't a folder."));
    }
    let checkout = resolved
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf);
    // A repository's checkout holds the folders under it; a folder
    // project only its own folder.
    let known = known
        .iter()
        .filter_map(|k| {
            let dir = rampant_core::os::canonicalize(&k.worktree.path).ok()?;
            let holds = match k.kind {
                ProjectKind::Git => checkout.as_ref() == Some(&dir),
                ProjectKind::Folder | ProjectKind::Home => resolved == dir,
            };
            holds.then(|| (dir.components().count(), &k.worktree))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, w)| w.clone());
    Ok(Checked {
        path: resolved,
        checkout,
        known,
    })
}

/// The link prompt: a Rampant link typed or pasted, opened on Enter.
#[derive(Default)]
pub struct Prompt {
    input: Input,
}

impl View for Prompt {
    fn title(&self, _: &Ctx) -> String {
        "Open a Rampant link".to_owned()
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        self.input.render(
            "› ",
            "rampant://session/… or rampant://open?path=…",
            theme,
            Rect { height: 1, ..area },
            buf,
        );
        let help = Line::from(Span::styled(
            " Paste a link, then Enter. Esc closes.",
            theme.faint(),
        ));
        let below = Rect {
            y: area.y + 2,
            height: area.height.saturating_sub(2),
            ..area
        };
        Paragraph::new(help).render(below, buf);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.input.cursor_at("› ", Rect { height: 1, ..area }))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "escape") {
            out.ui(Ui::Close);
        } else if crate::keys::is(key.pressed, "enter") {
            let text = self.input.text().trim().to_owned();
            if text.is_empty() {
                return true;
            }
            out.ui(Ui::Close);
            go(ctx.sidebar, ctx.env.paths.as_ref(), &text, out);
        } else {
            self.input.key(key.pressed);
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.input.insert(text.trim());
        true
    }
}

/// Asks before a link opens a folder Rampant doesn't know, as the
/// desktop app's sheet does, then registers it and shows it.
pub struct OpenFolder {
    checked: Checked,
    sent: Option<ActionId>,
}

impl OpenFolder {
    pub fn new(checked: Checked) -> Self {
        Self {
            checked,
            sent: None,
        }
    }

    fn shown(&self) -> String {
        rampant_view::paths::tilde(&self.checked.path.to_string_lossy())
    }
}

impl View for OpenFolder {
    fn title(&self, _: &Ctx) -> String {
        "Open a folder".to_owned()
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let what = match &self.checked.checkout {
            Some(_) => "A link asks to open the repository holding",
            None => "A link asks to open the folder",
        };
        let mut lines = vec![
            Line::default(),
            Line::from(Span::styled(format!(" {what}"), theme.text())),
            Line::from(Span::styled(format!(" {}", self.shown()), theme.strong())),
            Line::default(),
            Line::from(Span::styled(
                " Rampant doesn't know it yet: opening it adds it as a project.",
                theme.muted(),
            )),
            Line::default(),
        ];
        lines.push(match self.sent {
            Some(_) => Line::from(Span::styled(" Opening…", theme.faint())),
            None => Line::from(vec![
                Span::raw(" "),
                Span::styled(" Enter ", theme.key()),
                Span::styled(" Open", theme.text()),
                Span::raw("   "),
                Span::styled(" Esc ", theme.key()),
                Span::styled(" Cancel", theme.text()),
            ]),
        });
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "escape") {
            out.ui(Ui::Close);
        } else if crate::keys::is(key.pressed, "enter") && self.sent.is_none() {
            let path = self.checked.path.to_string_lossy().into_owned();
            self.sent = Some(out.act(Action::OpenProject { path }));
        }
        true
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.sent != Some(id) {
            return;
        }
        self.sent = None;
        match result {
            ActResult::Done {
                created: Some(Created::Project { project, .. }),
                ..
            } => {
                out.act(Action::ListSidebarProject {
                    project: project.clone(),
                });
                out.ui(Ui::Close);
                out.ui(Ui::Select(Item::Project(project.clone())));
            }
            ActResult::Done { .. } => {
                out.ui(Ui::Close);
                out.message(Tone::Plain, format!("Couldn't open {}.", self.shown()));
            }
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.ui(Ui::Close);
                out.message(
                    Tone::Plain,
                    format!("Couldn't open {}: {why}", self.shown()),
                );
            }
        }
    }
}
