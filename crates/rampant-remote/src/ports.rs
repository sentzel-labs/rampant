//! What opens one server's ports on this machine and takes files to it.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use rampant_client::read_file::{self, Facts, Listing};
use rampant_client::send_file::{Transfer, send_file};
use rampant_client::ssh::{SshError, put_attachment, put_picture};
use rampant_client::tunnel::{ForwardError, Forwarded, PortForwarder};

/// What opens one server's ports on this machine's loopback, and takes
/// files to it.
pub trait Forwards: Send + Sync {
    /// Forwards the server's `port`, or tells where it is forwarded
    /// already. Blocks while it connects.
    fn open(&self, port: u16) -> Result<Forwarded, ForwardError>;
    /// Whether this machine has the number `port` free to forward the
    /// server's under. Blocks for a moment.
    fn free(&self, port: u16) -> bool;
    /// The ports forwarded, by the server's number.
    fn list(&self) -> Vec<Forwarded>;
    /// Learns on which ports the server's jobs listen, whose numbers no
    /// port here may take to stand for another.
    fn set_listening(&self, _ports: BTreeSet<u16>) {}
    fn stop(&self, port: u16) -> bool;
    /// Counts the connections made to the server: a change means that what
    /// went through its ports before broke off.
    fn connections(&self) -> u64;
    /// Puts `bytes` in the server's attachment store. Blocks until they
    /// are there.
    fn put_attachment(&self, bytes: &[u8]) -> Result<(), SshError>;
    /// Copies the file at `path` to the server as `name`, for agents there
    /// to read, and returns its path there. Blocks until it is there or
    /// `transfer` is canceled.
    fn send_file(&self, path: &Path, name: &str, transfer: &Transfer) -> Result<String, SshError>;
    /// Puts the picture `bytes` among the server's page pictures, for the
    /// agent there that asked for it. Blocks until it is there.
    fn put_picture(&self, bytes: &[u8]) -> Result<(), SshError>;
    /// Reads the server's file at `path` into `into`, as
    /// [`read_file::read_file`] does.
    fn read_file(
        &self,
        path: &str,
        max: u64,
        cut: bool,
        into: &mut dyn Write,
        stop: &AtomicBool,
    ) -> Result<Facts, SshError>;
    /// Reads the file at `path` as `rev` of the server's repository at
    /// `root` has it, as [`read_file::read_revision`] does.
    fn read_revision(
        &self,
        of: (&str, &str, &str),
        max: u64,
        into: &mut dyn Write,
        stop: &AtomicBool,
    ) -> Result<Facts, SshError>;
    /// Lists the files under the server's folder `root`, as
    /// [`read_file::list_files`] does.
    fn list_files(
        &self,
        root: &str,
        seen: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Option<Listing>, SshError>;
    /// Closes the connection, keeping the ports, until [`Self::resume`].
    fn suspend(&self);
    fn resume(&self);
    /// Connects now if the connection is down and a port wants it.
    fn retry(&self);
    /// Finds out soon whether the connection still works.
    fn probe(&self);
    /// Stops forwarding, for good.
    fn end(&self);
}

impl Forwards for PortForwarder {
    fn open(&self, port: u16) -> Result<Forwarded, ForwardError> {
        self.open(port)
    }
    fn free(&self, port: u16) -> bool {
        self.free(port)
    }
    fn list(&self) -> Vec<Forwarded> {
        self.list()
    }
    fn set_listening(&self, ports: BTreeSet<u16>) {
        self.set_listening(ports);
    }
    fn stop(&self, port: u16) -> bool {
        self.stop(port)
    }
    fn connections(&self) -> u64 {
        self.connections()
    }
    fn put_attachment(&self, bytes: &[u8]) -> Result<(), SshError> {
        put_attachment(&self.config(), bytes)
    }
    fn send_file(&self, path: &Path, name: &str, transfer: &Transfer) -> Result<String, SshError> {
        send_file(&self.config(), path, name, transfer)
    }
    fn put_picture(&self, bytes: &[u8]) -> Result<(), SshError> {
        put_picture(&self.config(), bytes)
    }
    fn read_file(
        &self,
        path: &str,
        max: u64,
        cut: bool,
        mut into: &mut dyn Write,
        stop: &AtomicBool,
    ) -> Result<Facts, SshError> {
        read_file::read_file(&self.config(), path, max, cut, &mut into, stop)
    }
    fn read_revision(
        &self,
        of: (&str, &str, &str),
        max: u64,
        mut into: &mut dyn Write,
        stop: &AtomicBool,
    ) -> Result<Facts, SshError> {
        read_file::read_revision(&self.config(), of, max, &mut into, stop)
    }
    fn list_files(
        &self,
        root: &str,
        seen: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Option<Listing>, SshError> {
        read_file::list_files(&self.config(), root, seen, stop)
    }
    fn suspend(&self) {
        self.suspend();
    }
    fn resume(&self) {
        self.resume();
    }
    fn retry(&self) {
        self.retry();
    }
    fn probe(&self) {
        self.probe();
    }
    fn end(&self) {
        self.end();
    }
}
