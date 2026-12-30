//! Searching the text of a worktree's files (`search-files`, ⌃F /): the
//! lines holding what is typed, found as it is typed by the desktop app's
//! search ([`rampant_view::text_search`], ripgrep's libraries) on a thread
//! of its own, over the files the file picker lists. As in the desktop
//! app's search window, Alt+C matches case, Alt+W whole words and Alt+R
//! takes a regular expression; Tab moves to the paths it is limited to
//! (globs parted by commas, `!` leaving one out) and back. The lines
//! around the selected one show beside the list; Enter opens the file
//! there ([`FileView`]).

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use rampant_view::text_search::{self, Ended, LIMIT, Options, Pattern, Within};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::files::{list_in_background, render_lines};
use super::list::{Entry, Filter, FuzzyList, Outcome};
use super::viewer::{FileView, Text};
use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};

/// A line found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    /// From 1.
    pub line: usize,
    /// The line as shown, without its indent.
    pub text: String,
    /// The characters of `text` the search matched, by index.
    pub hits: Vec<usize>,
}

/// What a search thread sends: hits as files' are found, then how it
/// ended.
enum Found {
    Hits(Vec<Hit>),
    Ended(Ended),
}

/// A search under way.
struct Running {
    stop: Arc<AtomicBool>,
    rx: Receiver<Found>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

const QUERY: (&str, &str) = ("› ", "Search the files' text…");
const PATHS: (&str, &str) = ("in ", "Only in these paths…  src, *.rs, !tests");

pub struct TextSearch {
    root: PathBuf,
    label: String,
    list: FuzzyList<Hit>,
    files: Option<Arc<Vec<String>>>,
    coming: Option<Receiver<Vec<String>>>,
    running: Option<Running>,
    /// The lines found so far.
    found: Vec<Hit>,
    options: Options,
    /// The query line edits the paths, the text searched for kept aside.
    in_paths: bool,
    /// What the query line doesn't edit now: the paths, or the text.
    aside: String,
    /// Why what is typed can't be searched for.
    error: Option<String>,
    /// How the last search ended.
    ended: Option<Ended>,
    /// The file previewed and its lines.
    preview: RefCell<Option<(String, Vec<String>)>>,
}

impl TextSearch {
    pub fn new(root: PathBuf, label: String) -> Self {
        let coming = list_in_background(root.clone());
        let mut list = FuzzyList::new(QUERY.0, QUERY.1).filter(Filter::AsGiven);
        list.empty = "Type to search".into();
        Self {
            root,
            label,
            list,
            files: None,
            coming: Some(coming),
            running: None,
            found: Vec::new(),
            options: Options::default(),
            in_paths: false,
            aside: String::new(),
            error: None,
            ended: None,
            preview: RefCell::new(None),
        }
    }

    /// The text searched for and the paths it is limited to.
    fn texts(&self) -> (String, String) {
        let typed = self.list.query().to_owned();
        if self.in_paths {
            (self.aside.clone(), typed)
        } else {
            (typed, self.aside.clone())
        }
    }

    /// Moves the query line to the paths, or back to the text.
    fn switch(&mut self) {
        let typed = self.list.query().to_owned();
        let other = std::mem::replace(&mut self.aside, typed);
        self.in_paths = !self.in_paths;
        let (prompt, placeholder) = if self.in_paths { PATHS } else { QUERY };
        self.list.set_prompt(prompt, placeholder);
        self.list.set_query(other);
        self.show();
        self.status();
    }

