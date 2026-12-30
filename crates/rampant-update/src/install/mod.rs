//! Where an update goes and how it gets there.
//!
//! An installation updates itself only in the layouts rampant installs: on
//! macOS a tree `install.sh` made, on Linux a tree `install-linux` made, on
//! Windows the tree `install.ps1` made. Anything else, a Homebrew
//! installation included, gets [`NotUpdatable`], whose message says what to
//! do instead.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

/// The file the updater writes into each directory it creates beside an
/// installation, so cleanup removes only those.
pub(crate) const OWNER_MARKER: &str = ".rampant-update-owner";
pub(crate) const OWNER_TEXT: &str = "made by rampant's updater; safe to delete\n";

/// Whether `dir` is a real directory, not a link, that the updater made:
/// its marker file is there with the updater's text.
pub(crate) fn made_by_updater(dir: &Path) -> bool {
    use std::fs;
    let real_dir = fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    let marker = dir.join(OWNER_MARKER);
    real_dir
        && fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file())
        && fs::read_to_string(&marker).is_ok_and(|text| text == OWNER_TEXT)
}

/// Marks `dir`, a directory the updater just made, as its own.
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn mark(dir: &Path) -> std::io::Result<()> {
    std::fs::write(dir.join(OWNER_MARKER), OWNER_TEXT)
}

/// Checks the release archive at `archive` for this platform as an
/// install does before it changes anything: extracts it into a private
/// directory, then verifies the tree it holds is `version`: whole, and
/// every binary printing that version. The release workflows run it on the
/// archives they publish.
pub fn verify_archive(archive: &Path, version: &semver::Version) -> Result<()> {
    let staging = tempfile::tempdir().map_err(Error::io("create a staging directory"))?;
    let file = std::fs::File::open(archive).map_err(Error::at("open", archive))?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    #[cfg(windows)]
    {
        let root =
            crate::archive::extract_from(file, staging.path(), windows::ARCHIVE_ROOT, &cancel)?;
        windows::verify_tree(&root, version)
    }
    #[cfg(target_os = "macos")]
    {
        let root =
            crate::archive::extract_from(file, staging.path(), macos::ARCHIVE_ROOT, &cancel)?;
        macos::verify_tree(&root, version)
    }
    #[cfg(target_os = "linux")]
    {
        let root =
            crate::archive::extract_from(file, staging.path(), linux::ARCHIVE_ROOT, &cancel)?;
        linux::verify_tree(&root, version, &linux::BINARIES)
    }
}

/// Checks a Linux headless release archive as [`verify_archive`] checks the
/// full one: its `SHA256SUMS` and the `--version` of `rampant`, `rampantd`
/// and `rampant-shim`, and that it holds no terminal UI.
#[cfg(target_os = "linux")]
pub fn verify_headless_archive(archive: &Path, version: &semver::Version) -> Result<()> {
    let staging = tempfile::tempdir().map_err(Error::io("create a staging directory"))?;
    let file = std::fs::File::open(archive).map_err(Error::at("open", archive))?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let root = crate::archive::extract_from(file, staging.path(), linux::ARCHIVE_ROOT, &cancel)?;
    if root.join("rampant-tui").exists() {
        return Err(Error::Verification(
            "a headless archive holds rampant-tui".into(),
        ));
    }
    linux::verify_tree(&root, version, &linux::HEADLESS_BINARIES)
}

/// An installation that can update itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    #[cfg(windows)]
    WindowsTree { tree: PathBuf },
    /// A tree `install.sh` installed on macOS.
    MacTree { tree: PathBuf },
    /// A tree `install-linux` installed, with the options that installed
    /// it. `data_home` is the `XDG_DATA_HOME` of a tree installed with the
    /// desktop app, whose entry and icons an update removes.
    LinuxTree {
        tree: PathBuf,
        channel: String,
        dest: PathBuf,
        bin_dir: PathBuf,
        data_home: Option<PathBuf>,
    },
}

impl Target {
    /// The installation running this process.
    pub fn running() -> Result<Self, NotUpdatable> {
        let exe = rampant_core::executable().map_err(|e| NotUpdatable::UnknownLayout {
            path: PathBuf::new(),
            reason: format!("cannot locate this executable: {e}"),
        })?;
        Self::of_executable(&exe)
    }

