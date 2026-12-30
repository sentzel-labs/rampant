//! A server's files as the TUI reaches them, as the desktop app's
//! `remote_files.rs` and `server_files.rs` do: files of this machine that
//! go to a server (a prompt's images and pasted texts to its attachment
//! store, its videos and other files to where its agents read them by
//! path, files pasted into its terminal), and copies here of the server's
//! own files, to show or to list.
//!
//! [`ServerFiles`] is a server's handle on them, which a view of the
//! server's finds in its [`Env::server`](crate::views::Env): its
//! [`Forwards`] connection, made once its client is
//! ([`super::Clients`]), and the copies made of its files. What it does
//! blocks, so views do it on a thread of its own ([`spawn`]), which wakes
//! the loop when done.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rampant_client::bridge::{MAX_ATTACHMENT_BYTES, MAX_READ_BYTES};
use rampant_client::read_file::Listing;
use rampant_client::send_file::Transfer;
use rampant_client::ssh::SshError;
use rampant_core::channel::ChannelPaths;
use rampant_model::Attachment;
use rampant_remote::files::{Copies, Failure, Want, away, outdated, unwritten};
use rampant_remote::hosts::HostId;
use rampant_remote::ports::Forwards;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::ServerId;
use crate::event::Waker;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// How long a file is on its way before it says how far it is.
const PERCENT_AFTER: Duration = Duration::from_secs(1);

/// A server's files, as views of the server's reach them. Clones share
/// the connection and the copies.
#[derive(Clone)]
pub struct ServerFiles {
    id: ServerId,
    name: String,
    /// `None` while the user has the server disconnected, or before its
    /// client was made.
    forwards: Option<Arc<dyn Forwards>>,
    copies: Arc<Mutex<Copies>>,
    /// This machine's channel, whose attachment store holds what goes to
    /// the server.
    local: Option<ChannelPaths>,
}

impl std::fmt::Debug for ServerFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerFiles")
            .field("id", &self.id)
            .field("connected", &self.forwards.is_some())
            .finish()
    }
}

