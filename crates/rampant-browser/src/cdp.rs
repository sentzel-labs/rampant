//! One headless browser process and the DevTools protocol connection to it,
//! over the pipe `--remote-debugging-pipe` opens on its descriptors 3 and 4:
//! JSON messages, each ended by a NUL. Nothing else can connect to it, as a
//! debugging port would let any local program do.
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};

use crate::page::Core;

/// How long a browser may take to start and answer.
const START_WAIT: Duration = Duration::from_secs(15);
/// How many of the last lines the browser wrote to stderr are kept, to say
/// why it didn't start.
const STDERR_LINES: usize = 12;

type Answer = Result<Value, String>;

/// The connection, shared by the reader thread and every caller.
pub(crate) struct Conn {
    write: Mutex<Option<std::io::PipeWriter>>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, mpsc::Sender<Answer>>>,
    /// The pages attached, by their DevTools session.
    pages: Mutex<HashMap<String, Weak<Core>>>,
    closed: AtomicBool,
    stderr: Mutex<VecDeque<String>>,
}

impl Conn {
    fn new(write: std::io::PipeWriter) -> Self {
        Self {
            write: Mutex::new(Some(write)),
            next: AtomicU64::new(1),
            waiting: Mutex::new(HashMap::new()),
            pages: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            stderr: Mutex::new(VecDeque::new()),
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub(crate) fn attach(&self, session: &str, page: &Arc<Core>) {
        lock(&self.pages).insert(session.to_owned(), Arc::downgrade(page));
    }

    pub(crate) fn detach(&self, session: &str) {
        lock(&self.pages).remove(session);
    }

    /// Whether `target` is one of the pages attached here.
    fn page_of_target(&self, target: &str) -> Option<Arc<Core>> {
        (lock(&self.pages).values())
            .filter_map(Weak::upgrade)
            .find(|page| page.target == target)
    }

    fn write(&self, message: &Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        bytes.push(0);
        let mut write = lock(&self.write);
        let Some(pipe) = write.as_mut() else {
            return Err(GONE.into());
        };
        if pipe.write_all(&bytes).and_then(|()| pipe.flush()).is_err() {
            *write = None;
            return Err(GONE.into());
        }
        Ok(())
    }

    /// Sends `method` to the browser, or to the page of `session`, and
    /// returns where its answer will come.
    fn send(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<(u64, mpsc::Receiver<Answer>), String> {
        if self.is_closed() {
            return Err(GONE.into());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.waiting).insert(id, tx);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = session.into();
        }
        if let Err(e) = self.write(&message) {
            lock(&self.waiting).remove(&id);
            return Err(e);
        }
        Ok((id, rx))
    }

    /// Sends `method` and waits up to `wait` for its result.
    pub(crate) fn call(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        wait: Duration,
    ) -> Answer {
        let (id, rx) = self.send(method, params, session)?;
        match rx.recv_timeout(wait) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                lock(&self.waiting).remove(&id);
                Err(format!(
                    "The browser didn't answer within {} s.",
                    wait.as_secs()
                ))
            }
            Err(RecvTimeoutError::Disconnected) => Err(GONE.into()),
        }
    }

    /// Sends `method` without waiting for its answer, which is dropped.
    pub(crate) fn tell(&self, method: &str, params: Value, session: Option<&str>) {
        if let Ok((id, _)) = self.send(method, params, session) {
            lock(&self.waiting).remove(&id);
        }
    }

    fn read(self: Arc<Self>, out: impl Read) {
        let mut out = BufReader::new(out);
        let mut message = Vec::new();
        loop {
            message.clear();
            match out.read_until(0, &mut message) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if message.last() == Some(&0) {
                message.pop();
            }
            let Ok(message) = serde_json::from_slice::<Value>(&message) else {
                continue;
            };
            self.receive(message);
        }
        self.closed.store(true, Ordering::Release);
        *lock(&self.write) = None;
        // Dropping the senders fails every call still waiting.
        lock(&self.waiting).clear();
        for page in lock(&self.pages).values().filter_map(Weak::upgrade) {
            page.gone();
        }
    }

    fn receive(&self, message: Value) {
        if let Some(id) = message["id"].as_u64() {
            let Some(tx) = lock(&self.waiting).remove(&id) else {
                return;
            };
            let answer = match message.get("error") {
                Some(error) => Err(error["message"].as_str().unwrap_or("error").to_owned()),
                None => Ok(message["result"].clone()),
            };
            let _ = tx.send(answer);
            return;
        }
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        match message["sessionId"].as_str() {
            Some(session) => {
                let page = lock(&self.pages).get(session).and_then(Weak::upgrade);
                if let Some(page) = page {
                    page.event(self, method, params);
                }
            }
            None => self.browser_event(method, params),
        }
    }

    /// A page of ours opened another window, which nobody can see: it is
    /// closed, and its opener tells the agent of it.
    fn browser_event(&self, method: &str, params: &Value) {
        if method != "Target.targetCreated" {
            return;
        }
        let info = &params["targetInfo"];
        let Some(opener) = info["openerId"].as_str() else {
            return;
        };
        if info["type"] == "page" && self.page_of_target(opener).is_some() {
            let target = info["targetId"].clone();
            self.tell("Target.closeTarget", json!({ "targetId": target }), None);
        }
    }

    fn stderr_tail(&self) -> String {
        let lines = lock(&self.stderr);
        (lines.iter().cloned()).collect::<Vec<_>>().join("\n")
    }
}

pub(crate) const GONE: &str = "rampant's headless browser quit. Try again, which starts it anew.";

