//! Searching the text of a worktree's files (`search-files`, ⌃F /): the
//! lines holding what is typed, found by ripgrep's libraries on a thread
//! of their own as it is typed, over the files the file picker lists.
//! What is typed is found as it is, ignoring case unless it has a capital
//! (smart case). The lines around the selected one show beside the list;
//! Enter opens the file there ([`FileView`]).
//!
//! The desktop app's search window (its `text_search`) also takes
//! regular expressions, whole words and globs; this is its plain case.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use grep_matcher::Matcher as _;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, SearcherBuilder, sinks};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::files::{list_in_background, render_lines};
use super::list::{Entry, Filter, FuzzyList, Outcome};
use super::viewer::{FileView, Text};
use crate::views::{Ctx, Key, Out, Ui, View};

/// The most lines a search finds.
pub const LIMIT: usize = 1_000;

/// The most of a line shown, in characters.
const SHOWN: usize = 240;

/// A line found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    /// From 1.
    pub line: usize,
    /// The line, trimmed, at most [`SHOWN`] characters.
    pub text: String,
    /// The characters of `text` the search matched, by index.
    pub hits: Vec<usize>,
}

/// What a search thread sends: hits as each file's are found, then that
/// it ended.
enum Found {
    Hits(Vec<Hit>),
    Ended,
}

/// `line` as shown, with the byte ranges matched in it as character
/// indices of what is shown.
fn shown(line: &str, matched: &[(usize, usize)]) -> (String, Vec<usize>) {
    let line = line.trim_end_matches(['\n', '\r']);
    let lead = line.len() - line.trim_start().len();
    let mut text = String::new();
    let mut hits = Vec::new();
    for (i, (at, c)) in line[lead..].char_indices().take(SHOWN).enumerate() {
        let at = lead + at;
        if matched.iter().any(|(s, e)| (*s..*e).contains(&at)) {
            hits.push(i);
        }
        text.push(if c == '\t' { ' ' } else { c });
    }
    (text, hits)
}

/// Searches `files` under `root` for `pattern` until done, [`LIMIT`]
/// lines are found, `stop` is set or the receiver is gone.
fn search(root: &Path, files: &[String], pattern: &str, stop: &AtomicBool, tx: &Sender<Found>) {
    let Ok(matcher) = RegexMatcherBuilder::new()
        .case_smart(true)
        .fixed_strings(true)
        .build(pattern)
    else {
        return;
    };
    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(0))
        .line_number(true)
        .build();
    let mut found = 0;
    for path in files {
        if stop.load(Ordering::Relaxed) || found >= LIMIT {
            return;
        }
        let mut hits = Vec::new();
        let sink = sinks::UTF8(|n, line| {
            let mut matched = Vec::new();
            let _ = matcher.find_iter(line.as_bytes(), |m| {
                matched.push((m.start(), m.end()));
                true
            });
            let (text, at) = shown(line, &matched);
            hits.push(Hit {
                path: path.clone(),
                line: n as usize,
                text,
                hits: at,
            });
            Ok(found + hits.len() < LIMIT && !stop.load(Ordering::Relaxed))
        });
        if searcher
            .search_path(&matcher, root.join(path), sink)
            .is_err()
        {
            continue;
        }
        if !hits.is_empty() {
            found += hits.len();
            if tx.send(Found::Hits(hits)).is_err() {
                return;
            }
        }
    }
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

pub struct TextSearch {
    root: PathBuf,
    label: String,
    list: FuzzyList<Hit>,
    files: Option<Arc<Vec<String>>>,
    coming: Option<Receiver<Vec<String>>>,
    running: Option<Running>,
    /// The lines found so far.
    found: Vec<Hit>,
    /// The file previewed and its lines.
    preview: RefCell<Option<(String, Vec<String>)>>,
}

impl TextSearch {
    pub fn new(root: PathBuf, label: String) -> Self {
        let coming = list_in_background(root.clone());
        let mut list = FuzzyList::new("› ", "Search the files' text…").filter(Filter::AsGiven);
        list.empty = "Type to search".into();
        Self {
            root,
            label,
            list,
            files: None,
            coming: Some(coming),
            running: None,
            found: Vec::new(),
            preview: RefCell::new(None),
        }
    }

    /// Starts searching for the query, stopping the last search.
    fn start(&mut self) {
        self.running = None;
        self.found.clear();
        let pattern = self.list.query().to_owned();
        if pattern.trim().is_empty() {
            self.list.empty = "Type to search".into();
            self.list.status = None;
            self.show();
            return;
        }
        let Some(files) = self.files.clone() else {
            self.list.status = Some("Listing files…".into());
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let root = self.root.clone();
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("rampant-tui-search".into())
            .spawn(move || {
                search(&root, &files, &pattern, &flag, &tx);
                let _ = tx.send(Found::Ended);
            })
            .expect("spawn the search thread");
        self.running = Some(Running { stop, rx });
        self.list.empty = "Searching…".into();
        self.list.status = Some("Searching…".into());
        self.show();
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

    fn count(&self, ended: bool) -> String {
        let n = self.found.len();
        let lines = if n == 1 { "line" } else { "lines" };
        match (ended, n >= LIMIT) {
            (_, true) => format!("The first {n} {lines}"),
            (true, _) => format!("{n} {lines}"),
            (false, _) => format!("{n} {lines} so far…"),
        }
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
        match self.list.key(key.pressed) {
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
        let mut ended = false;
        let mut more = false;
        loop {
            match running.rx.try_recv() {
                Ok(Found::Hits(hits)) => {
                    self.found.extend(hits);
                    more = true;
                }
                Ok(Found::Ended) | Err(TryRecvError::Disconnected) => {
                    ended = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if !(more || ended) {
            return changed;
        }
        self.found.truncate(LIMIT);
        self.list.status = Some(self.count(ended));
        if ended {
            self.running = None;
            self.list.empty = "Nothing found".into();
        }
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
    fn a_line_shows_trimmed_with_its_matches() {
        let (text, hits) = shown("    let x = foo(foo);\n", &[(12, 15), (16, 19)]);
        assert_eq!(text, "let x = foo(foo);");
        assert_eq!(hits, [8, 9, 10, 12, 13, 14]);
    }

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
        assert_eq!(search.list.status.as_deref(), Some("2 lines"));
        search.list.select_where(|h| h.path == "a.txt");
        let text = draw(100, 8, |area, buf| search.render(&ctx, area, buf));
        assert!(text.contains("› Needle here  a.txt:2"), "{text}");
        assert!(text.contains("2 Needle here"), "{text}");
        // A capital makes it match case.
        search.list.set_query("Needle");
        search.start();
        while search.running.is_some() {
            search.poll(&ctx, &mut out);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(search.found.len(), 1);
    }
}
