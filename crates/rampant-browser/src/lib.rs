//! rampantd's headless browser, which answers `rampant browser` calls.
//!
//! Each chat has a page of its own, a tab in a headless Chrome, Chromium or
//! Edge ([`find`]) that rampantd starts when an agent first uses the page,
//! one process per project so that a project's pages share their cookies
//! and site data, which are kept in rampant's data directory. A tab nobody
//! used for a while closes, keeping its address to load again, and a
//! browser with no tabs quits.
//!
//! The user doesn't see this page: their preview is the app's browser pane or
//! their own browser, at the same address.
mod calls;
mod cdp;
pub mod find;
mod page;

#[cfg(test)]
mod live_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rampant_protocol::{BrowserCommand, BrowserReply, BrowserUrl, SessionId};

use cdp::{Chrome, lock};
use page::{Memory, Page};

/// How long a chat's tab stays open after its last call.
const PAGE_IDLE: Duration = Duration::from_secs(10 * 60);
/// How often idle tabs and browsers are looked for.
const SWEEP: Duration = Duration::from_secs(30);
/// Where the projects' browser profiles are, in the data directory.
const DIR: &str = "headless-browser";

const NOT_HERE: &str = "rampant's headless browser, which `rampant browser` commands use, runs on \
                        macOS and Linux only for now. Test the page another way, such as with curl.";
const NO_PAGE: &str =
    "No page is open in this chat's browser. Open one with `rampant browser open <port or URL>`.";

/// Whose cookies and site data a page shares.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Store {
    /// A project's, kept in rampant's data directory.
    Project(String),
    /// None's: a page of a chat outside any project keeps nothing.
    Apart,
}

/// The chats' pages and the browsers they are in.
#[derive(Clone)]
pub struct Browsers {
    inner: Arc<Inner>,
}

struct Inner {
    data_dir: PathBuf,
    places: find::Places,
    tabs: Mutex<Tabs>,
}

#[derive(Default)]
struct Tabs {
    chromes: HashMap<Store, Arc<Chrome>>,
    by_session: HashMap<SessionId, Tab>,
    /// Whether the thread that closes idle tabs runs.
    sweeping: bool,
}

/// A chat's page, open or not.
struct Tab {
    store: Store,
    /// Where it is to go before it is next used.
    pending: Option<String>,
    page: Option<Arc<Page>>,
    memory: Arc<Memory>,
    used: Instant,
}

impl Browsers {
    /// Keeps profiles under `data_dir`, and finds the browser by the
    /// environment ([`find::Places::from_env`]).
    pub fn new(data_dir: &Path) -> Self {
        Self::with_places(data_dir, find::Places::from_env())
    }

    pub fn with_places(data_dir: &Path, places: find::Places) -> Self {
        Self {
            inner: Arc::new(Inner {
                data_dir: data_dir.to_owned(),
                places,
                tabs: Mutex::default(),
            }),
        }
    }

    /// Has the page of `session` go to `url` when it is next used.
    pub fn open(&self, session: SessionId, store: Store, url: &BrowserUrl) {
        let mut tabs = lock(&self.inner.tabs);
        let tab = tabs.tab(session, store);
        tab.pending = Some(url.as_str().to_owned());
    }

    /// Does `command` on the page of `session`, whose cookies are those of
    /// `store`, starting the browser or opening its tab as needed. `ended`
    /// says whether whoever asked is gone, which ends a wait.
    pub fn call(
        &self,
        session: SessionId,
        store: Store,
        command: BrowserCommand,
        ended: &dyn Fn() -> bool,
    ) -> Result<BrowserReply, String> {
        let (page, pending) = self.page(session, store)?;
        if let Some(url) = pending {
            page.navigate(&url)?;
        }
        let reply = calls::call(&page, command, ended);
        if let Some(tab) = lock(&self.inner.tabs).by_session.get_mut(&session) {
            tab.used = Instant::now();
        }
        reply
    }

