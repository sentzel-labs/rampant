//! The metrics page in the app, its report answered by hand.

use crossterm::event::KeyCode;
use rampant_protocol::{FetchBody, FetchReq, MetricsReport, Outcomes, ProjectId, ProjectMetrics};

use crate::history::tests::Harness;

fn metrics(r: &FetchReq) -> bool {
    matches!(r, FetchReq::Metrics { .. })
}

fn report(days: u32) -> MetricsReport {
    let o = |merges, reverted| Outcomes {
        merges,
        reverted,
        reworked: 1,
        lead_median_ms: Some(2 * 3_600_000 + 5 * 60_000),
        ci_rounds: 4,
        tokens: 12_345,
        cost_usd: Some(3.25),
        ..Outcomes::default()
    };
    MetricsReport {
        days,
        since_ms: 0,
        projects: vec![ProjectMetrics {
            project: ProjectId("p".into()),
            name: "alpha".into(),
            total: o(3, 1),
            by_harness: vec![("claude".into(), o(2, 1)), ("pi".into(), o(1, 0))],
            weeks: vec![o(0, 0), o(1, 0), o(2, 1)],
        }],
        failed: Vec::new(),
    }
}

#[test]
fn it_shows_a_table_per_project_and_switches_windows() {
    let mut h = Harness::new(Vec::new());
    h.run("show-metrics");
    let req = h.reply(
        metrics,
        FetchBody::Metrics {
            report: Box::new(report(30)),
        },
    );
    assert_eq!(
        req,
        FetchReq::Metrics {
            project: None,
            days: 30
        }
    );
    let text = h.screen();
    for want in [
        "30 days",
        "alpha",
        "merges",
        "reverted",
        "reworked",
        "2h05m",
        "12k",
        "$3.25",
        "claude",
        "pi",
        "merges per week",
        "█",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert!(!text.contains("lines"), "{text}");

    h.press(KeyCode::Char('d'));
    let req = h.reply(
        metrics,
        FetchBody::Metrics {
            report: Box::new(MetricsReport {
                days: 90,
                ..MetricsReport::default()
            }),
        },
    );
    assert_eq!(
        req,
        FetchReq::Metrics {
            project: None,
            days: 90
        }
    );
    assert!(h.screen().contains("No merges in the last 90 days."));
}
