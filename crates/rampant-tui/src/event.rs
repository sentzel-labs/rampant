//! What the app hears: the terminal's input and rampantd's events, merged
//! onto one channel by a thread for each source, and the ticks the loop
//! makes itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

use crossterm::event::{KeyEvent, MouseEvent};

/// Events in flight to the loop; a source waits while it is full, and so
/// in turn does rampantd's socket.
const CAPACITY: usize = 256;

#[derive(Debug)]
pub enum Event {
    Key(KeyEvent),
    Paste(String),
    /// A mouse button, motion or the wheel, which a terminal pane takes
    /// ([`crate::terminal::mouse`]).
    Mouse(MouseEvent),
    /// The terminal is this many columns and rows now.
    Resize(u16, u16),
    /// The terminal window gained or lost focus.
    Focus(bool),
    Sync(rampant_client::Event),
    /// The client stopped: no more of rampantd's events come.
    SyncClosed,
    /// What a registered server's rampantd, or the work on it, said
    /// ([`crate::remote`]).
    Remote(crate::remote::Event),
    /// Links handed over by `rampant open` ([`crate::external::links`]).
    Links(Vec<String>),
    /// Time passed with nothing else: messages expire.
    Tick,
    /// A view's own thread has something for it: a [`Waker`] was woken.
    /// The views hear it as [`View::woken`](crate::views::View::woken).
    Wake,
}

impl Event {
    /// The terminal's event as the app's.
    pub fn from_terminal(event: crossterm::event::Event) -> Option<Self> {
        use crossterm::event::Event as T;
        Some(match event {
            T::Key(key) => Self::Key(key),
            T::Paste(text) => Self::Paste(text),
            T::Resize(w, h) => Self::Resize(w, h),
            T::FocusGained => Self::Focus(true),
            T::FocusLost => Self::Focus(false),
            T::Mouse(mouse) => Self::Mouse(mouse),
        })
    }
}

/// The loop's end of the merged channel.
pub struct Events {
    rx: Receiver<Event>,
    tx: SyncSender<Event>,
}

impl Default for Events {
    fn default() -> Self {
        let (tx, rx) = sync_channel(CAPACITY);
        Self { rx, tx }
    }
}

impl Events {
    /// Reads the terminal's input on a thread of its own until the loop is
    /// gone.
    pub fn read_terminal(&self) {
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("rampant-tui-input".into())
            .spawn(move || {
                loop {
                    // Another program has the terminal for now.
                    if crate::term::input_paused() {
                        thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    match crossterm::event::poll(Duration::from_millis(50)) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(_) => return,
                    }
                    let Ok(event) = crossterm::event::read() else {
                        return;
                    };
                    let Some(event) = Event::from_terminal(event) else {
                        continue;
                    };
                    if tx.send(event).is_err() {
                        return;
                    }
                }
            })
            .expect("spawn the input thread");
    }

    /// Passes on the client's events until it stops or the loop is gone.
    pub fn follow(&self, events: rampant_client::Events) {
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("rampant-tui-sync".into())
            .spawn(move || {
                while let Some(event) = events.recv() {
                    if tx.send(Event::Sync(event)).is_err() {
                        return;
                    }
                }
                let _ = tx.send(Event::SyncClosed);
            })
            .expect("spawn the sync event thread");
    }

    /// The next event, waiting at most `timeout`: a [`Event::Tick`] if
    /// none comes. `None` once every source is gone.
    pub fn next(&self, timeout: Duration) -> Option<Event> {
        match self.rx.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => Some(Event::Tick),
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    /// An event that is waiting, if any.
    pub fn try_next(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    /// The loop's end of the channel to send events on, for a source
    /// that starts later: a server's client ([`crate::remote`]).
    pub(crate) fn sender(&self) -> SyncSender<Event> {
        self.tx.clone()
    }

    /// A handle that wakes the loop from any thread.
    pub fn waker(&self) -> Waker {
        Waker(Arc::new(WakerInner {
            tx: Some(self.tx.clone()),
            pending: AtomicBool::new(false),
        }))
    }
}

/// Wakes the loop from another thread, for a view whose work goes on
/// there (a terminal's screen, a file being read): [`Waker::wake`] says
/// there is something, and the views hear [`View::woken`] after the batch
/// of events it came in. Wakes between two batches are one.
///
/// It never blocks, so it is safe to call from a callback that the view's
/// own thread may be waiting on: with the loop's channel full, the wake
/// is still seen at the end of the batch being applied.
///
/// [`View::woken`]: crate::views::View::woken
#[derive(Clone, Debug)]
pub struct Waker(Arc<WakerInner>);

#[derive(Debug)]
struct WakerInner {
    /// None for a waker of no loop, as in tests: wakes are only marked.
    tx: Option<SyncSender<Event>>,
    pending: AtomicBool,
}

impl Default for Waker {
    /// A waker of no loop: the app sees its wakes when it next flushes.
    fn default() -> Self {
        Self(Arc::new(WakerInner {
            tx: None,
            pending: AtomicBool::new(false),
        }))
    }
}

impl Waker {
    pub fn wake(&self) {
        if !self.0.pending.swap(true, Ordering::SeqCst)
            && let Some(tx) = &self.0.tx
        {
            // Full, the loop is busy and sees `pending` when it flushes.
            let _ = tx.try_send(Event::Wake);
        }
    }

    /// Whether it was woken since last asked; clears it.
    pub fn take(&self) -> bool {
        self.0.pending.swap(false, Ordering::SeqCst)
    }
}
