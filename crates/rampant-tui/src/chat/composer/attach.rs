//! Files on their way into the composer, as the desktop app's
//! `attachments/importing.rs` takes them: an image on the clipboard
//! ([`PASTE_IMAGE`]), files picked to attach (`attach-files`, [`Picker`]),
//! and in a chat on a server every file pasted, which goes there before it
//! is attached ([`crate::remote::files`]).
//!
//! In a chat here a file is read into the attachment store at once. One on
//! its way to a server, and the clipboard's image, arrive on a thread of
//! their own ([`Arriving`]); the rule over the text says how far they are,
//! and a prompt waits for them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use rampant_model::Attachment;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::Composer;
use super::intake::{self, Pending};
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::remote::files::{Sending, Upload};
use crate::views::{Ctx, Key, Out, Ui, View};

/// The keys that paste the clipboard's image: a terminal's own paste
/// carries only text. ⌥V where ⌃V is the terminal's paste.
pub const PASTE_IMAGE: [&str; 2] = ["ctrl-v", "alt-v"];

/// How often what is on its way to a server says how far it is.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);

/// What arrives for the composer.
pub(super) enum Arrival {
    /// The clipboard's image, or why there is none.
    Clipboard(Result<Vec<u8>, String>),
    /// A file read in, and sent to the server, or why it wasn't.
    File(Result<Attachment, String>),
}

/// Files on their way in.
pub(super) struct Arriving {
    rx: Receiver<Arrival>,
    /// What shows how far files on their way to a server are.
    sending: Option<Sending>,
    /// What it says while it has no `sending`.
    what: &'static str,
    /// Set as it ends, which stops its ticks.
    done: Arc<AtomicBool>,
}

impl Drop for Arriving {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

impl Composer {
    /// Takes `pending` into the draft: read into this machine's store at
    /// once, or in a chat on a server sent there first, on a thread.
    pub(super) fn take_in(&mut self, ctx: &Ctx, pending: Vec<Pending>, out: &mut Out) {
        if pending.is_empty() {
            return;
        }
        let Some(server) = ctx.env.server.clone() else {
            let Some(paths) = ctx.env.paths.clone() else {
                self.notice = Some("Not attached: no channel to store the files in".into());
                return;
            };
            // A video's still is made on a thread, as it may take a while.
            let (videos, pending): (Vec<_>, Vec<_>) =
                (pending.into_iter()).partition(|p| matches!(p, Pending::Video(_)));
            if !videos.is_empty() {
                let store = paths.clone();
                self.arrive(ctx, move |send| {
                    for video in videos {
                        send(Arrival::File(intake::import(&store, video)));
                    }
                });
                if let Some(arriving) = self.arriving.last_mut() {
                    arriving.what = "Making the video's still…";
                }
            }
            for p in pending {
                // A long text that can't be stored is better typed than
                // lost.
                let typed = match &p {
                    Pending::Text(text) => Some(text.clone()),
                    _ => None,
                };
                match (intake::import(&paths, p), typed) {
                    (Ok(a), _) => self.attach(a),
                    (Err(_), Some(text)) => {
                        self.editor.insert(&text);
                        self.edited(ctx, out, false);
                    }
                    (Err(why), None) => self.notice = Some(format!("Not attached: {why}")),
                }
            }
            return;
        };
        let Some(local) = server.local().cloned() else {
            self.notice = Some("Not attached: no channel to read the files into".into());
            return;
        };
        let sending = Sending::default();
        let shown = sending.clone();
        self.arrive(ctx, move |send| {
            for p in pending {
                let made = intake::import(&local, p).and_then(|file| {
                    let upload = Upload::new(file);
                    match sending.start(&upload) {
                        true => server.put(&upload),
                        false => Err("the files were canceled".into()),
                    }
                });
                send(Arrival::File(made));
            }
        });
        if let Some(arriving) = self.arriving.last_mut() {
            arriving.sending = Some(shown);
        }
    }

    /// Attaches `file`, kept in this machine's attachment store, as a
    /// terminal's text is: in a chat on a server once it is there, on a
    /// thread, as a pasted file goes.
    pub(super) fn take_kept(&mut self, ctx: &Ctx, file: Attachment) {
        let Some(server) = ctx.env.server.clone().filter(|_| file.origin().is_none()) else {
            return self.attach(file);
        };
        let sending = Sending::default();
        let shown = sending.clone();
        self.arrive(ctx, move |send| {
            let upload = Upload::new(file);
            let made = match sending.start(&upload) {
                true => server.put(&upload),
                false => Err("the files were canceled".into()),
            };
            send(Arrival::File(made));
        });
        if let Some(arriving) = self.arriving.last_mut() {
            arriving.sending = Some(shown);
        }
    }

