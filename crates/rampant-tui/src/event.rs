//! What the app hears: the terminal's input and rampantd's events, merged
//! onto one channel by a thread for each source, and the ticks the loop
//! makes itself.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

use crossterm::event::KeyEvent;

/// Events in flight to the loop; a source waits while it is full, and so
/// in turn does rampantd's socket.
const CAPACITY: usize = 256;

#[derive(Debug)]
pub enum Event {
    Key(KeyEvent),
    Paste(String),
    /// The terminal is this many columns and rows now.
    Resize(u16, u16),
    /// The terminal window gained or lost focus.
    Focus(bool),
    Sync(rampant_client::Event),
    /// The client stopped: no more of rampantd's events come.
    SyncClosed,
    /// Time passed with nothing else: messages expire.
    Tick,
}

impl Event {
    /// The terminal's event as the app's; `None` for what it ignores
    /// (the mouse, for now).
    pub fn from_terminal(event: crossterm::event::Event) -> Option<Self> {
        use crossterm::event::Event as T;
        Some(match event {
            T::Key(key) => Self::Key(key),
            T::Paste(text) => Self::Paste(text),
            T::Resize(w, h) => Self::Resize(w, h),
            T::FocusGained => Self::Focus(true),
            T::FocusLost => Self::Focus(false),
            T::Mouse(_) => return None,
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
                while let Ok(event) = crossterm::event::read() {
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
}
