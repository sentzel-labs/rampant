//! A chat's page in the headless browser: one tab, what is known of it from
//! the browser's events, and running scripts in it.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rampant_protocol::BrowserUrl;
use serde_json::{Value, json};

use crate::cdp::{Chrome, Conn, GONE, lock};

/// The name of rampant's own script world, which shares the page's DOM but
/// not its JavaScript.
const WORLD: &str = "rampant";
/// Keeps the page's console for `rampant browser console`.
const CONSOLE: &str = include_str!("js/console.js");
/// How many lines of what became of the page's dialogs and windows are kept
/// to tell the agent, and how many more are counted.
const MAX_TOLD: usize = 10;
/// How long setting up a page may take.
const SETUP_WAIT: Duration = Duration::from_secs(10);
/// How long a script may wait for its world, as one a new document makes.
const WORLD_WAIT: Duration = Duration::from_secs(5);

pub(crate) const NOT_LOCAL: &str = "Only local web pages can open here.";

/// What the browser's events say of a page.
#[derive(Default)]
pub(crate) struct State {
    /// The main frame's address.
    pub url: String,
    pub loading: bool,
    /// The latest navigation to another document, by its loader, and the
    /// loader of the document shown. A browser too old to tell when a
    /// navigation starts leaves them `None`.
    loader: Option<String>,
    committed: Option<String>,
    /// What `loader` and `loading` were before the latest navigation, for
    /// one that is refused.
    before: (Option<String>, bool),
    /// Why the page shown didn't load, if it didn't.
    pub trouble: Option<String>,
    /// How many navigations to non-local pages were stopped.
    pub refused: u64,
    /// The main frame's execution contexts: the page's and rampant's.
    page_world: Option<i64>,
    own_world: Option<i64>,
    /// What to tell the agent of what the page asked for.
    told: Vec<String>,
    told_more: usize,
    /// Calls under way.
    pub calls: usize,
}

/// A page, as the reader thread sees it.
pub(crate) struct Core {
    /// The DevTools session attached to it.
    pub session: String,
    /// Its target, which is also its main frame.
    pub target: String,
    pub state: Mutex<State>,
}

impl Core {
    fn main(&self, frame: &Value) -> bool {
        frame.as_str() == Some(&self.target)
    }

    /// The browser quit.
    pub(crate) fn gone(&self) {
        let mut state = lock(&self.state);
        state.page_world = None;
        state.own_world = None;
        state.loading = false;
    }

