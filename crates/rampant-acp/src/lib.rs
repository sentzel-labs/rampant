//! The Agent Client Protocol as rampant sees it: one agent process per run,
//! speaking JSON-RPC 2.0 as newline-delimited JSON on stdio.
//!
//! - [`wire`]: message classification and the frames rampant writes.
//! - [`AcpMapper`]: one run's evidence, both directions in the order the
//!   shim observed them, as canonical events. ACP doesn't echo what the
//!   client writes, so rampant's own writes ([`RunEvidence::In`]) are
//!   evidence too: a prompt starts its turn when it is written, and an
//!   answer resolves its request when it is written.
//! - [`Dialect`]: what differs between agents speaking ACP: tool names and
//!   input keys, requests beyond the protocol's own, and how failures
//!   read.
//!
//! [`RunEvidence::In`]: rampant_model::RunEvidence::In

mod dialect;
mod mapper;
pub mod wire;

pub use dialect::{Dialect, PlainAcp, Route, acp_tool_kind, permission_kind};
pub use mapper::{
    AcpMapper, commands, line_tool_output as tool_output, tool_image, tool_output as update_output,
};
