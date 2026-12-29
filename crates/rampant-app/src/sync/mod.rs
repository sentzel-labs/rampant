//! The app's connection to rampantd.
//!
//! [`SyncHub`] is an app global owning the [`rampant_client::Client`]. A
//! thread blocks on the client's events and hands them over a bounded
//! channel to a foreground task, which applies them to [`state::SyncState`] in
//! batches and notifies each changed topic's cell once per batch.
//! Views hold a [`Lease`] per topic; see [`leases`] for how subscriptions
//! are shared and linger.
//!
//! The state, leases and launch stages are [`rampant_client::sync`]'s, so
//! other clients keep rampantd the same way.

mod hub;
pub mod state;

pub use hub::{Acked, AttentionEdges, Fetched, Lease, SyncHub, TopicCell};
pub use rampant_client::sync::{leases, stages};
pub use state::AttentionEdge;
