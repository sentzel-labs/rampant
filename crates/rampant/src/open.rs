//! `rampant open [PATH]`: opens a directory as a project in the channel's
//! running UI, or else starts the terminal UI on it on this terminal.
//! `rampant open <link>` hands a `rampant://` link to the channel's running
//! UI, or else opens the terminal UI on it, on this terminal.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use rampant_client::ctl::{self, Response};
use rampant_core::app_instance;
use rampant_core::channel::ChannelPaths;
use rampant_protocol::{ProjectId, WorktreeRef};

use crate::layout;

#[derive(clap::Args)]
pub struct Args {
    /// The directory to open: a git repository, a worktree or subdirectory
    /// of one, or any folder [default: the current directory]; or a
    /// Rampant link, such as `rampant://session/<id>`
    path: Option<PathBuf>,
}

pub fn run(paths: &ChannelPaths, args: Args) -> Result<ExitCode> {
    if let Some(link) = args
        .path
        .as_deref()
        .and_then(|p| p.to_str())
        .filter(|p| is_link(p))
    {
        return open_link(paths, link);
    }
    let path = args.path.unwrap_or_else(|| PathBuf::from("."));
    let path = rampant_core::os::canonicalize(&path)
        .with_context(|| format!("can't open {}", path.display()))?;
    if !path.is_dir() {
        bail!("can't open {}: not a directory", path.display());
    }
    // No UI runs without rampantd, which starts first so the UI opens on
    // the project.
    crate::daemon::ensure_started(paths)?;
    let worktree = add_project(paths, &path)?;
    // A shell opened in a subdirectory starts there.
    let cwd = (Path::new(&worktree.path) != path)
        .then(|| path.to_str().map(str::to_owned))
        .flatten();
    layout::open_worktree(paths, worktree, cwd)?;
    // A running UI follows the layout to the worktree.
    if app_instance::show_running(paths)? {
        return Ok(ExitCode::SUCCESS);
    }
    if !on_terminal() {
        bail!(
            "added {}, but no Rampant UI is running: run `rampant` in a terminal",
            path.display()
        );
    }
    crate::tui::run(Vec::new())
}

/// Whether this process reads and writes a terminal, where the terminal
/// UI can run.
fn on_terminal() -> bool {
    use std::io::IsTerminal as _;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Whether `text` is a Rampant link, of any channel's scheme, rather
/// than a path.
fn is_link(text: &str) -> bool {
    text.split_once("://").is_some_and(|(scheme, _)| {
        let stable = rampant_model::link::STABLE_SCHEME;
        (scheme.get(..stable.len())).is_some_and(|s| s.eq_ignore_ascii_case(stable))
    })
}

/// Hands `link` to the running UI, else runs the terminal UI on it here.
fn open_link(paths: &ChannelPaths, link: &str) -> Result<ExitCode> {
    let request = app_instance::Request::Open(vec![link.to_owned()]);
    if app_instance::ask_running(paths, &request)? {
        return Ok(ExitCode::SUCCESS);
    }
    if !on_terminal() {
        bail!("no Rampant UI is running: start `rampant tui` and paste the link into it");
    }
    crate::tui::run(vec![link.into()])
}

/// Registers the project holding `path`, if it isn't already, and returns
/// its worktree holding `path`, or its root.
fn add_project(paths: &ChannelPaths, path: &Path) -> Result<WorktreeRef> {
    let request = ctl::Request::ProjectAdd {
        path: path.to_owned(),
        name: None,
    };
    match crate::request(paths, request)? {
        Response::ProjectAdded {
            project_id,
            root,
            worktrees,
            ..
        } => Ok(WorktreeRef {
            project: ProjectId(project_id),
            path: holding(path, &root, worktrees),
        }),
        other => bail!(crate::unexpected("response", other)),
    }
}

/// The deepest of `root` and `worktrees` that holds `path`, or `root`.
fn holding(path: &Path, root: &str, worktrees: Vec<String>) -> String {
    worktrees
        .into_iter()
        .chain([root.to_owned()])
        .filter(|w| {
            let dir = rampant_core::os::canonicalize(w).unwrap_or_else(|_| PathBuf::from(w));
            path.starts_with(dir)
        })
        .max_by_key(|w| Path::new(w).components().count())
        .unwrap_or_else(|| root.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{holding, is_link};

    #[test]
    fn a_link_is_told_from_a_path() {
        assert!(is_link("rampant://session/01ARZ3NDEKTSV4RRFFQ69G5FAV"));
        assert!(is_link("rampant-dev://open?path=%2Ftmp"));
        assert!(!is_link("./rampant"));
        assert!(!is_link("https://example.com"));
    }
    use std::path::Path;

    #[test]
    fn a_path_opens_the_worktree_holding_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = rampant_core::os::canonicalize(tmp.path()).unwrap();
        let main = root.join("repo");
        let linked = root.join("repo__worktrees/fix");
        std::fs::create_dir_all(main.join("src")).unwrap();
        std::fs::create_dir_all(linked.join("src")).unwrap();
        let s = |p: &Path| p.to_str().unwrap().to_owned();
        let worktrees = vec![s(&main), s(&linked)];
        assert_eq!(
            holding(&linked.join("src"), &s(&main), worktrees.clone()),
            s(&linked)
        );
        assert_eq!(
            holding(&main.join("src"), &s(&main), worktrees.clone()),
            s(&main)
        );
        assert_eq!(holding(&root, &s(&main), worktrees), s(&main));
    }
}
