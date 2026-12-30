//! Replacing an installed macOS tree with a release's.
//!
//! `install.sh` installs the release's binaries into a tree, by default
//! `~/.local/lib/rampant` (`rampant-<channel>` for another channel), with
//! the tree's channel in `.rampant-channel` and the CLI link it made in
//! `.rampant-links`, as `scripts/install-linux` does on Linux. A Homebrew
//! installation has neither and updates with `brew upgrade`.
//!
//! The release is extracted beside the tree, in a locked
//! `.rampant-update-XXXXXX` directory on the same volume, and checked: its
//! `SHA256SUMS` lists every file, and each binary's `--version` prints the
//! release version. Its own integrity comes from the signed manifest, which
//! gives the archive's SHA-256. The tree's markers are copied in, then one
//! `renamex_np(RENAME_SWAP)` exchanges it with the installed tree, so the
//! path is never missing and running processes keep their files. The
//! previous tree moves to `.rampant-update-previous/`, deleted once the new
//! build runs ([`crate::cleanup`]). The CLI link and the LaunchAgent name
//! the tree's path, so they follow the swap.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::{Installed, NotUpdatable, Target, made_by_updater, mark};
use crate::archive;
use crate::error::{Error, Result};
use crate::manifest::Manifest;
use crate::state::StateDir;

/// The tree directory in a release archive.
pub const ARCHIVE_ROOT: &str = "rampant-macos";
const STAGING_PREFIX: &str = ".rampant-update-";
/// Where the tree an update replaced waits to be deleted.
pub const PREVIOUS_DIR: &str = ".rampant-update-previous";
/// The binaries in a release tree whose `--version` must match.
pub(crate) const BINARIES: [&str; 5] = [
    "rampant",
    "rampantd",
    "rampant-shim",
    "rampant-tui",
    "rampant-device-shim",
];
/// The installation's own files, which an update keeps.
const MARKERS: [&str; 2] = [".rampant-channel", ".rampant-links"];
/// The release's list of its files, which the installed tree doesn't keep.
const SUMS: &str = "SHA256SUMS";
/// A staging directory this old that nobody holds was left by a process
/// that exited mid-install.
const STAGING_GRACE: Duration = Duration::from_secs(60);

/// The tree `exe` runs from, if it may update itself. A link to the
/// executable, as `~/.local/bin/rampant` is, is followed; the directories
/// above the tree are resolved, but not the tree itself, so a linked tree
/// is refused rather than replaced by the swap.
pub fn target(exe: &Path) -> Result<Target, NotUpdatable> {
    let source = || super::not_installed(exe);
    let exe = follow_links(exe).ok_or_else(source)?;
    let tree = exe.parent().ok_or_else(source)?;
    if MARKERS
        .iter()
        .all(|m| fs::symlink_metadata(tree.join(m)).is_err())
    {
        return Err(super::not_installed(&exe));
    }
    let parent = tree
        .parent()
        .and_then(|p| fs::canonicalize(p).ok())
        .ok_or_else(source)?;
    let tree = parent.join(tree.file_name().ok_or_else(source)?);
    check_tree(&tree).map_err(|reason| NotUpdatable::UnknownLayout {
        path: tree.clone(),
        reason,
    })?;
    Ok(Target::MacTree { tree })
}

/// `path` with its own symbolic links followed, but none of its
/// directories'; `None` if it doesn't exist or links in a loop.
fn follow_links(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_owned();
    for _ in 0..40 {
        if !fs::symlink_metadata(&path).ok()?.is_symlink() {
            return Some(path);
        }
        let target = fs::read_link(&path).ok()?;
        path = path.parent()?.join(target);
    }
    None
}

/// Fails unless `tree` is an installation `install.sh` made, in a
/// directory this user can write: a real directory named for the channel
/// its `.rampant-channel` gives, whose `.rampant-links` names the CLI link.
pub(crate) fn check_tree(tree: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(tree).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err("not a directory".into());
    }
    let read = |name: &str| -> Result<String, String> {
        let path = tree.join(name);
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("{name}: {e}"))?;
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        if !meta.is_file() || meta.uid() != uid {
            return Err(format!("{name} is not a file of yours"));
        }
        fs::read_to_string(&path).map_err(|e| format!("{name}: {e}"))
    };
    let channel = read(".rampant-channel")?;
    let channel = channel
        .strip_suffix('\n')
        .and_then(|c| rampant_core::channel::Channel::parse(c).ok())
        .ok_or("invalid .rampant-channel")?;
    let name = if channel.as_str() == "stable" {
        "rampant".to_owned()
    } else {
        format!("rampant-{channel}")
    };
    if tree.file_name().is_none_or(|n| *n != *name) {
        return Err(format!("the tree of channel {channel} is named {name}"));
    }
    let links: Vec<PathBuf> = serde_json::from_str(&read(".rampant-links")?)
        .map_err(|e| format!("invalid .rampant-links: {e}"))?;
    match links.as_slice() {
        [command] if command.is_absolute() && command.file_name().is_some_and(|n| *n == *name) => {}
        _ => return Err("invalid .rampant-links: expected the CLI link".into()),
    }
    let parent = tree.parent().ok_or("no parent directory")?;
    let c_parent = CString::new(parent.as_os_str().as_bytes()).map_err(|_| "an invalid path")?;
    // SAFETY: a NUL-terminated path that outlives the call.
    if unsafe { libc::access(c_parent.as_ptr(), libc::W_OK) } != 0 {
        return Err(format!("{} is not writable", parent.display()));
    }
    Ok(())
}

