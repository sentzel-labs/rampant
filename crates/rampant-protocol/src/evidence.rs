//! Evidence bundles (`FetchReq::Evidence`): what rampantd itself saw run
//! and captured for a worktree's change, kept out of the agent's reach in
//! rampantd's database and data directory: the checks it ran and how they
//! went, the reward-hacking signals on the diff, CI results, the diff's
//! size, the tokens spent, and the screenshots taken. A merge freezes a
//! copy with its landing, so it outlives the worktree.

use serde::{Deserialize, Serialize};

use crate::WorktreeSignal;
use crate::index::ProjectId;

/// A worktree's evidence.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub project: ProjectId,
    /// The checkout's path.
    pub worktree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Each check run, the earliest first.
    #[serde(default)]
    pub checks: Vec<EvidenceCheck>,
    /// The reward-hacking signals as last checked.
    #[serde(default)]
    pub signals: Vec<WorktreeSignal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signals_checked_ms: Option<i64>,
    /// What CI watches told the worktree's agents, the earliest first.
    #[serde(default)]
    pub ci: Vec<EvidenceCi>,
    /// The diff against the base, as last measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffStats>,
    /// What the worktree's agents used, where they reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<EvidenceUsage>,
    #[serde(default)]
    pub artifacts: Vec<EvidenceArtifact>,
    /// The merge that froze this copy; `None` for a live record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landed: Option<EvidenceLanding>,
    /// The latest independent evaluation of the worktree's change
    /// (`review.evaluator` in `.rampant.yaml`). Advice only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation: Option<EvidenceEvaluation>,
}

/// What an evaluator, a fresh session that saw only the task, the evidence
/// and the diff, made of the change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceEvaluation {
    /// The evaluator's session.
    pub session: rampant_model::SessionId,
    /// `claude` or `pi`.
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The tree of the worktree's files it judged, what isn't committed
    /// included.
    pub tree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    /// Why, in its words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasons: String,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
}

/// An evaluator's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approve,
    Reject,
    /// It can't tell, or a human should decide.
    Escalate,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Escalate => "escalate",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "approve" => Some(Self::Approve),
            "reject" => Some(Self::Reject),
            "escalate" => Some(Self::Escalate),
            _ => None,
        }
    }
}

/// One run of one check.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceCheck {
    pub run_id: String,
    /// Runs of one pass of the ladder share it.
    pub round_id: String,
    pub check: String,
    /// `turn-end` or `merge`.
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// `None` when it timed out, was stopped or couldn't start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// `pass`, `fail` or `quarantined`.
    pub outcome: String,
    pub started_ms: i64,
    pub duration_ms: i64,
    #[serde(default)]
    pub passed: u32,
    /// Tests that failed, quarantined ones not included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failing: Vec<String>,
    /// Tests that failed while quarantined.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quarantined: Vec<String>,
    #[serde(default)]
    pub skipped: u32,
    /// The whole output, in rampantd's data directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
}

/// A CI notice an agent of the worktree got.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceCi {
    pub at_ms: i64,
    pub text: String,
}

/// The size of the worktree's changes since the merge base with its base,
/// what isn't committed included.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffStats {
    /// The base measured against.
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub at_ms: i64,
    pub files: Vec<FileStat>,
}

impl DiffStats {
    pub fn added(&self) -> u64 {
        self.files.iter().map(|f| f.added).sum()
    }
    pub fn removed(&self) -> u64 {
        self.files.iter().map(|f| f.removed).sum()
    }
}

/// One file's lines added and removed; both 0 for a binary file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStat {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EvidenceUsage {
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

/// A file Rampant captured in the worktree's sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceArtifact {
    /// `browser-screenshot` or `device-screenshot`.
    pub kind: String,
    /// The copy in rampantd's data directory.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceLanding {
    pub into: String,
    /// The base's commit after the merge.
    pub head: String,
    pub commits: u64,
    pub merged_at: i64,
}

/// Files a summary lists at most.
const LISTED_FILES: usize = 20;
/// Tests a check's line lists at most.
const LISTED_TESTS: usize = 10;

