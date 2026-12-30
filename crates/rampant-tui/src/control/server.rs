//! The control socket itself: a thread accepts connections and one per
//! connection reads its requests a line at a time, hands each to the loop
//! and writes back the reply, so a slow client holds up nobody else.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::{Request, error};

/// The longest request line, a paste's text included.
const LINE: u64 = 4 << 20;

/// A request and where its reply goes.
pub type Incoming = (Request, Sender<Value>);

pub struct Server {
    path: PathBuf,
    rx: Receiver<Incoming>,
}

impl Server {
    /// Listens at `path`, which must not exist yet; only this user may
    /// connect.
    pub fn bind(path: &Path) -> Result<Self> {
        if path.symlink_metadata().is_ok() {
            bail!("{} already exists", path.display());
        }
        let listener =
            UnixListener::bind(path).with_context(|| format!("listen at {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let (tx, rx) = sync_channel(64);
        thread::Builder::new()
            .name("rampant-tui-control".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let tx = tx.clone();
                    let _ = thread::Builder::new()
                        .name("rampant-tui-control-conn".into())
                        .spawn(move || serve(stream, &tx));
                }
            })?;
        Ok(Self {
            path: path.to_owned(),
            rx,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A request waiting to be handled, if any.
    pub fn next(&self) -> Option<Incoming> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Answers one connection's requests until it closes or the loop is gone.
fn serve(stream: UnixStream, tx: &SyncSender<Incoming>) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        match (&mut reader).take(LINE).read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if !line.ends_with('\n') && line.len() as u64 >= LINE {
            let _ = reply(&mut writer, &error("request line too long"));
            return;
        }
        if line.trim().is_empty() {
            continue;
        }
        let answer = match Request::parse(line.trim()) {
            Err(e) => error(format!("bad request: {e}")),
            Ok(request) => {
                let (reply_tx, reply_rx) = channel();
                if tx.send((request, reply_tx)).is_err() {
                    let _ = reply(&mut writer, &error("rampant-tui is exiting"));
                    return;
                }
                reply_rx
                    .recv()
                    .unwrap_or_else(|_| error("rampant-tui exited before it answered"))
            }
        };
        if reply(&mut writer, &answer).is_err() {
            return;
        }
    }
}

fn reply(writer: &mut UnixStream, value: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}
