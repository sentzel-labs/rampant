//! Files and commits a reply names, as links, as the desktop's chat links
//! them ([`markup::file_links`]).
//!
//! A word or inline code citing a file that is there, such as
//! `src/main.rs:42`, links to it, a relative path from the session's
//! directory, then its worktree's root; it opens in the changes panel's
//! file mode at its line, or the file viewer outside the worktree
//! ([`crate::chat::links`]). On a server, absolute paths link and open
//! the server's file. A word written as a commit's hash links once
//! rampantd has found the one commit it names in the worktree's
//! repository ([`FetchReq::NamedCommits`]); the rows are laid out again
//! as answers come.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use markup::file_links::{self, is_commit_hash};
use rampant_client::TimelineView;
use rampant_model::ItemId;
use rampant_protocol::{
    FetchBody, FetchError, FetchId, FetchReq, ItemRev, MAX_NAMED_COMMITS, WorktreeRef,
};

/// A link to a file: `cite:<line>:<path>`, line 0 for none.
const CITE: &str = "cite:";
/// A link to a commit: `commit:<full hash>`.
const COMMIT: &str = "commit:";

/// What is known of a hash.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Lookup {
    Asked,
    Found(String),
    Missing,
}

/// Makes links of the citations and hashes a reply's text holds.
#[derive(Default)]
pub struct Linker {
    /// The worktree's root, which relative paths resolve under.
    pub root: Option<String>,
    /// The session's directory under the root, `/`-separated.
    pub inside: String,
    /// The chat is on a server: its files aren't here to look at.
    pub remote: bool,
    worktree: Option<WorktreeRef>,
    commits: RefCell<HashMap<String, Lookup>>,
    /// The replies looked through for hashes, at their revision.
    scanned: HashMap<ItemId, ItemRev>,
    /// The hashes each question in flight asked about.
    asking: Vec<(FetchId, Vec<String>)>,
}

/// The link of `path`, at `line`.
pub fn cite_link(path: &str, line: Option<u32>) -> String {
    format!("{CITE}{}:{path}", line.unwrap_or(0))
}

/// What a link made here opens.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    File { path: String, line: Option<u32> },
    Commit(String),
}

impl Target {
    pub fn of(link: &str) -> Option<Self> {
        if let Some(rest) = link.strip_prefix(CITE) {
            let (line, path) = rest.split_once(':')?;
            let line = line.parse().ok().filter(|n| *n > 0);
            return Some(Self::File {
                path: path.to_owned(),
                line,
            });
        }
        link.strip_prefix(COMMIT)
            .map(|oid| Self::Commit(oid.to_owned()))
    }
}

impl Linker {
    /// Takes up where the chat is: its worktree and directory.
    pub fn place(&mut self, worktree: Option<&WorktreeRef>, cwd: Option<&str>, remote: bool) {
        self.remote = remote;
        if self.worktree.as_ref() != worktree {
            self.commits.borrow_mut().clear();
            self.scanned.clear();
        }
        self.worktree = worktree.cloned();
        self.root = worktree.map(|w| w.path.trim_end_matches('/').to_owned());
        self.inside = match (&self.root, cwd) {
            (Some(root), Some(cwd)) => (cwd.strip_prefix(root.as_str()))
                .map(|rest| rest.trim_matches('/').to_owned())
                .unwrap_or_default(),
            _ => String::new(),
        };
    }

    /// The link of `token`, a word of plain text when `plain`, else inline
    /// code: a file's that is there, or a commit's found.
    pub fn link(&self, token: &str, plain: bool) -> Option<String> {
        if is_commit_hash(token, plain) {
            return match self.commits.borrow().get(token) {
                Some(Lookup::Found(oid)) => Some(format!("{COMMIT}{oid}")),
                _ => None,
            };
        }
        let cite = file_links::parse(token, plain)?;
        let path = match cite.path.starts_with('/') {
            true if self.remote => cite.path,
            true => Path::new(&cite.path).is_file().then_some(cite.path)?,
            false if self.remote => return None,
            false => {
                let root = self.root.as_deref()?;
                let is_file = |rel: &str| Path::new(root).join(rel).is_file();
                let rel = file_links::resolve(&cite.path, root, &self.inside, is_file)?;
                format!("{root}/{rel}")
            }
        };
        Some(cite_link(&path, cite.line))
    }

