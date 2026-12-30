//! Banners and sounds for agents that need the user or finished, and for
//! programs' notifications in shells (OSC 9 and 777 they print), as the
//! desktop app's notifier has them, posted through the terminal the TUI
//! runs in ([`osc`]) and sounded with its bell.
//!
//! The rules are the desktop app's ([`rampant_view::notify::policy`]):
//! rampantd's attention edges gather per session for a moment, then the
//! session's current `Index` row decides; a muted project raises nothing;
//! a banner needs its agent out of view, and a sound only that the user
//! isn't looking at it, which they aren't while the terminal doesn't have
//! the focus. Bursts due together ring once, and never twice within
//! [`SOUND_GAP`](rampant_view::notify::policy::SOUND_GAP).
//!
//! Banners are off until the user turns them on (the status details,
//! `s` in the sidebar), kept per channel in the same file the desktop app
//! keeps its choice in, so the two agree. `notifications.banners` says
//! which alerts show one; `notifications.sound` which ring the bell, with
//! or without banners. There is no Dock count, and a banner can't bring
//! the TUI forward when clicked: terminals don't say.

pub mod osc;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use rampant_client::View as TopicView;
use rampant_client::sync::state::AttentionEdge;
use rampant_core::channel::ChannelPaths;
use rampant_model::TerminalId;
use rampant_model::config::{BannerScope, NotificationSounds};
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq, Key, Row, Topic};
use rampant_view::notify::content;
use rampant_view::notify::policy::{self, Banner, Policy, SoundGate};
use rampant_view::workspace::{self, Selection};

use crate::app::{App, Effect};
use crate::sync::Sync;
use crate::views::Out;

pub use osc::{Flavor, Note, Osc};

/// The file in the channel's data directory whose presence turns banners
/// on, the desktop app's too.
pub const ENABLED_FILE: &str = "app-banners-enabled";

#[derive(Debug)]
pub struct Notifier {
    policy: Policy,
    gate: SoundGate,
    /// Banners post: the user turned them on.
    pub enabled: bool,
    /// Where the choice is kept, once the channel is known.
    file: Option<PathBuf>,
    /// How the terminal is asked to post a notification.
    pub osc: Osc,
    /// The terminal has the focus, so what the TUI shows is what the user
    /// looks at.
    pub active: bool,
    /// The `Index` snapshot bursts were gathered against.
    index_snapshot: Option<u64>,
    /// Banners waiting for the peek they say, before it was sent.
    asking: Vec<Banner>,
    /// And once it was, by its ID.
    peeks: HashMap<FetchId, Banner>,
}

impl Default for Notifier {
    fn default() -> Self {
        Self {
            policy: Policy::default(),
            gate: SoundGate::default(),
            enabled: false,
            file: None,
            osc: Osc::default(),
            active: true,
            index_snapshot: None,
            asking: Vec::new(),
            peeks: HashMap::new(),
        }
    }
}

impl Notifier {
    /// Reads the user's choice for `paths`' channel, once.
    fn load(&mut self, paths: &ChannelPaths) {
        if self.file.is_some() {
            return;
        }
        let file = paths.data_dir.join(ENABLED_FILE);
        self.enabled = file.exists();
        self.file = Some(file);
    }

