//! Typing a folder's path with completion, as the project picker and the
//! add-root picker take one: the folders of the directory typed so far,
//! listed by rampantd ([`FetchReq::BrowseDirectory`]) on the machine it
//! runs on, matched against the last part typed. `~` is that machine's
//! home ([`FetchReq::HostInfo`]).

use rampant_protocol::{DirectoryEntry, FetchBody, FetchError, FetchId, FetchReq};

use super::list::{Entry, ranked};
use crate::views::Out;

/// The folders listed at most, after matching.
const SHOWN: usize = 200;

#[derive(Debug, Default)]
pub struct Paths {
    /// rampantd's home, once it said, else this process's.
    home: Option<String>,
    home_asked: Option<FetchId>,
    /// The directory asked for, and the fetch's ID once sent.
    asked: Option<(String, Option<FetchId>)>,
    /// The directory listed and its folders.
    listing: Option<(String, Vec<DirectoryEntry>)>,
    /// Why the directory asked for can't be listed.
    pub error: Option<String>,
}

/// Whether `typed` is a path rather than a name: absolute, or from `~`.
pub fn is_path(typed: &str) -> bool {
    typed.starts_with('/') || typed == "~" || typed.starts_with("~/")
}

impl Paths {
    /// Asks rampantd for its home, which `~` stands for.
    pub fn new(out: &mut Out) -> Self {
        out.fetch(FetchReq::HostInfo {});
        Self {
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
            ..Self::default()
        }
    }

    pub fn home(&self) -> Option<&str> {
        self.home.as_deref()
    }

    /// `typed` with `~` as the home.
    pub fn expand(&self, typed: &str) -> String {
        match (self.home(), typed.strip_prefix('~')) {
            (Some(home), Some(rest)) if rest.is_empty() || rest.starts_with('/') => {
                format!("{}{rest}", home.trim_end_matches('/'))
            }
            _ => typed.to_owned(),
        }
    }

    /// `path` with the home as `~`.
    pub fn shorten(&self, path: &str) -> String {
        match self.home() {
            Some(home) if path == home => "~".to_owned(),
            Some(home) => match path.strip_prefix(home) {
                Some(rest) if rest.starts_with('/') => format!("~{rest}"),
                _ => path.to_owned(),
            },
            None => path.to_owned(),
        }
    }

    /// `typed` cut at its last `/`: the directory typed, `/`-ended, and
    /// the part of a name after it.
    pub fn split(typed: &str) -> (&str, &str) {
        match typed.rfind('/') {
            Some(at) => (&typed[..=at], &typed[at + 1..]),
            None if typed == "~" => ("~/", ""),
            None => ("", typed),
        }
    }

    /// The directory `typed` names, expanded, if it is a path.
    fn dir_of(&self, typed: &str) -> Option<String> {
        if !is_path(typed) {
            return None;
        }
        let (dir, _) = Self::split(typed);
        let dir = self.expand(dir);
        let dir = dir.trim_end_matches('/');
        Some(if dir.is_empty() {
            "/".into()
        } else {
            dir.into()
        })
    }