    pub(crate) fn event(&self, conn: &Conn, method: &str, params: &Value) {
        let session = Some(self.session.as_str());
        match method {
            // A navigation's events can come after the next one started, as
            // an error page's do: they are told apart by their loaders.
            "Page.frameStartedNavigating"
                if self.main(&params["frameId"]) && params["navigationType"] != "sameDocument" =>
            {
                let mut state = lock(&self.state);
                state.before = (state.loader.take(), state.loading);
                state.loader = params["loaderId"].as_str().map(str::to_owned);
                state.loading = true;
            }
            "Page.frameStartedLoading" if self.main(&params["frameId"]) => {
                let mut state = lock(&self.state);
                state.loading = true;
            }
            "Page.lifecycleEvent" if self.main(&params["frameId"]) && params["name"] == "load" => {
                let mut state = lock(&self.state);
                if state.loader.is_none() || state.loader.as_deref() == params["loaderId"].as_str()
                {
                    state.loading = false;
                }
            }
            "Page.frameStoppedLoading" if self.main(&params["frameId"]) => {
                let mut state = lock(&self.state);
                if state.loader == state.committed {
                    state.loading = false;
                }
            }
            "Page.frameNavigated" if self.main(&params["frame"]["id"]) => {
                let frame = &params["frame"];
                let mut state = lock(&self.state);
                let loader = frame["loaderId"].as_str().map(str::to_owned);
                if state.loader.is_some() && state.loader != loader {
                    return;
                }
                state.committed = loader;
                match frame["unreachableUrl"].as_str() {
                    Some(unreachable) => {
                        state.url = unreachable.to_owned();
                        state.trouble.get_or_insert_with(|| {
                            format!("{unreachable} can't be reached. Is its server running?")
                        });
                    }
                    None => {
                        let fragment = frame["urlFragment"].as_str().unwrap_or_default();
                        state.url =
                            format!("{}{fragment}", frame["url"].as_str().unwrap_or_default());
                        state.trouble = None;
                    }
                }
            }
            "Page.navigatedWithinDocument" if self.main(&params["frameId"]) => {
                lock(&self.state).url = params["url"].as_str().unwrap_or_default().to_owned();
            }
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                let aux = &context["auxData"];
                if !self.main(&aux["frameId"]) {
                    return;
                }
                let id = context["id"].as_i64();
                let mut state = lock(&self.state);
                if aux["isDefault"] == true {
                    state.page_world = id;
                } else if context["name"] == WORLD {
                    state.own_world = id;
                }
            }
            "Runtime.executionContextDestroyed" => {
                let id = params["executionContextId"].as_i64();
                let mut state = lock(&self.state);
                if state.page_world == id {
                    state.page_world = None;
                }
                if state.own_world == id {
                    state.own_world = None;
                }
            }
            "Runtime.executionContextsCleared" => {
                let mut state = lock(&self.state);
                state.page_world = None;
                state.own_world = None;
            }
            // Only local pages open; a page refused leaves the page as it was.
            "Fetch.requestPaused" => {
                let request = params["requestId"].clone();
                let url = params["request"]["url"].as_str().unwrap_or_default();
                let main = params["resourceType"] == "Document" && self.main(&params["frameId"]);
                if main && !local(url) {
                    let mut state = lock(&self.state);
                    state.refused += 1;
                    if state.loader != state.committed {
                        (state.loader, state.loading) = std::mem::take(&mut state.before);
                    }
                    drop(state);
                    let params = json!({ "requestId": request, "errorReason": "Aborted" });
                    conn.tell("Fetch.failRequest", params, session);
                } else {
                    conn.tell(
                        "Fetch.continueRequest",
                        json!({ "requestId": request }),
                        session,
                    );
                }
            }
            // Nobody sees the page to answer its dialogs, so they are
            // answered at once as though cancelled, and the agent told.
            "Page.javascriptDialogOpening" => {
                let kind = params["type"].as_str().unwrap_or_default();
                let leaving = kind == "beforeunload";
                let answer = json!({ "accept": leaving });
                conn.tell("Page.handleJavaScriptDialog", answer, session);
                if !leaving {
                    let message = params["message"].as_str().unwrap_or_default();
                    self.tell_agent(dialog_told(kind, message));
                }
            }
            // A local page the page opens in a new window replaces it here;
            // any other isn't opened. The window itself is closed as it
            // comes ([`Conn`]).
            "Page.windowOpen" => {
                let url = params["url"].as_str().unwrap_or_default();
                if local(url) {
                    conn.tell("Page.navigate", json!({ "url": url }), session);
                } else if url.starts_with("http:") || url.starts_with("https:") {
                    self.tell_agent(format!(
                        "the page asked to open {url} in a new window; Rampant didn't open it."
                    ));
                }
            }
            "Inspector.targetCrashed" => {
                let mut state = lock(&self.state);
                state.loading = false;
                state.trouble =
                    Some("The page crashed. Run `rampant browser reload` to load it again.".into());
            }
            _ => {}
        }
    }

    /// Keeps `line`, which starts in lower case, to tell the agent with its
    /// call's answer, or its next call's if none is under way.
    fn tell_agent(&self, line: String) {
        let mut state = lock(&self.state);
        if state.told.len() >= MAX_TOLD {
            state.told_more += 1;
            return;
        }
        let line = if state.calls == 0 {
            format!("After your previous call ended, {line}")
        } else {
            let mut chars = line.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        };
        state.told.push(line);
    }

    /// What to tell the agent of what the page asked since last told.
    pub(crate) fn take_told(&self) -> Vec<String> {
        let mut state = lock(&self.state);
        let mut told = std::mem::take(&mut state.told);
        match std::mem::take(&mut state.told_more) {
            0 => {}
            more => told.push(format!("…and {more} more the same way.")),
        }
        told
    }
}

fn dialog_told(kind: &str, message: &str) -> String {
    let answer = match kind {
        "confirm" => {
            "Rampant answered Cancel. To answer OK, run `rampant browser eval \
             'window.confirm = () => true'` first."
        }
        "prompt" => {
            "Rampant answered Cancel. To answer it, run `rampant browser eval \
             'window.prompt = () => \"text\"'` first."
        }
        _ => "Rampant closed it.",
    };
    let (article, name) = match kind {
        "confirm" => ("a", "confirm"),
        "prompt" => ("a", "prompt"),
        _ => ("an", "alert"),
    };
    format!("the page opened {article} {name} dialog ({message:?}); {answer}")
}

/// Whether the page may go to `url`: a loopback HTTP(S) one without
/// credentials, as the app's browser pane allows.
pub(crate) fn local(url: &str) -> bool {
    BrowserUrl::try_from(url.to_owned()).is_ok()
}

