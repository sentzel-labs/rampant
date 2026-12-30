//! The chat's composer: the text field a prompt is written in, and what
//! sits around it, as the desktop app's composer has them. The chat view
//! embeds it ([`Composer`]) and forwards what it hears.
//!
//! - **Writing** ([`editor`]): several lines on `rampant-text`, with
//!   chips for mentions, undo and a kill ring. The keymap's composer keys
//!   ([`Keymap::composer`]) send: by default Enter steers the running turn
//!   (or sends, with none), ⌥Enter queues the prompt for the turn's end,
//!   and Esc stops the turn. ⇧Enter or ⌃J breaks the line.
//! - **The draft** is rampantd's, through a [`DraftMachine`] as the
//!   desktop app keeps it: saved [`SAVE_DELAY`] after typing stops, sent
//!   or stashed against the revision it replaces, put back if refused.
//! - **Completions** ([`menu`]) after `/`, `@` and `#`.
//! - **Pastes** ([`intake`]): pasted (or dragged) paths of images and
//!   videos become attachments, other paths mentions (in a chat on a
//!   server, attachments too), and a long paste an attachment. ⌃V pastes
//!   the clipboard's image and `attach-files` picks files ([`attach`]).
//!   The attachments show as chips over the text; ⌫ at the text's start
//!   picks the last, ←→ pick another, ⌫ or Delete removes it, Enter opens
//!   it ([`pasted`]).
//! - **Recall**: ↑ on the first row walks back through earlier prompts,
//!   ↓ forward, back to the draft.
//! - **The tray** ([`tray`]): queued prompts, failed writes and stashed
//!   drafts, which [`TRAY_KEY`] takes the keyboard to.
//! - **The footer** ([`foot`]): the agent, model, mode and effort, which
//!   the composer's keys and the keymap's pickers change.
//! - `/side <question>` and `/btw <question>` start a side chat, `/login`
//!   signs in to a signed-out agent in a terminal tab, as the desktop
//!   app's do.
//!
//! The host forwards [`Composer::changed`], [`Composer::acked`],
//! [`Composer::fetch_sent`], [`Composer::fetched`], [`Composer::woken`]
//! and [`Composer::command`], and holds [`Composer::topics`].

pub mod attach;
pub mod clipboard;
pub mod editor;
pub mod foot;
pub mod intake;
pub mod menu;
pub mod pasted;
pub mod tray;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use rampant_client::View as TopicView;
use rampant_core::files::Listing;
use rampant_keymap::Cmd;
use rampant_model::{ActionId, AgentCommand, Attachment, CommandKind, Harness, SessionId};
use rampant_protocol::layout::{LayoutAction, PlaceResource, Placement};
use rampant_protocol::{
    ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, LiveSnapshot, ProjectId,
    QueuePlace, SendMode, Topic,
};
use rampant_view::actions::draft::{
    Captured, DraftMachine, Effect as DraftEffect, Goes, Readiness, describe,
};
use rampant_view::chat::completion::{self, Kind};
use rampant_view::chat::facts::{self, Facts};
use rampant_view::chat::mentions::{self, Token};
use rampant_view::chat::recall::{self, Recall};
use rampant_view::chat::references::Known;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

pub use rampant_view::actions::draft::SAVE_DELAY;

use crate::app::Effect;
use crate::keys::is;
use crate::views::{Ctx, Key, Out};
use editor::{Edit, Editor, Paint};
use foot::{Picker, Setting, Settings};
use menu::{Menu, Sources};
use tray::Row as TrayRow;

/// The key that takes the keyboard to the tray, and back.
pub const TRAY_KEY: &str = "alt-q";

/// Keys that break the line, besides an Enter no composer key takes.
const NEWLINE: [&str; 3] = ["shift-enter", "ctrl-j", "alt-shift-j"];

/// The most rows the text grows to before it scrolls.
const MAX_ROWS: u16 = 10;

/// What the prompt's first column shows.
const PROMPT: &str = "› ";

/// The commands that start a side chat, the one the menu names first.
const SIDE_CHAT: [&str; 2] = ["/side", "/btw"];

/// Rampant's own command that signs in to the session's agent.
const LOGIN: &str = "/login";

/// How long a worktree's file list is kept before an `@` lists it again.
const LISTING_AGE: Duration = Duration::from_secs(30);

/// An edit of a queued prompt, which the composer shows in place of the
/// draft until it is saved or cancelled.
struct QueuedEdit {
    machine: DraftMachine,
    /// The `EditQueued` that began it, as `Live` names it.
    id: ActionId,
}

/// What a fetch the composer asked is for.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    Recall,
    Github {
        project: ProjectId,
        find: Option<String>,
    },
}

pub struct Composer {
    session: SessionId,
    editor: Editor,
    draft: DraftMachine,
    edit: Option<QueuedEdit>,
    menu: Menu,
    recall: Recall,
    /// The text and selection ↑ was pressed on before the prompts came.
    recall_asked: Option<(String, Range<usize>)>,
    /// The start of the mention being typed, which stays text, not a chip,
    /// while the caret is in it.
    typing: Option<usize>,
    /// The attachment chip picked, by its index.
    picked: Option<usize>,
    /// The tray's selected row, while it has the keyboard.
    tray: Option<usize>,
    /// The queued prompt last removed, which `u` puts back.
    removed: Option<ActionId>,
    picker: Option<Picker>,
    /// What the composer tells the user, over the text, until the next
    /// edit or send.
    notice: Option<String>,
    /// Fetches asked and not yet sent, and those sent, by ID.
    asking: Vec<(FetchReq, Asked)>,
    asked: HashMap<FetchId, Asked>,
    /// GitHub finds asked for, so each is asked once.
    asked_github: Vec<String>,
    /// Actions sent that the user hears of if refused, and what they did.
    acts: HashMap<ActionId, &'static str>,
    /// When the timer that wakes the loop for the next save goes off.
    timer: Option<Instant>,
    /// The worktree's files, for `@`, when last listed.
    listing: Option<(PathBuf, Instant, Listing)>,
    listing_rx: Option<(PathBuf, Receiver<Listing>)>,
    /// The prompts sent, for the host's transcript, until it takes them.
    sent: Vec<Captured>,
    /// A prompt sent while no turn ran, which Esc stops before it starts.
    starting: Option<ActionId>,
    /// A sign-in ran in a terminal: rampantd checks the agents again at
    /// the next key.
    signed_in: bool,
    /// The host takes what is sent ([`Composer::hold_sends`]), and what
    /// it took.
    holds: bool,
    held: Option<(String, Vec<Attachment>)>,
    /// The tray's rows as last drawn, which [`Composer::height`] counts.
    tray_height: std::cell::Cell<u16>,
    /// Files on their way in ([`attach`]).
    arriving: Vec<attach::Arriving>,
    /// What the send key does to a request waiting on the user, and the
    /// empty composer's text then, as the chat says
    /// ([`crate::chat::follow_up`]).
    pub on_send: Option<(&'static str, &'static str)>,
}