fn duration(ms: i64) -> String {
    match ms {
        ms if ms < 1000 => format!("{ms}ms"),
        ms if ms < 60_000 => format!("{:.1}s", ms as f64 / 1000.0),
        ms => format!("{}m{:02}s", ms / 60_000, ms % 60_000 / 1000),
    }
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

fn tests(label: &str, names: &[String]) -> String {
    let mut shown: Vec<String> = names
        .iter()
        .take(LISTED_TESTS)
        .map(|t| format!("`{t}`"))
        .collect();
    if names.len() > LISTED_TESTS {
        shown.push(format!("and {} more", names.len() - LISTED_TESTS));
    }
    format!("{label} {}", shown.join(", "))
}

impl EvidenceCheck {
    /// One line saying how it went.
    pub fn describe(&self) -> String {
        let exit = match self.exit_code {
            Some(code) => format!("exit {code}"),
            None => "no exit code".into(),
        };
        let mut out = format!(
            "{} `{}` ({}, {}, {exit}, {})",
            self.outcome.to_uppercase(),
            self.check,
            self.trigger,
            self.commit.as_deref().map_or("uncommitted", short),
            duration(self.duration_ms),
        );
        let counted = self.passed as usize + self.failing.len() + self.quarantined.len();
        if counted > 0 || self.skipped > 0 {
            out.push_str(&format!(
                ": {} passed, {} failed",
                self.passed,
                self.failing.len()
            ));
            if !self.quarantined.is_empty() {
                out.push_str(&format!(", {} quarantined", self.quarantined.len()));
            }
            if self.skipped > 0 {
                out.push_str(&format!(", {} skipped", self.skipped));
            }
        }
        if !self.failing.is_empty() {
            out.push_str(&format!("; {}", tests("failing:", &self.failing)));
        }
        if !self.quarantined.is_empty() {
            out.push_str(&format!("; {}", tests("quarantined:", &self.quarantined)));
        }
        out
    }
}

impl Evidence {
    /// The checks' latest runs, one per check, in the order first run.
    pub fn latest_checks(&self) -> Vec<&EvidenceCheck> {
        let mut out: Vec<&EvidenceCheck> = Vec::new();
        for run in &self.checks {
            match out.iter_mut().find(|r| r.check == run.check) {
                Some(slot) => *slot = run,
                None => out.push(run),
            }
        }
        out
    }

    /// The evidence as Markdown, for people, PR comments and evaluators.
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        let name = self.branch.as_deref().unwrap_or(&self.worktree);
        md.push_str(&format!("## Evidence for `{name}`\n\n"));
        md.push_str(&format!("Worktree: `{}`\n", self.worktree));
        if let Some(l) = &self.landed {
            md.push_str(&format!(
                "Merged into `{}` at `{}` ({} commit{})\n",
                l.into,
                short(&l.head),
                l.commits,
                if l.commits == 1 { "" } else { "s" }
            ));
        }
        md.push_str("\nRecorded by rampantd, outside the worktree: agents can't change it.\n");

        md.push_str("\n### Checks\n\n");
        if self.checks.is_empty() {
            md.push_str("No checks ran.\n");
        } else {
            let latest = self.latest_checks();
            let passing = latest.iter().filter(|r| r.outcome != "fail").count();
            md.push_str(&format!(
                "Latest: {passing} of {} check{} passing.\n\n",
                latest.len(),
                if latest.len() == 1 { "" } else { "s" }
            ));
            for run in &self.checks {
                md.push_str(&format!("- {}\n", run.describe()));
                if let Some(log) = &run.log {
                    md.push_str(&format!("  - log: `{log}`\n"));
                }
            }
        }

        md.push_str("\n### Reward-hacking signals\n\n");
        if self.signals_checked_ms.is_none() {
            md.push_str("Not checked.\n");
        } else if self.signals.is_empty() {
            md.push_str("None found.\n");
        } else {
            for s in &self.signals {
                md.push_str(&format!("- {}\n", s.describe()));
            }
        }

        md.push_str("\n### Diff\n\n");
        match &self.diff {
            None => md.push_str("Not measured.\n"),
            Some(d) => {
                md.push_str(&format!(
                    "{} file{} changed, +{} -{} against `{}`\n",
                    d.files.len(),
                    if d.files.len() == 1 { "" } else { "s" },
                    d.added(),
                    d.removed(),
                    d.base
                ));
                let mut files: Vec<&FileStat> = d.files.iter().collect();
                files.sort_by_key(|f| std::cmp::Reverse(f.added + f.removed));
                if !files.is_empty() {
                    md.push('\n');
                }
                for f in files.iter().take(LISTED_FILES) {
                    md.push_str(&format!("- `{}` +{} -{}\n", f.path, f.added, f.removed));
                }
                if files.len() > LISTED_FILES {
                    md.push_str(&format!("- and {} more\n", files.len() - LISTED_FILES));
                }
            }
        }

        if !self.ci.is_empty() {
            md.push_str("\n### CI\n\n");
            for n in &self.ci {
                let text = n.text.lines().next().unwrap_or("");
                md.push_str(&format!("- {text}\n"));
            }
        }

        if let Some(u) = &self.usage {
            md.push_str("\n### Cost\n\n");
            md.push_str(&format!("{} tokens", u.tokens));
            if let Some(cost) = u.cost_usd {
                md.push_str(&format!(", ${cost:.2}"));
            }
            md.push('\n');
        }

        if !self.artifacts.is_empty() {
            md.push_str("\n### Artifacts\n\n");
            for a in &self.artifacts {
                md.push_str(&format!("- {}: `{}`\n", a.kind, a.path));
            }
        }

        if let Some(e) = &self.evaluation {
            md.push_str("\n### Evaluation\n\n");
            let by = match &e.model {
                Some(model) => format!("{} ({model})", e.harness),
                None => e.harness.clone(),
            };
            match e.verdict {
                None => md.push_str(&format!("Running ({by}, tree `{}`).\n", short(&e.tree))),
                Some(v) => {
                    md.push_str(&format!(
                        "{} by an independent evaluator ({by}, tree `{}`). Advice only.\n",
                        v.as_str().to_uppercase(),
                        short(&e.tree)
                    ));
                    if !e.reasons.is_empty() {
                        md.push('\n');
                        for line in e.reasons.lines() {
                            md.push_str(&format!("> {line}\n"));
                        }
                    }
                }
            }
        }
        md
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SignalKind;

    fn run(check: &str, outcome: &str, exit: i32, failing: &[&str]) -> EvidenceCheck {
        EvidenceCheck {
            run_id: format!("{check}-{outcome}"),
            round_id: "r".into(),
            check: check.into(),
            trigger: "turn-end".into(),
            commit: Some("0123456789abcdef".into()),
            exit_code: Some(exit),
            outcome: outcome.into(),
            duration_ms: 1500,
            passed: 3,
            failing: failing.iter().map(|s| s.to_string()).collect(),
            log: Some("/data/checks/x.log".into()),
            ..EvidenceCheck::default()
        }
    }

    #[test]
    fn markdown_says_each_part() {
        let e = Evidence {
            project: ProjectId("p".into()),
            worktree: "/w".into(),
            branch: Some("feature".into()),
            checks: vec![
                run("test", "fail", 1, &["a::b"]),
                run("test", "pass", 0, &[]),
            ],
            signals: vec![WorktreeSignal {
                kind: SignalKind::TestSkipped,
                path: "src/x.rs".into(),
                line: Some(4),
                matched: "#[ignore]".into(),
                text: "#[ignore]".into(),
            }],
            signals_checked_ms: Some(1),
            diff: Some(DiffStats {
                base: "main".into(),
                head: None,
                at_ms: 1,
                files: vec![FileStat {
                    path: "src/x.rs".into(),
                    added: 5,
                    removed: 2,
                }],
            }),
            usage: Some(EvidenceUsage {
                tokens: 1200,
                cost_usd: Some(0.5),
            }),
            artifacts: vec![EvidenceArtifact {
                kind: "browser-screenshot".into(),
                path: "/data/evidence/a.png".into(),
                session: None,
                at_ms: 1,
            }],
            landed: Some(EvidenceLanding {
                into: "main".into(),
                head: "fedcba9876543210".into(),
                commits: 2,
                merged_at: 3,
            }),
            ..Evidence::default()
        };
        let md = e.to_markdown();
        for part in [
            "## Evidence for `feature`",
            "Merged into `main` at `fedcba9876` (2 commits)",
            "Latest: 1 of 1 check passing.",
            "- FAIL `test` (turn-end, 0123456789, exit 1, 1.5s): 3 passed, 1 failed; failing: `a::b`",
            "- PASS `test` (turn-end, 0123456789, exit 0, 1.5s): 3 passed, 0 failed",
            "  - log: `/data/checks/x.log`",
            "- test skipped: src/x.rs:4  #[ignore]",
            "1 file changed, +5 -2 against `main`",
            "1200 tokens, $0.50",
            "- browser-screenshot: `/data/evidence/a.png`",
        ] {
            assert!(md.contains(part), "{part:?} missing from:\n{md}");
        }
    }

    #[test]
    fn markdown_of_nothing_says_so() {
        let md = Evidence::default().to_markdown();
        assert!(md.contains("No checks ran."));
        assert!(md.contains("Not checked."));
        assert!(md.contains("Not measured."));
        assert!(!md.contains("### CI"));
    }
}