    /// The installation `exe` belongs to.
    pub fn of_executable(exe: &Path) -> Result<Self, NotUpdatable> {
        #[cfg(target_os = "macos")]
        return macos::target(exe);
        #[cfg(target_os = "linux")]
        return linux::target(exe);
        #[cfg(windows)]
        return windows::target(exe);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        Err(NotUpdatable::UnknownLayout {
            path: exe.to_owned(),
            reason: "self-update unsupported on this platform".into(),
        })
    }

    /// The installation's own path, its tree.
    pub fn path(&self) -> &Path {
        match self {
            Self::MacTree { tree } => tree,
            Self::LinuxTree { tree, .. } => tree,
            #[cfg(windows)]
            Self::WindowsTree { tree } => tree,
        }
    }

    /// The installed `rampant` CLI.
    pub fn cli(&self) -> PathBuf {
        match self {
            Self::MacTree { tree } | Self::LinuxTree { tree, .. } => tree.join("rampant"),
            #[cfg(windows)]
            Self::WindowsTree { tree } => tree.join("rampant.exe"),
        }
    }
}

/// Why this installation can't update itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotUpdatable {
    /// Not in an installed layout: a cargo build, say.
    SourceBuild { exe: PathBuf },
    /// Installed by Homebrew, which updates it.
    Homebrew { exe: PathBuf },
    /// A macOS bundle of another channel than stable, or another app.
    OtherBundle { bundle: PathBuf, reason: String },
    /// Something that looks installed but that the updater can't vouch
    /// for: a translocated or read-only bundle, a modified Linux tree.
    UnknownLayout { path: PathBuf, reason: String },
}

impl fmt::Display for NotUpdatable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceBuild { exe } => write!(
                f,
                "{} isn't an installed rampant; update a source checkout with \
                 `git pull` and `just install`",
                exe.display()
            ),
            Self::Homebrew { exe } => write!(
                f,
                "{} was installed with Homebrew; update it with `brew upgrade rampant`",
                exe.display()
            ),
            Self::OtherBundle { bundle, reason } => write!(
                f,
                "{} can't update itself ({reason}); install the release archive \
                 by hand, or update from a checkout with `just install`",
                bundle.display()
            ),
            Self::UnknownLayout { path, reason } => write!(
                f,
                "{} can't update itself ({reason}); install the release archive by hand",
                path.display()
            ),
        }
    }
}

/// Why `exe`, outside any installation the updater knows, can't update
/// itself: a Homebrew keg's, whose path has a `Cellar` directory, or a
/// build's.
#[cfg(unix)]
pub(crate) fn not_installed(exe: &Path) -> NotUpdatable {
    let resolved = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_owned());
    if resolved.components().any(|c| c.as_os_str() == "Cellar") {
        NotUpdatable::Homebrew {
            exe: exe.to_owned(),
        }
    } else {
        NotUpdatable::SourceBuild {
            exe: exe.to_owned(),
        }
    }
}

/// The version the tree's `rampant --version` prints.
#[cfg(unix)]
pub(crate) fn installed_version(tree: &Path) -> Option<semver::Version> {
    let out = crate::verify::probe_output(&tree.join("rampant")).ok()?;
    crate::version::parse_version(out.strip_prefix("rampant ")?)
}

