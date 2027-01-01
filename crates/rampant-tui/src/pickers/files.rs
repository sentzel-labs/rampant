//! The file picker (`open-file`, ⌃F f): a worktree's files by name and
//! path, git's tracked and untracked ones it doesn't ignore, as the
//! `@` mentions list them ([`rampant_core::files::list`], on a thread of its own). Matched
//! fuzzily, a match on a file's name over one in its folders; `name:12`
//! opens it at line 12. The selected file's first lines show beside the
//! list; Enter opens it in the main pane ([`FileView`]).
//!
//! It lists local worktrees only, for now, not a server's.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::list::{Entry, Filter, FuzzyList, Outcome, ranked};
use super::viewer::{FileView, Text};
use crate::style::Styles;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The most files listed after matching.
const SHOWN: usize = 300;

/// What is typed: words to find a file by, and the line to open it at.
pub fn query(typed: &str) -> (&str, Option<usize>) {
    let typed = typed.trim();
    match typed.rsplit_once(':') {
        Some((name, n)) if !name.is_empty() => match n.parse::<usize>() {
            Ok(n) if n > 0 => (name, Some(n)),
            _ => (typed, None),
        },
        _ => (typed, None),
    }
}

/// Lists the files under `root` on a thread; the receiver gets them once.
pub fn list_in_background(root: PathBuf) -> Receiver<Vec<String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("rampant-tui-files".into())
        .spawn(move || {
            let _ = tx.send(rampant_core::files::list(&root));
        })
        .expect("spawn the file listing thread");
    rx
}

/// The name of the file at `path`: after its last `/`.
fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The first lines of the file at `path`, for a preview.
pub fn head(path: &Path, rows: usize) -> Vec<String> {
    match super::viewer::read(path) {
        Text::Lines(lines) => lines.into_iter().take(rows).collect(),
        Text::Binary => vec!["(binary)".into()],
        Text::Unreadable(why) => vec![why],
    }
}

/// Draws `lines` from line `first` (from 1), numbered, `mark` bold.
pub fn render_lines(
    styles: &Styles,
    lines: &[String],
    first: usize,
    mark: Option<usize>,
    area: Rect,
    buf: &mut Buffer,
) {
    let width = (first + lines.len()).to_string().len();
    let shown: Vec<Line> = (lines.iter().enumerate())
        .map(|(i, text)| {
            let n = first + i;
            let here = Some(n) == mark;
            Line::from(vec![
                Span::styled(
                    format!("{n:>width$} "),
                    if here {
                        styles.accent()
                    } else {
                        styles.faint()
                    },
                ),
                Span::styled(
                    text.clone(),
                    if here {
                        styles.strong()
                    } else {
                        styles.muted()
                    },
                ),
            ])
        })
        .collect();
    Paragraph::new(shown).render(area, buf);
}

pub struct FilePicker {
    root: PathBuf,
    /// The worktree's label, for the title.
    label: String,
    list: FuzzyList<String>,
    files: Option<Vec<String>>,
    coming: Option<Receiver<Vec<String>>>,
    /// The files opened lately here, the latest first: listed first.
    recent: Vec<String>,
    /// The worktree is a server's ([`Self::on_server`]): listed there
    /// through the view's [`Env::server`](crate::views::Env) once the
    /// picker first polls, and a file chosen is copied here to show.
    server: Option<Server>,
    /// The file previewed and its first lines.
    preview: RefCell<Option<(String, Vec<String>)>>,
}

/// A server's worktree's listing, asked once.
#[derive(Default)]
struct Server {
    asked: bool,
    coming: Option<Receiver<Result<Vec<String>, String>>>,
    _stop: crate::remote::files::Stop,
}

impl FilePicker {
    /// The picker over the files under `root`, listed as it opens.
    pub fn new(root: PathBuf, label: String) -> Self {
        let coming = list_in_background(root.clone());
        Self::with(root, label, None, Some(coming))
    }

