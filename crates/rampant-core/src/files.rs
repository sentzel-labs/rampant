//! The files of a worktree or folder, as the app completes `@` mentions
//! from: listed by the app here, and by `rampant bridge --read` on a server.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// The most files a list holds, besides their directories.
pub const CAP: usize = 200_000;

/// A file changed in the worktree.
#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    pub path: String,
    /// New to git, rather than modified.
    pub added: bool,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Default, PartialEq)]
struct Packed {
    /// Worktree-relative paths packed end to end, sorted for citation lookups.
    names: String,
    /// Each path starts at the previous path's end, or byte zero.
    ends: Vec<usize>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Listing {
    packed: Arc<Packed>,
    /// Its files changed since the last commit, still there, the latest
    /// changed first.
    pub changed: Vec<Changed>,
    /// Only listed paths with a change, by index in `ends`.
    changes: HashMap<usize, usize>,
}

impl Listing {
    pub fn new(mut paths: Vec<String>, changed: Vec<Changed>) -> Self {
        paths.sort_unstable();
        let mut names = String::with_capacity(paths.iter().map(String::len).sum());
        let mut ends = Vec::with_capacity(paths.len());
        for path in paths {
            names.push_str(&path);
            ends.push(names.len());
        }
        Self::with_changes(Arc::new(Packed { names, ends }), changed)
    }

    /// The same paths as `self`, sharing them, with `changed` for changes.
    pub fn with_paths_of(&self, changed: Vec<Changed>) -> Self {
        Self::with_changes(self.packed.clone(), changed)
    }

    /// Whether `self` lists the same paths as `other`.
    pub fn same_paths(&self, other: &Listing) -> bool {
        self.packed == other.packed
    }

    /// Whether `self` shares `other`'s list of paths, rather than a copy.
    pub fn shares_paths(&self, other: &Listing) -> bool {
        Arc::ptr_eq(&self.packed, &other.packed)
    }

    fn with_changes(packed: Arc<Packed>, changed: Vec<Changed>) -> Self {
        let mut listing = Self {
            packed,
            changed,
            changes: HashMap::new(),
        };
        for (i, change) in listing.changed.iter().enumerate() {
            if let Some(index) = listing.index(&change.path) {
                listing.changes.insert(index, i);
            }
        }
        listing
    }

    fn path(&self, i: usize) -> &str {
        let Packed { names, ends } = self.packed.as_ref();
        let start = if i == 0 { 0 } else { ends[i - 1] };
        &names[start..ends[i]]
    }

    fn index(&self, path: &str) -> Option<usize> {
        let mut search = 0..self.packed.ends.len();
        while !search.is_empty() {
            let mid = search.start.midpoint(search.end);
            match self.path(mid).cmp(path) {
                std::cmp::Ordering::Less => search.start = mid + 1,
                std::cmp::Ordering::Greater => search.end = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        (0..self.packed.ends.len()).map(|i| self.path(i))
    }

    /// Whether `path`, relative to the worktree, is one of its paths.
    pub fn contains(&self, path: &str) -> bool {
        self.index(path).is_some()
    }

    /// How `path` changed, if it did.
    pub fn change(&self, path: &str) -> Option<&Changed> {
        let index = self.index(path)?;
        self.changes.get(&index).map(|&i| &self.changed[i])
    }
}

/// The paths under `root`: git's tracked and not ignored files where it
/// is a checkout, else every file not hidden, with their directories.
pub fn list(root: &Path) -> Vec<String> {
    let files = git_files(root).unwrap_or_else(|| walk(root));
    let mut dirs = BTreeSet::new();
    for file in &files {
        let mut end = 0;
        while let Some(i) = file[end..].find('/') {
            end += i + 1;
            dirs.insert(&file[..end]);
        }
    }
    let mut out: Vec<String> = dirs.into_iter().map(str::to_owned).collect();
    out.extend(files);
    out
}

/// Git's tracked and untracked, not ignored files, less those deleted
/// from the worktree.
fn git_files(root: &Path) -> Option<Vec<String>> {
    let mut command = std::process::Command::new("git");
    command.arg("-C").arg(root).args([
        "ls-files",
        "-z",
        "-t",
        "--cached",
        "--others",
        "--exclude-standard",
        "--deleted",
    ]);
    let out = crate::spawn::output(&mut command).ok()?;
    if !out.status.success() {
        return None;
    }
    // A deleted path occurs twice, once in the index and once tagged R.
    // Collect the deletions before applying the limit to the surviving paths.
    let records = out.stdout.split(|b| *b == 0);
    let deleted: BTreeSet<_> = records
        .clone()
        .filter_map(|p| p.strip_prefix(b"R "))
        .collect();
    let mut files: Vec<String> = records
        .filter_map(|p| p.get(2..))
        .filter(|p| !deleted.contains(p))
        .filter_map(|p| std::str::from_utf8(p).ok())
        .take(CAP)
        .map(str::to_owned)
        .collect();
    files.sort_unstable();
    files.dedup();
    Some(files)
}

/// The files git sees changed in the checkout at `root`, still there, the
/// latest changed first; none outside a checkout.
pub fn changed(root: &Path) -> Vec<Changed> {
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command.arg("-C").arg(root).args(args);
        crate::spawn::output(&mut command)
            .ok()
            .filter(|out| out.status.success())
    };
    // Status names paths from the repository's top, which `root` may be
    // below.
    let Some(prefix) = git(&["rev-parse", "--show-prefix"]) else {
        return Vec::new();
    };
    let prefix = String::from_utf8_lossy(&prefix.stdout)
        .trim_end()
        .to_owned();
    let Some(out) = git(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--",
        ".",
    ]) else {
        return Vec::new();
    };
    let mut fields = out.stdout.split(|b| *b == 0);
    let mut found = Vec::new();
    while let Some(entry) = fields.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        // A rename or copy names where it came from next.
        if code.contains(&b'R') || code.contains(&b'C') {
            fields.next();
        }
        let Some(path) = std::str::from_utf8(path)
            .ok()
            .and_then(|p| p.strip_prefix(prefix.as_str()))
        else {
            continue;
        };
        if code.contains(&b'D') || path.ends_with('/') {
            continue;
        }
        let Ok(meta) = std::fs::metadata(root.join(path)) else {
            continue;
        };
        found.push(Changed {
            path: path.to_owned(),
            added: code == b"??" || code.contains(&b'A'),
            modified: meta.modified().ok(),
        });
        if found.len() >= CAP {
            break;
        }
    }
    found.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    found
}

