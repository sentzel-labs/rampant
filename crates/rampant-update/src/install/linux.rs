//! Checks of a Linux headless server archive, the only Linux release.
//! Servers don't update themselves: the Mac that connects to one installs
//! the archive of its own release there (see [`crate::headless`]).

use std::path::Path;

use crate::error::Result;
use crate::verify;

/// The tree directory in a release archive.
pub const ARCHIVE_ROOT: &str = "rampant-linux";
/// The programs of a headless archive, which installs servers.
pub(crate) const HEADLESS_BINARIES: [&str; 3] = ["rampant", "rampantd", "rampant-shim"];

/// Fails unless the extracted release tree at `root` is whole and is
/// `version`: `SHA256SUMS` lists every file, and each of
/// [`HEADLESS_BINARIES`] prints
/// `version` for `--version`.
pub(crate) fn verify_tree(root: &Path, version: &semver::Version) -> Result<()> {
    super::check_sums(root)?;
    let version = version.to_string();
    for name in HEADLESS_BINARIES {
        verify::probe_version(&root.join(name), name, &version)?;
    }
    Ok(())
}