    /// Asks which commits the hashes in replies not looked through yet
    /// name.
    pub fn ask(&mut self, view: Option<&TimelineView>) -> Option<FetchReq> {
        let (view, worktree) = (view?, self.worktree.clone()?);
        let mut wanted = Vec::new();
        let mut seen = HashSet::new();
        let mut commits = self.commits.borrow_mut();
        for row in view.rows.values() {
            let rampant_model::ItemBody::AssistantText { text, .. } = &row.item.body else {
                continue;
            };
            if self.scanned.get(&row.item.id) == Some(&row.rev) {
                continue;
            }
            self.scanned.insert(row.item.id.clone(), row.rev);
            for word in text.split(|c: char| c.is_whitespace() || c == '`') {
                let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                if is_commit_hash(word, true)
                    && !commits.contains_key(word)
                    && seen.insert(word.to_owned())
                    && wanted.len() < MAX_NAMED_COMMITS
                {
                    commits.insert(word.to_owned(), Lookup::Asked);
                    wanted.push(word.to_owned());
                }
            }
        }
        (!wanted.is_empty()).then_some(FetchReq::NamedCommits {
            worktree,
            hashes: wanted,
        })
    }

    pub fn sent(&mut self, id: FetchId, req: &FetchReq) {
        if let FetchReq::NamedCommits { hashes, .. } = req
            && (self.commits.borrow())
                .get(hashes.first().map_or("", String::as_str))
                .is_some_and(|l| *l == Lookup::Asked)
        {
            self.asking.push((id, hashes.clone()));
        }
    }

    /// Takes rampantd's answer; whether it changed what links.
    pub fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) -> bool {
        let Some(at) = self.asking.iter().position(|(i, _)| *i == id) else {
            return false;
        };
        let (_, hashes) = self.asking.remove(at);
        let mut commits = self.commits.borrow_mut();
        match body {
            Ok(FetchBody::NamedCommits { commits: found }) => {
                let mut any = false;
                for (n, hash) in hashes.into_iter().enumerate() {
                    let lookup = match found.get(n).and_then(Option::as_ref) {
                        Some(c) => {
                            any = true;
                            Lookup::Found(c.oid.clone())
                        }
                        None => Lookup::Missing,
                    };
                    commits.insert(hash, lookup);
                }
                any
            }
            _ => {
                // Asked again with the next change.
                for hash in hashes {
                    commits.remove(&hash);
                }
                self.scanned.clear();
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_citation_links_only_to_a_file_that_is_there() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut linker = Linker::default();
        let worktree = WorktreeRef {
            project: rampant_protocol::ProjectId("p".into()),
            path: root.clone(),
        };
        linker.place(Some(&worktree), Some(&root), false);
        let link = linker.link("src/main.rs:3", true).expect("links");
        assert_eq!(
            Target::of(&link),
            Some(Target::File {
                path: format!("{root}/src/main.rs"),
                line: Some(3)
            })
        );
        assert_eq!(linker.link("src/gone.rs:3", true), None);
        assert_eq!(linker.link("hello", true), None);
    }

    #[test]
    fn a_hash_links_once_its_commit_is_found() {
        let mut linker = Linker::default();
        let worktree = WorktreeRef {
            project: rampant_protocol::ProjectId("p".into()),
            path: "/w".into(),
        };
        linker.place(Some(&worktree), None, false);
        linker
            .commits
            .borrow_mut()
            .insert("abc1234".into(), Lookup::Asked);
        let req = FetchReq::NamedCommits {
            worktree,
            hashes: vec!["abc1234".into()],
        };
        assert_eq!(linker.link("abc1234", true), None);
        linker.sent(FetchId(1), &req);
        let commit: rampant_protocol::HistoryCommit = serde_json::from_value(serde_json::json!({
            "oid": "abc1234ffff", "subject": "s", "author": "a", "authored_ms": 0, "committed_ms": 0
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let body = Ok(FetchBody::NamedCommits {
            commits: vec![Some(commit)],
        });
        assert!(linker.fetched(FetchId(1), &body));
        assert_eq!(
            linker.link("abc1234", true).as_deref().and_then(Target::of),
            Some(Target::Commit("abc1234ffff".into()))
        );
    }
}