    /// Starts `work` on a thread, which hands what arrives to `send`; it
    /// wakes the loop as each arrives, and now and then meanwhile so what
    /// shows how far it is moves.
    fn arrive(&mut self, ctx: &Ctx, work: impl FnOnce(&dyn Fn(Arrival)) + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let waker = ctx.env.waker.clone();
        let (ticks, ended) = (waker.clone(), done.clone());
        let _ = std::thread::Builder::new()
            .name("rampant-tui-ticks".into())
            .spawn(move || {
                while !ended.load(Ordering::Acquire) {
                    std::thread::sleep(PROGRESS_EVERY);
                    ticks.wake();
                }
            });
        let ended = done.clone();
        let spawned = std::thread::Builder::new()
            .name("rampant-tui-attach".into())
            .spawn(move || {
                work(&|arrival| {
                    let _ = tx.send(arrival);
                    waker.wake();
                });
                ended.store(true, Ordering::Release);
                waker.wake();
            });
        if spawned.is_err() {
            done.store(true, Ordering::Release);
        }
        self.arriving.push(Arriving {
            rx,
            sending: None,
            what: "Reading the clipboard…",
            done,
        });
    }

    /// Pastes the clipboard's image, read on a thread.
    pub(super) fn paste_image(&mut self, ctx: &Ctx) {
        self.arrive(ctx, |send| {
            send(Arrival::Clipboard(super::clipboard::image()))
        });
    }

    /// Takes in what arrived; whether anything did.
    pub(super) fn take_arrivals(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        let mut arrived = Vec::new();
        self.arriving.retain(|a| {
            loop {
                match a.rx.try_recv() {
                    Ok(arrival) => arrived.push(arrival),
                    Err(TryRecvError::Empty) => break !a.done.load(Ordering::Acquire),
                    Err(TryRecvError::Disconnected) => break false,
                }
            }
        });
        let any = !arrived.is_empty();
        for arrival in arrived {
            match arrival {
                Arrival::Clipboard(Ok(bytes)) => {
                    let image = Pending::Image { bytes, name: None };
                    self.take_in(ctx, vec![image], out);
                }
                Arrival::File(Ok(a)) => self.attach(a),
                Arrival::Clipboard(Err(why)) => self.notice = Some(why),
                Arrival::File(Err(why)) => self.notice = Some(format!("Not attached: {why}")),
            }
        }
        any
    }

    /// Whether files are on their way in, which a prompt waits for.
    pub(super) fn attaching(&self) -> bool {
        !self.arriving.is_empty()
    }

    /// What says how far the files on their way are.
    pub(super) fn arriving_shown(&self) -> Option<String> {
        let first = self.arriving.first()?;
        Some(match &first.sending {
            Some(sending) => sending.shown(),
            None => first.what.into(),
        })
    }

    /// Stops the files on their way, as Esc on the rule does.
    pub(super) fn cancel_arriving(&mut self) -> bool {
        if self.arriving.is_empty() {
            return false;
        }
        for a in self.arriving.drain(..) {
            if let Some(sending) = &a.sending {
                sending.cancel();
            }
        }
        self.notice = Some("Stopped attaching".into());
        true
    }

    /// Opens the attachment picked: a pasted text's view, an image's
    /// picture. Whether it opened one.
    pub(super) fn open_attachment(&mut self, ctx: &Ctx, at: usize, out: &mut Out) -> bool {
        let Some(a) = self.machine().attachments().get(at).cloned() else {
            return false;
        };
        if super::pasted::open_attachment(ctx, &a, out) {
            return true;
        }
        let shown = match &a {
            Attachment::Image { blob, .. } => (super::pasted::store(ctx))
                .map(|paths| rampant_core::attachments::path(paths, blob.as_str()))
                .filter(|p| p.is_file()),
            Attachment::Video { path, origin, .. } => {
                let here = origin.as_deref().unwrap_or(path);
                (crate::external::picture::is_picture(here) && Path::new(here).is_file())
                    .then(|| PathBuf::from(here))
            }
            _ => None,
        };
        match shown {
            Some(path) => crate::external::picture::Viewer::open(ctx, &path, out),
            None => out.message(crate::status::Tone::Plain, a.label()),
        }
        true
    }

