use super::*;
use rampant_core::{
    daemon::rampantd_bin,
    os::{binary, home_dir},
};
use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    {
        if rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_err() {
            return false;
        }
    }
    meta.is_file()
}

fn find_path(name: &Path) -> Option<PathBuf> {
    find_in(&env::var_os("PATH")?, name)
}

fn find_in(path: &OsStr, name: &Path) -> Option<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|p| executable(p))
}

/// The `PATH` the CLI and tool checks search.
#[derive(Clone, Debug)]
pub enum Search {
    /// The `PATH` rampantd gives its terminals, agents and popups.
    Daemon(OsString),
    /// This process's `PATH`, when the daemon's is unknown.
    Process(Option<OsString>),
}

impl Search {
    pub fn daemon(path: Option<String>) -> Self {
        match path {
            Some(path) => Self::Daemon(path.into()),
            None => Self::Process(env::var_os("PATH")),
        }
    }
    fn find(&self, name: &str) -> Option<PathBuf> {
        let path = match self {
            Self::Daemon(path) => path,
            Self::Process(path) => path.as_ref()?,
        };
        find_in(path, Path::new(&binary(name)))
    }
    fn found(&self) -> &'static str {
        match self {
            Self::Daemon(_) => "Found on the daemon PATH",
            Self::Process(_) => "Found on this process PATH",
        }
    }
    fn missing(&self) -> &'static str {
        match self {
            Self::Daemon(_) => "Missing from the daemon PATH",
            Self::Process(_) => "Missing from this process PATH",
        }
    }
    fn evidence(&self) -> &'static str {
        match self {
            Self::Daemon(_) => "Only command presence was checked.",
            Self::Process(_) => {
                "The daemon did not report its PATH, so this process PATH was checked. \
                 Terminals and agents may have a different PATH. Only command presence was checked."
            }
        }
    }
}

/// The terminal UI beside `caller`, where `rampant` looks first, or on
/// `PATH`, where it looks next.
pub(super) fn tui_installation(caller: Option<&Path>) -> Vec<Finding> {
    let name = PathBuf::from(binary("rampant-tui"));
    let beside = caller
        .map(|c| c.with_file_name(&name))
        .filter(|p| executable(p));
    vec![match beside.or_else(|| find_path(&name)) {
        Some(tui) => row(Installation, "tui", "Terminal UI", Pass, "Executable found")
            .evidence(tui.display()),
        None => row(
            Installation,
            "tui",
            "Terminal UI",
            Warning,
            "No executable beside caller or on PATH",
        )
        .reason(Reason::Missing)
        .help(
            "`rampant` can't start the terminal UI.",
            "Install rampant-tui next to rampant, or on PATH.",
            Action::Recheck,
        ),
    }]
}

pub fn tui() -> Vec<Finding> {
    let caller = rampant_core::executable()
        .and_then(rampant_core::os::canonicalize)
        .ok();
    tui_installation(caller.as_deref())
}

pub fn build(label: &'static str) -> Finding {
    row(
        Installation,
        "build",
        label,
        Pass,
        env!("CARGO_PKG_VERSION"),
    )
    .evidence(format!("{} · {}", rampant_build::BUILD_ID, env::consts::OS))
}

pub fn cli(search: &Search) -> Vec<Finding> {
    vec![
        match search.find("rampant") {
            Some(path) => row(Installation, "cli", "CLI on PATH", Pass, search.found())
                .detail(format!("{} · version unchecked", path.display())),
            None => row(
                Installation,
                "cli",
                "CLI on PATH",
                Warning,
                search.missing(),
            )
            .reason(Reason::Missing)
            .help(
                "Shell commands may need the full path.",
                "Add the Rampant bin directory to your shell PATH.",
                Action::Recheck,
            ),
        }
        .evidence(search.evidence()),
    ]
}

pub fn daemon_executable() -> Vec<Finding> {
    vec![
        match rampantd_bin().map_err(|e| e.to_string()).and_then(|p| {
            if p.parent() == Some(Path::new("")) {
                find_path(&p).ok_or_else(|| p.display().to_string())
            } else if executable(&p) {
                Ok(p)
            } else {
                Err(p.display().to_string())
            }
        }) {
            Ok(p) => row(Installation, "rampantd", "Daemon executable", Pass, "Found")
                .detail(p.display()),
            Err(e) => row(
                Installation,
                "rampantd",
                "Daemon executable",
                Error,
                "Missing or not executable",
            )
            .evidence(e)
            .reason(Reason::Missing)
            .help(
                "Rampant may be unable to start its daemon.",
                "Check RAMPANTD_BIN or reinstall Rampant with its matching rampantd.",
                Action::Recheck,
            ),
        },
    ]
}