    /// Starts searching for the query, stopping the last search.
    fn start(&mut self) {
        self.running = None;
        self.found.clear();
        self.error = None;
        self.ended = None;
        let (query, paths) = self.texts();
        if query.is_empty() {
            self.list.empty = "Type to search".into();
            self.show();
            self.status();
            return;
        }
        let read = Pattern::new(&query, self.options)
            .map_err(|why| format!("Not a regular expression: {why}."))
            .and_then(|pattern| match Within::new(&paths) {
                Ok(within) => Ok((pattern, within)),
                Err(why) => Err(format!("Not a path pattern: {why}.")),
            });
        let (pattern, within) = match read {
            Ok(read) => read,
            Err(why) => {
                self.error = Some(why);
                self.list.empty = "Nothing searched".into();
                self.show();
                self.status();
                return;
            }
        };
        let Some(files) = self.files.clone() else {
            self.list.empty = "Listing files…".into();
            self.show();
            self.status();
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let root = self.root.clone();
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("rampant-tui-search".into())
            .spawn(move || {
                let all: Vec<&str> = (files.iter())
                    .map(String::as_str)
                    .filter(|p| !p.ends_with('/'))
                    .collect();
                let found = |found: Vec<text_search::Found>| {
                    let hits = (found.into_iter())
                        .flat_map(|file| {
                            let path = file.path;
                            (file.lines.into_iter()).map(move |line| Hit {
                                path: path.clone(),
                                line: line.number as usize,
                                text: line.text,
                                hits: line.hits,
                            })
                        })
                        .collect();
                    let _ = tx.send(Found::Hits(hits));
                };
                let ended = text_search::search(&root, &all, &pattern, &within, &flag, found);
                let _ = tx.send(Found::Ended(ended));
            })
            .expect("spawn the search thread");
        self.running = Some(Running { stop, rx });
        self.list.empty = "Searching…".into();
        self.show();
        self.status();
    }

    fn entries(&self) -> Vec<Entry<Hit>> {
        (self.found.iter())
            .map(|hit| {
                Entry::new(hit.clone(), hit.text.clone())
                    .detail(format!("{}:{}", hit.path, hit.line))
                    .hits(hit.hits.clone())
            })
            .collect()
    }

    fn show(&mut self) {
        let entries = self.entries();
        self.list.set_entries(entries);
    }

    /// [`Self::show`], the selection kept.
    fn show_kept(&mut self) {
        let entries = self.entries();
        self.list.update_entries(entries);
    }

    /// The status line: the count or why nothing was searched, then the
    /// options on and the keys that change them.
    fn status(&mut self) {
        let n = self.found.len();
        let lines = if n == 1 { "line" } else { "lines" };
        let count = if let Some(why) = &self.error {
            Some(why.clone())
        } else if self.texts().0.is_empty() {
            None
        } else {
            Some(match self.ended {
                _ if n >= LIMIT => format!("The first {n} {lines}"),
                Some(Ended { unread: 0, .. }) => format!("{n} {lines}"),
                Some(Ended { unread, .. }) => {
                    let files = if unread == 1 { "file" } else { "files" };
                    format!("{n} {lines}, {unread} {files} unread")
                }
                None if self.running.is_some() => format!("{n} {lines} so far…"),
                None => "Listing files…".into(),
            })
        };
        let on = [
            (self.options.case, "match case"),
            (self.options.word, "whole word"),
            (self.options.regex, "regex"),
        ];
        let on: Vec<&str> = on.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
        let options = if on.is_empty() {
            "alt-c case · alt-w word · alt-r regex".to_owned()
        } else {
            format!("{} · alt-c/w/r", on.join(", "))
        };
        let (_, paths) = self.texts();
        let tab = match (self.in_paths, paths.trim().is_empty()) {
            (true, _) => "tab: the text".to_owned(),
            (false, true) => "tab: paths".to_owned(),
            (false, false) => format!("in {} · tab", paths.trim()),
        };
        let mut parts: Vec<String> = count.into_iter().collect();
        parts.push(options);
        parts.push(tab);
        self.list.status = Some(parts.join("   "));
    }

    /// Turns an option on or off and searches again.
    fn toggle(&mut self, option: fn(&mut Options) -> &mut bool) {
        let at = option(&mut self.options);
        *at = !*at;
        self.start();
    }
}

impl View for TextSearch {
    fn title(&self, _: &Ctx) -> String {
        format!("Search files in {}", self.label)
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let preview = |e: &Entry<Hit>, area: Rect, buf: &mut Buffer| {
            let hit = &e.value;
            let mut cached = self.preview.borrow_mut();
            if cached.as_ref().is_none_or(|(p, _)| *p != hit.path) {
                let lines = match super::viewer::read(&self.root.join(&hit.path)) {
                    Text::Lines(lines) => lines,
                    _ => Vec::new(),
                };
                *cached = Some((hit.path.clone(), lines));
            }
            if let Some((_, lines)) = cached.as_ref() {
                let rows = usize::from(area.height);
                let first = hit.line.saturating_sub(rows / 3).max(1);
                let end = (first - 1 + rows).min(lines.len());
                let shown = lines.get(first - 1..end).unwrap_or_default();
                render_lines(ctx.theme, shown, first, Some(hit.line), area, buf);
            }
        };
        self.list.render(ctx.theme, area, buf, Some(&preview));
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        type Of = fn(&mut Options) -> &mut bool;
        let toggles: [(&str, Of); 3] = [
            ("alt-c", |o| &mut o.case),
            ("alt-w", |o| &mut o.word),
            ("alt-r", |o| &mut o.regex),
        ];
        if let Some((_, option)) = toggles.iter().find(|(k, _)| is(key.pressed, k)) {
            self.toggle(*option);
            return true;
        }
        match self.list.key(key.pressed) {
            Outcome::Complete => self.switch(),
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(hit) = self.list.selected().cloned() {
                    out.ui(Ui::Close);
                    let view = FileView::open(&self.root, &hit.path, Some(hit.line));
                    out.ui(Ui::Open(Box::new(view)));
                }
            }
            Outcome::Typed => self.start(),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        self.start();
        true
    }