    /// Opens the picker of files to attach, as `attach-files` does.
    pub(super) fn pick_files(&mut self, ctx: &Ctx, out: &mut Out) {
        let start = match &ctx.env.server {
            // Files of this machine's go to a server too: start at home.
            Some(_) => None,
            None => self.files_root(ctx).map(|(root, inside)| root.join(inside)),
        };
        let start = (start.filter(|d| d.is_dir()))
            .or_else(rampant_core::os::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        out.ui(Ui::Overlay(Box::new(Picker::new(start))));
    }
}

/// What the picker lists: a folder to go into, or a file to attach.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Up,
    Folder(PathBuf),
    File(PathBuf),
}

/// The picker of files to attach, as the desktop app's file dialog: the
/// folder's files and folders, matched by what is typed. Enter goes into a
/// folder or attaches a file (with those marked), Tab marks a file or goes
/// into a folder, ⌫ with nothing typed goes up, and a path typed from `/`
/// or `~` goes there.
pub struct Picker {
    dir: PathBuf,
    list: FuzzyList<Item>,
    marked: Vec<PathBuf>,
}

impl Picker {
    pub fn new(dir: PathBuf) -> Self {
        let list = FuzzyList::new("› ", "Find a file, or type a path…").filter(Filter::Fuzzy);
        let mut picker = Self {
            dir,
            list: list.ungrouped(),
            marked: Vec::new(),
        };
        picker.fill();
        picker
    }

    /// Lists the folder.
    fn fill(&mut self) {
        let mut entries = Vec::new();
        if self.dir.parent().is_some() {
            entries.push(Entry::new(Item::Up, "..").detail("the folder above"));
        }
        let mut found: Vec<(bool, String, PathBuf)> = std::fs::read_dir(&self.dir)
            .map(|dir| {
                dir.flatten()
                    .map(|e| {
                        let path = e.path();
                        let name = e.file_name().to_string_lossy().into_owned();
                        (path.is_dir(), name, path)
                    })
                    .collect()
            })
            .unwrap_or_default();
        found.sort_by_key(|(folder, name, _)| (!*folder, name.to_lowercase()));
        let hidden = self.list.query().starts_with('.');
        for (folder, name, path) in found {
            if name.starts_with('.') && !hidden {
                continue;
            }
            entries.push(match folder {
                true => Entry::new(Item::Folder(path), format!("{name}/")),
                false => {
                    let marked = self.marked.contains(&path);
                    let entry = Entry::new(Item::File(path), name);
                    match marked {
                        true => entry.detail("marked"),
                        false => entry,
                    }
                }
            });
        }
        self.list.status = Some(self.status());
        self.list.empty = "Nothing here".into();
        self.list.set_entries(entries);
    }

    fn status(&self) -> String {
        let home = rampant_core::os::home_dir();
        let dir = match home.as_deref().and_then(|h| self.dir.strip_prefix(h).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => self.dir.display().to_string(),
        };
        let marked = match self.marked.len() {
            0 => String::new(),
            n => format!(" · {n} marked"),
        };
        format!("{dir}{marked} · ↵ attach · Tab marks · ⌫ up")
    }

    fn go(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.list.set_query("");
        self.fill();
    }

    /// A path typed from `/` or `~` that names a folder goes there.
    fn typed_path(&self) -> Option<PathBuf> {
        let typed = self.list.query().trim();
        let path = match typed.strip_prefix("~/") {
            Some(rest) => rampant_core::os::home_dir()?.join(rest),
            None if typed == "~" => rampant_core::os::home_dir()?,
            None if typed.starts_with('/') => PathBuf::from(typed),
            None => return None,
        };
        Some(path)
    }