/// A browser process. Dropping it closes the browser and waits for it.
pub(crate) struct Chrome {
    pub(crate) conn: Arc<Conn>,
    child: Mutex<Option<Child>>,
    /// The profile of a browser whose cookies aren't kept, deleted with it.
    _scratch: Option<tempfile::TempDir>,
}

impl Chrome {
    /// Starts `exe` headless with its profile in `profile`, and waits until
    /// it answers.
    pub(crate) fn start(
        exe: &Path,
        profile: &Path,
        scratch: Option<tempfile::TempDir>,
    ) -> Result<Arc<Self>, String> {
        let mut command = Command::new(exe);
        command.args(args(exe, profile));
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let (child, write, read) = spawn(command).map_err(|e| {
            format!(
                "rampant's headless browser, {}, didn't start: {e}",
                exe.display()
            )
        })?;
        let conn = Arc::new(Conn::new(write));
        let mut child = child;
        if let Some(stderr) = child.stderr.take() {
            let conn = Arc::downgrade(&conn);
            std::thread::Builder::new()
                .name("browser-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        let Some(conn) = conn.upgrade() else { break };
                        let mut lines = lock(&conn.stderr);
                        if lines.len() == STDERR_LINES {
                            lines.pop_front();
                        }
                        lines.push_back(line);
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        let reader = conn.clone();
        std::thread::Builder::new()
            .name("browser-cdp".into())
            .spawn(move || reader.read(read))
            .map_err(|e| e.to_string())?;
        let chrome = Arc::new(Self {
            conn,
            child: Mutex::new(Some(child)),
            _scratch: scratch,
        });
        let started = chrome
            .conn
            .call("Browser.getVersion", json!({}), None, START_WAIT)
            .and_then(|_| {
                chrome.conn.call(
                    "Target.setDiscoverTargets",
                    json!({ "discover": true }),
                    None,
                    START_WAIT,
                )
            })
            // What a page downloads would land in the user's Downloads.
            .and_then(|_| {
                chrome.conn.call(
                    "Browser.setDownloadBehavior",
                    json!({ "behavior": "deny" }),
                    None,
                    START_WAIT,
                )
            });
        if let Err(mut e) = started {
            if e == GONE {
                e = "it quit at once".into();
            }
            // Its last words come before its pipe closes, mostly.
            std::thread::sleep(Duration::from_millis(200));
            let said = chrome.conn.stderr_tail();
            let said = if said.is_empty() {
                String::new()
            } else {
                format!("\nIt said:\n{said}")
            };
            return Err(format!(
                "rampant's headless browser, {}, didn't start: {e}{said}",
                exe.display()
            ));
        }
        Ok(chrome)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.conn.is_closed()
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        // Asked first, so it can save cookies; a browser whose pipe closes
        // quits too.
        let _ = (self.conn).call("Browser.close", json!({}), None, Duration::from_secs(2));
        *lock(&self.conn.write) = None;
        if let Some(mut child) = lock(&self.child).take() {
            for _ in 0..30 {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The browser's flags: headless, on the pipe, its own profile, and none
/// of what a browser does for a person, such as updates or sync.
fn args(exe: &Path, profile: &Path) -> Vec<String> {
    let mut args = vec![
        "--remote-debugging-pipe".to_owned(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-background-networking".into(),
        "--disable-background-timer-throttling".into(),
        "--disable-backgrounding-occluded-windows".into(),
        "--disable-renderer-backgrounding".into(),
        "--disable-breakpad".into(),
        "--disable-component-update".into(),
        "--disable-default-apps".into(),
        "--disable-extensions".into(),
        "--disable-sync".into(),
        "--disable-features=Translate,MediaRouter,OptimizationHints".into(),
        "--password-store=basic".into(),
        "--use-mock-keychain".into(),
        "--mute-audio".into(),
        "--hide-scrollbars".into(),
        "--force-color-profile=srgb".into(),
        // The profile keeps cookies and site data; its cache needn't grow.
        "--disk-cache-size=33554432".into(),
        "--window-size=1280,800".into(),
    ];
    if !crate::find::is_shell(exe) {
        args.insert(0, "--headless".into());
    }
    #[cfg(unix)]
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        // Chrome refuses to sandbox itself as root, as in containers.
        args.push("--no-sandbox".into());
    }
    args.push("about:blank".into());
    args
}

/// Starts `command` with the pipe's ends on its descriptors 3 (what it
/// reads) and 4 (what it writes).
#[cfg(unix)]
fn spawn(
    mut command: Command,
) -> std::io::Result<(Child, std::io::PipeWriter, std::io::PipeReader)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    let (their_in, our_out) = std::io::pipe()?;
    let (our_in, their_out) = std::io::pipe()?;
    let (fd_in, fd_out) = (their_in.as_raw_fd(), their_out.as_raw_fd());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            // Moved above 4 first, so neither lands on the other's place.
            let high_in = libc::fcntl(fd_in, libc::F_DUPFD, 10);
            let high_out = libc::fcntl(fd_out, libc::F_DUPFD, 10);
            if high_in < 0
                || high_out < 0
                || libc::dup2(high_in, 3) < 0
                || libc::dup2(high_out, 4) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(high_in);
            libc::close(high_out);
            Ok(())
        });
    }
    let child = command.spawn()?;
    // The browser's ends are its alone now, so its quitting ends ours.
    drop((their_in, their_out));
    Ok((child, our_out, our_in))
}

#[cfg(not(unix))]
fn spawn(_: Command) -> std::io::Result<(Child, std::io::PipeWriter, std::io::PipeReader)> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "rampant's headless browser runs on macOS and Linux only for now",
    ))
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