    /// Asks for the folders of the directory `typed` names, unless they
    /// are listed already. One directory is asked for at a time: the one
    /// typed meanwhile is asked for once it is answered, when the picker
    /// calls this again.
    pub fn want(&mut self, typed: &str, out: &mut Out) {
        let Some(dir) = self.dir_of(typed) else {
            return;
        };
        let listed = self.listing.as_ref().is_some_and(|(d, _)| *d == dir);
        if listed || self.asked.is_some() {
            return;
        }
        self.error = None;
        out.fetch(FetchReq::BrowseDirectory {
            path: dir.clone(),
            after: None,
            limit: rampant_protocol::MAX_DIRECTORY_ENTRIES,
        });
        self.asked = Some((dir, None));
    }

    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        match req {
            FetchReq::HostInfo {} => self.home_asked = Some(id),
            FetchReq::BrowseDirectory { path, .. } => {
                if let Some((dir, sent)) = &mut self.asked
                    && dir == path
                {
                    *sent = Some(id);
                }
            }
            _ => {}
        }
    }

    /// Takes in a fetch's result. Returns whether it was one of these,
    /// which changes what [`Self::entries`] lists.
    pub fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) -> bool {
        if self.home_asked == Some(id) {
            self.home_asked = None;
            if let Ok(FetchBody::HostInfo { info }) = body
                && let Some(home) = &info.home
            {
                self.home = Some(home.clone());
            }
            return true;
        }
        let Some((dir, Some(sent))) = &self.asked else {
            return false;
        };
        if *sent != id {
            return false;
        }
        let dir = dir.clone();
        self.asked = None;
        match body {
            Ok(FetchBody::BrowseDirectory { entries, .. }) => {
                let mut entries = entries.clone();
                entries.sort_by_key(|a| a.name.to_lowercase());
                self.listing = Some((dir, entries));
            }
            Ok(_) => {}
            Err(FetchError::Superseded {}) => {}
            Err(e) => {
                self.error = Some(fetch_error(e));
                self.listing = Some((dir, Vec::new()));
            }
        }
        true
    }

    /// The folders of the directory `typed` names that its last part
    /// matches, as entries giving each one's path: those it starts, as a
    /// shell completes, else those it matches fuzzily, best first; hidden
    /// ones only once a `.` is typed.
    pub fn entries(&self, typed: &str) -> Vec<Entry<String>> {
        let Some(dir) = self.dir_of(typed) else {
            return Vec::new();
        };
        let Some((listed, folders)) = &self.listing else {
            return Vec::new();
        };
        if *listed != dir {
            return Vec::new();
        }
        let (_, part) = Self::split(typed);
        let entries: Vec<Entry<String>> = (folders.iter())
            .filter(|f| part.starts_with('.') || !f.name.starts_with('.'))
            .map(|f| Entry::new(f.path.clone(), format!("{}/", f.name)))
            .collect();
        let lower = part.to_lowercase();
        let starts = |e: &Entry<String>| e.text.to_lowercase().starts_with(&lower);
        if !part.is_empty() && entries.iter().any(starts) {
            let n = part.chars().count();
            return (entries.into_iter().filter(starts))
                .take(SHOWN)
                .map(|e| e.hits((0..n).collect()))
                .collect();
        }
        ranked(part, entries, SHOWN, |e| vec![e.text.as_str()], |_| None)
    }

    /// `typed` completed to the folder at `path`, `/`-ended, as typed:
    /// with `~` if it was.
    pub fn complete(&self, typed: &str, path: &str) -> String {
        let path = format!("{}/", path.trim_end_matches('/'));
        if typed.starts_with('~') {
            self.shorten(&path)
        } else {
            path
        }
    }

    /// Whether the directory `typed` names is being listed.
    pub fn listing(&self, typed: &str) -> bool {
        let Some(dir) = self.dir_of(typed) else {
            return false;
        };
        let listed = self.listing.as_ref().is_some_and(|(d, _)| *d == dir);
        !listed && (self.asked.is_some() || self.error.is_none())
    }
}

/// A fetch's failure in words.
pub fn fetch_error(e: &FetchError) -> String {
    match e {
        FetchError::NotFound {} => "not found".into(),
        FetchError::Superseded {} => "replaced by a later one".into(),
        FetchError::Unsupported {} => "this rampantd can't do that".into(),
        FetchError::InvalidInput { message } | FetchError::Internal { message } => message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths {
            home: Some("/home/me".into()),
            ..Paths::default()
        }
    }

    #[test]
    fn home_is_tilde_both_ways() {
        let p = paths();
        assert_eq!(p.expand("~/code"), "/home/me/code");
        assert_eq!(p.expand("~"), "/home/me");
        assert_eq!(p.expand("~other"), "~other");
        assert_eq!(p.shorten("/home/me/code"), "~/code");
        assert_eq!(p.shorten("/home/meow"), "/home/meow");
    }

    #[test]
    fn typing_a_path_lists_its_directory_once() {
        let mut p = paths();
        let mut out = Out::default();
        p.want("~/co", &mut out);
        p.want("~/cod", &mut out);
        let [crate::app::Effect::Fetch(req)] = &out.effects[..] else {
            panic!("{:?}", out.effects);
        };
        assert!(
            matches!(req, FetchReq::BrowseDirectory { path, .. } if path == "/home/me"),
            "{req:?}"
        );
        assert!(p.listing("~/co"));
        p.fetch_sent(FetchId(4), req);
        let folder = |name: &str| DirectoryEntry {
            name: name.into(),
            path: format!("/home/me/{name}"),
        };
        let body = Ok(FetchBody::BrowseDirectory {
            path: "/home/me".into(),
            parent: Some("/home".into()),
            entries: vec![folder("docs"), folder("code"), folder(".config")],
            next: None,
        });
        assert!(p.fetched(FetchId(4), &body));
        let names =
            |typed: &str| -> Vec<String> { p.entries(typed).into_iter().map(|e| e.text).collect() };
        assert_eq!(names("~/"), ["code/", "docs/"]);
        assert_eq!(names("~/do"), ["docs/"]);
        assert_eq!(names("~/.c"), [".config/"]);
        assert_eq!(p.complete("~/co", "/home/me/code"), "~/code/");
        assert_eq!(p.complete("/home/me/c", "/home/me/code"), "/home/me/code/");
        // A name isn't a path.
        assert!(names("code").is_empty());
    }
}