    fn attach(&mut self, file: Option<PathBuf>, out: &mut Out) {
        let mut files = std::mem::take(&mut self.marked);
        if let Some(file) = file
            && !files.contains(&file)
        {
            files.push(file);
        }
        out.ui(Ui::Close);
        if !files.is_empty() {
            out.ui(Ui::Paste(intake::quoted(&files)));
        }
    }
}

impl View for Picker {
    fn title(&self, _: &Ctx) -> String {
        "Attach files".into()
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if crate::keys::is(p, "backspace") && self.list.query().is_empty() {
            if let Some(parent) = self.dir.parent() {
                let parent = parent.to_owned();
                self.go(parent);
            }
            return true;
        }
        match self.list.key(p) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Typed => {
                if let Some(path) = self.typed_path() {
                    if path.is_dir() && self.list.query().ends_with('/') {
                        self.go(path);
                    } else if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
                        // Find the rest by name there.
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                        if parent != self.dir {
                            self.dir = parent.to_owned();
                            self.fill();
                        }
                        self.list.set_query(name.unwrap_or_default());
                        self.list.refilter();
                    }
                } else {
                    self.fill();
                }
            }
            Outcome::Chose => match self.list.selected().cloned() {
                Some(Item::Up) => {
                    if let Some(parent) = self.dir.parent() {
                        let parent = parent.to_owned();
                        self.go(parent);
                    }
                }
                Some(Item::Folder(dir)) => self.go(dir),
                Some(Item::File(file)) => self.attach(Some(file), out),
                None if !self.marked.is_empty() => self.attach(None, out),
                None => {}
            },
            Outcome::Complete => match self.list.selected().cloned() {
                Some(Item::Folder(dir)) => self.go(dir),
                Some(Item::File(file)) => {
                    match self.marked.iter().position(|m| *m == file) {
                        Some(at) => {
                            self.marked.remove(at);
                        }
                        None => self.marked.push(file.clone()),
                    }
                    let query = self.list.query().to_owned();
                    self.fill();
                    self.list.set_query(query);
                    self.list.refilter();
                    self.list.select_where(|i| *i == Item::File(file.clone()));
                    self.list.step(1);
                }
                _ => {}
            },
            Outcome::Moved | Outcome::Ignored => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyed(picker: &mut Picker, key: &str) -> Out {
        let mut out = Out::default();
        let event = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Null,
            crossterm::event::KeyModifiers::NONE,
        );
        let pressed = rampant_keymap::Pressed::parse(key).unwrap();
        let parts = crate::pickers::testing::Parts::default();
        let key = Key {
            event: &event,
            pressed: &pressed,
        };
        picker.key(&parts.ctx(), &key, &mut out);
        out
    }

