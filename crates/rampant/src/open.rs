//! `rampant open [PATH]`: opens a directory in the app as a project,
//! starting the app if it isn't running and bringing it to the front if it
//! is. `rampant open <link>` hands a `rampant://` link to the channel's
//! running UI, the desktop app or the terminal UI, or else opens the
//! terminal UI on it, on this terminal.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use rampant_client::ctl::{self, Response};
use rampant_core::app_instance;
use rampant_core::channel::{Channel, ChannelPaths};
use rampant_protocol::{ProjectId, WorktreeRef};

use crate::layout;

/// How long a started app has to start listening.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// The started app's output, kept to explain an app that didn't start.
const LAUNCH_LOG: &str = "app-launch.log";

#[derive(clap::Args)]
pub struct Args {
    /// The directory to open: a git repository, a worktree or subdirectory
    /// of one, or any folder [default: the current directory]; or a
    /// Rampant link, such as `rampant://session/<id>`
    path: Option<PathBuf>,
}

pub fn run(paths: &ChannelPaths, args: Args) -> Result<()> {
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
    // The app isn't running without rampantd, which starts first so the
    // app opens on the project.
    crate::daemon::ensure_started(paths)?;
    let worktree = add_project(paths, &path)?;
    // A shell opened in a subdirectory starts there.
    let cwd = (Path::new(&worktree.path) != path)
        .then(|| path.to_str().map(str::to_owned))
        .flatten();
    layout::open_worktree(paths, worktree, cwd)?;
    if !app_instance::show_running(paths)? {
        launch(paths)?;
    }
    Ok(())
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
fn open_link(paths: &ChannelPaths, link: &str) -> Result<()> {
    use std::io::IsTerminal as _;
    let request = app_instance::Request::Open(vec![link.to_owned()]);
    if app_instance::ask_running(paths, &request)? {
        return Ok(());
    }
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!("no Rampant UI is running: start `rampant tui` and paste the link into it");
    }
    crate::tui::run(vec![link.into()])?;
    Ok(())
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

/// Starts the channel's app, the `rampant-app` installed beside this
/// `rampant`, and returns once it listens.
fn launch(paths: &ChannelPaths) -> Result<()> {
    let app = rampant_core::os::canonicalize(rampant_core::executable()?)?
        .with_file_name(rampant_core::os::binary("rampant-app"));
    // An installed app runs on its own channel, where the project wasn't
    // added.
    if let Some(own) = Channel::installed_at(&app)?.filter(|own| *own != paths.channel) {
        bail!(
            "the app of channel {} isn't running, and {} is the app of channel {own}",
            paths.channel,
            app.display()
        );
    }
    // A bundle starts through LaunchServices, as the Dock starts it.
    #[cfg(target_os = "macos")]
    if let Some(bundle) = rampant_core::channel::bundle_of(&app) {
        let status = rampant_core::spawn::status(
            Command::new("/usr/bin/open")
                .arg(&bundle)
                .stdin(Stdio::null()),
        )
        .context("run open")?;
        if !status.success() {
            bail!("open {} failed: {status}", bundle.display());
        }
        return Ok(());
    }
    let log_path = paths.ensure_runtime_dir()?.join(LAUNCH_LOG);
    let log = std::fs::File::create(&log_path)
        .with_context(|| format!("create {}", log_path.display()))?;
    let mut command = Command::new(&app);
    #[cfg(target_os = "linux")]
    command.envs(paths.channel_env());
    command
        .env(rampant_core::channel::CHANNEL_ENV, paths.channel.as_str())
        // Started from a rampant terminal or agent, the app is the user's,
        // not that run's.
        .env_remove(rampant_core::daemon::RUN_TOKEN_ENV)
        .env_remove(rampant_core::SESSION_ENV)
        .env_remove(rampant_core::WORKTREE_ENV)
        // Where a desktop launcher starts it, not in the opened folder,
        // which the app would keep in use for as long as it runs.
        .current_dir(rampant_core::os::home_dir().unwrap_or_else(|| paths.data_dir.clone()))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    rampant_core::os::detach(&mut command);
    #[cfg(unix)]
    let started = rampant_core::spawn::spawn(&mut command);
    #[cfg(windows)]
    let started = rampant_core::spawn::detached(&mut command);
    let mut child = started.with_context(|| format!("start {}", app.display()))?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if app_instance::running(paths) {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            // It found another app starting at the same time, and showed it.
            if status.success() {
                return Ok(());
            }
            let output = std::fs::read_to_string(&log_path).unwrap_or_default();
            bail!("rampant-app exited with {status}\n{}", output.trim_end());
        }
        if Instant::now() > deadline {
            bail!(
                "rampant-app didn't start in {}s; its output is in {}",
                START_TIMEOUT.as_secs(),
                log_path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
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