pub const TOOLS: &[(&str, Severity, &str, &str)] = &[
    (
        "git",
        Error,
        "Git worktrees require git.",
        "Install git and check the daemon PATH.",
    ),
    (
        "gh",
        Warning,
        "GitHub pull request status may be unavailable.",
        "Install gh on the daemon PATH for GitHub integration.",
    ),
    (
        "fd",
        Warning,
        "The bundled file picker needs fd.",
        "Install fd or fdfind on the daemon PATH.",
    ),
    (
        "fzf",
        Warning,
        "The bundled file picker needs fzf.",
        "Install fzf with --freeze-right support on the daemon PATH.",
    ),
];

pub fn tool(index: usize, search: &Search) -> Vec<Finding> {
    let (name, severity, effect, fix) = TOOLS[index];
    let found = search.find(name).or_else(|| {
        if name == "fd" {
            search.find("fdfind")
        } else {
            None
        }
    });
    vec![
        match found {
            Some(p) => row(Tools, name, name, Pass, search.found()).detail(p.display()),
            None => row(Tools, name, name, severity, search.missing())
                .reason(Reason::Missing)
                .help(effect, fix, Action::Recheck),
        }
        .evidence(search.evidence()),
    ]
}

pub fn config(paths: &ChannelPaths) -> Vec<Finding> {
    config_at(paths, rampant_config::path_from_process(), &[])
}

pub(super) fn config_at(
    paths: &ChannelPaths,
    path: Option<PathBuf>,
    reported: &[rampant_config::Diagnostic],
) -> Vec<Finding> {
    let (Some(home), Some(path)) = (home_dir(), path) else {
        return vec![
            row(
                Configuration,
                "config",
                "Caller config",
                Error,
                "Home unavailable",
            )
            .reason(Reason::Unavailable)
            .help(
                "Cannot locate config.yaml.",
                "Check the home directory environment.",
                Action::Recheck,
            ),
        ];
    };
    use std::io::{ErrorKind, Read};
    let failure = |value| {
        vec![
            row(Configuration, "config", "Caller config", Error, value)
                .reason(Reason::Invalid)
                .help(
                    "Settings could not be validated.",
                    "Check RAMPANT_CONFIG, file size and read permissions.",
                    Action::Recheck,
                ),
        ]
    };
    const MAX_BYTES: u64 = 1024 * 1024;
    let mut text = String::new();
    let absent = match path.metadata() {
        Ok(meta) if !meta.is_file() => return failure("Expected a regular file"),
        Ok(meta) if meta.len() > MAX_BYTES => return failure("File exceeds 1 MiB check limit"),
        Ok(_) => {
            let Ok(file) = std::fs::File::open(&path) else {
                return failure("Cannot open file");
            };
            if file.take(MAX_BYTES + 1).read_to_string(&mut text).is_err() {
                return failure("Cannot read UTF-8 file");
            }
            if text.len() as u64 > MAX_BYTES {
                return failure("File exceeds 1 MiB check limit");
            }
            false
        }
        Err(e) if e.kind() == ErrorKind::NotFound => true,
        Err(_) => return failure("Cannot inspect file"),
    };
    if !rampant_config::within_diagnostic_limits(&text) {
        return vec![
            row(
                Configuration,
                "config",
                "Caller config",
                Warning,
                "YAML exceeds check limits",
            )
            .reason(Reason::Unavailable)
            .help(
                "Validation skipped.",
                "Check YAML nesting and alias expansion.",
                Action::Recheck,
            ),
        ];
    }
    let themes = rampant_config::themes::read(&path, &[]);
    let parsed = rampant_config::parse_with_themes(&text, paths.channel.as_str(), &home, themes);
    let mut rows = vec![
        if parsed.config.is_none() {
            row(
                Configuration,
                "config",
                "Caller config",
                Info,
                "Not applied · see validation",
            )
        } else if absent {
            row(
                Configuration,
                "config",
                "Caller config",
                Info,
                "No file · defaults",
            )
        } else {
            row(Configuration, "config", "Caller config", Pass, "Read")
        }
        .evidence(path.display()),
    ];
    if parsed.diagnostics.is_empty() {
        rows.push(row(
            Configuration,
            "validation",
            "Caller validation",
            Pass,
            "No diagnostics",
        ))
    }
    let mut occurrences = std::collections::BTreeMap::new();
    for d in parsed.diagnostics {
        // The last-read finding already explains this exact problem.
        if reported.contains(&d) {
            continue;
        }
        let error = d.severity == rampant_config::Severity::Error;
        let r = row(
            Configuration,
            "validation",
            "Caller validation",
            if error { Error } else { Warning },
            if error {
                "Configuration error"
            } else {
                "Configuration warning"
            },
        )
        .reason(Reason::Invalid)
        .help(
            if error {
                "The file or affected setting cannot be applied."
            } else {
                "Settings may be ignored or use fallback values."
            },
            "Review the highlighted setting in config.yaml and recheck.",
            Action::OpenConfig,
        );
        rows.push(r.diagnostic(&d, &mut occurrences));
    }
    if let Some(c) = parsed.config {
        rows.push(
            row(
                Configuration,
                "defined",
                "Caller profiles",
                Pass,
                if c.profiles.is_some() {
                    "Defined"
                } else {
                    "Implicit default"
                },
            )
            .count(rampant_config::profile_ids(c.profiles.as_deref()).len()),
        );
    }
    rows
}

