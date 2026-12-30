//! Where a link in a terminal's text goes, as the desktop's terminal links
//! do: Ctrl-click on one, or `o` on it in copy mode, opens it; copy mode's
//! bar names where it goes while its mark is on one.
//!
//! - A web URL opens in the system's browser (the TUI's browser is the
//!   system's, as decided for the port).
//! - A file reference, or a `file://` URL naming a file, opens in the
//!   editor at its line. A relative path resolves against the terminal's
//!   working directory, then its worktree's root; only a file that exists
//!   is a link.
//! - Another listed worktree's directory goes to that worktree.
//! - From a server's terminal, a public web or mail address opens in the
//!   system's browser; anything else, a path or a page of the server
//!   itself, is copied, never opened against this machine.

use std::path::{Path, PathBuf};

use rampant_protocol::WorktreeRef;
use rampant_shim_protocol::Screen;
use rampant_terminal_model::links::{self, Link, Target};
use rampant_terminal_model::viewport::{LineId, Scrollback};

use crate::app::Effect;
use crate::sidebar::{Item, SidebarModel};
use crate::status::Tone;
use crate::views::{Out, Ui};

/// Where a link goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// The system's browser, or its handler of the URL.
    Browser(String),
    /// The editor, at the line.
    Edit { path: PathBuf, line: Option<u32> },
    Worktree {
        worktree: WorktreeRef,
        label: String,
    },
    /// Copied: a server's path or address that means nothing here.
    Copy(String),
}

impl Route {
    /// Where it goes, in a few words, for copy mode's bar.
    pub fn hint(&self) -> String {
        match self {
            Self::Browser(url)
                if url
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("file:")) =>
            {
                "opens in the default app".into()
            }
            Self::Browser(_) => "opens in the browser".into(),
            Self::Edit { .. } => "opens in the editor".into(),
            Self::Worktree { label, .. } => format!("goes to worktree {label}"),
            Self::Copy(_) => "copies the server's link".into(),
        }
    }

    /// Goes there.
    pub fn open(self, out: &mut Out) {
        match self {
            Self::Browser(url) => out.effect(Effect::OpenUrl(url)),
            Self::Edit { path, line } => crate::diagnostics::open_file(&path, line, out),
            Self::Worktree { worktree, .. } => out.ui(Ui::Select(Item::Worktree(worktree))),
            Self::Copy(text) => {
                out.message(Tone::Plain, format!("Copied {text}"));
                out.effect(Effect::Copy(text));
            }
        }
    }
}

/// What a terminal's links resolve against.
#[derive(Debug, Default)]
pub struct Place {
    /// Its working directory, as its shell reports it.
    pub cwd: Option<PathBuf>,
    /// The worktree it was made in.
    pub worktree: Option<WorktreeRef>,
    pub home: Option<PathBuf>,
    /// The listed worktrees, with their labels.
    pub worktrees: Vec<(WorktreeRef, String)>,
    /// It is a server's terminal.
    pub remote: bool,
}

impl Place {
    /// Where terminal `id` is, as `model` lists it.
    pub fn of(model: &SidebarModel, id: rampant_model::TerminalId, remote: bool) -> Self {
        let row = model.any_shell(id);
        let worktrees = (model.projects.iter())
            .flat_map(|p| {
                p.worktrees.iter().map(|w| {
                    let worktree = WorktreeRef {
                        project: p.id.clone(),
                        path: w.path.clone(),
                    };
                    (worktree, w.label.clone())
                })
            })
            .collect();
        Self {
            cwd: row.and_then(|r| r.cwd.as_ref()).map(PathBuf::from),
            worktree: row.map(|r| r.worktree.clone()),
            home: rampant_core::os::home_dir(),
            worktrees,
            remote,
        }
    }
}

/// The first link at `col` of displayed `line` that goes somewhere: an
/// OSC 8 hyperlink wins over one in the text.
pub fn at(
    screen: &Screen,
    scroll: &Scrollback,
    line: LineId,
    col: usize,
    place: &Place,
) -> Option<(Link, Route)> {
    let (row, rowlinks) = scroll.row(screen, line)?;
    let found = match row.cells.get(col)?.link {
        Some(id) => {
            let uri = rowlinks.get(&id)?;
            let cells = |c: &rampant_shim_protocol::Cell| c.link.and_then(|l| rowlinks.get(&l));
            let start = (0..=col)
                .rev()
                .take_while(|c| cells(&row.cells[*c]) == Some(uri))
                .last()?;
            let end = (col..row.cells.len())
                .take_while(|c| cells(&row.cells[*c]) == Some(uri))
                .last()?;
            vec![Link {
                target: Target::Url(uri.clone()),
                spans: vec![(line, start..end + 1)],
            }]
        }
        None => {
            let rows = |l| scroll.row(screen, l).map(|(row, _)| row);
            let (joined, hit) = links::wrapped_rows(line, rows)?;
            links::links_at(&joined, hit, col)
        }
    };
    found
        .into_iter()
        .find_map(|link| Some((link.clone(), route(&link.target, place)?)))
}