impl ServerFiles {
    pub fn new(
        id: ServerId,
        name: impl Into<String>,
        forwards: Option<Arc<dyn Forwards>>,
        copies: Arc<Mutex<Copies>>,
        local: Option<ChannelPaths>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            forwards,
            copies,
            local,
        }
    }

    pub fn id(&self) -> &ServerId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// This machine's channel, whose attachment store a prompt's files are
    /// read into before they go.
    pub fn local(&self) -> Option<&ChannelPaths> {
        self.local.as_ref()
    }

    fn forwards(&self) -> Result<&Arc<dyn Forwards>, String> {
        (self.forwards.as_ref()).ok_or_else(|| format!("{} is disconnected", self.name))
    }

    /// Puts the file of `upload` where the server's agents get it, and
    /// returns the attachment that names it there, or the reason it didn't
    /// get there. Blocks until then.
    pub fn put(&self, upload: &Upload) -> Result<Attachment, String> {
        let (server, file) = (&self.name, &upload.file);
        if file.origin().is_some() {
            return Ok(file.clone());
        }
        let what = match file {
            Attachment::Image { .. } => "the image".to_owned(),
            Attachment::Text { .. } => "the pasted text".to_owned(),
            file => file.label(),
        };
        let forwards = self.forwards()?;
        let sent = match (file.path(), file.blob()) {
            (Some(path), _) => {
                // One at a time: each has a connection of its own, which
                // together would crowd out the chat's.
                let turn = turn(server);
                let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
                if upload.is_canceled() {
                    return Err(format!("{what} was canceled"));
                }
                let _ = upload.since.set(Instant::now());
                forwards
                    .send_file(Path::new(path), &file.label(), &upload.transfer)
                    .map(|there| copied(file, there))
            }
            (None, Some(blob)) => {
                let paths = (self.local.as_ref())
                    .ok_or_else(|| format!("{what} isn't stored on this machine"))?;
                let bytes = std::fs::read(rampant_core::attachments::path(paths, blob.as_str()))
                    .map_err(|e| format!("cannot read {what}: {e}"))?;
                if bytes.len() > MAX_ATTACHMENT_BYTES {
                    let most = MAX_ATTACHMENT_BYTES >> 20;
                    return Err(format!("{what} is over {most} MB, the most {server} takes"));
                }
                forwards.put_attachment(&bytes).map(|()| file.clone())
            }
            (None, None) => return Err(format!("{what} can't go to {server}")),
        };
        sent.map_err(|e| match e {
            SshError::Outdated => format!(
                "Rampant on {server} is too old to take {what}. Update it there and try again."
            ),
            e => format!("{what} didn't reach {server}: {}", reason(server, &e)),
        })
    }

    /// Sends the files at `files` one by one, as files dropped into a
    /// terminal of the server's, and returns their paths there. Blocks
    /// until all are there or one isn't.
    pub fn send(&self, files: &[PathBuf], sending: &Sending) -> Result<Vec<String>, String> {
        let canceled = || "The files were canceled".to_owned();
        // What can't be sent says so before the others take their time.
        let files = (files.iter().map(|f| crate::chat::composer::intake::file(f)))
            .collect::<Result<Vec<_>, _>>()?;
        let mut there = Vec::new();
        for file in files {
            let upload = Upload::new(file);
            if !sending.start(&upload) {
                return Err(canceled());
            }
            let sent = self.put(&upload)?;
            there.push(sent.path().unwrap_or_default().to_owned());
        }
        Ok(there)
    }

    /// A copy here of the server's file at `path`, whole, made now. Blocks
    /// until it is here.
    pub fn copy(&self, path: &str, stop: &AtomicBool) -> Result<PathBuf, Failure> {
        let (folder, into) = self.lock().place(path)?;
        let forwards = self.forwards().map_err(|_| away(&self.name))?;
        let mut file = std::fs::File::create(&into).map_err(|e| unwritten(&e))?;
        let facts = (forwards.read_file(path, MAX_READ_BYTES, false, &mut file, stop))
            .map_err(|e| unread(&self.name, &e))?;
        let copy = rampant_remote::files::ServerCopy {
            path: into.clone(),
            facts,
        };
        let host = HostId::Remote(self.id.clone());
        (self.lock()).keep(folder, host, path.to_owned(), None, Want::Whole, copy);
        Ok(into)
    }

    /// The server's file that `path`, here, is a copy of.
    pub fn origin(&self, path: &Path) -> Option<PathBuf> {
        self.lock().origin(path).map(|(_, there)| there)
    }

    /// The files under the server's folder `root`, as `@` completes them.
    /// Blocks until they are listed.
    pub fn list(&self, root: &str, stop: &AtomicBool) -> Result<Listing, Failure> {
        let forwards = self.forwards().map_err(|_| away(&self.name))?;
        let turn = turn(&format!("{}\u{0}list", self.name));
        let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
        match forwards.list_files(root, None, stop) {
            Ok(Some(listing)) => Ok(listing),
            Ok(None) => Ok(Listing {
                files: Vec::new(),
                changed: Vec::new(),
                digest: String::new(),
            }),
            Err(e) => Err(unread(&self.name, &e)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Copies> {
        self.copies.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A file of this machine on its way to a server. Clones are the same
/// upload.
#[derive(Clone, Debug)]
pub struct Upload {
    /// It as this machine has it.
    pub file: Attachment,
    transfer: Arc<Transfer>,
    /// When it set off, once it did.
    since: Arc<OnceLock<Instant>>,
}

impl Upload {
    pub fn new(file: Attachment) -> Self {
        Self {
            file,
            transfer: Arc::default(),
            since: Arc::default(),
        }
    }

    /// Ends it, as nobody wants the file any more.
    pub fn cancel(&self) {
        self.transfer.cancel();
    }

    pub fn is_canceled(&self) -> bool {
        self.transfer.is_canceled()
    }

    /// How much of it is there, if it has been on its way for long.
    pub fn percent(&self) -> Option<u8> {
        let bytes = match &self.file {
            Attachment::Video { bytes, .. } | Attachment::File { bytes, .. } => *bytes,
            Attachment::Image { .. } | Attachment::Text { .. } => 0,
        };
        let long = (self.since.get()).is_some_and(|since| since.elapsed() >= PERCENT_AFTER);
        (long && bytes > 0)
            .then(|| (self.transfer.arrived().min(bytes) as f64 / bytes as f64 * 100.) as u8)
    }

    /// What says it is on its way: "Sending clip.mov… 40%".
    pub fn shown(&self) -> String {
        let percent = self.percent().map(|p| format!(" {p}%")).unwrap_or_default();
        format!("Sending {}…{percent}", self.file.label())
    }
}

/// Files on their way to a server, which the view that sent them shows and
/// may cancel. Clones are the same.
#[derive(Clone, Debug, Default)]
pub struct Sending {
    inner: Arc<Mutex<(bool, Option<Upload>)>>,
}

impl Sending {
    /// `upload` sets off; `false` if the files were canceled.
    pub fn start(&self, upload: &Upload) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.0 {
            return false;
        }
        inner.1 = Some(upload.clone());
        true
    }

    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.0 = true;
        if let Some(upload) = &inner.1 {
            upload.cancel();
        }
    }

    /// What says how far they are.
    pub fn shown(&self) -> String {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (inner.1.as_ref()).map_or_else(|| "Sending…".into(), Upload::shown)
    }
}

/// `file`, of this machine, as an attachment of its copy on a server at
/// `there`.
fn copied(file: &Attachment, there: String) -> Attachment {
    let mut file = file.clone();
    if let Attachment::Video { path, origin, .. } | Attachment::File { path, origin, .. } =
        &mut file
    {
        *origin = Some(std::mem::replace(path, there));
    }
    file
}

/// What the files on their way to `server` take turns by.
fn turn(server: &str) -> Arc<Mutex<()>> {
    static TURNS: Mutex<BTreeMap<String, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
    turns.entry(server.to_owned()).or_default().clone()
}

/// `error`, about a file between here and `server`, in a few words.
pub fn reason(server: &str, error: &SshError) -> String {
    let _ = server;
    match error {
        SshError::Io(e) if e.kind() == io::ErrorKind::TimedOut => "the connection stalled".into(),
        // What the server itself answered.
        SshError::Io(e) if e.kind() == io::ErrorKind::Other => e.to_string(),
        SshError::Io(_) => "the server can't be reached".into(),
        e => e.to_string(),
    }
}

fn unread(server: &str, error: &SshError) -> Failure {
    if matches!(error, SshError::Outdated) {
        return outdated(server);
    }
    Failure {
        why: format!(
            "The file didn't arrive from {server}: {}.",
            reason(server, error)
        ),
        sure: false,
    }
}

/// Runs `work` on a thread of its own, waking the loop with `waker` when it
/// is done; the receiver gets what it gave.
pub fn spawn<T: Send + 'static>(
    name: &str,
    waker: &Waker,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let waker = waker.clone();
    let spawned = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = tx.send(work());
            waker.wake();
        });
    if let Err(e) = spawned {
        eprintln!("rampant-tui: cannot start {name}: {e}");
    }
    rx
}

