//! `rampant ctl metrics`: outcome metrics of agent work per project.

use std::path::PathBuf;

use anyhow::{Result, bail};
use rampant_core::channel::ChannelPaths;
use rampant_protocol::{FetchBody, FetchReq, MetricsReport, Outcomes};

use crate::rampantd::Rampantd;

/// Prints the metrics of the project `project` is in, else of every
/// project, over the last `days` days. False if rampantd couldn't say.
pub(crate) fn run(
    paths: &ChannelPaths,
    project: Option<PathBuf>,
    days: u32,
    json: bool,
) -> Result<bool> {
    let project = project
        .map(|p| crate::act::project_id(paths, &p))
        .transpose()?;
    let mut rampantd = Rampantd::connect(paths)?;
    let report = match rampantd.fetch(FetchReq::Metrics { project, days })? {
        Ok(FetchBody::Metrics { report }) => report,
        Ok(other) => bail!(crate::unexpected("fetch result", other)),
        Err(e) => bail!("rampantd couldn't compute metrics: {e:?}"),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", text(&report));
    }
    for (project, why) in &report.failed {
        eprintln!(
            "rampant: {}: git history couldn't be read: {why}",
            project.0
        );
    }
    Ok(report.failed.is_empty())
}

/// The report as a table, a row per project and per its harnesses.
fn text(report: &MetricsReport) -> String {
    let mut out = format!("last {} days\n", report.days);
    if report.projects.is_empty() {
        out.push_str("no merges\n");
        return out;
    }
    out.push_str(&format!(
        "{:<24} {:>6} {:>8} {:>7} {:>7} {:>4} {:>9}\n",
        "project", "merges", "lead", "revert", "rework", "ci", "cost"
    ));
    for p in &report.projects {
        out.push_str(&row(&p.name, &p.total));
        if p.by_harness.len() > 1 {
            for (harness, o) in &p.by_harness {
                let name = if harness.is_empty() { "?" } else { harness };
                out.push_str(&row(&format!("  {name}"), o));
            }
        }
        let trend: Vec<String> = p.weeks.iter().map(|w| w.merges.to_string()).collect();
        out.push_str(&format!("  merges per week: {}\n", trend.join(" ")));
    }
    out
}

fn row(name: &str, o: &Outcomes) -> String {
    format!(
        "{:<24} {:>6} {:>8} {:>7} {:>7} {:>4} {:>9}\n",
        name,
        o.merges,
        o.lead_median_ms.map_or("-".into(), duration),
        o.reverted,
        o.reworked,
        o.ci_rounds,
        o.cost_usd.map_or("-".into(), |c| format!("${c:.2}")),
    )
}

/// A lead time as the largest unit or two that say it.
pub(crate) fn duration(ms: i64) -> String {
    let mins = ms / 60_000;
    match mins {
        m if m < 60 => format!("{m}m"),
        m if m < 48 * 60 => format!("{}h{:02}m", m / 60, m % 60),
        m => format!("{}d{}h", m / (24 * 60), m / 60 % 24),
    }
}

#[cfg(test)]
mod tests {
    use rampant_protocol::{ProjectId, ProjectMetrics};

    use super::*;

    #[test]
    fn text_lists_projects_harnesses_and_weeks() {
        let o = |merges| Outcomes {
            merges,
            lead_median_ms: Some(90 * 60_000),
            cost_usd: Some(1.5),
            ..Outcomes::default()
        };
        let report = MetricsReport {
            days: 14,
            since_ms: 0,
            projects: vec![ProjectMetrics {
                project: ProjectId("p".into()),
                name: "proj".into(),
                total: o(3),
                by_harness: vec![("claude".into(), o(2)), ("pi".into(), o(1))],
                weeks: vec![o(1), o(2)],
            }],
            failed: Vec::new(),
        };
        let text = text(&report);
        assert!(
            text.contains("proj                          3    1h30m"),
            "{text}"
        );
        assert!(text.contains("  pi "), "{text}");
        assert!(text.contains("merges per week: 1 2"), "{text}");
        assert_eq!(duration(3 * 24 * 3_600_000 + 7_200_000), "3d2h");
    }
}