    fn poll(&mut self, _: &Ctx, _: &mut Out) -> bool {
        let mut changed = false;
        if let Some(coming) = &self.coming {
            match coming.try_recv() {
                Ok(files) => {
                    self.files = Some(Arc::new(files));
                    self.coming = None;
                    self.start();
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.files = Some(Arc::new(Vec::new()));
                    self.coming = None;
                }
            }
        }
        let Some(running) = &self.running else {
            return changed;
        };
        let mut ended = None;
        let mut more = false;
        loop {
            match running.rx.try_recv() {
                Ok(Found::Hits(hits)) => {
                    self.found.extend(hits);
                    more = true;
                }
                Ok(Found::Ended(how)) => {
                    ended = Some(how);
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    ended = Some(Ended::default());
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if !(more || ended.is_some()) {
            return changed;
        }
        self.found.truncate(LIMIT);
        if ended.is_some() {
            self.ended = ended;
            self.running = None;
            self.list.empty = "Nothing found".into();
        }
        self.status();
        if more {
            // New lines go at the end; the selection stays.
            self.show_kept();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::list::tests::{draw, type_in};
    use crate::pickers::testing::Parts;

    #[test]
    fn it_finds_lines_as_typed_and_previews_them() {
        let dir = tempfile::tempdir().unwrap();
        let ok = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success();
        assert!(ok);
        std::fs::write(dir.path().join("a.txt"), "one\nNeedle here\nthree\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "no match\nneedle again\n").unwrap();
        std::fs::write(dir.path().join("bin"), b"needle\0").unwrap();
        let mut search = TextSearch::new(dir.path().to_owned(), "main".into());
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        type_in(&mut search.list, "needle");
        search.start();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while search.coming.is_some() || search.running.is_some() {
            search.poll(&ctx, &mut out);
            assert!(
                std::time::Instant::now() < deadline,
                "the search never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut found: Vec<(String, usize)> = (search.found.iter())
            .map(|h| (h.path.clone(), h.line))
            .collect();
        found.sort();
        assert_eq!(found, [("a.txt".into(), 2), ("b.txt".into(), 2)]);
        let status = search.list.status.clone().unwrap_or_default();
        assert!(status.starts_with("2 lines   "), "{status}");
        search.list.select_where(|h| h.path == "a.txt");
        let text = draw(100, 8, |area, buf| search.render(&ctx, area, buf));
        assert!(text.contains("› Needle here  a.txt:2"), "{text}");
        assert!(text.contains("2 Needle here"), "{text}");
        let mut wait = |search: &mut TextSearch| {
            while search.running.is_some() {
                search.poll(&ctx, &mut out);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        // Matching case.
        search.toggle(|o| &mut o.case);
        wait(&mut search);
        assert_eq!(search.found.len(), 1);
        let status = search.list.status.clone().unwrap_or_default();
        assert!(status.contains("match case"), "{status}");
        search.toggle(|o| &mut o.case);
        // A regular expression, and one that isn't.
        search.toggle(|o| &mut o.regex);
        search.list.set_query("^no|again$");
        search.start();
        wait(&mut search);
        let mut found: Vec<usize> = search.found.iter().map(|h| h.line).collect();
        found.sort();
        assert_eq!(found, [1, 2]);
        search.list.set_query("(");
        search.start();
        let status = search.list.status.clone().unwrap_or_default();
        assert!(status.starts_with("Not a regular expression"), "{status}");
        // Limited to paths: Tab edits them, the text kept aside.
        search.list.set_query("needle");
        search.toggle(|o| &mut o.regex);
        search.switch();
        assert_eq!(search.list.query(), "");
        search.list.set_query("a.*");
        search.start();
        wait(&mut search);
        let paths: Vec<&str> = search.found.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(paths, ["a.txt"]);
        search.switch();
        assert_eq!(search.list.query(), "needle");
        let status = search.list.status.clone().unwrap_or_default();
        assert!(status.contains("in a.*"), "{status}");
    }
}