    /// The picker over the files of a server's worktree at `root`, shown
    /// inside the server's view ([`crate::remote::OnServer`]).
    pub fn on_server(root: PathBuf, label: String) -> Self {
        let mut picker = Self::with(root, label, None, None);
        picker.server = Some(Server::default());
        picker
    }

    /// Asks the server for its worktree's files, once, on a thread.
    fn list_on_server(&mut self, ctx: &Ctx) {
        let Some(server) = self.server.as_mut().filter(|s| !s.asked) else {
            return;
        };
        server.asked = true;
        let Some(files) = ctx.env.server.clone() else {
            self.files = Some(Vec::new());
            self.list.empty = "The server's files aren't reachable".into();
            return;
        };
        let (root, stop) = (
            self.root.to_string_lossy().into_owned(),
            server._stop.0.clone(),
        );
        server.coming = Some(crate::remote::files::spawn(
            "rampant-tui-server-files",
            &ctx.env.waker,
            move || {
                (files.list(&root, &stop))
                    .map(|l| l.files)
                    .map_err(|f| f.why)
            },
        ));
    }

    /// With the files opened lately in it, the latest first, listed
    /// before the rest.
    pub fn recent(mut self, recent: Vec<String>) -> Self {
        self.recent = recent;
        self.fill();
        self
    }

    fn with(
        root: PathBuf,
        label: String,
        files: Option<Vec<String>>,
        coming: Option<Receiver<Vec<String>>>,
    ) -> Self {
        let mut list = FuzzyList::new("› ", "Open a file… (name:line · Alt+Enter: in the editor)")
            .filter(Filter::AsGiven);
        list.empty = "Listing files…".into();
        let mut picker = Self {
            root,
            label,
            list,
            files,
            coming,
            recent: Vec::new(),
            server: None,
            preview: RefCell::new(None),
        };
        picker.fill();
        picker
    }

    fn fill(&mut self) {
        let Some(files) = &self.files else {
            return;
        };
        let (words, _) = query(self.list.query());
        // The files opened lately first; a match ranked as well as another goes to the recent one.
        let listed = (self.recent.iter()).filter(|p| files.contains(p));
        let rest = (files.iter()).filter(|p| !self.recent.contains(p));
        let entries: Vec<Entry<String>> = (listed.chain(rest))
            .map(|path| Entry::new(path.clone(), path.clone()))
            .collect();
        let entries = ranked(
            words,
            entries,
            SHOWN,
            |e| vec![name_of(&e.text)],
            |e| Some(e.text.as_str()),
        );
        if self.list.empty == "Listing files…" {
            self.list.empty = "No file matches".into();
        }
        self.list.status = Some(match files.len() {
            1 => "1 file".into(),
            n => format!("{n} files"),
        });
        self.list.set_entries(entries);
    }
}

impl View for FilePicker {
    fn title(&self, _: &Ctx) -> String {
        format!("Open file in {}", self.label)
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        if self.server.is_some() {
            // The server's files aren't here to preview.
            return self.list.render(ctx.styles, area, buf, None);
        }
        let preview = |e: &Entry<String>, area: Rect, buf: &mut Buffer| {
            let mut cached = self.preview.borrow_mut();
            if cached.as_ref().is_none_or(|(p, _)| *p != e.value) {
                let lines = head(&self.root.join(&e.value), 200);
                *cached = Some((e.value.clone(), lines));
            }
            if let Some((_, lines)) = cached.as_ref() {
                let rows = usize::from(area.height);
                let shown = &lines[..lines.len().min(rows)];
                render_lines(ctx.styles, shown, 1, None, area, buf);
            }
        };
        self.list.render(ctx.styles, area, buf, Some(&preview));
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        // open-in-editor's key, or Alt+Enter, opens it in the editor, as
        // that command's key does elsewhere.
        let edit = crate::keys::is(key.pressed, "alt-enter")
            || ctx.keymap.direct_command(key.pressed) == Some(rampant_keymap::Cmd::OpenInEditor);
        if edit && self.server.is_none() {
            if let Some(path) = self.list.selected().cloned() {
                let (_, line) = query(self.list.query());
                let line = line.and_then(|n| u32::try_from(n).ok());
                let root = self.root.to_string_lossy().into_owned();
                out.ui(Ui::Close);
                out.ui(Ui::Shell(crate::shell::pick::Pick::EditFile(
                    root, path, line,
                )));
            }
            return true;
        }
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose if self.server.is_some() => {
                if let Some(path) = self.list.selected().cloned() {
                    out.ui(Ui::Close);
                    let there = self.root.join(&path).to_string_lossy().into_owned();
                    crate::remote::files::open_path(ctx, &there, out);
                }
            }
            Outcome::Chose => {
                if let Some(path) = self.list.selected().cloned() {
                    let (_, line) = query(self.list.query());
                    out.ui(Ui::Close);
                    out.ui(Ui::Open(Box::new(FileView::open(&self.root, &path, line))));
                    let at = self.root.to_string_lossy().into_owned();
                    out.ui(Ui::Shell(crate::shell::pick::Pick::Opened(at, path)));
                }
            }
            Outcome::Typed => self.fill(),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        self.fill();
        true
    }