    #[test]
    fn the_picker_goes_into_folders_and_attaches_the_files_marked() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("shots")).unwrap();
        std::fs::write(dir.path().join("shots/a.png"), b"a").unwrap();
        std::fs::write(dir.path().join("shots/b.txt"), b"b").unwrap();
        std::fs::write(dir.path().join(".hidden"), b"h").unwrap();
        let mut picker = Picker::new(dir.path().to_owned());
        let names: Vec<_> = picker
            .list
            .entries()
            .iter()
            .map(|e| e.text.clone())
            .collect();
        assert_eq!(names, ["..", "shots/"]);
        picker.list.select_where(|i| matches!(i, Item::Folder(_)));
        keyed(&mut picker, "enter");
        assert_eq!(picker.dir, dir.path().join("shots"));
        picker
            .list
            .select_where(|i| matches!(i, Item::File(f) if f.ends_with("a.png")));
        keyed(&mut picker, "tab");
        assert_eq!(picker.marked, [dir.path().join("shots/a.png")]);
        picker
            .list
            .select_where(|i| matches!(i, Item::File(f) if f.ends_with("b.txt")));
        let out = keyed(&mut picker, "enter");
        let pasted: Vec<_> = (out.ui.iter())
            .filter_map(|u| match u {
                Ui::Paste(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        let files = [
            dir.path().join("shots/a.png"),
            dir.path().join("shots/b.txt"),
        ];
        assert_eq!(pasted, [intake::quoted(&files)]);
        // ⌫ with nothing typed goes up.
        let mut picker = Picker::new(dir.path().join("shots"));
        keyed(&mut picker, "backspace");
        assert_eq!(picker.dir, dir.path());
    }

    fn press(composer: &mut Composer, parts: &crate::pickers::testing::Parts, key: &str) -> Out {
        let mut out = Out::default();
        let event = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Null,
            crossterm::event::KeyModifiers::NONE,
        );
        let pressed = rampant_keymap::Pressed::parse(key).unwrap();
        let key = Key {
            event: &event,
            pressed: &pressed,
        };
        composer.key(&parts.ctx(), &key, &mut out);
        out
    }

    fn overlays(out: &Out) -> Vec<String> {
        let parts = crate::pickers::testing::Parts::default();
        (out.ui.iter())
            .filter_map(|u| match u {
                Ui::Overlay(view) => Some(view.title(&parts.ctx())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_long_paste_is_attached_and_its_chip_opens_its_text() {
        let dir = tempfile::tempdir().unwrap();
        let mut parts = crate::pickers::testing::Parts::default();
        parts.env.paths = Some(crate::remote::files::fake::channel(dir.path()));
        let mut composer = Composer::new(crate::testing::sid(1));
        let long = "line\n".repeat(intake::LARGE_PASTE);
        let mut out = Out::default();
        composer.paste(&parts.ctx(), &long, &mut out);
        assert_eq!(composer.attachments().len(), 1);
        assert_eq!(composer.text(), "");
        // ⌫ at the start picks its chip; Enter opens the text.
        press(&mut composer, &parts, "backspace");
        let out = press(&mut composer, &parts, "enter");
        let lines = intake::LARGE_PASTE;
        assert_eq!(overlays(&out), [format!("Pasted text · {lines} lines")]);
        // A video goes by its path.
        let clip = dir.path().join("clip.mp4");
        std::fs::write(&clip, b"not really").unwrap();
        composer.paste(&parts.ctx(), &clip.to_string_lossy(), &mut Out::default());
        // Its still is made on a thread; this one makes none.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while composer.attachments().len() < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            composer.woken(&parts.ctx(), &mut Out::default());
        }
        let label = intake::label(&composer.attachments()[1]);
        assert_eq!(label, "clip.mp4 · 10 B");
    }

    #[test]
    fn in_a_server_s_chat_a_terminal_s_text_goes_there_before_it_is_attached() {
        use crate::remote::files::fake::{FakeForwards, channel};
        let dir = tempfile::tempdir().unwrap();
        let server = Arc::new(FakeForwards::default());
        let forwards: Arc<dyn rampant_remote::ports::Forwards> = server.clone();
        let local = channel(dir.path());
        let mut parts = crate::pickers::testing::Parts::default();
        parts.env.server = Some(crate::remote::files::ServerFiles::new(
            crate::remote::ServerId::parse("srv").unwrap(),
            "build-box",
            Some(forwards),
            Arc::default(),
            Some(local.clone()),
        ));
        let blob = rampant_core::attachments::store(&local, b"cargo test").unwrap();
        let text = Attachment::Text {
            blob: blob.parse().unwrap(),
            bytes: 10,
            lines: 1,
            terminal: None,
        };
        let mut composer = Composer::new(crate::testing::sid(1));
        composer.take_kept(&parts.ctx(), text.clone());
        assert!(composer.attaching());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while composer.attachments().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "{:?}",
                composer.notice()
            );
            std::thread::sleep(Duration::from_millis(5));
            composer.woken(&parts.ctx(), &mut Out::default());
        }
        assert_eq!(composer.attachments(), [text]);
        assert_eq!(
            server.attachments.lock().unwrap()[..],
            [b"cargo test".to_vec()]
        );
    }

    #[test]
    fn in_a_server_s_chat_a_pasted_file_goes_there_before_it_is_attached() {
        use crate::remote::files::fake::{FakeForwards, channel};
        let dir = tempfile::tempdir().unwrap();
        let server = Arc::new(FakeForwards::default());
        let forwards: Arc<dyn rampant_remote::ports::Forwards> = server.clone();
        let mut parts = crate::pickers::testing::Parts::default();
        parts.env.server = Some(crate::remote::files::ServerFiles::new(
            crate::remote::ServerId::parse("srv").unwrap(),
            "build-box",
            Some(forwards),
            Arc::default(),
            Some(channel(dir.path())),
        ));
        let mut composer = Composer::new(crate::testing::sid(1));
        let notes = dir.path().join("notes.md");
        std::fs::write(&notes, b"# notes").unwrap();
        composer.paste(&parts.ctx(), &notes.to_string_lossy(), &mut Out::default());
        // Not a mention: the path names nothing there.
        assert_eq!(composer.text(), "");
        assert!(composer.attaching());
        // A prompt waits for it.
        composer.send(
            &parts.ctx(),
            rampant_protocol::SendMode::Queue,
            &mut Out::default(),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while composer.attachments().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "{:?}",
                composer.notice()
            );
            std::thread::sleep(Duration::from_millis(5));
            composer.woken(&parts.ctx(), &mut Out::default());
        }
        let sent = composer.attachments()[0].clone();
        assert_eq!(sent.path(), Some("/srv/pastes/1/notes.md"));
        assert_eq!(sent.origin(), notes.to_str());
        assert_eq!(server.sent.lock().unwrap()[0].1, b"# notes");
        // The server away, a file doesn't get there and says why.
        *server.away.lock().unwrap() = true;
        composer.paste(&parts.ctx(), &notes.to_string_lossy(), &mut Out::default());
        while composer.attaching() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
            composer.woken(&parts.ctx(), &mut Out::default());
        }
        let why = composer.notice().unwrap_or_default();
        assert!(why.starts_with("Not attached: notes.md"), "{why}");
        assert_eq!(composer.attachments().len(), 1);
    }
}
