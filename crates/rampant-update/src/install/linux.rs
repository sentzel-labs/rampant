//! Updating a tree `install-linux` installed, with the release's own
//! installer.
//!
//! The tree records its channel in `.rampant-channel` and its links in
//! `.rampant-links`: the CLI link in the bin directory. The release is
//! extracted into a private directory, its `SHA256SUMS` checked and its programs' `--version`
//! probed, and only then its `install` run with the options those files
//! give, so the installer stages, probes and exchanges the tree as a
//! manual upgrade would.

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Installed, NotUpdatable, Target, installed_version};
use crate::archive;
use crate::error::{Error, Result};
use crate::manifest::Manifest;
use crate::state::StateDir;
use crate::verify;

/// The tree directory in a release archive.
pub const ARCHIVE_ROOT: &str = "rampant-linux";
/// The programs in a release tree whose `--version` must match.
pub(crate) const BINARIES: [&str; 4] = ["rampant", "rampantd", "rampant-shim", "rampant-tui"];
/// The programs of a headless archive, which installs servers.
pub(crate) const HEADLESS_BINARIES: [&str; 3] = ["rampant", "rampantd", "rampant-shim"];

/// The tree `exe` runs from, if it may update itself.
pub fn target(exe: &Path) -> Result<Target, NotUpdatable> {
    let tree = exe.parent().ok_or_else(|| super::not_installed(exe))?;
    if !tree.join(".rampant-channel").exists() && !tree.join(".rampant-links").exists() {
        return Err(super::not_installed(exe));
    }
    tree_target(tree).map_err(|reason| NotUpdatable::UnknownLayout {
        path: tree.to_owned(),
        reason,
    })
}

/// Reads the options that installed `tree` from its marker files, and
/// checks that they describe it: the tree is the channel's, the links
/// are the ones `install-linux` makes for it.
fn tree_target(tree: &Path) -> Result<Target, String> {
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
    let parsed = channel
        .strip_suffix('\n')
        .and_then(|c| rampant_core::channel::Channel::parse(c).ok())
        .ok_or("invalid .rampant-channel")?;
    let channel = parsed.as_str().to_owned();
    let name = if channel == "stable" {
        "rampant".to_owned()
    } else {
        format!("rampant-{channel}")
    };
    if tree.file_name().is_none_or(|n| *n != *name) {
        return Err(format!("the tree of channel {channel} is named {name}"));
    }
    let links: Vec<PathBuf> = serde_json::from_str(&read(".rampant-links")?)
        .map_err(|e| format!("invalid .rampant-links: {e}"))?;
    let [command] = links.as_slice() else {
        return Err("invalid .rampant-links: expected the CLI link alone".into());
    };
    if !command.is_absolute() {
        return Err("invalid .rampant-links: relative path".into());
    }
    let bin_dir = command
        .parent()
        .filter(|_| command.file_name().is_some_and(|n| *n == *name))
        .ok_or("invalid .rampant-links: unexpected CLI link")?;
    Ok(Target::LinuxTree {
        tree: tree.to_owned(),
        channel,
        dest: tree.parent().ok_or("no parent directory")?.to_owned(),
        bin_dir: bin_dir.to_owned(),
    })
}