    fn poll(&mut self, ctx: &Ctx, _: &mut Out) -> bool {
        self.list_on_server(ctx);
        if let Some(rx) = self.server.as_ref().and_then(|s| s.coming.as_ref()) {
            let listed = match rx.try_recv() {
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => Err("The listing stopped".to_owned()),
                Ok(listed) => listed,
            };
            if let Some(server) = &mut self.server {
                server.coming = None;
            }
            match listed {
                Ok(files) => self.files = Some(files),
                Err(why) => {
                    self.files = Some(Vec::new());
                    self.list.empty = why;
                }
            }
            self.fill();
            return true;
        }
        let Some(coming) = &self.coming else {
            return false;
        };
        match coming.try_recv() {
            Ok(files) => {
                self.files = Some(files);
                self.coming = None;
                self.fill();
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.coming = None;
                self.files = Some(Vec::new());
                self.fill();
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::list::tests::{draw, type_in};
    use crate::pickers::testing::Parts;

    #[test]
    fn the_files_opened_lately_come_first_and_choosing_one_notes_it() {
        let files = ["a.rs", "b.rs", "gone.rs", "src/c.rs"]
            .map(String::from)
            .to_vec();
        let picker = FilePicker::with(PathBuf::from("/x"), "main".into(), Some(files), None);
        let mut picker = picker.recent(
            ["src/c.rs", "missing.rs", "b.rs"]
                .map(String::from)
                .to_vec(),
        );
        let listed: Vec<&str> = (picker.list.entries().iter())
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(listed, ["src/c.rs", "b.rs", "a.rs", "gone.rs"]);
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        let pressed = crate::pickers::list::tests::p("enter");
        let event = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter);
        let enter = Key {
            event: &event,
            pressed: &pressed,
        };
        assert!(picker.key(&ctx, &enter, &mut out));
        assert!(
            (out.ui.iter()).any(|u| matches!(
                u,
                Ui::Shell(crate::shell::pick::Pick::Opened(at, file)) if at == "/x" && file == "src/c.rs"
            )),
            "{:?}",
            out.ui.len()
        );
    }

    #[test]
    fn a_server_s_worktree_is_listed_there_and_a_file_chosen_is_copied_here() {
        use crate::remote::files::fake::{FakeForwards, channel};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let server = Arc::new(FakeForwards::default());
        (server.files.lock().unwrap()).insert("/srv/w/src/lib.rs".into(), b"fn x() {}".to_vec());
        let forwards: Arc<dyn rampant_remote::ports::Forwards> = server.clone();
        let mut parts = Parts::default();
        parts.env.server = Some(crate::remote::files::ServerFiles::new(
            crate::remote::ServerId::parse("srv").unwrap(),
            "build-box",
            Some(forwards),
            Arc::default(),
            Some(channel(dir.path())),
        ));
        let ctx = parts.ctx();
        let mut picker = FilePicker::on_server(PathBuf::from("/srv/w"), "main".into());
        let mut out = Out::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !picker.poll(&ctx, &mut out) {
            assert!(std::time::Instant::now() < deadline, "never listed");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*server.listed.lock().unwrap(), ["/srv/w"]);
        let listed: Vec<&str> = (picker.list.entries().iter())
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(listed, ["src/lib.rs"]);
        let text = draw(90, 6, |area, buf| picker.render(&ctx, area, buf));
        assert!(text.contains("› src/lib.rs"), "{text}");
        let pressed = crate::pickers::list::tests::p("enter");
        let event = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter);
        let enter = Key {
            event: &event,
            pressed: &pressed,
        };
        picker.key(&ctx, &enter, &mut out);
        // Copied here to show, not opened as this machine's file nor noted
        // among this machine's recent ones.
        assert_eq!(out.ui.len(), 2);
        assert!(matches!(out.ui[0], Ui::Close));
        let Ui::Overlay(opening) = &out.ui[1] else {
            panic!("not copied");
        };
        assert_eq!(opening.title(&ctx), "lib.rs");
    }

    #[test]
    fn alt_enter_opens_the_file_in_the_editor_at_its_line() {
        let files = ["src/a.rs"].map(String::from).to_vec();
        let mut picker = FilePicker::with(PathBuf::from("/x"), "main".into(), Some(files), None);
        picker.list.set_query("a.rs:7");
        picker.fill();
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        let pressed = crate::pickers::list::tests::p("alt-enter");
        let event = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter);
        let key = Key {
            event: &event,
            pressed: &pressed,
        };
        assert!(picker.key(&ctx, &key, &mut out));
        assert!(
            (out.ui.iter()).any(|u| matches!(
                u,
                Ui::Shell(crate::shell::pick::Pick::EditFile(root, file, Some(7)))
                    if root == "/x" && file == "src/a.rs"
            )),
            "{}",
            out.ui.len()
        );
    }