/// Stops a read when nobody waits for it any more.
#[derive(Debug, Default)]
pub struct Stop(pub Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Files of this machine pasted into a terminal of a server's, as the
/// desktop app's terminal takes files dropped on it: sent there, then
/// their paths there typed, each escaped as a shell word.
pub struct ToTerminal {
    rx: Receiver<Result<Vec<String>, String>>,
    sending: Sending,
}

impl ToTerminal {
    /// Sends the files `text` names, if it names only files of this
    /// machine's and the view is of a server's terminal.
    pub fn pasted(ctx: &Ctx, text: &str) -> Option<Self> {
        let server = ctx.env.server.clone()?;
        let home = rampant_core::os::home_dir();
        let files = crate::chat::composer::intake::paths(text, home.as_deref())?;
        if files.iter().any(|f| f.is_dir()) {
            return None;
        }
        let sending = Sending::default();
        let going = sending.clone();
        let rx = spawn("rampant-tui-send-files", &ctx.env.waker, move || {
            server.send(&files, &going)
        });
        Some(Self { rx, sending })
    }

    /// What says how far they are.
    pub fn shown(&self) -> String {
        format!("{} · Esc stops", self.sending.shown())
    }

    pub fn cancel(&self) {
        self.sending.cancel();
    }

    /// What to type once they are there, or why they aren't; `None` while
    /// they are on their way.
    pub fn done(&self) -> Option<Result<String, String>> {
        let sent = match self.rx.try_recv() {
            Ok(sent) => sent,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("The files couldn't be sent".into())
            }
        };
        Some(sent.map(|paths| {
            let words: Vec<String> = paths.iter().map(|p| shell_word(p)).collect();
            words.join(" ")
        }))
    }
}

/// `path` as a terminal types a dropped file's: shell characters and
/// spaces escaped with a backslash.
pub fn shell_word(path: &str) -> String {
    let mut word = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_control() {
            continue;
        }
        if c.is_whitespace() || (c.is_ascii_punctuation() && !"-_./:@%+,".contains(c)) {
            word.push('\\');
        }
        word.push(c);
    }
    word
}