/// Installs the verified `archive` of `manifest`'s release over `tree`,
/// unless its `rampant` already is that version or newer.
pub(crate) fn install(
    tree: &Path,
    archive: fs::File,
    manifest: &Manifest,
    state: &StateDir,
    cancel: &AtomicBool,
) -> Result<Installed> {
    let target = Target::MacTree {
        tree: tree.to_owned(),
    };
    if super::installed_version(tree).is_some_and(|v| v >= manifest.version) {
        return Ok(Installed {
            target,
            already: true,
        });
    }
    check_tree(tree).map_err(|reason| {
        Error::NotUpdatable(NotUpdatable::UnknownLayout {
            path: tree.to_owned(),
            reason,
        })
    })?;
    let parent = tree.parent().expect("check_tree checked the parent");
    sweep_staging(parent);
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(Error::at("create a staging directory in", parent))?;
    let _held = lock_dir(staging.path()).map_err(Error::at("lock", staging.path()))?;
    mark(staging.path()).map_err(Error::at("mark", staging.path()))?;
    let staged = archive::extract_from(archive, staging.path(), ARCHIVE_ROOT, cancel)?;
    verify_tree(&staged, &manifest.version)?;
    fs::remove_file(staged.join(SUMS)).map_err(Error::at("remove", &staged.join(SUMS)))?;
    for marker in MARKERS {
        fs::copy(tree.join(marker), staged.join(marker))
            .map_err(Error::at("copy", &tree.join(marker)))?;
    }
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    rename_swap(&staged, tree)
        .map_err(|e| Error::Install(format!("cannot swap {} into place: {e}", tree.display())))?;
    // `staged` now holds the previous tree. Failing to keep it only
    // means deleting it with the staging directory now.
    if let Some(previous) = keep_previous(&staged, tree) {
        let _ = state.modify(|s| s.pending_cleanup = Some(previous));
    }
    Ok(Installed {
        target,
        already: false,
    })
}

/// Fails unless the extracted release tree at `root` is whole and is
/// `version`: its `SHA256SUMS` lists every file, and each of [`BINARIES`]
/// prints `version` for `--version`.
pub(crate) fn verify_tree(root: &Path, version: &semver::Version) -> Result<()> {
    super::check_sums(root)?;
    let version = version.to_string();
    for name in BINARIES {
        crate::verify::probe_version(&root.join(name), name, &version)?;
    }
    Ok(())
}

/// Exchanges `a` and `b` in one rename.
pub(crate) fn rename_swap(a: &Path, b: &Path) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: NUL-terminated paths that outlive the call.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Moves the previous tree at `old` to [`PREVIOUS_DIR`] beside `tree`,
/// replacing an older one the updater kept there, and returns that
/// directory. A [`PREVIOUS_DIR`] the updater didn't make stays, and
/// nothing is kept.
fn keep_previous(old: &Path, tree: &Path) -> Option<PathBuf> {
    let dir = tree.parent()?.join(PREVIOUS_DIR);
    if fs::symlink_metadata(&dir).is_ok() {
        if !made_by_updater(&dir) {
            return None;
        }
        fs::remove_dir_all(&dir).ok()?;
    }
    fs::create_dir(&dir).ok()?;
    mark(&dir).ok()?;
    fs::rename(old, dir.join(tree.file_name()?)).ok()?;
    Some(dir)
}

