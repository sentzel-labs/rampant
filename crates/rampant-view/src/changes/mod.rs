//! The changes panel without GPUI: a file's diff as rows, the files' tree,
//! the commit timeline's rows, review comments and the one being written,
//! following lines across reads, conflicts' sides, and what the panel says
//! of the writes it asks rampantd for.

pub mod acting;
pub mod comments;
pub mod conflict;
pub mod diff;
pub mod drafts;
pub mod items;
pub mod reading;
pub mod review;
pub mod timeline;
pub mod tree;

/// A commit's ID as the panel shows it: its first seven characters.
pub fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}