/// Opens the server's file a chat's `link` names, in a chat on a server:
/// copied here, then shown in the picture viewer or the file viewer, as
/// the desktop app's viewer shows a server's files. Whether it took the
/// link.
pub fn open_link(ctx: &Ctx, link: &str, out: &mut Out) -> bool {
    let Some(server) = &ctx.env.server else {
        return false;
    };
    let path = link.strip_prefix("file://").unwrap_or(link);
    if !path.starts_with('/') || path.contains(char::is_whitespace) {
        return false;
    }
    out.ui(Ui::Overlay(Box::new(Opening::new(ctx, server, path))));
    true
}

/// Opens the server's file at `path`, as [`open_link`] does a link's: as
/// the file picker opens one of a server's worktree. Whether there is a
/// server to copy it from.
pub fn open_path(ctx: &Ctx, path: &str, out: &mut Out) -> bool {
    let Some(server) = &ctx.env.server else {
        return false;
    };
    out.ui(Ui::Overlay(Box::new(Opening::new(ctx, server, path))));
    true
}

/// A server's file on its way here to be shown.
pub struct Opening {
    server: String,
    path: String,
    rx: Receiver<Result<PathBuf, Failure>>,
    _stop: Stop,
}

impl Opening {
    fn new(ctx: &Ctx, server: &ServerFiles, path: &str) -> Self {
        let stop = Stop::default();
        let (files, there, stopped) = (server.clone(), path.to_owned(), stop.0.clone());
        let rx = spawn("rampant-tui-server-file", &ctx.env.waker, move || {
            files.copy(&there, &stopped)
        });
        Self {
            server: server.name().to_owned(),
            path: path.to_owned(),
            rx,
            _stop: stop,
        }
    }
}

impl View for Opening {
    fn title(&self, _: &Ctx) -> String {
        rampant_model::file_name(&self.path).to_owned()
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let text = format!(" Copying {} from {}… · Esc stops", self.path, self.server);
        Paragraph::new(Line::styled(text, ctx.theme.muted()))
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "escape") {
            out.ui(Ui::Close);
        }
        true
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        let copy = match self.rx.try_recv() {
            Ok(copy) => copy,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(away(&self.server)),
        };
        out.ui(Ui::Close);
        match copy {
            Ok(copy) if crate::external::picture::is_picture(&self.path) => {
                crate::external::picture::Viewer::open(ctx, &copy, out);
            }
            Ok(copy) => {
                let root = copy.parent().map(Path::to_path_buf).unwrap_or_default();
                let name = rampant_model::file_name(&self.path).to_owned();
                let view = crate::pickers::viewer::FileView::open(&root, &name, None);
                out.ui(Ui::Open(Box::new(view)));
            }
            Err(failure) => out.message(Tone::Bad, failure.why),
        }
    }
}

#[cfg(test)]
pub mod fake {
    //! A server's files kept in memory, standing in for SSH in tests.

    use std::collections::{BTreeMap, BTreeSet};
    use std::io::Write;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    use rampant_client::read_file::{Facts, Listing};
    use rampant_client::send_file::Transfer;
    use rampant_client::ssh::SshError;
    use rampant_client::tunnel::{ForwardError, Forwarded};
    use rampant_remote::ports::Forwards;

    /// A channel under `dir`, whose attachment store is there.
    pub fn channel(dir: &Path) -> rampant_core::channel::ChannelPaths {
        let channel = rampant_core::channel::Channel::parse("dev").unwrap();
        let mut paths = rampant_core::channel::ChannelPaths::new(channel, dir, 1);
        paths.data_dir = dir.join("data");
        paths
    }

    #[derive(Default)]
    pub struct FakeForwards {
        /// The files there, by path.
        pub files: Mutex<BTreeMap<String, Vec<u8>>>,
        /// The attachments put there.
        pub attachments: Mutex<Vec<Vec<u8>>>,
        /// The files sent there, by name, and their contents.
        pub sent: Mutex<Vec<(String, Vec<u8>)>>,
        /// The folders listed.
        pub listed: Mutex<Vec<String>>,
        /// It answers nothing, as a server away.
        pub away: Mutex<bool>,
    }

    impl FakeForwards {
        fn check(&self) -> Result<(), SshError> {
            match *self.away.lock().unwrap() {
                true => Err(SshError::Io(std::io::ErrorKind::NotConnected.into())),
                false => Ok(()),
            }
        }
    }