/// Where `target` goes from a terminal at `place`; `None` if it doesn't.
pub fn route(target: &Target, place: &Place) -> Option<Route> {
    match target {
        Target::Url(url) if place.remote => Some(
            if rampant_view::shell::link_policy::opens_from_remote(url) {
                Route::Browser(url.clone())
            } else {
                Route::Copy(url.clone())
            },
        ),
        Target::Url(url) => {
            if !links::openable(url) {
                return None;
            }
            if let Some(path) = file_url_path(url) {
                let (bare, line, _) = links::split_citation(&path);
                for (path, line) in [(path.as_str(), None), (bare, line)] {
                    if Path::new(path).is_file() {
                        return Some(Route::Edit {
                            path: path.into(),
                            line,
                        });
                    }
                }
            }
            Some(Route::Browser(url.clone()))
        }
        Target::Path { path, .. } if place.remote => Some(Route::Copy(path.clone())),
        Target::Path { path, line, .. } => {
            for found in candidates(path, place) {
                let Ok(meta) = std::fs::metadata(&found) else {
                    continue;
                };
                if meta.is_file() {
                    return Some(Route::Edit {
                        path: found,
                        line: *line,
                    });
                }
                if meta.is_dir() {
                    return worktree_at(&found, place);
                }
            }
            None
        }
    }
}

/// The path of a `file://` URL of this machine, its `%` escapes decoded.
fn file_url_path(url: &str) -> Option<String> {
    let rest = url
        .get(..7)?
        .eq_ignore_ascii_case("file://")
        .then(|| &url[7..])?;
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let path = &rest[slash..];
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Where `path` may be: itself if absolute, in the home directory after
/// `~/`, else in the working directory, then the worktree's root.
fn candidates(path: &str, place: &Place) -> Vec<PathBuf> {
    if path == "~" || path.starts_with("~/") {
        return rampant_view::paths::expand_tilde(path, place.home.as_deref())
            .into_iter()
            .collect();
    }
    let p = Path::new(path);
    if p.is_absolute() {
        return vec![p.to_owned()];
    }
    let root = place.worktree.as_ref().map(|w| PathBuf::from(&w.path));
    let mut bases: Vec<PathBuf> = place.cwd.iter().cloned().chain(root).collect();
    bases.dedup();
    bases.into_iter().map(|base| base.join(p)).collect()
}

/// The listed worktree whose root is `dir`, unless it is the terminal's
/// own.
fn worktree_at(dir: &Path, place: &Place) -> Option<Route> {
    let real = rampant_core::os::canonicalize(dir).ok();
    let is = |root: &str| {
        let root = Path::new(root);
        root == dir
            || real
                .as_deref()
                .is_some_and(|real| rampant_core::os::canonicalize(root).is_ok_and(|r| r == real))
    };
    let (worktree, label) = place.worktrees.iter().find(|(w, _)| is(&w.path))?;
    if place.worktree.as_ref() == Some(worktree) {
        return None;
    }
    Some(Route::Worktree {
        worktree: worktree.clone(),
        label: label.clone(),
    })
}

#[cfg(test)]
mod tests {
    use rampant_protocol::ProjectId;

    use super::*;

    fn worktree(path: &Path) -> WorktreeRef {
        WorktreeRef {
            project: ProjectId("p".into()),
            path: path.display().to_string(),
        }
    }

    #[test]
    fn web_urls_open_in_the_browser_and_files_in_the_editor() {
        let dir = std::env::temp_dir().join(format!("rampant-tui-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        let place = Place {
            cwd: Some(dir.join("src")),
            worktree: Some(worktree(&dir)),
            ..Place::default()
        };
        let url = |u: &str| Target::Url(u.into());
        assert_eq!(
            route(&url("https://example.com/a"), &place),
            Some(Route::Browser("https://example.com/a".into()))
        );
        // Neither a scheme that isn't the web's nor a missing file opens.
        assert_eq!(route(&url("ssh://example.com"), &place), None);
        let path = |p: &str, line| Target::Path {
            path: p.into(),
            line,
            col: None,
        };
        assert_eq!(route(&path("nope.rs", Some(3)), &place), None);
        // Relative to the working directory, then the worktree's root.
        let edit = Some(Route::Edit {
            path: dir.join("src/main.rs"),
            line: Some(12),
        });
        assert_eq!(route(&path("main.rs", Some(12)), &place), edit);
        assert_eq!(route(&path("src/main.rs", Some(12)), &place), edit);
        let file = format!("file://{}/src/main.rs:12", dir.display());
        assert_eq!(route(&url(&file), &place), edit);
        // The terminal's own worktree isn't a link; another listed one is.
        let other = dir.join("src");
        let place = Place {
            worktrees: vec![
                (worktree(&dir), "main".into()),
                (worktree(&other), "feature".into()),
            ],
            ..place
        };
        assert_eq!(route(&path(&dir.display().to_string(), None), &place), None);
        assert_eq!(
            route(&path(&other.display().to_string(), None), &place).map(|r| r.hint()),
            Some("goes to worktree feature".to_owned())
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_server_s_links_open_only_on_the_web_and_are_otherwise_copied() {
        let place = Place {
            remote: true,
            ..Place::default()
        };
        let url = |u: &str| route(&Target::Url(u.into()), &place);
        assert_eq!(
            url("https://example.com"),
            Some(Route::Browser("https://example.com".into()))
        );
        assert_eq!(
            url("http://localhost:3000/"),
            Some(Route::Copy("http://localhost:3000/".into()))
        );
        let path = Target::Path {
            path: "/etc/hosts".into(),
            line: None,
            col: None,
        };
        assert_eq!(route(&path, &place), Some(Route::Copy("/etc/hosts".into())));
    }

    #[test]
    fn file_urls_decode_to_this_machine_s_paths() {
        assert_eq!(file_url_path("file:///a%20b/c"), Some("/a b/c".into()));
        assert_eq!(file_url_path("FILE://localhost/x?y"), Some("/x".into()));
        assert_eq!(file_url_path("file://other/x"), None);
        assert_eq!(file_url_path("https://x/y"), None);
    }
}