/// Files under `root`, skipping hidden entries and symlinked directories.
fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&rel)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = rel.join(name);
            if kind.is_dir() {
                stack.push(path);
            } else if let Some(p) = path.to_str() {
                #[cfg(windows)]
                out.push(p.replace('\\', "/"));
                #[cfg(not(windows))]
                out.push(p.to_owned());
                if out.len() >= CAP {
                    out.sort();
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn packed_paths_iterate_and_resolve_at_utf8_boundaries() {
        let empty = Listing::default();
        assert_eq!(empty.iter().len(), 0);
        assert!(!empty.contains("a"));

        let paths = ["a", "a/", "a/é", "a/猫", "z"];
        let listing = Listing::new(paths.iter().rev().map(|p| p.to_string()).collect(), vec![]);
        assert!(listing.iter().eq(paths));
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(listing.index(path), Some(i));
        }
        for missing in ["", "a/aa", "a/猫.txt", "zz"] {
            assert!(!listing.contains(missing));
        }
    }

    #[test]
    fn changes_only_resolve_for_listed_paths_and_keep_status_order() {
        let changed = |path: &str, added| Changed {
            path: path.into(),
            added,
            modified: None,
        };
        let listing = Listing::new(
            vec!["src/猫".into(), "src/".into()],
            vec![
                changed("missing", true),
                changed("src/猫", true),
                changed("src/猫", false),
            ],
        );
        assert_eq!(listing.changed[0].path, "missing");
        assert_eq!(listing.change("src/猫"), Some(&listing.changed[2]));
        assert_eq!(listing.change("missing"), None);
        assert_eq!(listing.change("src/"), None);
        assert!(!listing.contains("src"));
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn a_checkout_lists_what_git_doesnt_ignore() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        for f in [
            "src/main.rs",
            "src/deep/a b.rs",
            "target/out",
            ".gitignore",
            "new.txt",
            "R keep.txt",
        ] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        git(root, &["add", "src/main.rs"]);
        // Tracked, then deleted without staging it.
        std::fs::write(root.join("gone.rs"), "x").unwrap();
        git(root, &["add", "gone.rs"]);
        std::fs::remove_file(root.join("gone.rs")).unwrap();
        assert_eq!(
            list(root),
            [
                "src/",
                "src/deep/",
                ".gitignore",
                "R keep.txt",
                "new.txt",
                "src/deep/a b.rs",
                "src/main.rs"
            ]
        );
    }

    #[test]
    fn changes_are_git_statuses_latest_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        for f in ["kept.rs", "edited.rs", "gone.rs"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        git(root, &["add", "."]);
        git(
            root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "x",
            ],
        );
        std::fs::write(root.join("edited.rs"), "y").unwrap();
        std::fs::remove_file(root.join("gone.rs")).unwrap();
        std::fs::create_dir_all(root.join("new")).unwrap();
        std::fs::write(root.join("new/file.rs"), "x").unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(root.join("edited.rs"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let found = changed(root);
        let got: Vec<_> = found.iter().map(|c| (c.path.as_str(), c.added)).collect();
        assert_eq!(got, [("new/file.rs", true), ("edited.rs", false)]);
        // Below the repository's top, paths are the directory's own.
        let below: Vec<_> = changed(&root.join("new"))
            .into_iter()
            .map(|c| c.path)
            .collect();
        assert_eq!(below, ["file.rs"]);
        assert!(changed(&root.join("missing")).is_empty());
    }

    #[test]
    fn a_plain_directory_lists_what_isnt_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/.hidden")).unwrap();
        for f in ["a/x", "a/.hidden/y", ".z", "b"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        assert_eq!(list(root), ["a/", "a/x", "b"]);
    }
}