/// Holds an advisory lock on directory `dir` for as long as the returned
/// file is open.
fn lock_dir(dir: &Path) -> io::Result<fs::File> {
    let file = fs::File::open(dir)?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

/// Removes the staging directories beside the tree that the updater
/// made (they have its marker) and no process holds, left by one that
/// exited mid-install. A directory younger than [`STAGING_GRACE`] may be
/// about to be locked.
fn sweep_staging(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(STAGING_PREFIX) || name == PREVIOUS_DIR {
            continue;
        }
        let path = entry.path();
        let settled = fs::symlink_metadata(&path).is_ok_and(|meta| {
            meta.is_dir()
                && meta
                    .modified()
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age >= STAGING_GRACE)
        });
        if !settled || !made_by_updater(&path) {
            continue;
        }
        if let Ok(_held) = lock_dir(&path) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tree of `channel` in `dir`, its CLI linked from `dir/bin`.
    fn tree(dir: &Path, channel: &str) -> PathBuf {
        let name = if channel == "stable" {
            "rampant".to_owned()
        } else {
            format!("rampant-{channel}")
        };
        let tree = dir.join(&name);
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join(".rampant-channel"), format!("{channel}\n")).unwrap();
        let link = dir.join("bin").join(&name);
        fs::write(
            tree.join(".rampant-links"),
            serde_json::to_string(&[link]).unwrap(),
        )
        .unwrap();
        fs::write(tree.join("rampant"), "").unwrap();
        tree
    }

    #[test]
    fn only_an_installed_tree_updates_itself() {
        let dir = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(dir.path()).unwrap();
        let stable = tree(&dir, "stable");
        assert_eq!(
            target(&stable.join("rampant")),
            Ok(Target::MacTree {
                tree: stable.clone()
            })
        );
        let preview = tree(&dir, "preview");
        assert!(target(&preview.join("rampant")).is_ok());
        let loose = dir.join("loose");
        fs::create_dir(&loose).unwrap();
        fs::write(loose.join("rampant"), "").unwrap();
        assert!(matches!(
            target(&loose.join("rampant")),
            Err(NotUpdatable::SourceBuild { .. })
        ));
        let keg = dir.join("Cellar/rampant/0.4.0/bin");
        fs::create_dir_all(&keg).unwrap();
        fs::write(keg.join("rampant"), "").unwrap();
        assert!(matches!(
            target(&keg.join("rampant")),
            Err(NotUpdatable::Homebrew { .. })
        ));
        // A link to the tree's CLI, as ~/.local/bin/rampant is.
        let link = dir.join("link");
        std::os::unix::fs::symlink(stable.join("rampant"), &link).unwrap();
        assert_eq!(target(&link), Ok(Target::MacTree { tree: stable }));
    }

    #[test]
    fn a_tree_unlike_its_markers_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(dir.path()).unwrap();
        let unknown = |exe: &Path| matches!(target(exe), Err(NotUpdatable::UnknownLayout { .. }));
        // Misnamed for its channel.
        let misnamed = tree(&dir.join("a"), "stable");
        fs::write(misnamed.join(".rampant-channel"), "preview\n").unwrap();
        assert!(unknown(&misnamed.join("rampant")));
        // Links that aren't the CLI's.
        let links = tree(&dir.join("b"), "stable");
        fs::write(links.join(".rampant-links"), "[\"/x/other\"]").unwrap();
        assert!(unknown(&links.join("rampant")));
        // A marker lost.
        let lost = tree(&dir.join("c"), "stable");
        fs::remove_file(lost.join(".rampant-channel")).unwrap();
        assert!(unknown(&lost.join("rampant")));
        // The tree directory itself a link: the swap would replace the
        // link, not the tree.
        let real = tree(&dir.join("d"), "stable");
        let linked = dir.join("e/rampant");
        fs::create_dir_all(linked.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        assert!(
            unknown(&linked.join("rampant")),
            "{:?}",
            target(&linked.join("rampant"))
        );
    }

    #[test]
    fn a_previous_directory_the_updater_didn_t_make_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("rampant");
        let foreign = dir.path().join(PREVIOUS_DIR);
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("precious"), "x").unwrap();
        let old = dir.path().join("staged");
        fs::create_dir(&old).unwrap();
        assert_eq!(keep_previous(&old, &tree), None);
        assert!(foreign.join("precious").exists());
    }

    #[test]
    fn rename_swap_exchanges_directories() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("x"), "a").unwrap();
        fs::write(b.join("x"), "b").unwrap();
        rename_swap(&a, &b).unwrap();
        assert_eq!(fs::read_to_string(a.join("x")).unwrap(), "b");
        assert_eq!(fs::read_to_string(b.join("x")).unwrap(), "a");
    }

    #[test]
    fn only_abandoned_staging_is_swept() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().join(".rampant-update-held");
        let fresh = dir.path().join(".rampant-update-fresh");
        let other = dir.path().join("keep");
        let previous = dir.path().join(PREVIOUS_DIR);
        for d in [&held, &fresh, &other, &previous] {
            fs::create_dir(d).unwrap();
        }
        let old = std::time::SystemTime::now() - 2 * STAGING_GRACE;
        for d in [&held, &other, &previous] {
            fs::File::open(d).unwrap().set_modified(old).unwrap();
        }
        let abandoned = dir.path().join(".rampant-update-abandoned");
        fs::create_dir(&abandoned).unwrap();
        mark(&abandoned).unwrap();
        fs::File::open(&abandoned)
            .unwrap()
            .set_modified(old)
            .unwrap();
        // Someone else's directory that only shares the prefix.
        let unmarked = dir.path().join(".rampant-update-notes");
        fs::create_dir(&unmarked).unwrap();
        fs::File::open(&unmarked)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let _lock = lock_dir(&held).unwrap();
        sweep_staging(dir.path());
        assert!(!abandoned.exists());
        for d in [&held, &fresh, &other, &previous, &unmarked] {
            assert!(d.exists(), "{}", d.display());
        }
    }
}