    impl Forwards for FakeForwards {
        fn open(&self, _: u16) -> Result<Forwarded, ForwardError> {
            Err(ForwardError::Disconnected)
        }
        fn free(&self, _: u16) -> bool {
            true
        }
        fn list(&self) -> Vec<Forwarded> {
            Vec::new()
        }
        fn stop(&self, _: u16) -> bool {
            false
        }
        fn connections(&self) -> u64 {
            0
        }
        fn put_attachment(&self, bytes: &[u8]) -> Result<(), SshError> {
            self.check()?;
            self.attachments.lock().unwrap().push(bytes.to_vec());
            Ok(())
        }
        fn send_file(&self, path: &Path, name: &str, _: &Transfer) -> Result<String, SshError> {
            self.check()?;
            let bytes = std::fs::read(path)?;
            let mut sent = self.sent.lock().unwrap();
            sent.push((name.to_owned(), bytes));
            Ok(format!("/srv/pastes/{}/{name}", sent.len()))
        }
        fn put_picture(&self, _: &[u8]) -> Result<(), SshError> {
            Ok(())
        }
        fn read_file(
            &self,
            path: &str,
            _: u64,
            _: bool,
            into: &mut dyn Write,
            _: &AtomicBool,
        ) -> Result<Facts, SshError> {
            self.check()?;
            let files = self.files.lock().unwrap();
            let bytes = (files.get(path))
                .ok_or_else(|| SshError::Io(std::io::Error::other("no such file")))?;
            into.write_all(bytes)?;
            Ok(Facts {
                size: bytes.len() as u64,
                modified_ms: 1,
            })
        }
        fn read_revision(
            &self,
            _: (&str, &str, &str),
            _: u64,
            _: &mut dyn Write,
            _: &AtomicBool,
        ) -> Result<Facts, SshError> {
            Err(SshError::Outdated)
        }
        fn list_files(
            &self,
            root: &str,
            _: Option<&str>,
            _: &AtomicBool,
        ) -> Result<Option<Listing>, SshError> {
            self.check()?;
            self.listed.lock().unwrap().push(root.to_owned());
            let prefix = format!("{}/", root.trim_end_matches('/'));
            let files: BTreeSet<String> = (self.files.lock().unwrap().keys())
                .filter_map(|p| p.strip_prefix(&prefix).map(str::to_owned))
                .collect();
            Ok(Some(Listing {
                files: files.into_iter().collect(),
                changed: Vec::new(),
                digest: "d".into(),
            }))
        }
        fn suspend(&self) {}
        fn resume(&self) {}
        fn retry(&self) {}
        fn probe(&self) {}
        fn end(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeForwards;
    use super::*;

    fn files(forwards: &Arc<FakeForwards>, local: Option<ChannelPaths>) -> ServerFiles {
        let id = ServerId::parse("srv").unwrap();
        let forwards: Arc<dyn Forwards> = forwards.clone();
        ServerFiles::new(id, "build-box", Some(forwards), Arc::default(), local)
    }

    #[test]
    fn a_file_goes_by_path_and_an_image_to_the_store() {
        let home = tempfile::tempdir().unwrap();
        let paths = super::fake::channel(home.path());
        let server = Arc::new(FakeForwards::default());
        let files = files(&server, Some(paths.clone()));
        let report = home.path().join("the report.csv");
        std::fs::write(&report, b"a,b\n").unwrap();
        let file = crate::chat::composer::intake::file(&report).unwrap();
        let sent = files.put(&Upload::new(file)).unwrap();
        assert_eq!(sent.path(), Some("/srv/pastes/1/the report.csv"));
        assert_eq!(sent.origin(), Some(report.to_str().unwrap()));
        // Sent once: one that went is as it is.
        assert_eq!(files.put(&Upload::new(sent.clone())).unwrap(), sent);
        assert_eq!(server.sent.lock().unwrap().len(), 1);

        let text = crate::chat::composer::intake::text(&paths, "pasted").unwrap();
        assert_eq!(files.put(&Upload::new(text.clone())).unwrap(), text);
        assert_eq!(*server.attachments.lock().unwrap(), [b"pasted".to_vec()]);

        *server.away.lock().unwrap() = true;
        let why = files.put(&Upload::new(text)).unwrap_err();
        assert!(
            why.starts_with("the pasted text didn't reach build-box"),
            "{why}"
        );
        let gone = ServerFiles::new(
            ServerId::parse("srv").unwrap(),
            "build-box",
            None,
            Arc::default(),
            None,
        );
        let why = gone
            .put(&Upload::new(
                crate::chat::composer::intake::file(&report).unwrap(),
            ))
            .unwrap_err();
        assert_eq!(why, "build-box is disconnected");
    }

    #[test]
    fn a_server_file_is_copied_here_under_its_name() {
        let server = Arc::new(FakeForwards::default());
        (server.files.lock().unwrap()).insert("/srv/app/a b.md".into(), b"one".to_vec());
        let files = files(&server, None);
        let stop = AtomicBool::new(false);
        let copy = files.copy("/srv/app/a b.md", &stop).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"one");
        assert_eq!(copy.file_name().unwrap(), "a b.md");
        assert_eq!(files.origin(&copy), Some(PathBuf::from("/srv/app/a b.md")));
        let failed = files.copy("/srv/none", &stop).unwrap_err();
        assert!(
            failed.why.contains("didn't arrive from build-box"),
            "{failed:?}"
        );
    }