    /// The open page of `session`, and where it is to go first.
    fn page(
        &self,
        session: SessionId,
        store: Store,
    ) -> Result<(Arc<Page>, Option<String>), String> {
        let mut tabs = lock(&self.inner.tabs);
        if !tabs.sweeping {
            tabs.sweeping = sweep(Arc::downgrade(&self.inner));
        }
        let Some(tab) = tabs.by_session.get(&session) else {
            return Err(NO_PAGE.into());
        };
        if tab.page.is_none() && tab.pending.is_none() {
            return Err(NO_PAGE.into());
        }
        let tab = tabs.tab(session, store.clone());
        tab.used = Instant::now();
        if let Some(page) = tab.page.clone().filter(|p| !p.is_closed()) {
            return Ok((page, tab.pending.take()));
        }
        // The browser quit: the page goes where it was.
        if let Some(page) = tab.page.take() {
            let url = page.state(|s| s.url.clone());
            tab.pending = tab.pending.take().or(page::local(&url).then_some(url));
        }
        let memory = tab.memory.clone();
        let chrome = self.chrome(&mut tabs, &store)?;
        let page = Arc::new(Page::open(chrome, memory)?);
        let tab = tabs.tab(session, store);
        tab.page = Some(page.clone());
        Ok((page, tab.pending.take()))
    }

    /// The running browser of `store`, started if there is none.
    fn chrome(&self, tabs: &mut Tabs, store: &Store) -> Result<Arc<Chrome>, String> {
        if let Some(chrome) = tabs.chromes.get(store).filter(|c| !c.is_closed()) {
            return Ok(chrome.clone());
        }
        tabs.chromes.remove(store);
        if cfg!(not(unix)) {
            return Err(NOT_HERE.into());
        }
        let exe = find::browser(&self.inner.places)?;
        let (profile, scratch) = match store {
            Store::Project(project) => {
                let dir = self.inner.data_dir.join(DIR).join(dir_name(project));
                std::fs::create_dir_all(&dir).map_err(|e| {
                    format!(
                        "Cannot make the browser's profile at {}: {e}",
                        dir.display()
                    )
                })?;
                (dir, None)
            }
            Store::Apart => {
                let scratch = tempfile::Builder::new()
                    .prefix("rampant-browser-")
                    .tempdir()
                    .map_err(|e| format!("Cannot make the browser's profile: {e}"))?;
                (scratch.path().to_owned(), Some(scratch))
            }
        };
        let chrome = match Chrome::start(&exe, &profile, scratch) {
            Ok(chrome) => chrome,
            // A browser of a rampantd just gone may hold the profile for a
            // moment, and a new one would hand it its pages and quit.
            Err(_) if matches!(store, Store::Project(_)) => {
                std::thread::sleep(Duration::from_secs(1));
                Chrome::start(&exe, &profile, None)?
            }
            Err(e) => return Err(e),
        };
        tabs.chromes.insert(store.clone(), chrome.clone());
        Ok(chrome)
    }

    /// Closes every page and browser, and waits for the browsers to quit.
    pub fn close_all(&self) {
        let closed: Vec<_> = {
            let mut tabs = lock(&self.inner.tabs);
            for tab in tabs.by_session.values_mut() {
                tab.page = None;
            }
            tabs.chromes.drain().map(|(_, chrome)| chrome).collect()
        };
        drop(closed);
    }

    /// How many browser processes run, for tests.
    pub fn running(&self) -> usize {
        let tabs = lock(&self.inner.tabs);
        tabs.chromes.values().filter(|c| !c.is_closed()).count()
    }
}

impl Tabs {
    /// The tab of `session`, made if it has none, with `store`'s cookies:
    /// a chat whose project changed starts over in the new one's browser.
    fn tab(&mut self, session: SessionId, store: Store) -> &mut Tab {
        let tab = self.by_session.entry(session).or_insert_with(|| Tab {
            store: store.clone(),
            pending: None,
            page: None,
            memory: Arc::default(),
            used: Instant::now(),
        });
        if tab.store != store {
            tab.store = store;
            if let Some(page) = tab.page.take() {
                let url = page.state(|s| s.url.clone());
                tab.pending = tab.pending.take().or(page::local(&url).then_some(url));
            }
        }
        tab
    }