    /// Turns banners on or off, keeping the choice for the next launch.
    /// Says why it couldn't be kept, if it couldn't; it holds for now
    /// either way.
    pub fn set_enabled(&mut self, on: bool) -> Result<(), String> {
        self.enabled = on;
        if !on {
            self.asking.clear();
            self.peeks.clear();
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        let stored = if on {
            (file.parent().map_or(Ok(()), std::fs::create_dir_all))
                .and_then(|()| std::fs::write(file, b""))
        } else {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        };
        stored.map_err(|e| format!("The banner choice couldn't be saved for next time: {e}"))
    }

    /// When the next burst is due, for the loop to wake.
    pub fn next_due(&self) -> Option<Instant> {
        self.policy.next_due()
    }

    /// Plays the bell for `what` unless it rang within the gap.
    fn ring(&mut self, now: Instant, out: &mut Out) {
        if self.gate.allow(now) {
            out.effect(Effect::Bell);
        }
    }
}

/// The `Index` rows while rampantd's view of them is current.
fn rows(sync: &Sync) -> Option<&HashMap<Key, Row>> {
    match sync.view(&Topic::Index {})? {
        (TopicView::Index(rows), true) => Some(rows),
        _ => None,
    }
}

/// `notifications.banners`.
fn scope(sync: &Sync) -> BannerScope {
    (sync.workspace())
        .and_then(|w| w.config.as_ref())
        .map(|c| c.banners)
        .unwrap_or_default()
}

/// `notifications.sound`, once the config came.
fn sounds(sync: &Sync) -> Option<&NotificationSounds> {
    Some(&sync.workspace()?.config.as_ref()?.notification_sounds)
}

/// The agents and shells the main area shows: the tab's panes, or the
/// one shown by itself.
pub fn visible(app: &App) -> Vec<Selection> {
    if app.shell.loose {
        return app.opened.iter().filter_map(|i| i.selection()).collect();
    }
    match app.shown_window() {
        Some((_, window)) => (workspace::shown_leaves(&window).into_iter())
            .map(|(_, binding)| Selection::from(binding))
            .collect(),
        None => Vec::new(),
    }
}

/// Takes in a batch of rampantd's events: shells' notifications post at
/// once, attention edges gather, and what is due posts.
pub(crate) fn flush(app: &mut App, edges: &[AttentionEdge], now: Instant, out: &mut Out) {
    if let Some(paths) = app.env.paths.clone() {
        app.notifier.load(&paths);
    }
    // What waits was gathered against a view that's gone, even if a new
    // snapshot replaced it within one batch.
    let snapshot = (app.sync.handle(&Topic::Index {})).map(|h| app.sync.state().snapshots(h));
    if rows(&app.sync).is_none() || snapshot != app.notifier.index_snapshot {
        app.notifier.index_snapshot = snapshot;
        app.notifier.policy.reset();
    }
    for edge in edges {
        if let AttentionEdge::Notice {
            terminal,
            title,
            body,
        } = edge
        {
            notice(app, *terminal, title, body, now, out);
        }
    }
    // Edges count only against a current view.
    if let Some(rows) = rows(&app.sync) {
        for edge in edges {
            app.notifier.policy.edge(edge, now);
        }
        app.notifier.policy.drop_muted(rows);
    }
    tick(app, now, out);
}

/// Posts what is due by `now`: rings for it, and asks for the peeks the
/// banners tell.
pub(crate) fn tick(app: &mut App, now: Instant, out: &mut Out) {
    if app.notifier.next_due().is_none_or(|due| due > now) {
        return;
    }
    let visible = visible(app);
    let Some(rows) = rows(&app.sync) else {
        app.notifier.policy.reset();
        return;
    };
    let banners =
        (app.notifier.policy).due(now, rows, |id| visible.contains(&Selection::Agent(id)));
    let active = app.notifier.active;
    let sound = sounds(&app.sync).and_then(|s| policy::burst_sound(&banners, s, active));
    if sound.is_some() {
        app.notifier.ring(now, out);
    }
    if !app.notifier.enabled {
        return;
    }
    let scope = scope(&app.sync);
    for banner in (banners.into_iter()).filter(|b| !b.visible && b.in_scope(scope)) {
        out.fetch(peek(banner.session));
        app.notifier.asking.push(banner);
    }
}

/// The peek a banner says: the start of the reply, or the call an
/// approval waits on.
fn peek(session: rampant_model::SessionId) -> FetchReq {
    FetchReq::Peek {
        session,
        tail: 0,
        preview: true,
        before: None,
    }
}

/// A fetch went as `id`: a banner's peek, if one waits for it.
pub(crate) fn fetch_sent(app: &mut App, id: FetchId, req: &FetchReq) {
    let FetchReq::Peek {
        session,
        preview: true,
        ..
    } = req
    else {
        return;
    };
    let asking = &mut app.notifier.asking;
    if let Some(at) = asking.iter().position(|b| b.session == *session) {
        let banner = asking.remove(at);
        app.notifier.peeks.insert(id, banner);
    }
}

/// A fetch's result: posts the banner it was for, unless its cause went,
/// its agent came into view or its project was muted meanwhile.
pub(crate) fn fetched(
    app: &mut App,
    id: FetchId,
    body: &Result<FetchBody, FetchError>,
    out: &mut Out,
) {
    let Some(banner) = app.notifier.peeks.remove(&id) else {
        return;
    };
    if !app.notifier.enabled {
        return;
    }
    let preview = match body {
        Ok(FetchBody::Peek { preview, .. }) => preview.as_ref(),
        _ => None,
    };
    let agent = Selection::Agent(banner.session);
    let shown = visible(app).contains(&agent);
    let Some(rows) = rows(&app.sync) else {
        return;
    };
    let Some(Row::Session(row)) = rows.get(&Key::Session { id: banner.session }) else {
        return;
    };
    if row.disposition.is_some()
        || row.effective_attention.as_ref().map(|a| &a.cause_id) != Some(&banner.cause_id)
        || shown
        || policy::muted(rows, agent)
    {
        return;
    }
    let said = content::content(row, rows, &banner.reason, preview);
    out.effect(Effect::Notify(Note::of(&said)));
}

/// A program in `terminal` asked for a notification: posted at once unless
/// the TUI shows that terminal, with the shell sound unless the user looks
/// at it. One without a title takes its terminal's.
fn notice(
    app: &mut App,
    terminal: TerminalId,
    title: &str,
    body: &str,
    now: Instant,
    out: &mut Out,
) {
    let shell = Selection::Terminal(terminal);
    // By the rows last heard, current or not.
    let rows = app.sync.index();
    if rows.is_some_and(|rows| policy::muted(rows, shell)) {
        return;
    }
    let shown = visible(app).contains(&shell);
    let rings = sounds(&app.sync).is_some_and(|s| s.shell.is_some());
    if !(shown && app.notifier.active) && rings {
        app.notifier.ring(now, out);
    }
    if !app.notifier.enabled || scope(&app.sync) == BannerScope::NeedsYou || shown {
        return;
    }
    let title = match title.trim() {
        "" => (rows.and_then(|rows| rows.get(&Key::Terminal { id: terminal })))
            .and_then(|row| match row {
                Row::Terminal(t) => t.title.clone().or_else(|| t.foreground.clone()),
                _ => None,
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Shell".to_owned()),
        title => title.to_owned(),
    };
    out.effect(Effect::Notify(Note {
        title,
        body: body.to_owned(),
    }));
}

#[cfg(test)]
mod tests;