    #[test]
    fn a_line_after_a_colon_is_where_it_opens() {
        assert_eq!(query("main.rs:12"), ("main.rs", Some(12)));
        assert_eq!(query("main.rs:"), ("main.rs:", None));
        assert_eq!(query("a b"), ("a b", None));
    }

    #[test]
    fn names_match_over_folders() {
        let files = [
            "src/chat/mod.rs",
            "src/chat.rs",
            "tests/mod.rs",
            "README.md",
        ]
        .map(String::from)
        .to_vec();
        let mut picker = FilePicker::with(PathBuf::from("/x"), "main".into(), Some(files), None);
        type_in(&mut picker.list, "chat");
        picker.fill();
        assert_eq!(
            picker.list.selected().map(String::as_str),
            Some("src/chat.rs")
        );
        picker.list.set_query("mod");
        picker.fill();
        let found: Vec<&str> = (picker.list.entries().iter())
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn it_lists_a_git_worktree_and_previews_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "pub fn hello() {}\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "notes\n").unwrap();
        let mut picker = FilePicker::new(dir.path().to_owned(), "main".into());
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !picker.poll(&ctx, &mut out) {
            assert!(std::time::Instant::now() < deadline, "the files never came");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        type_in(&mut picker.list, "lib");
        picker.fill();
        let text = draw(90, 8, |area, buf| picker.render(&ctx, area, buf));
        assert!(text.contains("› src/lib.rs"), "{text}");
        assert!(text.contains("1 pub fn hello() {}"), "{text}");
        assert!(text.contains(" files"), "{text}");
    }

    #[test]
    fn prefix_f_opens_it_on_the_selected_worktree() {
        use crate::pickers::testing::press;
        use crossterm::event::{KeyCode, KeyModifiers};
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Char('f'), KeyModifiers::NONE);
        let text = crate::screen(&app, 120, 30);
        assert!(text.contains("Open file in main"), "{text}");
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
        let text = crate::screen(&app, 120, 30);
        assert!(text.contains("Search files in main"), "{text}");
    }
}
