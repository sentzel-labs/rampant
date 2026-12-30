//! The chat pane: its rows projected from the timeline, Markdown laid out
//! by block, the composer's completions and mentions, and the text of its
//! cards, notices and senders.

pub mod activation;
pub mod agent_report;
pub mod attachments;
pub mod away;
pub mod completion;
pub mod context;
pub mod diff;
pub mod facts;
pub mod file_match;
pub mod findings;
pub mod gist;
pub mod goal;
pub mod harness;
pub mod heartbeats;
pub mod markdown;
pub mod mentions;
pub mod model;
pub mod patch;
pub mod recall;
pub mod references;
pub mod rows;
pub mod sender;
pub mod status_items;
pub mod subagent_type;
pub mod watch_state;
pub mod watches;

#[cfg(test)]
pub(crate) mod fixtures;