    #[test]
    fn a_path_there_is_typed_as_one_shell_word() {
        assert_eq!(
            shell_word("/srv/pastes/1/a b(1).txt"),
            "/srv/pastes/1/a\\ b\\(1\\).txt"
        );
    }

    #[test]
    fn files_sent_to_a_terminal_come_back_as_their_paths_there() {
        let home = tempfile::tempdir().unwrap();
        let server = Arc::new(FakeForwards::default());
        let files = files(&server, None);
        let a = home.path().join("a.txt");
        std::fs::write(&a, b"a").unwrap();
        let sending = Sending::default();
        let there = files.send(std::slice::from_ref(&a), &sending).unwrap();
        assert_eq!(there, ["/srv/pastes/1/a.txt"]);
        assert!(
            sending.shown().starts_with("Sending a.txt"),
            "{}",
            sending.shown()
        );
        sending.cancel();
        let why = files.send(&[a], &sending).unwrap_err();
        assert_eq!(why, "The files were canceled");
        let why = (files.send(&[home.path().to_owned()], &Sending::default())).unwrap_err();
        assert!(why.ends_with("is a folder"), "{why}");
    }

    fn parts_on(server: &Arc<FakeForwards>) -> crate::pickers::testing::Parts {
        let mut parts = crate::pickers::testing::Parts::default();
        parts.env.server = Some(files(server, None));
        parts
    }

    #[test]
    fn a_server_s_file_linked_from_its_chat_opens_once_it_is_here() {
        let server = Arc::new(FakeForwards::default());
        (server.files.lock().unwrap()).insert("/srv/app/notes.md".into(), b"# hi\n".to_vec());
        let parts = parts_on(&server);
        let ctx = parts.ctx();
        let mut out = Out::default();
        assert!(!open_link(&ctx, "https://example.com", &mut out));
        assert!(open_link(&ctx, "/srv/app/notes.md", &mut out));
        let Some(Ui::Overlay(mut opening)) = out.ui.pop() else {
            panic!("no overlay");
        };
        assert_eq!(opening.title(&ctx), "notes.md");
        let deadline = Instant::now() + Duration::from_secs(10);
        let opened = loop {
            assert!(Instant::now() < deadline);
            let mut out = Out::default();
            opening.woken(&ctx, &mut out);
            if !out.ui.is_empty() {
                break out;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let titles: Vec<_> = (opened.ui.iter())
            .filter_map(|u| match u {
                Ui::Open(view) => Some(view.title(&ctx)),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["notes.md"]);
        // Not on this machine's chats.
        let here = crate::pickers::testing::Parts::default();
        assert!(!open_link(
            &here.ctx(),
            "/srv/app/notes.md",
            &mut Out::default()
        ));
    }

    #[test]
    fn files_pasted_into_a_server_s_terminal_are_typed_as_their_paths_there() {
        let home = tempfile::tempdir().unwrap();
        let server = Arc::new(FakeForwards::default());
        let parts = parts_on(&server);
        let a = home.path().join("a b.txt");
        std::fs::write(&a, b"a").unwrap();
        let pasted = format!("'{}'", a.display());
        assert!(ToTerminal::pasted(&parts.ctx(), "echo hi").is_none());
        let sending = ToTerminal::pasted(&parts.ctx(), &pasted).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let typed = loop {
            assert!(Instant::now() < deadline);
            if let Some(done) = sending.done() {
                break done;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(typed, Ok("/srv/pastes/1/a\\ b.txt".to_owned()));
    }
}
