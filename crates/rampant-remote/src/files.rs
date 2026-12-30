//! A server's files as a frontend shows them: what is wanted of one, why
//! there is none to show, and the copies of them kept on this machine.
//!
//! The copies are in a private temporary directory, each under its own name
//! in a folder of its own, until [`Copies`] is dropped or they are too many.
//! Reading them from the server is the frontend's: it asks [`Copies`] for
//! one it has, for a place for a new one, and keeps what arrived.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rampant_client::read_file::Facts;
use rampant_protocol::FileFact;
use tempfile::TempDir;

use crate::hosts::HostId;

/// How many bytes of copies are kept.
pub const KEPT_BYTES: u64 = 256 << 20;

/// How much of a file is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// All of it, or nothing of one larger than a server gives.
    Whole,
    /// Its first bytes, this many at most.
    Start(u64),
}

/// What a read is for. Those for one thing take turns, so that together
/// they don't crowd out the chat's connection, and none waits for a read
/// for something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum For {
    /// A file the user opened.
    Opening,
    /// An image that a chat or a document shows.
    Preview,
    /// A project's icon.
    Icon,
    /// The files `@` completes.
    List,
}

/// Why there is no file to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// As a sentence.
    pub why: String,
    /// The file itself is why, rather than the way to it.
    pub sure: bool,
}

/// A copy of a server's file, or of its start.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerCopy {
    /// Where it is on this machine.
    pub path: PathBuf,
    /// The file as it was when it was read.
    pub facts: Facts,
}

struct Kept {
    /// What the copy is in, deleted with this.
    _folder: TempDir,
    host: HostId,
    path: String,
    /// The commit or tree that has it so, if it isn't the file now.
    rev: Option<String>,
    want: Want,
    copy: ServerCopy,
    bytes: u64,
    used: Instant,
}

impl Kept {
    /// It is of the file at `path` on `host`, as `rev` has it if given.
    fn is(&self, host: &HostId, path: &str, rev: Option<&str>) -> bool {
        self.path == path && self.host == *host && self.rev.as_deref() == rev
    }
}

/// What there is to show of an image on a server.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Reading,
    Failed,
    /// The copy to show.
    Ready(PathBuf),
}

/// The copies of servers' files on this machine, the least recently used
/// going once they are over [`KEPT_BYTES`].
#[derive(Default)]
pub struct Copies {
    dir: Option<TempDir>,
    kept: Vec<Kept>,
}

impl Copies {
    /// Deletes the directory of the copies, as the frontend quits: statics
    /// and globals aren't dropped then.
    pub fn end(&mut self) {
        self.dir.take();
    }

    /// The server's file that `path`, on this machine, is a copy of.
    pub fn origin(&self, path: &Path) -> Option<(HostId, PathBuf)> {
        (self.kept.iter())
            .find(|kept| kept.copy.path == path && kept.rev.is_none())
            .map(|kept| (kept.host.clone(), kept.path.clone().into()))
    }

    /// The latest whole copy of the file at `path` on `host`, if there is
    /// one.
    pub fn at_hand(&self, host: &HostId, path: &str) -> Option<PathBuf> {
        (self.kept.iter().rev())
            .find(|k| k.is(host, path, None) && k.want == Want::Whole)
            .map(|kept| kept.copy.path.clone())
    }

    /// The copy of the file at `path` on `host` as `rev` has it, if one was
    /// made.
    pub fn revision(&mut self, host: &HostId, path: &str, rev: &str) -> Option<ServerCopy> {
        let kept = (self.kept.iter_mut()).find(|k| k.is(host, path, Some(rev)))?;
        kept.used = Instant::now();
        Some(kept.copy.clone())
    }

    /// The copy of a file that is still as `now`.
    pub fn reuse(
        &mut self,
        host: &HostId,
        path: &str,
        want: Want,
        now: Facts,
    ) -> Option<ServerCopy> {
        let kept = (self.kept.iter_mut())
            .find(|k| k.is(host, path, None) && k.want == want && k.copy.facts == now)?;
        kept.used = Instant::now();
        Some(kept.copy.clone())
    }

    /// Where the next copy goes, of the file at `path`, and the folder of
    /// its own it is in.
    pub fn place(&mut self, path: &str) -> Result<(TempDir, PathBuf), Failure> {
        if self.dir.is_none() {
            let dir = tempfile::Builder::new().prefix("rampant-files-").tempdir();
            self.dir = Some(dir.map_err(|e| unwritten(&e))?);
        }
        let dir = self.dir.as_ref().expect("just made").path();
        let folder = tempfile::tempdir_in(dir).map_err(|e| unwritten(&e))?;
        // Windows takes the others for separators, or for a drive's.
        let name = path.rsplit(['/', '\\', ':']).next();
        let name = name.filter(|name| !matches!(*name, "" | "." | ".."));
        let into = folder.path().join(name.unwrap_or("file"));
        Ok((folder, into))
    }

    /// Keeps `copy`, in `folder`, of the file at `path` on `host` as `rev`
    /// has it if given.
    pub fn keep(
        &mut self,
        folder: TempDir,
        host: HostId,
        path: String,
        rev: Option<String>,
        want: Want,
        copy: ServerCopy,
    ) {
        self.kept.push(Kept {
            _folder: folder,
            bytes: match want {
                Want::Whole => copy.facts.size,
                Want::Start(max) => copy.facts.size.min(max),
            },
            host,
            path,
            rev,
            want,
            copy,
            used: Instant::now(),
        });
        while self.kept.iter().map(|k| k.bytes).sum::<u64>() > KEPT_BYTES && self.kept.len() > 1 {
            let oldest = (self.kept.iter().enumerate())
                .min_by_key(|(_, kept)| kept.used)
                .map_or(0, |(at, _)| at);
            self.kept.remove(oldest);
        }
    }
}

/// The regular file that `fact` says `server` has, or what is there
/// instead.
pub fn seen(fact: FileFact, server: &str) -> Result<Facts, Failure> {
    let why = match fact {
        FileFact::File { bytes, modified_ms } => {
            return Ok(Facts {
                size: bytes,
                modified_ms,
            });
        }
        FileFact::Missing {} => format!("The file doesn't exist on {server}."),
        FileFact::Outside {} => {
            format!("The file is outside the folders of the projects on {server}.")
        }
        FileFact::Folder {} | FileFact::Other {} => "It isn't a file.".into(),
    };
    Err(Failure { why, sure: true })
}

pub fn away(server: &str) -> Failure {
    Failure {
        why: format!("{server} isn't connected."),
        sure: false,
    }
}

pub fn outdated(server: &str) -> Failure {
    Failure {
        why: format!(
            "Rampant on {server} is too old to show its files. Update it there and try again."
        ),
        sure: true,
    }
}

pub fn unwritten(e: &std::io::Error) -> Failure {
    Failure {
        why: format!("The file can't be copied to this machine: {e}."),
        sure: false,
    }
}