/// Fails unless `SHA256SUMS` in `root` lists every other file there, as
/// `./NAME`, with its hash.
#[cfg(unix)]
pub(crate) fn check_sums(root: &Path) -> Result<()> {
    use sha2::{Digest as _, Sha256};
    use std::collections::BTreeMap;
    use std::fs;
    let bad = |why: String| Error::Verification(format!("release SHA256SUMS: {why}"));
    let sums = fs::read_to_string(root.join("SHA256SUMS")).map_err(|e| bad(e.to_string()))?;
    let mut listed = BTreeMap::new();
    for line in sums.lines() {
        let (hash, name) = line
            .split_once("  ")
            .ok_or_else(|| bad(format!("invalid line {line:?}")))?;
        let name = name.strip_prefix("./").unwrap_or(name);
        if name.contains('/') || listed.insert(name.to_owned(), hash.to_owned()).is_some() {
            return Err(bad(format!("invalid entry {name:?}")));
        }
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(root).map_err(Error::at("read", root))? {
        let entry = entry.map_err(Error::at("read", root))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != "SHA256SUMS" {
            files.push(name);
        }
    }
    files.sort();
    if files != listed.keys().cloned().collect::<Vec<_>>() {
        return Err(bad(format!(
            "lists {:?}, the archive has {files:?}",
            listed.keys()
        )));
    }
    for (name, hash) in &listed {
        let path = root.join(name);
        let bytes = fs::read(&path).map_err(Error::at("read", &path))?;
        if crate::manifest::hex(&Sha256::digest(&bytes)) != *hash {
            return Err(bad(format!("{name} doesn't match")));
        }
    }
    Ok(())
}

/// An installed update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub target: Target,
    /// The installation already had this release or a newer one, so
    /// nothing changed.
    pub already: bool,
}

impl Installed {
    /// Has the installed build's `rampant ctl upgrade` replace a rampantd of an
    /// older build, waiting until the new one serves; with `start`, also
    /// starts one if none runs. Shims keep running. Returns its output.
    pub fn handover(&self, start: bool) -> Result<String> {
        handover(&self.target.cli(), start)
    }
}

/// Runs `cli ctl upgrade [--start]`, the new build replacing rampantd. The
/// installation has changed by then, so a failure is
/// [`Error::AfterSwap`].
pub fn handover(cli: &Path, start: bool) -> Result<String> {
    let mut command = Command::new(cli);
    command.args(["ctl", "upgrade"]);
    if start {
        command.arg("--start");
    }
    // These name the running build's binaries, not the installed ones.
    for var in [
        "RAMPANTD_BIN",
        "RAMPANT_SHIM_BIN",
        "RAMPANT_DEVICE_SHIM_BIN",
        "RAMPANT_CLI_BIN",
    ] {
        command.env_remove(var);
    }
    let output = rampant_core::spawn::output(&mut command)
        .map_err(|e| Error::AfterSwap(format!("cannot run {}: {e}", cli.display())))?;
    if !output.status.success() {
        return Err(Error::AfterSwap(format!(
            "restarting rampantd failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use sha2::{Digest as _, Sha256};

    use super::*;
    use crate::manifest::hex;

    #[test]
    fn sums_must_cover_every_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a"), "a").unwrap();
        fs::write(root.join("b"), "b").unwrap();
        let sum = |s: &str| hex(&Sha256::digest(s.as_bytes()));
        let write = |text: String| fs::write(root.join("SHA256SUMS"), text).unwrap();
        write(format!("{}  ./a\n{}  ./b\n", sum("a"), sum("b")));
        check_sums(root).unwrap();
        write(format!("{}  ./a\n", sum("a")));
        assert!(check_sums(root).is_err(), "unlisted file");
        write(format!("{}  ./a\n{}  ./b\n", sum("a"), sum("c")));
        assert!(check_sums(root).is_err(), "wrong hash");
        write(format!(
            "{}  ./a\n{}  ./b\n{}  ./c\n",
            sum("a"),
            sum("b"),
            sum("c")
        ));
        assert!(check_sums(root).is_err(), "missing file");
    }

    #[test]
    fn a_homebrew_keg_updates_with_brew() {
        let dir = tempfile::tempdir().unwrap();
        let keg = dir.path().join("Cellar/rampant/0.4.0/bin");
        fs::create_dir_all(&keg).unwrap();
        fs::write(keg.join("rampant"), "").unwrap();
        let why = not_installed(&keg.join("rampant"));
        assert!(matches!(why, NotUpdatable::Homebrew { .. }), "{why:?}");
        assert!(why.to_string().contains("brew upgrade rampant"), "{why}");
        assert!(matches!(
            not_installed(&dir.path().join("target/release/rampant")),
            NotUpdatable::SourceBuild { .. }
        ));
    }
}