impl Composer {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            editor: Editor::default(),
            draft: DraftMachine::new(session),
            edit: None,
            menu: Menu::default(),
            recall: Recall::default(),
            recall_asked: None,
            typing: None,
            picked: None,
            tray: None,
            removed: None,
            picker: None,
            notice: None,
            asking: Vec::new(),
            asked: HashMap::new(),
            asked_github: Vec::new(),
            acts: HashMap::new(),
            timer: None,
            listing: None,
            listing_rx: None,
            sent: Vec::new(),
            starting: None,
            signed_in: false,
            holds: false,
            held: None,
            tray_height: std::cell::Cell::new(0),
            arriving: Vec::new(),
            on_send: None,
        }
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    /// The topics the composer reads, for the host to hold: the session's
    /// `Live`. The `Index` the app holds anyway.
    pub fn topics(&self) -> Vec<Topic> {
        vec![Topic::Live {
            session: self.session,
        }]
    }

    /// The text the composer shows.
    pub fn text(&self) -> &str {
        self.editor.text()
    }

    /// What it tells the user now, if anything.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// The prompts sent since the last call, as their `Send`s captured
    /// them, for the host to show in the transcript until they arrive
    /// ([`rampant_view::actions::prompts::Prompts::add`]).
    pub fn take_sent(&mut self) -> Vec<Captured> {
        std::mem::take(&mut self.sent)
    }

    /// While `hold`, the `send` and `steer` keys hand the text and the
    /// attachments to the host ([`Self::take_held`]) in place of sending
    /// them, as the new-agent sheet takes a prompt that starts a worktree.
    pub fn hold_sends(&mut self, hold: bool) {
        self.holds = hold;
    }

    /// What the `send` or `steer` key handed over since, while held.
    pub fn take_held(&mut self) -> Option<(String, Vec<Attachment>)> {
        self.held.take()
    }

    /// Attaches the terminal texts that wait for this chat
    /// ([`crate::terminal::to_chat`]), and puts a command popup's result at
    /// the caret, once rampantd's draft is known, so
    /// as not to compete with it. Returns whether it took any.
    pub fn take_terminal_texts(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        if self.machine().base().is_none() {
            return false;
        }
        let texts = crate::terminal::to_chat::take(ctx, self.session);
        if texts.is_empty() {
            return false;
        }
        for text in texts {
            match text {
                crate::terminal::handoff::ForChat::Attachment(a) => self.take_kept(ctx, a),
                crate::terminal::handoff::ForChat::Text(text) => {
                    self.editor.insert(&text);
                    self.edited(ctx, out, false);
                }
            }
        }
        self.poll_drafts(ctx, out);
        true
    }

    /// The attachments the draft has.
    pub fn attachments(&self) -> &[Attachment] {
        self.machine().attachments()
    }

    /// Puts `text` in place of the draft's, without its attachments when
    /// `text` is empty, and saves it as an edit would.
    pub fn set_text(&mut self, ctx: &Ctx, text: &str, out: &mut Out) {
        self.editor.load(text);
        let now = Instant::now();
        self.machine_mut().edited(text, now);
        if text.is_empty() {
            self.machine_mut().set_attachments(Vec::new(), now);
        }
        self.refresh(ctx, false);
        self.poll_drafts(ctx, out);
    }

    /// Sends `text` with `attachments` again, as the prompt a failed turn
    /// was given: through the draft, queued, as the desktop's Try again.
    pub fn retry(&mut self, ctx: &Ctx, text: &str, attachments: Vec<Attachment>, out: &mut Out) {
        self.editor.load(text);
        let now = Instant::now();
        self.machine_mut().edited(text, now);
        self.machine_mut().set_attachments(attachments, now);
        self.refresh(ctx, false);
        self.send(ctx, SendMode::Queue, out);
    }

    /// Whether `key` would send the draft now: a send or steer key, with
    /// no list, tray or picker of the composer's taking it.
    pub fn sends(&self, ctx: &Ctx, key: &Key) -> bool {
        let p = key.pressed;
        let open = self.picked.is_some()
            || self.tray.is_some()
            || self.picker.is_some()
            || self.menu.showing()
            || self.holds
            || self.edit.is_some();
        !open
            && (ctx.keymap.composer().iter())
                .any(|(k, name)| is(p, k) && matches!(name, Some("send" | "steer")))
    }

    /// Whether an edit of a queued prompt shows in place of the draft.
    pub fn editing_queued(&self) -> bool {
        self.edit.is_some()
    }

    fn machine(&self) -> &DraftMachine {
        self.edit.as_ref().map_or(&self.draft, |e| &e.machine)
    }

    fn machine_mut(&mut self) -> &mut DraftMachine {
        match &mut self.edit {
            Some(e) => &mut e.machine,
            None => &mut self.draft,
        }
    }

    fn live<'a>(&self, ctx: &Ctx<'a>) -> Option<&'a LiveSnapshot> {
        let topic = Topic::Live {
            session: self.session,
        };
        match ctx.sync.view(&topic)? {
            (TopicView::Live(Some(live)), _) => Some(live),
            _ => None,
        }
    }

    fn facts(&self, ctx: &Ctx) -> Option<Facts> {
        Facts::of(ctx.sync.index()?, self.session)
    }

    fn harness(&self, ctx: &Ctx) -> Harness {
        self.facts(ctx).map_or(Harness::Claude, |f| f.harness)
    }

    /// The commands a prompt can name: the agent's and Rampant's, and for
    /// a lone `/word`, Rampant's own side chat and sign-in commands.
    fn commands(&self, ctx: &Ctx) -> Vec<AgentCommand> {
        let facts = self.facts(ctx);
        let harness = facts.as_ref().map_or(Harness::Claude, |f| f.harness);
        let reported = self.live(ctx).map_or(&[][..], LiveSnapshot::commands);
        let native: &[AgentCommand] = match harness {
            Harness::Codex => &*completion::CODEX_COMMANDS,
            Harness::Agy => &*completion::AGY_COMMANDS,
            _ => &[],
        };
        let mut list: Vec<AgentCommand> = (native.iter())
            .chain(completion::prompt_commands(reported))
            .cloned()
            .collect();
        let draft = self.editor.text();
        let lone = draft.starts_with('/') && !draft.contains(char::is_whitespace);
        if lone && self.edit.is_none() {
            let side_chat = facts.as_ref().is_some_and(|f| f.side_chat_of.is_some());
            if harness.caps().side_chats && !side_chat {
                list.extend(SIDE_CHAT.map(|token| AgentCommand {
                    kind: CommandKind::Command,
                    name: token.trim_start_matches('/').to_owned(),
                    description: Some(
                        "Side chat: ask a side question while this chat keeps working".into(),
                    ),
                    argument_hint: Some("[question]".into()),
                    source: None,
                }));
            }
            if !agent_has_login(reported) {
                list.push(AgentCommand {
                    kind: CommandKind::Command,
                    name: LOGIN.trim_start_matches('/').to_owned(),
                    description: Some(format!(
                        "Sign in to {} in a terminal",
                        harness.display_name()
                    )),
                    argument_hint: None,
                    source: None,
                });
            }
        }
        list
    }

    /// The worktree whose files `@` completes, and the session's
    /// directory relative to it.
    fn files_root(&self, ctx: &Ctx) -> Option<(PathBuf, String)> {
        let facts = self.facts(ctx)?;
        let root = (facts.worktree.as_ref()).map_or(facts.cwd.as_str(), |(w, _)| w.path.as_str());
        let inside = std::path::Path::new(&facts.cwd)
            .strip_prefix(root)
            .ok()
            .and_then(|p| p.to_str())
            .unwrap_or_default()
            .to_owned();
        Some((PathBuf::from(root), inside))
    }

    // Keys.

    /// A key no binding took, while the composer has the keyboard.
    /// Returns whether it took it.
    pub fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if self.signed_in {
            self.signed_in = false;
            self.act(out, Action::RecheckHarnesses {}, None);
        }
        let taken = self.key_inner(ctx, key, out);
        if let Some(copied) = self.editor.take_copied() {
            out.effect(Effect::Copy(copied));
        }
        self.poll_drafts(ctx, out);
        taken
    }

    fn key_inner(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if self.picked.is_some() && self.picked_key(ctx, key, out) {
            return true;
        }
        if is(p, TRAY_KEY) {
            self.tray = match self.tray {
                Some(_) => None,
                None => (!self.tray_rows(ctx).is_empty()).then_some(0),
            };
            return true;
        }
        if self.tray.is_some() {
            return self.tray_key(ctx, key, out);
        }
        if let Some(picker) = &mut self.picker {
            if is(p, "up") || is(p, "ctrl-p") {
                picker.step(false);
            } else if is(p, "down") || is(p, "ctrl-n") || is(p, "tab") {
                picker.step(true);
            } else if is(p, "enter") {
                let action = picker.action(self.session);
                self.picker = None;
                if let Some(action) = action {
                    self.act(out, action, Some("Not changed"));
                }
            } else if is(p, "escape") {
                self.picker = None;
            } else {
                return false;
            }
            return true;
        }
        if self.menu.showing() && self.menu_key(ctx, key, out) {
            return true;
        }
        if attach::PASTE_IMAGE.iter().any(|k| is(p, k)) {
            self.paste_image(ctx);
            return true;
        }
        if is(p, "escape") && self.cancel_arriving() {
            return true;
        }
        // The composer's own keys: send, steer, stash and the rest.
        let bound = (ctx.keymap.composer().iter())
            .find(|(k, _)| is(p, k))
            .map(|(_, name)| *name);
        if let Some(Some(name)) = bound
            && self.composer_command(ctx, name, out)
        {
            return true;
        }
        if NEWLINE.iter().any(|k| is(p, k)) || (is(p, "enter") && bound.is_none()) {
            self.editor.insert("\n");
            self.edited(ctx, out, false);
            return true;
        }
        if (is(p, "up") || is(p, "ctrl-p")) && self.recall_step(ctx, true, out) {
            return true;
        }
        if (is(p, "down") || is(p, "ctrl-n")) && self.recall_step(ctx, false, out) {
            return true;
        }
        if is(p, "backspace") && self.pick_chip(ctx) {
            return true;
        }
        match self.editor.key(p) {
            Edit::Changed { typed } => {
                self.edited(ctx, out, typed);
                true
            }
            Edit::Moved => {
                self.moved(ctx);
                true
            }
            Edit::Ignored => false,
        }
    }

    /// Sends what is written as its send key does, as a prefill that says
    /// so sends it.
    pub fn send_now(&mut self, ctx: &Ctx, out: &mut Out) {
        self.send(ctx, SendMode::Queue, out);
    }

    /// Runs the composer's command `name`, one of `keys.composer`'s.
    /// Whether it did anything, so a key that does nothing goes on.
    fn composer_command(&mut self, ctx: &Ctx, name: &str, out: &mut Out) -> bool {
        if self.holds && self.edit.is_none() && matches!(name, "send" | "steer") {
            self.menu.close();
            let attachments = self.machine().attachments().to_vec();
            self.held = Some((self.editor.text().to_owned(), attachments));
            return true;
        }
        match name {
            "send" => self.send(ctx, SendMode::Queue, out),
            "steer" => self.send(ctx, SendMode::Steer, out),
            "stash-draft" => self.stash(ctx, out),
            "edit-queued" => self.edit_latest_queued(ctx, out),
            "stop" => return self.stop(ctx, out),
            "cycle-agent" => return self.cycle_mode(ctx, out),
            "increase-effort" => return self.step_effort(ctx, 1, out),
            "decrease-effort" => return self.step_effort(ctx, -1, out),
            _ => return false,
        }
        true
    }

    /// A command of the keymap, before the app's: the pickers of the
    /// footer, editing the latest queued prompt and stopping the turn.
    /// Returns whether the composer handled it.
    pub fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        let setting = match cmd {
            Cmd::ChooseModel => Setting::Model,
            Cmd::ChooseMode => Setting::Mode,
            Cmd::ChooseEffort => Setting::Effort,
            Cmd::EditQueuedPrompt => {
                self.edit_latest_queued(ctx, out);
                return true;
            }
            Cmd::AttachFiles => {
                self.pick_files(ctx, out);
                return true;
            }
            Cmd::StopTurn => {
                self.interrupt(ctx, out);
                return true;
            }
            Cmd::ReopenSideChat => {
                match side_chat_to_reopen(ctx, self.session) {
                    Some(session) => self.act(
                        out,
                        Action::ReopenSideChat { session },
                        Some("Not reopened"),
                    ),
                    None => {
                        out.message(crate::status::Tone::Plain, "No closed side chat to reopen")
                    }
                }
                return true;
            }
            _ => return false,
        };
        let settings = self.settings(ctx);
        self.picker = Picker::of(setting, &settings);
        if self.picker.is_none() {
            out.message(
                crate::status::Tone::Plain,
                "Nothing to choose from for this agent yet",
            );
        }
        true
    }

    fn menu_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "up") || is(p, "ctrl-p") {
            if self.menu.entries.is_empty() {
                return false;
            }
            self.menu.step(false);
        } else if is(p, "down") || is(p, "ctrl-n") {
            if self.menu.entries.is_empty() {
                return false;
            }
            self.menu.step(true);
        } else if is(p, "pageup") {
            self.menu.page(false);
        } else if is(p, "pagedown") {
            self.menu.page(true);
        } else if is(p, "tab") {
            let ix = self.menu.selected;
            self.choose(ctx, ix, true, out);
        } else if is(p, "enter") {
            let harness = self.harness(ctx);
            match self.menu.chosen() {
                Some(ix) if !self.menu.typed_in_full(self.editor.text(), harness) => {
                    self.choose(ctx, ix, false, out);
                }
                // On to the composer's Enter, which sends.
                _ => return false,
            }
        } else if is(p, "escape") {
            self.menu.dismiss();
        } else {
            return false;
        }
        true
    }

    /// Puts the menu's row `ix` in place of the word being completed.
    fn choose(&mut self, ctx: &Ctx, ix: usize, open: bool, out: &mut Out) {
        let inside = self.files_root(ctx).map(|(_, d)| d).unwrap_or_default();
        let harness = self.harness(ctx);
        let Some((range, insert, caret)) =
            self.menu
                .accept(ix, self.editor.text(), &inside, open, harness)
        else {
            return;
        };
        self.editor.replace(range, &insert, caret);
        // A folder opened goes on; any other choice is done.
        self.typing = (open && insert.ends_with(['/', '"'])).then_some(caret);
        self.edited(ctx, out, open);
    }

    // Editing.

    /// The text changed by the user: the draft follows, and the chips and
    /// the menu.
    fn edited(&mut self, ctx: &Ctx, out: &mut Out, typed: bool) {
        self.notice = None;
        self.picked = None;
        let text = self.editor.text().to_owned();
        // An edit of a recalled prompt makes it the draft.
        let recalled = self.recall.showing(&text);
        if self.recall.walking() && !recalled {
            self.recall.end();
        }
        if !recalled {
            self.machine_mut().edited(&text, Instant::now());
        }
        self.follow_typing(typed);
        self.refresh(ctx, typed);
        self.poll_drafts(ctx, out);
    }

    /// Only the caret moved.
    fn moved(&mut self, ctx: &Ctx) {
        self.follow_typing(false);
        self.refresh(ctx, false);
    }

    /// Follows the mention being typed: one a typed key opened stays text
    /// while the caret is in it.
    fn follow_typing(&mut self, typed: bool) {
        let text = self.editor.text();
        let found =
            completion::trigger(text, self.editor.selection()).filter(|t| t.kind != Kind::Command);
        let at = found.map(|t| t.range.start);
        self.typing = match self.typing {
            Some(start) if at == Some(start) => Some(start),
            _ if typed => at,
            _ => None,
        };
    }

    /// The chips and the menu, for the text as it is.
    fn refresh(&mut self, ctx: &Ctx, typed: bool) {
        let text = self.editor.text().to_owned();
        let chips = (mentions::tokens(&text).into_iter())
            .filter(|t| is_chip(&t.kind) && Some(t.range.start) != self.typing)
            .map(|t| t.range)
            .collect();
        self.editor.set_chips(chips);
        self.complete(ctx, typed);
    }

    /// Opens, updates or closes the menu for the word at the caret.
    fn complete(&mut self, ctx: &Ctx, typed: bool) {
        let text = self.editor.text().to_owned();
        let found = (!self.recall.showing(&text))
            .then(|| completion::trigger(&text, self.editor.selection()))
            .flatten()
            // A queued prompt's edit names no command of Rampant's own,
            // but an agent's command is fine.
            .filter(|t| {
                // A mention that is a chip, or a whole session, git or
                // GitHub mention, isn't being completed.
                t.kind == Kind::Command
                    || (self.typing == Some(t.range.start)
                        && rampant_model::mentioned_session(&text[t.range.start + 1..t.range.end])
                            .is_none()
                        && !rampant_model::GitReference::looks_like(&text[t.range.start..])
                        && !rampant_model::GithubMention::looks_like(&text[t.range.start..]))
            });
        // A `#` pasted opens nothing; one typed does.
        let found =
            found.filter(|t| t.kind != Kind::Item || typed || self.menu.kind() == Some(Kind::Item));
        if found.as_ref().is_some_and(|t| t.kind == Kind::Mention) {
            self.list_files(ctx);
        }
        let commands = match found.as_ref().map(|t| t.kind) {
            Some(Kind::Command) => self.commands(ctx),
            _ => Vec::new(),
        };
        let inside = self.files_root(ctx).map(|(_, d)| d).unwrap_or_default();
        let sources = Sources {
            commands: &commands,
            listing: self.listing.as_ref().map(|(_, _, l)| l),
            inside: &inside,
            now_ms: rampant_view::sidebar::now_ms(),
        };
        let session = self.session;
        let index = ctx.sync.index();
        let had_known = self.menu.known.is_some();
        self.menu.follow(found, &sources, || {
            index.map(|rows| Known::of(rows, session))
        });
        if self.menu.kind() == Some(Kind::Item) {
            self.ask_github(!had_known);
        }
    }

    /// Asks rampantd for the pull requests and issues it knows, as the
    /// `#` is typed, and GitHub for what the word names.
    fn ask_github(&mut self, first: bool) {
        let Some(known) = &self.menu.known else {
            return;
        };
        let Some(project) = known.github().cloned() else {
            return;
        };
        let query = (self.menu.trigger.as_ref()).map_or(String::new(), |t| t.query.clone());
        let wanted = known.wanted(&query);
        if first {
            self.fetch(
                FetchReq::GithubReferences {
                    project: project.clone(),
                    find: None,
                },
                Asked::Github {
                    project: project.clone(),
                    find: None,
                },
            );
        }
        if let Some(find) = wanted
            && !self.asked_github.contains(&find)
        {
            self.asked_github.push(find.clone());
            self.fetch(
                FetchReq::GithubReferences {
                    project: project.clone(),
                    find: Some(find.clone()),
                },
                Asked::Github {
                    project,
                    find: Some(find),
                },
            );
        }
    }

    /// Lists the worktree's files on a thread, unless a recent list is at
    /// hand or one is being made.
    fn list_files(&mut self, ctx: &Ctx) {
        let Some((root, _)) = self.files_root(ctx) else {
            return;
        };
        let fresh = (self.listing.as_ref())
            .is_some_and(|(r, at, _)| *r == root && at.elapsed() < LISTING_AGE);
        let listing = (self.listing_rx.as_ref()).is_some_and(|(r, _)| *r == root);
        if fresh || listing {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let waker = ctx.env.waker.clone();
        let dir = root.clone();
        // A server's worktree is listed there and the list brought here.
        let server = ctx.env.server.clone();
        let spawned = std::thread::Builder::new()
            .name("rampant-tui-mentions".into())
            .spawn(move || {
                let listing = match server {
                    Some(server) => {
                        let stop = std::sync::atomic::AtomicBool::new(false);
                        match server.list(&dir.to_string_lossy(), &stop) {
                            Ok(listed) => Listing::new(listed.files, listed.changed),
                            Err(_) => Listing::new(Vec::new(), Vec::new()),
                        }
                    }
                    None => Listing::new(
                        rampant_core::files::list(&dir),
                        rampant_core::files::changed(&dir),
                    ),
                };
                let _ = tx.send(listing);
                waker.wake();
            });
        if spawned.is_ok() {
            self.listing_rx = Some((root, rx));
        }
    }

    /// Takes in a file list that came; whether one did.
    fn take_listing(&mut self) -> bool {
        let Some((root, rx)) = &self.listing_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(listing) => {
                self.listing = Some((root.clone(), Instant::now(), listing));
                self.listing_rx = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.listing_rx = None;
                false
            }
        }
    }

    /// ⌫ at the text's start picks the last attachment.
    fn pick_chip(&mut self, ctx: &Ctx) -> bool {
        let _ = ctx;
        let count = self.machine().attachments().len();
        if count == 0 || self.editor.selection() != (0..0) {
            return false;
        }
        self.picked = Some(count - 1);
        true
    }

    fn picked_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let Some(at) = self.picked else { return false };
        let count = self.machine().attachments().len();
        if is(p, "left") {
            self.picked = Some(at.saturating_sub(1));
        } else if is(p, "right") {
            self.picked = (at + 1 < count).then_some(at + 1);
        } else if is(p, "backspace") || is(p, "delete") {
            let mut attachments = self.machine().attachments().to_vec();
            if at < attachments.len() {
                attachments.remove(at);
            }
            self.machine_mut()
                .set_attachments(attachments, Instant::now());
            self.picked = None;
            self.poll_drafts(ctx, out);
        } else if is(p, "escape") {
            self.picked = None;
        } else if is(p, "enter") || is(p, "space") {
            self.open_attachment(ctx, at, out);
        } else {
            self.picked = None;
            return false;
        }
        true
    }

    /// Text pasted while the composer has the keyboard. An empty paste,
    /// as some terminals send for a clipboard holding only a picture,
    /// pastes the clipboard's image.
    pub fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) {
        if text.is_empty() {
            self.paste_image(ctx);
            return;
        }
        let home = rampant_core::os::home_dir();
        let remote = ctx.env.server.is_some();
        match intake::pasted(text, home.as_deref(), remote) {
            intake::Intake::Text(text) => {
                self.editor.insert(&text);
                self.edited(ctx, out, false);
            }
            intake::Intake::Files { attach, mentions } => {
                if !mentions.is_empty() {
                    self.editor.insert(&mentions);
                    self.edited(ctx, out, false);
                }
                self.take_in(ctx, attach, out);
            }
            intake::Intake::Large(text) => {
                self.take_in(ctx, vec![intake::Pending::Text(text)], out);
            }
        }
        self.poll_drafts(ctx, out);
    }

    fn attach(&mut self, attachment: Attachment) {
        let mut attachments = self.machine().attachments().to_vec();
        if attachments.len() >= rampant_model::MAX_ATTACHMENTS {
            self.notice = Some(format!(
                "A prompt carries at most {} attachments",
                rampant_model::MAX_ATTACHMENTS
            ));
            return;
        }
        attachments.push(attachment);
        self.machine_mut()
            .set_attachments(attachments, Instant::now());
    }

    // Recall.

    /// Steps back (`back`) or forward through earlier prompts, if the
    /// caret is on the edge row that way. Whether it took the key. A first
    /// step back asks rampantd for the prompts, and is taken once they
    /// come.
    fn recall_step(&mut self, ctx: &Ctx, back: bool, out: &mut Out) -> bool {
        let _ = out;
        if self.edit.is_some() {
            return false;
        }
        let text = self.editor.text().to_owned();
        if !self.editor.on_edge_row(!back) || (!back && !self.recall.showing(&text)) {
            return false;
        }
        if !self.recall.listed() {
            if !back {
                return false;
            }
            // One ask at a time; the step waits on it.
            if self.recall_asked.is_some() || self.recall.asked.is_some() {
                return true;
            }
            let sessions = match ctx.sync.index() {
                Some(rows) => facts::recall_sessions(rows, self.session),
                None => vec![self.session],
            };
            self.recall_asked = Some((text, self.editor.selection()));
            self.fetch(
                FetchReq::PromptHistory {
                    sessions,
                    limit: recall::LIMIT,
                },
                Asked::Recall,
            );
            return true;
        }
        match self.recall.step(back, &text) {
            Some(shown) => {
                self.show_recalled(&shown, back);
                true
            }
            // The oldest prompt stays, with the caret where it is.
            None => back && self.recall.walking(),
        }
    }

    fn show_recalled(&mut self, text: &str, back: bool) {
        let at = if back { 0 } else { text.len() };
        self.editor.replace_all(text, at);
        self.typing = None;
        self.editor.set_chips(Vec::new());
        self.menu.close();
        if !self.recall.walking() {
            // Back at the draft.
            let text = self.editor.text().to_owned();
            self.machine_mut().edited(&text, Instant::now());
        }
    }

    /// Makes a recalled prompt showing the draft, for sending or stashing
    /// it.
    fn adopt_recalled(&mut self) {
        let text = self.editor.text().to_owned();
        if !self.recall.showing(&text) {
            return;
        }
        self.recall.end();
        self.machine_mut().edited(&text, Instant::now());
    }

    // Sending.

    /// Sends the draft as `mode` asks: steered into the running turn, or
    /// queued for its end. With no turn, it is a prompt either way.
    fn send(&mut self, ctx: &Ctx, mode: SendMode, out: &mut Out) {
        if !ctx.sync.state().can_act() {
            self.notice = Some("Not sent: rampantd isn't ready yet".into());
            return;
        }
        self.menu.close();
        if self.attaching() {
            self.notice = Some("Not sent: files are still on their way in".into());
            return;
        }
        if self.edit.is_some() {
            self.save_queued_edit(ctx, out);
            return;
        }
        let facts = self.facts(ctx);
        let harness = facts.as_ref().map_or(Harness::Claude, |f| f.harness);
        let text = self.editor.text().to_owned();
        let reported = self.live(ctx).map_or(&[][..], LiveSnapshot::commands);
        if text.trim() == LOGIN && !agent_has_login(reported) {
            self.sign_in(ctx, out);
            return;
        }
        let live = self.live(ctx);
        let unsupported = live.is_some_and(|l| {
            (l.state.open_requests.iter())
                .any(|r| matches!(r.req, rampant_model::Request::Unsupported { .. }))
        });
        if unsupported {
            return;
        }
        if let Some((why, fix)) = facts.as_ref().and_then(Facts::unavailable) {
            self.notice = Some(match fix.is_empty() {
                true => why,
                false => format!("{why}: {fix}"),
            });
            return;
        }
        self.adopt_recalled();
        if harness == Harness::Codex
            && harness.context_command(&text) == Some(rampant_model::ContextCommand::Compact)
        {
            self.give_up(ctx, Goes::Compact, out);
            return;
        }
        if self.start_side_chat(ctx, facts.as_ref(), out) {
            return;
        }
        let running = running_turn(live);
        // A steer needs a turn to land in; without one it is a prompt.
        let mode = match (mode, running) {
            (SendMode::Steer, None) => SendMode::Queue,
            (mode, _) => mode,
        };
        if self.give_up(ctx, Goes::Prompt(mode), out) && running.is_none() {
            self.starting = self.sent.last().map(|c| c.id);
        }
    }

    /// Hands the draft to `goes`, clearing the composer. Whether it went.
    fn give_up(&mut self, ctx: &Ctx, goes: Goes, out: &mut Out) -> bool {
        let Some((captured, effect)) = self
            .machine_mut()
            .send(goes, &mut rampant_client::new_action_id)
        else {
            return false;
        };
        self.notice = None;
        if matches!(captured.goes, Goes::Prompt(_)) {
            self.sent.push(captured);
        }
        if let Some(effect) = effect {
            self.apply(effect, out);
        }
        self.show_machine();
        self.poll_drafts(ctx, out);
        true
    }

    /// Starts the side chat the draft asks for, if it does, clearing the
    /// draft. One that can't start keeps the draft and says why.
    fn start_side_chat(&mut self, ctx: &Ctx, facts: Option<&Facts>, out: &mut Out) -> bool {
        let text = self.editor.text().to_owned();
        let Some(question) = side_chat_requested(&text) else {
            return false;
        };
        let harness = facts.map_or(Harness::Claude, |f| f.harness);
        let why = if facts.is_some_and(|f| f.side_chat_of.is_some()) {
            Some("A side chat can't start another side chat".to_owned())
        } else if !harness.caps().side_chats {
            Some(format!("{} can't start side chats", harness.display_name()))
        } else if question.is_some() && !self.machine().attachments().is_empty() {
            Some(
                "Send /side on its own to open a side chat with the attachments, then ask there"
                    .to_owned(),
            )
        } else {
            None
        };
        if let Some(why) = why {
            self.notice = Some(why);
            return true;
        }
        let session = self.session;
        let question = question.map(str::to_owned);
        self.editor.load("");
        self.machine_mut().edited("", Instant::now());
        self.act(
            out,
            Action::StartSideChat { session, question },
            Some("No side chat"),
        );
        self.poll_drafts(ctx, out);
        true
    }

    /// Runs the agent's sign-in in a terminal tab of the session's
    /// worktree, clearing `/login` from the draft.
    fn sign_in(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(facts) = self.facts(ctx) else {
            return;
        };
        let Some((worktree, _)) = facts.worktree.clone() else {
            self.notice = Some("This session has no directory to sign in from".into());
            return;
        };
        let harness = facts.harness;
        let command = sign_in_command(&facts.harnesses, harness);
        let name = match harness {
            // Pi signs in to a provider from its own prompt.
            Harness::Pi => "Pi · type /login to sign in".to_owned(),
            h => format!("Sign in to {}", h.display_name()),
        };
        self.act(
            out,
            Action::Layout(LayoutAction::Place {
                target: rampant_view::workspace::target(&worktree),
                resource: PlaceResource::Command {
                    command,
                    cwd: Some(facts.cwd.clone()),
                    remain_on_exit: true,
                    env: Vec::new(),
                },
                at: Placement::NewTab {
                    name: Some(name),
                    activate: true,
                },
            }),
            Some("Couldn't open the sign-in"),
        );
        self.signed_in = true;
        self.editor.load("");
        self.machine_mut().edited("", Instant::now());
        self.poll_drafts(ctx, out);
    }

    /// Stashes the draft, by the `stash-draft` key.
    fn stash(&mut self, ctx: &Ctx, out: &mut Out) {
        // An edit of a queued prompt is saved or cancelled, not stashed.
        if self.edit.is_some() {
            return;
        }
        self.adopt_recalled();
        if self.draft.is_blank() {
            let key = ctx.keymap.composer_shortcut("stash-draft");
            self.notice = Some(match key {
                Some(key) => format!("Nothing to stash: {key} sets aside what you are typing."),
                None => "Nothing to stash.".to_owned(),
            });
            return;
        }
        if !ctx.sync.state().can_act() {
            return;
        }
        self.give_up(ctx, Goes::Stash, out);
    }

    /// Esc: closes what is open over the text, ends an edit of a queued
    /// prompt, or stops the turn. Whether it did any, so the key goes on
    /// otherwise.
    fn stop(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        if self.picker.take().is_some() || self.picked.take().is_some() {
            return true;
        }
        if self.menu.showing() {
            self.menu.dismiss();
            return true;
        }
        if self.edit.is_some() {
            self.cancel_queued_edit(ctx, out);
            return true;
        }
        if running_turn(self.live(ctx)).is_some() || self.starting.is_some() {
            self.interrupt(ctx, out);
            return true;
        }
        false
    }

    /// Stops the running turn, or before it starts, the turn the prompt on
    /// its way is to start.
    fn interrupt(&mut self, ctx: &Ctx, out: &mut Out) {
        let session = self.session;
        if let Some(turn) = running_turn(self.live(ctx)) {
            self.act(
                out,
                Action::Interrupt { session, turn },
                Some("Not stopped"),
            );
        } else if let Some(prompt) = self.starting.take() {
            self.act(
                out,
                Action::StopPrompt { session, prompt },
                Some("Not stopped"),
            );
        }
    }

    // Queued prompts and the stash.

    /// Opens the latest of the user's queued prompts in the composer.
    fn edit_latest_queued(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.edit.is_some() {
            return;
        }
        let latest = self
            .live(ctx)
            .and_then(|l| l.queued.iter().rev().find(|q| q.editable))
            .map(|q| q.action);
        match latest {
            Some(prompt) => self.edit_queued(prompt, out),
            None => self.notice = Some("No queued prompt of yours to edit".into()),
        }
    }

    fn edit_queued(&mut self, prompt: ActionId, out: &mut Out) {
        let session = self.session;
        self.act(
            out,
            Action::EditQueued { session, prompt },
            Some("Can't edit the prompt"),
        );
    }

    /// Saves the edit into its prompt; nothing while it is empty.
    fn save_queued_edit(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.machine().is_blank() {
            self.notice = Some("A queued prompt can't be empty: Esc cancels the edit".into());
            return;
        }
        self.give_up(ctx, Goes::QueuedEdit, out);
    }

    /// Ends the edit without changing the prompt; what it changed goes to
    /// the stash, as rampantd keeps it.
    fn cancel_queued_edit(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(edit) = self.edit.take() else { return };
        if let Some(rest) = edit.machine.save_rest() {
            self.act(out, rest, None);
        }
        let session = self.session;
        self.act(
            out,
            Action::CancelQueuedEdit {
                session,
                edit: edit.id,
            },
            Some("Not cancelled"),
        );
        self.show_machine();
        self.poll_drafts(ctx, out);
    }

    fn tray_rows(&self, ctx: &Ctx) -> Vec<TrayRow> {
        self.live(ctx).map_or_else(Vec::new, tray::rows)
    }

    fn tray_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let rows = self.tray_rows(ctx);
        let Some(at) = self.tray else { return false };
        if rows.is_empty() || is(p, "escape") {
            self.tray = None;
            return true;
        }
        let at = at.min(rows.len() - 1);
        self.tray = Some(at);
        let session = self.session;
        let row = rows[at].clone();
        if is(p, "up") || is(p, "k") || is(p, "ctrl-p") {
            self.tray = Some(at.saturating_sub(1));
        } else if is(p, "down") || is(p, "j") || is(p, "ctrl-n") {
            self.tray = Some((at + 1).min(rows.len() - 1));
        } else if is(p, "enter") || is(p, "e") {
            match row {
                TrayRow::Queued {
                    prompt,
                    editable: true,
                    ..
                } => {
                    self.edit_queued(prompt, out);
                    self.tray = None;
                }
                TrayRow::Stashed { id, .. } => {
                    self.restore_stashed(ctx, id, out);
                    self.tray = None;
                }
                _ => {}
            }
        } else if is(p, "n") {
            if let TrayRow::Queued { prompt, .. } = row {
                self.act(
                    out,
                    Action::SendQueuedNow { session, prompt },
                    Some("Not sent"),
                );
            }
        } else if is(p, "shift-k") || is(p, "shift-j") {
            let up = is(p, "shift-k");
            let queued: Vec<ActionId> = (rows.iter())
                .filter_map(|r| match r {
                    TrayRow::Queued { prompt, .. } => Some(*prompt),
                    _ => None,
                })
                .collect();
            if let TrayRow::Queued { prompt, .. } = row
                && let Some(i) = queued.iter().position(|q| *q == prompt)
            {
                let to = match up {
                    true => i.checked_sub(1).map(|j| QueuePlace::Before(queued[j])),
                    false => queued.get(i + 1).map(|q| QueuePlace::After(*q)),
                };
                if let Some(to) = to {
                    self.act(
                        out,
                        Action::MoveQueued {
                            session,
                            prompt,
                            to,
                        },
                        Some("Not moved"),
                    );
                    self.tray = Some(if up { at - 1 } else { at + 1 });
                }
            }
        } else if is(p, "d") || is(p, "delete") || is(p, "backspace") {
            match row {
                TrayRow::Queued { prompt, .. } => {
                    self.act(
                        out,
                        Action::RemoveQueued { session, prompt },
                        Some("Not removed"),
                    );
                    self.removed = Some(prompt);
                    let key = rampant_model::config::keys::display_key("u");
                    self.notice = Some(format!("Removed from the queue: {key} puts it back"));
                }
                TrayRow::Outbox { intent, .. } => {
                    self.act(
                        out,
                        Action::Discard {
                            session,
                            intent_id: intent,
                        },
                        Some("Not discarded"),
                    );
                }
                TrayRow::Stashed { id, .. } => {
                    self.act(
                        out,
                        Action::DropStashed { session, stash: id },
                        Some("Not deleted"),
                    );
                }
            }
        } else if is(p, "u") {
            if let Some(prompt) = self.removed.take() {
                self.notice = None;
                self.act(
                    out,
                    Action::RestoreQueued { session, prompt },
                    Some("Not put back"),
                );
            }
        } else if is(p, "r") {
            if let TrayRow::Outbox { intent, .. } = row {
                self.act(
                    out,
                    Action::Resend {
                        session,
                        intent_id: intent,
                    },
                    Some("Not resent"),
                );
            }
        } else if is(p, TRAY_KEY) || is(p, "tab") {
            self.tray = None;
        } else {
            // Typing goes back to the text.
            self.tray = None;
            return false;
        }
        true
    }

    /// Takes the stashed draft `stash` back into the composer, stashing
    /// what it holds in its place. Waits for the draft's edits to be
    /// saved, as the swap names its revision.
    fn restore_stashed(&mut self, ctx: &Ctx, stash: ActionId, out: &mut Out) {
        self.adopt_recalled();
        let base_rev = match self.draft.readiness() {
            Readiness::Ready => self.draft.base(),
            Readiness::Waiting => {
                self.draft.flush(Instant::now());
                self.poll_drafts(ctx, out);
                None
            }
            Readiness::Blocked(why) => {
                self.notice = Some(format!("Can't restore a stashed draft: {why}."));
                return;
            }
        };
        let Some(base_rev) = base_rev else {
            self.notice = Some("The draft is still being saved; restore again in a moment.".into());
            return;
        };
        let session = self.session;
        self.act(
            out,
            Action::RestoreStashed {
                session,
                stash,
                base_rev,
            },
            Some("Not restored"),
        );
    }

    // The footer's settings.

    fn settings(&self, ctx: &Ctx) -> Settings {
        Settings::of(self.facts(ctx).as_ref(), self.live(ctx))
    }

    /// ⇧Tab: the next mode. Whether the harness has modes to step.
    fn cycle_mode(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        let settings = self.settings(ctx);
        if settings.modes.len() < 2 {
            return false;
        }
        if let Some(mode) = settings.next_mode() {
            let session = self.session;
            self.act(
                out,
                Action::SetMode { session, mode },
                Some("Mode not changed"),
            );
        }
        true
    }

    fn step_effort(&mut self, ctx: &Ctx, step: isize, out: &mut Out) -> bool {
        if self.menu.showing() {
            return false;
        }
        let settings = self.settings(ctx);
        if settings.efforts.is_empty() {
            return false;
        }
        if let Some(effort) = settings.stepped_effort(step) {
            let session = self.session;
            self.act(
                out,
                Action::SetEffort {
                    session,
                    effort,
                    picked: true,
                },
                Some("Effort not changed"),
            );
        }
        true
    }

    // rampantd.

    /// Sends `action`; one `refused` names is told of if refused.
    fn act(&mut self, out: &mut Out, action: Action, refused: Option<&'static str>) {
        let id = out.act(action);
        if let Some(what) = refused {
            self.acts.insert(id, what);
        }
    }

    fn fetch(&mut self, req: FetchReq, asked: Asked) {
        self.asking.push((req, asked));
    }

    /// Hands the fetches asked to `out`. Called at the end of each entry
    /// point that may ask.
    fn send_fetches(&mut self, out: &mut Out) {
        for (req, _) in &self.asking {
            if !out
                .effects
                .iter()
                .any(|e| matches!(e, Effect::Fetch(r) if r == req))
            {
                out.fetch(req.clone());
            }
        }
    }

    fn apply(&mut self, effect: DraftEffect, out: &mut Out) {
        match effect {
            DraftEffect::Act(id, action) => out.effect(Effect::Act { id, action }),
            DraftEffect::SendRejected {
                id, reason, goes, ..
            } => {
                self.sent.retain(|c| c.id != id);
                let not = match goes {
                    Goes::Prompt(_) => "Not sent",
                    Goes::Compact => "Couldn't compact",
                    Goes::Stash => "Not stashed",
                    Goes::QueuedEdit => "Not saved",
                };
                self.notice = Some(format!(
                    "{not}: {}. The text is back in the composer.",
                    describe(&reason)
                ));
            }
        }
    }

    /// Saves the drafts' edits that are due, and arms a timer that wakes
    /// the loop for the next.
    fn poll_drafts(&mut self, ctx: &Ctx, out: &mut Out) {
        let ready = ctx.sync.state().can_act();
        let now = Instant::now();
        let mut effects = Vec::new();
        for m in std::iter::once(&mut self.draft).chain(self.edit.as_mut().map(|e| &mut e.machine))
        {
            effects.extend(m.poll(now, ready, &mut rampant_client::new_action_id));
        }
        for effect in effects {
            self.apply(effect, out);
        }
        let due = [
            self.draft.due(),
            self.edit.as_ref().and_then(|e| e.machine.due()),
        ]
        .into_iter()
        .flatten()
        .min();
        if let Some(due) = due.filter(|d| *d > now && ready)
            && self.timer.is_none_or(|t| t <= now || t > due)
        {
            self.timer = Some(due);
            let waker = ctx.env.waker.clone();
            let wait = due - now;
            let _ = std::thread::Builder::new()
                .name("rampant-tui-draft".into())
                .spawn(move || {
                    std::thread::sleep(wait);
                    waker.wake();
                });
        }
        self.send_fetches(out);
    }

    /// Shows the text of the draft or edit, if it changed other than by
    /// typing: rampantd's, a send clearing it, a refused one restoring it.
    fn show_machine(&mut self) {
        if self.recall.walking() {
            return;
        }
        let text = self.machine().text().to_owned();
        if self.editor.text() != text {
            self.editor.load(&text);
            self.typing = None;
            let chips = (mentions::tokens(&text).into_iter())
                .filter(|t| is_chip(&t.kind))
                .map(|t| t.range)
                .collect();
            self.editor.set_chips(chips);
            self.menu.close();
        }
        let count = self.machine().attachments().len();
        self.picked = self.picked.filter(|p| *p < count);
    }

    /// `topics` changed: the draft, the queue and the edit follow `Live`.
    pub fn changed(&mut self, ctx: &Ctx, topics: &[Topic], out: &mut Out) {
        let live_topic = Topic::Live {
            session: self.session,
        };
        if topics.contains(&live_topic)
            && let Some(live) = self.live(ctx)
        {
            self.draft.live(&live.draft);
            match (&live.edit, &mut self.edit) {
                (Some(e), Some(mine)) if mine.id == e.id => mine.machine.live(&e.draft),
                (Some(e), _) => {
                    self.draft.flush(Instant::now());
                    self.edit = Some(QueuedEdit {
                        machine: DraftMachine::editing(self.session, e),
                        id: e.id,
                    });
                    self.recall.end();
                }
                (None, Some(mine)) => {
                    if !mine.machine.sending() {
                        self.notice = Some(
                            "The prompt you were editing is no longer queued. \
                             Your edit is with the stashed drafts."
                                .into(),
                        );
                    }
                    self.edit = None;
                }
                (None, None) => {}
            }
            if running_turn(Some(live)).is_some() {
                self.starting = None;
            }
            let rows = tray::rows(live).len();
            self.tray = self.tray.filter(|_| rows > 0).map(|t| t.min(rows - 1));
            self.show_machine();
        }
        if self.menu.kind() == Some(Kind::Command) && topics.contains(&live_topic) {
            self.complete(ctx, false);
        }
        self.poll_drafts(ctx, out);
    }

    /// An action's result; every one comes, and the composer looks for
    /// its own.
    pub fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let now = Instant::now();
        let mut effects = self.draft.acked(id, result, now);
        if let Some(edit) = &mut self.edit {
            effects.extend(edit.machine.acked(id, result, now));
        }
        for effect in effects {
            self.apply(effect, out);
        }
        if let Some(what) = self.acts.remove(&id)
            && let ActResult::Rejected { reason } = result
        {
            self.notice = Some(format!("{what}: {}", describe(reason)));
        }
        if self.starting == Some(id) && matches!(result, ActResult::Rejected { .. }) {
            self.starting = None;
        }
        self.show_machine();
        self.poll_drafts(ctx, out);
    }

    /// A fetch it asked for was sent as `id`.
    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asking.iter().position(|(r, _)| r == req) {
            let (_, asked) = self.asking.remove(at);
            if asked == Asked::Recall
                && let Some((text, selection)) = self.recall_asked.take()
            {
                self.recall.asked = Some((id, text, selection));
            }
            self.asked.insert(id, asked);
        }
    }

    /// A fetch's result; every one comes, and the composer looks for its
    /// own.
    pub fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        match self.asked.remove(&id) {
            Some(Asked::Recall) => self.recall_listed(id, body),
            Some(Asked::Github { project, find }) => {
                let Ok(FetchBody::GithubReferences { items }) = body else {
                    return;
                };
                let Some(known) = &mut self.menu.known else {
                    return;
                };
                if known.github() != Some(&project) {
                    return;
                }
                match &find {
                    Some(find) => known.answer(find, items),
                    None => known.add(items),
                }
                self.menu.github_told();
            }
            None => {}
        }
        self.poll_drafts(ctx, out);
    }

    /// Takes the prompts rampantd listed for a walk, and the step back
    /// asked for while the text and caret are still where it was asked.
    fn recall_listed(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        let Some((asked, text, selection)) = self.recall.asked.take() else {
            return;
        };
        if asked != id {
            return;
        }
        let prompts = match body {
            Ok(FetchBody::PromptHistory { prompts }) if !prompts.is_empty() => prompts.clone(),
            // Not kept, so the next ↑ asks again.
            _ => return,
        };
        self.recall.listed_as(prompts);
        let unmoved = self.editor.text() == text
            && self.editor.selection() == selection
            && (!self.menu.showing() || self.menu.entries.is_empty());
        if unmoved && let Some(shown) = self.recall.step(true, &text) {
            self.show_recalled(&shown, true);
        }
    }

    /// The loop was woken: a file list came, or a save is due.
    pub fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.take_listing() && self.menu.kind() == Some(Kind::Mention) {
            self.complete(ctx, false);
        }
        self.take_arrivals(ctx, out);
        self.poll_drafts(ctx, out);
    }

    /// Saves now what waits to be saved, as the desktop app does when its
    /// chat loses focus or closes.
    pub fn flush(&mut self, ctx: &Ctx, out: &mut Out) {
        let now = Instant::now();
        self.draft.flush(now);
        if let Some(e) = &mut self.edit {
            e.machine.flush(now);
        }
        self.poll_drafts(ctx, out);
    }

    // Drawing.

    /// The width the text gets in `width` columns.
    fn text_width(width: u16) -> u16 {
        width.saturating_sub(PROMPT.chars().count() as u16).max(1)
    }

    /// The rows over the text: the tray, the rule with the notice, and the
    /// attachments.
    fn heads(&self, ctx: &Ctx) -> (Vec<TrayRow>, bool) {
        let rows = self.tray_rows(ctx);
        let attachments = !self.machine().attachments().is_empty();
        (rows, attachments)
    }

    /// The rows the composer wants in `width` columns. It reads the tray's
    /// length as last drawn.
    pub fn height(&self, width: u16) -> u16 {
        let text = self.editor.height(Self::text_width(width), MAX_ROWS);
        let attachments = u16::from(!self.machine().attachments().is_empty());
        // The rule over it, the text, the footer.
        1 + self.tray_height.get() + attachments + text + 1
    }

    pub fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        if area.height == 0 || area.width == 0 {
            return;
        }
        let theme = ctx.theme;
        let (rows, attachments) = self.heads(ctx);
        let tray_h = tray::height(&rows, self.tray.is_some());
        self.tray_height.set(tray_h);
        let mut y = area.y;
        let take = |y: &mut u16, h: u16| {
            let h = h.min(area.bottom().saturating_sub(*y));
            let r = Rect::new(area.x, *y, area.width, h);
            *y += h;
            r
        };
        let tray_area = take(&mut y, tray_h);
        tray::render(theme, &rows, self.tray, tray_area, buf);
        let rule = take(&mut y, 1);
        self.render_rule(ctx, rule, buf);
        if attachments {
            let row = take(&mut y, 1);
            self.render_attachments(theme, row, buf);
        }
        let footer_h = u16::from(area.bottom() > y);
        let text_h = area.bottom().saturating_sub(y + footer_h);
        let text_area = take(&mut y, text_h);
        self.render_text(ctx, text_area, buf);
        let footer = take(&mut y, footer_h);
        self.settings(ctx)
            .render(theme, &self.hint(ctx), footer, buf);
    }

    /// The rule over the text, naming what the composer writes and what
    /// it tells the user.
    fn render_rule(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        if area.height == 0 {
            return;
        }
        let theme = ctx.theme;
        let facts = self.facts(ctx);
        let mut spans = vec![Span::styled("─", theme.border())];
        let mut tell = |text: String, style: Style| {
            spans.push(Span::styled(format!(" {text} "), style));
        };
        if self.edit.is_some() {
            tell(
                "Editing a queued prompt · Esc cancels".into(),
                theme.accent(),
            );
        }
        if self.machine().conflict().is_some() {
            tell("The draft changed elsewhere".into(), theme.strong());
        }
        if let Some(why) = self.machine().error() {
            tell(format!("Not saved: {why}"), theme.strong());
        }
        if let Some((why, fix)) = facts.as_ref().and_then(Facts::unavailable) {
            let signed_out = matches!(
                facts.as_ref().map(|f| f.availability(f.harness)),
                Some(rampant_protocol::Availability::SignedOut { .. })
            );
            let text = match signed_out {
                true => format!("{why} · send {LOGIN} to sign in"),
                false if fix.is_empty() => why,
                false => format!("{why} · {fix}"),
            };
            tell(text, theme.strong());
        }
        if let Some(arriving) = self.arriving_shown() {
            tell(arriving, theme.muted());
        }
        if let Some(limit) = usage_limit(self.live(ctx), facts.as_ref()) {
            let now = rampant_view::sidebar::now_ms();
            let style = match limit.needs_you {
                true => theme.fg(theme.scheme.wait),
                false => theme.fg(theme.scheme.soft),
            };
            tell(limit.sentence(now), style);
        }
        if let Some(notice) = &self.notice {
            tell(notice.clone(), theme.text());
        }
        let used: usize = spans.iter().map(Span::width).sum();
        let rest = usize::from(area.width).saturating_sub(used);
        spans.push(Span::styled("─".repeat(rest), theme.border()));
        Paragraph::new(Line::from(spans)).render(area, buf);
    }

    fn render_attachments(&self, theme: &crate::theme::Theme, area: Rect, buf: &mut Buffer) {
        let mut spans = vec![Span::raw("  ")];
        for (i, a) in self.machine().attachments().iter().enumerate() {
            let style = match self.picked == Some(i) {
                true => theme.key().add_modifier(Modifier::REVERSED),
                false => theme.key(),
            };
            spans.push(Span::styled(format!(" {} ", intake::label(a)), style));
            spans.push(Span::raw(" "));
        }
        if self.picked.is_some() {
            spans.push(Span::styled("⌫ removes · ←→ pick", theme.faint()));
        }
        Paragraph::new(Line::from(spans)).render(area, buf);
    }

    fn render_text(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        if area.height == 0 {
            return;
        }
        let theme = ctx.theme;
        buf.set_stringn(
            area.x,
            area.y,
            PROMPT,
            usize::from(area.width),
            theme.accent(),
        );
        let text_area = Rect {
            x: area.x + PROMPT.chars().count() as u16,
            width: Self::text_width(area.width).min(area.width),
            ..area
        };
        let text = self.editor.text();
        let mut paints: Vec<Paint> = (self.editor.chips().iter())
            .map(|r| Paint {
                range: r.clone(),
                style: theme.accent().add_modifier(Modifier::UNDERLINED),
            })
            .collect();
        if self.edit.is_none() {
            let commands = self.commands(ctx);
            let harness = self.harness(ctx);
            for token in mentions::tokens(text) {
                let known = match &token.kind {
                    Token::Command(typed) => {
                        mentions::has_command(&commands, typed, harness)
                            || SIDE_CHAT.contains(&typed.as_str())
                            || typed == LOGIN
                    }
                    Token::Agent(name) => mentions::has_agent(&commands, name),
                    _ => false,
                };
                if known {
                    paints.push(Paint {
                        range: token.range,
                        style: theme.accent().add_modifier(Modifier::BOLD),
                    });
                }
            }
        }
        let placeholder = self.placeholder(ctx);
        self.editor.render(
            text_area,
            buf,
            theme.text(),
            &paints,
            (&placeholder, theme.faint()),
        );
    }

    fn placeholder(&self, ctx: &Ctx) -> String {
        if self.edit.is_some() {
            return "Edit the queued prompt".into();
        }
        if let Some((_, placeholder)) = self.on_send {
            return placeholder.into();
        }
        let live = self.live(ctx);
        match running_turn(live) {
            Some(_) => "Write a follow-up".into(),
            None => match self.facts(ctx) {
                Some(f) => format!("Write to {}", f.harness.display_name()),
                None => "Write a prompt".into(),
            },
        }
    }

    /// The footer's keys, on its right.
    fn hint(&self, ctx: &Ctx) -> String {
        let keys = ctx.keymap.prompt_keys();
        let running = running_turn(self.live(ctx)).is_some();
        let mut parts = Vec::new();
        if let Some(primary) = &keys.primary {
            let what = match (keys.mode, running) {
                _ if self.edit.is_none() && self.on_send.is_some() => {
                    self.on_send.map_or("send", |(label, _)| label)
                }
                (SendMode::Steer, true) => "steer",
                (SendMode::Queue, true) => "queue",
                _ => "send",
            };
            parts.push(format!("{primary} {what}"));
        }
        if running && let Some(alternate) = &keys.alternate {
            let what = match keys.mode {
                SendMode::Steer => "queue",
                SendMode::Queue => "steer",
            };
            parts.push(format!("{alternate} {what}"));
        }
        if running && let Some(stop) = ctx.keymap.composer_shortcut("stop") {
            parts.push(format!("{stop} stop"));
        }
        parts.join(" · ")
    }

    /// Where the terminal's cursor goes, for the composer drawn in `area`.
    pub fn cursor(&self, area: Rect) -> Option<(u16, u16)> {
        if self.tray.is_some() || self.picker.is_some() || self.picked.is_some() {
            return None;
        }
        let attachments = u16::from(!self.machine().attachments().is_empty());
        let top = area.y + self.tray_height.get() + 1 + attachments;
        let footer = 1;
        let height = area.bottom().checked_sub(top + footer)?;
        if height == 0 || area.width <= 2 {
            return None;
        }
        let text_area = Rect::new(
            area.x + PROMPT.chars().count() as u16,
            top,
            Self::text_width(area.width).min(area.width),
            height,
        );
        Some(self.editor.cursor(text_area))
    }

    /// Draws the completion menu or a footer's picker at the bottom of
    /// `area_above`, the area over the composer.
    pub fn popup(&self, ctx: &Ctx, area_above: Rect, buf: &mut Buffer) {
        if let Some(picker) = &self.picker {
            picker.render(ctx.theme, area_above, buf);
        } else if self.menu.showing() {
            self.menu.render(ctx.theme, area_above, buf);
        }
    }
}

