//! Which installed browser rampantd drives: `RAMPANT_BROWSER` if set, else
//! the first Chrome, Chromium or Edge found where installers put them, on
//! `PATH`, or among the browsers Playwright and Puppeteer download.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The variable that names the browser's executable.
pub const VAR: &str = "RAMPANT_BROWSER";

/// Where to look, as read from the environment once.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// `RAMPANT_BROWSER`, if set and not empty.
    pub chosen: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub path: Option<OsString>,
}

impl Places {
    pub fn from_env() -> Self {
        Self {
            chosen: std::env::var_os(VAR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            home: std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            path: std::env::var_os("PATH"),
        }
    }
}

/// The browser's executable, or what to tell the agent when there is none.
pub fn browser(places: &Places) -> Result<PathBuf, String> {
    if let Some(chosen) = &places.chosen {
        return if runnable(chosen) {
            Ok(chosen.clone())
        } else {
            Err(format!(
                "{VAR} is set to {}, which isn't an executable file. Set it to a Chrome, Chromium \
                 or Edge executable, or unset it to have rampant look for one.",
                chosen.display()
            ))
        };
    }
    candidates(places)
        .into_iter()
        .find(|path| runnable(path))
        .ok_or_else(missing)
}

/// What an agent is told when no browser is installed.
pub fn missing() -> String {
    let install = if cfg!(target_os = "macos") {
        "install Google Chrome (or Chromium, Edge or Brave)"
    } else {
        "install Google Chrome or Chromium (such as `google-chrome-stable` or `chromium`)"
    };
    format!(
        "rampant's headless browser, which `rampant browser` commands use, needs Chrome, \
         Chromium or Edge, and none is installed. Ask the user to {install}, or to run `npx \
         @puppeteer/browsers install chrome-headless-shell@stable` and set {VAR} to the \
         executable it prints in the environment rampantd starts with. Meanwhile, test the page \
         another way, such as with curl."
    )
}

/// Every place a browser may be, best first: what installers put in fixed
/// places, then what `PATH` has, then downloaded test builds.
pub fn candidates(places: &Places) -> Vec<PathBuf> {
    let mut found = installed(places.home.as_deref());
    found.extend(on_path(places.path.as_deref()));
    if let Some(home) = &places.home {
        found.extend(downloaded(home));
    }
    found
}

#[cfg(target_os = "macos")]
fn installed(home: Option<&Path>) -> Vec<PathBuf> {
    const APPS: [(&str, &str); 6] = [
        ("Google Chrome.app", "Google Chrome"),
        ("Chromium.app", "Chromium"),
        ("Microsoft Edge.app", "Microsoft Edge"),
        ("Brave Browser.app", "Brave Browser"),
        ("Google Chrome Beta.app", "Google Chrome Beta"),
        ("Google Chrome Canary.app", "Google Chrome Canary"),
    ];
    let mut roots = vec![PathBuf::from("/Applications")];
    roots.extend(home.map(|home| home.join("Applications")));
    APPS.iter()
        .flat_map(|(app, exe)| {
            roots
                .iter()
                .map(move |root| root.join(app).join("Contents/MacOS").join(exe))
        })
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn installed(_: Option<&Path>) -> Vec<PathBuf> {
    [
        "/opt/google/chrome/chrome",
        "/opt/google/chrome-beta/chrome",
        "/usr/lib/chromium/chromium",
        "/usr/lib/chromium-browser/chromium-browser",
        "/opt/microsoft/msedge/msedge",
        "/opt/brave.com/brave/brave",
        "/snap/bin/chromium",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect()
}

#[cfg(windows)]
fn installed(_: Option<&Path>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for var in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        let Some(root) = std::env::var_os(var).map(PathBuf::from) else {
            continue;
        };
        found.push(root.join(r"Google\Chrome\Application\chrome.exe"));
        found.push(root.join(r"Microsoft\Edge\Application\msedge.exe"));
        found.push(root.join(r"Chromium\Application\chrome.exe"));
    }
    found
}

/// The names a browser goes by on `PATH`.
const NAMES: [&str; 9] = [
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "chrome",
    "microsoft-edge-stable",
    "microsoft-edge",
    "brave-browser",
    "chrome-headless-shell",
];

fn on_path(path: Option<&OsStr>) -> Vec<PathBuf> {
    let Some(path) = path else {
        return Vec::new();
    };
    let dirs: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .collect();
    NAMES
        .iter()
        .flat_map(|name| {
            let name = if cfg!(windows) {
                format!("{name}.exe")
            } else {
                (*name).to_owned()
            };
            dirs.iter()
                .map(move |dir| dir.join(&name))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The browsers Playwright and Puppeteer download for their tests, newest
/// first, headless shells before full browsers.
fn downloaded(home: &Path) -> Vec<PathBuf> {
    let caches = if cfg!(target_os = "macos") {
        vec![home.join("Library/Caches/ms-playwright")]
    } else if cfg!(windows) {
        vec![home.join(r"AppData\Local\ms-playwright")]
    } else {
        vec![home.join(".cache/ms-playwright")]
    };
    let puppeteer = home.join(".cache/puppeteer");
    let mut shells = Vec::new();
    let mut full = Vec::new();
    for cache in caches {
        for dir in newest(&cache, "chromium_headless_shell-") {
            shells.extend(executables(&dir));
        }
        for dir in newest(&cache, "chromium-") {
            full.extend(executables(&dir));
        }
    }
    for dir in newest(&puppeteer.join("chrome-headless-shell"), "") {
        shells.extend(executables(&dir));
    }
    for dir in newest(&puppeteer.join("chrome"), "") {
        full.extend(executables(&dir));
    }
    shells.extend(full);
    shells
}

/// The directories in `root` whose names start with `prefix`, the highest
/// version first.
fn newest(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<(Vec<u64>, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let rest = name.strip_prefix(prefix)?;
            let version = rest
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse().ok())
                .collect();
            Some((version, entry.path()))
        })
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    dirs.into_iter().map(|(_, dir)| dir).collect()
}

/// The browser executables one level down in a downloaded build's folder,
/// as `chrome-headless-shell-mac-arm64/chrome-headless-shell` or
/// `chrome-linux64/chrome`.
fn executables(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let inner = entry.path();
        for name in [
            "chrome-headless-shell",
            "chrome-headless-shell.exe",
            "chrome",
            "chrome.exe",
            "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
            "Chromium.app/Contents/MacOS/Chromium",
        ] {
            found.push(inner.join(name));
        }
    }
    found.sort();
    found
}

fn runnable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Whether `path` is a headless shell, which is headless without being told
/// and needs none of a full browser's flags for it.
pub fn is_shell(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.starts_with("chrome-headless-shell"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executable(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn the_chosen_browser_wins_or_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let chosen = dir.path().join("my-chrome");
        let places = Places {
            chosen: Some(chosen.clone()),
            ..Default::default()
        };
        let refused = browser(&places).unwrap_err();
        assert!(
            refused.contains(VAR) && refused.contains("my-chrome"),
            "{refused}"
        );
        executable(&chosen);
        assert_eq!(browser(&places).unwrap(), chosen);
    }

    #[cfg(unix)]
    #[test]
    fn path_names_are_tried_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        executable(&b.join("chromium"));
        executable(&a.join("chrome-headless-shell"));
        // Not executable, so passed over.
        std::fs::write(a.join("google-chrome"), "").unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        let found = on_path(Some(&path));
        let first = found.into_iter().find(|p| runnable(p)).unwrap();
        assert_eq!(first, b.join("chromium"));
    }

    #[test]
    fn downloaded_builds_newest_shell_first() {
        let home = tempfile::tempdir().unwrap();
        let cache = if cfg!(target_os = "macos") {
            home.path().join("Library/Caches/ms-playwright")
        } else if cfg!(windows) {
            home.path().join(r"AppData\Local\ms-playwright")
        } else {
            home.path().join(".cache/ms-playwright")
        };
        let old =
            cache.join("chromium_headless_shell-999/chrome-headless-shell-x/chrome-headless-shell");
        let new = cache
            .join("chromium_headless_shell-1228/chrome-headless-shell-x/chrome-headless-shell");
        let full = cache.join("chromium-1300/chrome-linux64/chrome");
        let pup = home
            .path()
            .join(".cache/puppeteer/chrome-headless-shell/linux-131.0.1/chrome-headless-shell-linux64/chrome-headless-shell");
        for path in [&old, &new, &full, &pup] {
            executable(path);
        }
        let found: Vec<_> = downloaded(home.path())
            .into_iter()
            .filter(|p| runnable(p))
            .collect();
        assert_eq!(found, [new, old, pup, full]);
        assert!(is_shell(&found[0]) && !is_shell(&found[3]));
    }

    #[test]
    fn a_missing_browser_says_what_to_install() {
        let places = Places {
            home: Some(PathBuf::from("/nonexistent-home")),
            path: Some(OsString::new()),
            ..Default::default()
        };
        if candidates(&places).iter().any(|p| runnable(p)) {
            return eprintln!("skipped: this machine has a browser installed");
        }
        let told = browser(&places).unwrap_err();
        assert!(told.contains("Chrome") && told.contains(VAR), "{told}");
    }
}