    /// Closes the tabs idle for `idle`, keeping their addresses to load
    /// again, and gives up the browsers with no tabs, for the caller to
    /// drop once it lets go of the lock, as closing one waits.
    fn close_idle(&mut self, idle: Duration) -> Vec<Arc<Chrome>> {
        for tab in self.by_session.values_mut() {
            let Some(page) = &tab.page else { continue };
            let busy = page.state(|s| s.calls > 0) || Arc::strong_count(page) > 1;
            if busy || tab.used.elapsed() < idle {
                continue;
            }
            let url = page.state(|s| s.url.clone());
            tab.pending = tab.pending.take().or(page::local(&url).then_some(url));
            tab.page = None;
        }
        // A browser that a page or a call holds has more than this one.
        let (kept, idle): (HashMap<_, _>, HashMap<_, _>) = std::mem::take(&mut self.chromes)
            .into_iter()
            .partition(|(_, chrome)| Arc::strong_count(chrome) > 1 && !chrome.is_closed());
        self.chromes = kept;
        idle.into_values().collect()
    }
}

/// Starts the thread that closes idle tabs and browsers while `inner` lives.
fn sweep(inner: Weak<Inner>) -> bool {
    std::thread::Builder::new()
        .name("browser-sweep".into())
        .spawn(move || {
            loop {
                std::thread::sleep(SWEEP);
                let Some(inner) = inner.upgrade() else { break };
                let closed = lock(&inner.tabs).close_idle(PAGE_IDLE);
                drop(closed);
            }
        })
        .is_ok()
}

/// A project's profile folder: its ID, where only safe characters are
/// kept, else in hex.
fn dir_name(project: &str) -> String {
    let safe = !project.is_empty()
        && project.len() <= 64
        && !project.starts_with('.')
        && project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
    if safe {
        project.to_owned()
    } else {
        let hex: String = project
            .bytes()
            .take(48)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("x-{hex}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid() -> SessionId {
        "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap()
    }

    #[test]
    fn profile_folders_are_safe_names() {
        assert_eq!(dir_name("01HZX3-abc_d.e"), "01HZX3-abc_d.e");
        assert_eq!(dir_name("../x"), "x-2e2e2f78");
        assert_eq!(dir_name(".hidden"), "x-2e68696464656e");
        assert_eq!(dir_name(""), "x-");
    }

    #[test]
    fn a_chat_without_an_opened_page_is_told_to_open_one() {
        let dir = tempfile::tempdir().unwrap();
        let places = find::Places {
            chosen: Some(dir.path().join("no-browser")),
            ..Default::default()
        };
        let browsers = Browsers::with_places(dir.path(), places);
        let session = sid();
        let never = || false;
        let snapshot = || BrowserCommand::Snapshot {};
        let told = browsers
            .call(session, Store::Apart, snapshot(), &never)
            .unwrap_err();
        assert_eq!(told, NO_PAGE);
        // Opened, it needs a browser, and says which is missing.
        let url = BrowserUrl::try_from("http://localhost:9/".to_owned()).unwrap();
        browsers.open(session, Store::Apart, &url);
        let told = browsers
            .call(session, Store::Apart, snapshot(), &never)
            .unwrap_err();
        assert!(
            told.contains(find::VAR) && told.contains("no-browser"),
            "{told}"
        );
        assert_eq!(browsers.running(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_browser_that_doesnt_start_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("chrome");
        // As a browser that can't sandbox itself does.
        std::fs::write(&exe, "#!/bin/sh\necho 'No usable sandbox!' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let places = find::Places {
            chosen: Some(exe),
            ..Default::default()
        };
        let browsers = Browsers::with_places(dir.path(), places);
        let url = BrowserUrl::try_from("http://localhost:9/".to_owned()).unwrap();
        browsers.open(sid(), Store::Apart, &url);
        let never = || false;
        let snapshot = BrowserCommand::Snapshot {};
        let told = browsers
            .call(sid(), Store::Apart, snapshot, &never)
            .unwrap_err();
        assert!(told.contains("didn't start: it quit at once"), "{told}");
        assert!(told.ends_with("It said:\nNo usable sandbox!"), "{told}");
    }
}
