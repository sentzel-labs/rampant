//! Outcome metrics of agent work (`FetchReq::Metrics`): what merged, how
//! long it took, and what came undone after. Deliberately no pull request
//! or line counts.

use serde::{Deserialize, Serialize};

use crate::index::ProjectId;

/// The windows the UI offers, in days.
pub const METRICS_WINDOWS: [u32; 3] = [7, 30, 90];

/// Days after a merge within which a change to a file it touched counts as
/// rework.
pub const REWORK_DAYS: u32 = 7;

/// Outcome metrics of every asked project over the last `days` days.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricsReport {
    pub days: u32,
    /// The window's start, in ms since the epoch.
    pub since_ms: i64,
    pub projects: Vec<ProjectMetrics>,
    /// Projects whose git history couldn't be read, with why: their merges
    /// count, their reverts and rework don't.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<(ProjectId, String)>,
}

/// One project's numbers, all of them and by agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectMetrics {
    pub project: ProjectId,
    pub name: String,
    pub total: Outcomes,
    /// By harness (`rampant_model::Harness::as_str`), "" where unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_harness: Vec<(String, Outcomes)>,
    /// Per week of the window, oldest first: the week starting at
    /// `since_ms + 7 days × index`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weeks: Vec<Outcomes>,
}

/// What merges in one slice of time came to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcomes {
    /// Merges rampantd made into a base branch.
    pub merges: u32,
    /// Median and mean time from work starting in the worktree to its
    /// merge, of the merges that know when it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_median_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_mean_ms: Option<i64>,
    /// Merges with a landed commit that a later commit on the base reverts.
    pub reverted: u32,
    /// Merges with a file the base changed again, in commits of its own,
    /// within [`REWORK_DAYS`] days.
    pub reworked: u32,
    /// The files of those merges changed again.
    pub rework_files: u32,
    /// CI results rampantd reported to the merged worktrees' agents.
    pub ci_rounds: u32,
    /// What the merged worktrees' agents used.
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Times their agents asked for a human, where rampantd records that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalations: Option<u32>,
}