/// Whether a token is drawn as a chip, one unit to the caret: a file,
/// session, worktree, git or GitHub mention.
/// The usage limit the session ran into, as the desktop says it above
/// the composer: the one the `Index` row tells, else one its running run
/// was refused for.
pub fn usage_limit(
    live: Option<&LiveSnapshot>,
    facts: Option<&Facts>,
) -> Option<rampant_view::sidebar::limit::Limit> {
    let state = &live?.state;
    let episode = state.rate_limit_rejection.as_ref()?;
    let now = rampant_view::sidebar::now_ms();
    facts.and_then(|f| f.limit).or_else(|| {
        let runs = matches!(state.run, rampant_model::RunState::Running { .. });
        (runs && episode.active_at(now)).then_some(rampant_view::sidebar::limit::Limit {
            resets_at_ms: episode.resets_at_ms,
            continues: false,
            needs_you: episode.resets_at_ms.is_none(),
        })
    })
}

fn is_chip(token: &Token) -> bool {
    matches!(
        token,
        Token::Path(_) | Token::Session(_) | Token::Worktree(_) | Token::Git(_) | Token::Github(_)
    )
}

fn agent_has_login(commands: &[AgentCommand]) -> bool {
    (commands.iter()).any(|c| c.kind == CommandKind::Command && c.name == "login")
}

