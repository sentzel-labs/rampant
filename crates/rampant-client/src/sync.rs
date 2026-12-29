//! What a UI keeps of rampantd from the client's events, without GPUI:
//! [`state::SyncState`] holds the connection's status and the topic views,
//! [`leases`] shares one subscription between the views holding a topic,
//! and [`stages`] logs when each stage of a launch was reached.

pub mod leases;
pub mod stages;
pub mod state;