/// A chat's tab in a browser. Dropping it closes the tab.
pub(crate) struct Page {
    pub chrome: Arc<Chrome>,
    pub core: Arc<Core>,
    /// What the chat's tabs keep from one to the next.
    pub memory: Arc<Memory>,
}

/// What a chat's page keeps when its tab closes, for the next one.
pub(crate) struct Memory {
    /// The highest element reference given out on any of the chat's pages,
    /// so an old one never names an element of the new.
    refs_given: AtomicU64,
    /// The size the page is laid out at, and whether it is to see a dark
    /// preference, a light one or the browser's.
    pub look: Mutex<((u32, u32), Option<bool>)>,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            refs_given: AtomicU64::new(0),
            look: Mutex::new((DEFAULT_SIZE, None)),
        }
    }
}

/// The size a page has until an agent gives it another.
pub(crate) const DEFAULT_SIZE: (u32, u32) = (1280, 800);

impl Page {
    /// Opens a tab in `chrome`, with the console kept and rampant's world in
    /// every document, at `size` CSS pixels.
    pub(crate) fn open(chrome: Arc<Chrome>, memory: Arc<Memory>) -> Result<Self, String> {
        let (size, dark) = *lock(&memory.look);
        let conn = &chrome.conn;
        let created = conn.call(
            "Target.createTarget",
            json!({ "url": "about:blank", "newWindow": true }),
            None,
            SETUP_WAIT,
        )?;
        let target = created["targetId"].as_str().ok_or(GONE)?.to_owned();
        let attached = conn.call(
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            None,
            SETUP_WAIT,
        )?;
        let session = attached["sessionId"].as_str().ok_or(GONE)?.to_owned();
        let core = Arc::new(Core {
            session: session.clone(),
            target,
            state: Mutex::new(State {
                url: "about:blank".into(),
                ..State::default()
            }),
        });
        conn.attach(&session, &core);
        let page = Self {
            chrome: chrome.clone(),
            core,
            memory,
        };
        let pattern =
            json!([{ "urlPattern": "*", "resourceType": "Document", "requestStage": "Request" }]);
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Page.setLifecycleEventsEnabled", json!({ "enabled": true })),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": CONSOLE }),
            ),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": "", "worldName": WORLD }),
            ),
            ("Fetch.enable", json!({ "patterns": pattern })),
            (
                "Emulation.setFocusEmulationEnabled",
                json!({ "enabled": true }),
            ),
        ] {
            page.cdp(method, params, SETUP_WAIT)?;
        }
        page.set_size(size)?;
        if let Some(dark) = dark {
            page.set_dark(dark)?;
        }
        Ok(page)
    }

    pub(crate) fn cdp(&self, method: &str, params: Value, wait: Duration) -> Result<Value, String> {
        let session = Some(self.core.session.as_str());
        self.chrome.conn.call(method, params, session, wait)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.chrome.is_closed()
    }

    pub(crate) fn state<R>(&self, read: impl FnOnce(&State) -> R) -> R {
        read(&lock(&self.core.state))
    }

    /// Lays the page out at `size` CSS pixels, two device pixels to each.
    pub(crate) fn set_size(&self, (width, height): (u32, u32)) -> Result<(), String> {
        let params =
            json!({ "width": width, "height": height, "deviceScaleFactor": 2, "mobile": false });
        self.cdp("Emulation.setDeviceMetricsOverride", params, SETUP_WAIT)
            .map(drop)
    }

    /// Has the page see a dark or light preference.
    pub(crate) fn set_dark(&self, dark: bool) -> Result<(), String> {
        let value = if dark { "dark" } else { "light" };
        let features = json!([{ "name": "prefers-color-scheme", "value": value }]);
        self.cdp(
            "Emulation.setEmulatedMedia",
            json!({ "features": features }),
            SETUP_WAIT,
        )
        .map(drop)
    }

    /// Goes to `url`, answering why not if the browser can't.
    pub(crate) fn navigate(&self, url: &str) -> Result<(), String> {
        {
            let mut state = lock(&self.core.state);
            state.loading = true;
            state.trouble = None;
        }
        let went = self.cdp("Page.navigate", json!({ "url": url }), SETUP_WAIT)?;
        if let Some(error) = went["errorText"].as_str().filter(|e| !e.is_empty()) {
            let mut state = lock(&self.core.state);
            state.loading = false;
            state.trouble = Some(match error {
                "net::ERR_CONNECTION_REFUSED" => {
                    format!(
                        "nothing answers at {url} (net::ERR_CONNECTION_REFUSED). Is its server running?"
                    )
                }
                error => format!("{url}: {error}"),
            });
        }
        Ok(())
    }

    pub(crate) fn reload(&self) -> Result<(), String> {
        {
            let mut state = lock(&self.core.state);
            state.loading = true;
            state.trouble = None;
        }
        self.cdp("Page.reload", json!({}), SETUP_WAIT).map(drop)
    }

    /// Runs `body` as an async function, in the page's world or rampant's,
    /// for the string it returns, or why it couldn't run.
    pub(crate) fn run(&self, body: &str, page: bool, wait: Duration) -> Result<String, String> {
        let until = Instant::now() + wait;
        let world_until = until.min(Instant::now() + WORLD_WAIT);
        let context = loop {
            let context = self.state(|s| if page { s.page_world } else { s.own_world });
            if let Some(context) = context {
                break context;
            }
            if self.is_closed() {
                return Err(GONE.into());
            }
            if Instant::now() >= world_until {
                return Err(format!(
                    "The page didn't answer within {} s.",
                    WORLD_WAIT.min(wait).as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let left = until.saturating_duration_since(Instant::now());
        let params = json!({
            "expression": format!("(async () => {{\n{body}\n}})()"),
            "contextId": context,
            "awaitPromise": true,
            "returnByValue": true,
            "userGesture": true,
        });
        let ran = self
            .cdp(
                "Runtime.evaluate",
                params,
                left.max(Duration::from_millis(100)),
            )
            .map_err(|e| match e.as_str() {
                "Cannot find context with specified id" | "Execution context was destroyed." => {
                    "The page went elsewhere while the script ran.".to_owned()
                }
                _ if e.starts_with("The browser didn't answer") => {
                    format!("The page didn't answer within {} s.", wait.as_secs())
                }
                _ => e,
            })?;
        if let Some(thrown) = ran.get("exceptionDetails") {
            let described = thrown["exception"]["description"].as_str();
            let text = thrown["text"].as_str().unwrap_or("Uncaught");
            return Err(described.unwrap_or(text).to_owned());
        }
        match &ran["result"]["value"] {
            Value::String(text) => Ok(text.clone()),
            _ => Err("The page's script answered with something unreadable.".into()),
        }
    }

    pub(crate) fn screenshot(&self, wait: Duration) -> Result<Vec<u8>, String> {
        use base64::Engine as _;
        let shot = self.cdp("Page.captureScreenshot", json!({ "format": "png" }), wait)?;
        let data = shot["data"]
            .as_str()
            .ok_or("The page couldn't be captured. Try again.")?;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "The page couldn't be captured. Try again.".into())
    }

    pub(crate) fn note_refs(&self, given: u64) {
        self.memory.refs_given.fetch_max(given, Ordering::Relaxed);
    }

    pub(crate) fn refs(&self) -> u64 {
        self.memory.refs_given.load(Ordering::Relaxed)
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        let conn = &self.chrome.conn;
        conn.detach(&self.core.session);
        let target = json!({ "targetId": self.core.target });
        conn.tell("Target.closeTarget", target, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_pages_open() {
        for url in [
            "http://localhost:5173/",
            "https://127.0.0.2/a",
            "http://[::1]:8000/",
        ] {
            assert!(local(url), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://user:pw@localhost/",
            "file:///etc/passwd",
            "http://localhost.example/",
            "chrome://settings",
        ] {
            assert!(!local(url), "{url}");
        }
    }

    #[test]
    fn dialogs_are_told_as_the_app_told_them() {
        assert_eq!(
            dialog_told("alert", "Hi"),
            "the page opened an alert dialog (\"Hi\"); Rampant closed it."
        );
        assert!(dialog_told("confirm", "Sure?").contains("answered Cancel. To answer OK"));
        assert!(dialog_told("prompt", "Name").starts_with("the page opened a prompt dialog"));
    }

    #[test]
    fn told_lines_say_when_they_came_and_stop_at_ten() {
        let core = Core {
            session: "s".into(),
            target: "t".into(),
            state: Mutex::default(),
        };
        core.tell_agent("the page did a thing".into());
        lock(&core.state).calls = 1;
        for _ in 0..12 {
            core.tell_agent("the page did another".into());
        }
        let told = core.take_told();
        assert_eq!(
            told[0],
            "After your previous call ended, the page did a thing"
        );
        assert_eq!(told[1], "The page did another");
        assert_eq!(told.len(), MAX_TOLD + 1);
        assert_eq!(told[MAX_TOLD], "…and 3 more the same way.");
        assert!(core.take_told().is_empty());
    }
}