/// The running turn, which a steer or an interrupt addresses.
fn running_turn(live: Option<&LiveSnapshot>) -> Option<rampant_model::TurnId> {
    match &live?.state.turn {
        rampant_model::TurnState::Running { turn, .. } => Some(*turn),
        rampant_model::TurnState::Idle {} => None,
    }
}

/// What `draft` asks a side chat, if it starts one with `/side` or
/// `/btw`: `Some(None)` for the command alone.
fn side_chat_requested(draft: &str) -> Option<Option<&str>> {
    let draft = draft.trim_start();
    let rest = SIDE_CHAT.iter().find_map(|t| draft.strip_prefix(t))?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let question = rest.trim();
    Some((!question.is_empty()).then_some(question))
}

/// The command that signs in to `harness`, as rampantd lists it.
fn sign_in_command(rows: &[rampant_protocol::HarnessRow], harness: Harness) -> String {
    (rows.iter())
        .find(|r| r.harness == harness && !r.sign_in.is_empty())
        .map(|r| r.sign_in.clone())
        .unwrap_or_else(|| harness.sign_in_command(harness.as_str()))
}

/// The side chat `reopen-side-chat` shows again: the newest kept side chat
/// of this chat's parent (or of this chat) that no pane shows, as the
/// desktop app's list of them offers it.
fn side_chat_to_reopen(ctx: &Ctx, session: SessionId) -> Option<SessionId> {
    let model = ctx.sidebar;
    let parent = (model.agent(session))
        .and_then(|a| a.side_chat_of)
        .unwrap_or(session);
    let shown = |id: SessionId| {
        (ctx.sync.workspace()).is_some_and(|w| {
            rampant_view::workspace::find(w, rampant_view::workspace::Selection::Agent(id))
                .is_some()
        })
    };
    (model.side_chats_of(parent))
        .filter(|a| !shown(a.id))
        .last()
        .map(|a| a.id)
}
