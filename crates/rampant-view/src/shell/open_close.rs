//! Closing a project: the drafts its close plan ends, which are saved
//! before it goes.

use std::collections::BTreeSet;

use rampant_model::SessionId;
use rampant_protocol::ProjectClosePlan;
use rampant_protocol::layout::Binding;

/// The sessions whose drafts closing by `plan` ends: its agents, side
/// chats and those its tabs show.
pub fn close_drafts(plan: &ProjectClosePlan) -> BTreeSet<SessionId> {
    plan.agents
        .iter()
        .chain(&plan.side_chats)
        .copied()
        .chain(plan.tabs.iter().flat_map(|tab| &tab.panes).filter_map(
            |(_, binding)| match binding {
                Binding::Agent { session } => Some(*session),
                Binding::Terminal { .. } => None,
            },
        ))
        .collect()
}