pub fn notifications(paths: &ChannelPaths) -> Vec<Finding> {
    let enabled = paths.data_dir.join("app-banners-enabled").try_exists();
    let rows = vec![match enabled {
        Ok(true) => row(Notifications, "banners", "Banner opt-in", Pass, "On"),
        Ok(false) => row(Notifications, "banners", "Banner opt-in", Info, "Off")
            .reason(Reason::Disabled)
            .help(
                "Desktop banners are off. Requests still appear in Rampant.",
                "Turn them on in Settings > Notifications or the command palette if wanted.",
                Action::Recheck,
            ),
        Err(ref e) => row(
            Notifications,
            "banners",
            "Banner opt-in",
            Warning,
            "Cannot read preference",
        )
        .reason(Reason::Unavailable)
        .evidence(e)
        .help(
            "Banner opt-in is unknown.",
            "Check access to the channel data directory.",
            Action::Recheck,
        ),
    }];
    rows
}

#[cfg(target_os = "macos")]
pub fn launch(paths: &ChannelPaths) -> Vec<Finding> {
    let Some(home) = home_dir() else {
        return vec![
            row(
                Installation,
                "launch",
                "LaunchAgent",
                Skipped,
                "No home directory",
            )
            .reason(Reason::Unavailable),
        ];
    };
    let plist = home.join("Library/LaunchAgents").join(format!(
        "{}.plist",
        rampant_core::daemon::launch_agent_label(paths)
    ));
    vec![match plist.try_exists() {
        Ok(true) => row(
            Installation,
            "launch",
            "LaunchAgent",
            Info,
            "Plist present · load state unchecked",
        )
        .detail(plist.display()),
        Ok(false) => row(
            Installation,
            "launch",
            "LaunchAgent",
            Info,
            "Optional · no plist",
        )
        .reason(Reason::Missing)
        .help(
            "The daemon can start when Rampant opens.",
            "For login startup use rampant ctl launch-agent install.",
            Action::Recheck,
        ),
        Err(e) => row(
            Installation,
            "launch",
            "LaunchAgent",
            Skipped,
            "Cannot inspect plist",
        )
        .reason(Reason::Unavailable)
        .evidence(e),
    }]
}

/// The size of the agent instruction files (`CLAUDE.md`, `AGENTS.md` and
/// their imports) an agent started in the current directory reads, against
/// the caller config's `agents.instruction_lines`.
pub fn instructions(paths: &ChannelPaths) -> Vec<Finding> {
    let home = home_dir();
    let limit = (rampant_config::path_from_process())
        .zip(home.as_deref())
        .and_then(|(path, home)| rampant_config::load(&path, paths.channel.as_str(), home).config)
        .map_or(rampant_config::instructions::DEFAULT_LINES, |c| {
            c.agents.instruction_lines
        });
    let Ok(dir) = env::current_dir() else {
        return vec![
            row(
                Harnesses,
                "instructions",
                "Agent instructions",
                Skipped,
                "No current directory",
            )
            .reason(Reason::Unavailable),
        ];
    };
    vec![instructions_row(&dir, home.as_deref(), limit)]
}

pub(super) fn instructions_row(dir: &Path, home: Option<&Path>, limit: u32) -> Finding {
    use rampant_config::instructions::{default_user_dir, measure};
    use rampant_protocol::Harness;
    let measure = [Harness::Claude, Harness::Pi]
        .into_iter()
        .map(|h| {
            let user = home.map(|d| default_user_dir(h, d));
            measure(h, dir, user.as_deref(), home)
        })
        .max_by_key(|m| m.project_lines())
        .unwrap_or_default();
    let label = "Agent instructions";
    let mut finding = match measure.over(limit) {
        true => row(Harnesses, "instructions", label, Warning, "Long")
            .help(
                "Every session pays for long instruction files in tokens.",
                "Shorten CLAUDE.md or AGENTS.md: move checkable rules into checks and deeper guidance into skills, or raise agents.instruction_lines.",
                Action::Recheck,
            ),
        false => row(Harnesses, "instructions", label, Pass, "Within limit"),
    };
    finding = finding.detail(format!(
        "{} (limit {})",
        measure.summary(),
        match limit {
            0 => "off".to_owned(),
            n => n.to_string(),
        }
    ));
    for f in &measure.files {
        finding = finding.evidence(format!("{}: {} lines", f.path.display(), f.lines));
    }
    finding
}