/// Installs the verified `archive` of `manifest`'s release over the tree
/// of `target`, unless its `rampant` already is that version or newer. A
/// failure once the installer may have exchanged the tree is
/// [`Error::AfterSwap`].
pub(crate) fn install(
    target: &Target,
    archive: fs::File,
    manifest: &Manifest,
    state: &StateDir,
    cancel: &AtomicBool,
) -> Result<Installed> {
    let Target::LinuxTree {
        tree,
        channel,
        dest,
        bin_dir,
    } = target
    else {
        unreachable!("a Linux install of a macOS target")
    };
    if installed_version(tree).is_some_and(|v| v >= manifest.version) {
        return Ok(Installed {
            target: target.clone(),
            already: true,
        });
    }
    state.ensure()?;
    let staging = tempfile::Builder::new()
        .prefix("staging-")
        .tempdir_in(state.path())
        .map_err(Error::at("create a staging directory in", state.path()))?;
    let root = archive::extract_from(archive, staging.path(), ARCHIVE_ROOT, cancel)?;
    verify_tree(&root, &manifest.version, &BINARIES)?;
    let version = manifest.version.to_string();
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let mut installer = Command::new(root.join("install"));
    installer
        .arg("--channel")
        .arg(channel)
        .arg("--dest")
        .arg(dest)
        .arg("--bin-dir")
        .arg(bin_dir)
        .current_dir(staging.path());
    let output = rampant_core::spawn::output(&mut installer)
        .map_err(Error::at("run", &root.join("install")))?;
    if !output.status.success() {
        let message = format!(
            "the release's installer failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        // The installer exchanges the tree last: if the tree is the
        // release, only what came after failed.
        return Err(
            if installed_version(tree).is_some_and(|v| v == manifest.version) {
                Error::AfterSwap(message)
            } else {
                Error::Install(message)
            },
        );
    }
    verify::probe_version(&tree.join("rampant"), "rampant", &version)
        .map_err(|e| Error::AfterSwap(e.to_string()))?;
    Ok(Installed {
        target: target.clone(),
        already: false,
    })
}

/// Fails unless the extracted release tree at `root` is whole and is
/// `version`: `SHA256SUMS` lists every file, and each of `binaries` prints
/// `version` for `--version`.
pub(crate) fn verify_tree(root: &Path, version: &semver::Version, binaries: &[&str]) -> Result<()> {
    super::check_sums(root)?;
    let version = version.to_string();
    for &name in binaries {
        verify::probe_version(&root.join(name), name, &version)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(dir: &Path, channel: &str, links: &str) -> PathBuf {
        let name = if channel == "stable" {
            "rampant".to_owned()
        } else {
            format!("rampant-{channel}")
        };
        let tree = dir.join("lib").join(name);
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join(".rampant-channel"), format!("{channel}\n")).unwrap();
        fs::write(tree.join(".rampant-links"), links).unwrap();
        fs::write(tree.join("rampant"), "").unwrap();
        tree
    }

    fn links(dir: &Path, name: &str) -> String {
        format!("[\"{}/bin/{name}\"]", dir.display())
    }

    #[test]
    fn an_installed_tree_names_its_install_options() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let stable = tree(d, "stable", &links(d, "rampant"));
        assert_eq!(
            target(&stable.join("rampant")),
            Ok(Target::LinuxTree {
                tree: stable.clone(),
                channel: "stable".into(),
                dest: d.join("lib"),
                bin_dir: d.join("bin"),
            })
        );
        let preview = tree(
            &d.join("p"),
            "preview",
            &links(&d.join("p"), "rampant-preview"),
        );
        assert!(target(&preview.join("rampant")).is_ok());
    }

    #[test]
    fn other_layouts_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let cargo = d.join("target/release");
        fs::create_dir_all(&cargo).unwrap();
        assert!(matches!(
            target(&cargo.join("rampant")),
            Err(NotUpdatable::SourceBuild { .. })
        ));
        for (what, links) in [
            ("wrong cli", links(d, "rampant-x")),
            (
                "more links",
                format!(
                    "[\"{0}/bin/rampant\", \"{0}/share/applications/com.sentzel.rampant.desktop\"]",
                    d.display()
                ),
            ),
            ("not json", "nope".to_owned()),
            ("relative", "[\"bin/rampant\"]".into()),
        ] {
            let sub = d.join(what.replace(' ', "-"));
            let tree = tree(&sub, "stable", &links);
            assert!(
                matches!(
                    target(&tree.join("rampant")),
                    Err(NotUpdatable::UnknownLayout { .. })
                ),
                "{what}"
            );
        }
        let misnamed = d.join("misnamed/rampant");
        fs::create_dir_all(&misnamed).unwrap();
        fs::write(misnamed.join(".rampant-channel"), "preview\n").unwrap();
        fs::write(misnamed.join(".rampant-links"), links(d, "rampant-preview")).unwrap();
        assert!(matches!(
            target(&misnamed.join("rampant")),
            Err(NotUpdatable::UnknownLayout { .. })
        ));
    }
}
