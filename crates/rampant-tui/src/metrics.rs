//! Metrics (`show-metrics`): outcome metrics of agent work per project, in
//! the main pane. A table per project, a row for it and one per agent, and
//! merges per week as a trend. `d` switches the window between 7, 30 and
//! 90 days, `r` asks again. Deliberately no pull request or line counts.

use rampant_protocol::{
    FetchBody, FetchError, FetchId, FetchReq, METRICS_WINDOWS, MetricsReport, Outcomes,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};

const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

#[derive(Default)]
pub struct MetricsView {
    /// Which of [`METRICS_WINDOWS`] it shows.
    window: usize,
    report: Option<MetricsReport>,
    error: Option<String>,
    /// Asked, not yet sent.
    waiting: bool,
    asked: Option<FetchId>,
}

impl MetricsView {
    pub fn new() -> Self {
        Self {
            window: 1,
            ..Self::default()
        }
    }

    fn days(&self) -> u32 {
        METRICS_WINDOWS[self.window]
    }

    fn ask(&mut self, out: &mut Out) {
        self.waiting = true;
        self.asked = None;
        out.fetch(FetchReq::Metrics {
            project: None,
            days: self.days(),
        });
    }

    fn lines(&self, ctx: &Ctx) -> Vec<Line<'static>> {
        let muted = ctx.styles.muted();
        let text = ctx.styles.text();
        let accent = ctx.styles.accent();
        let windows: Vec<Span> = (METRICS_WINDOWS.iter().enumerate())
            .flat_map(|(i, d)| {
                let style = if i == self.window { accent } else { muted };
                [Span::styled(format!("{d} days"), style), Span::raw("  ")]
            })
            .collect();
        let mut lines = vec![
            Line::default(),
            Line::from([vec![Span::raw("  ")], windows].concat()),
            Line::from(Span::styled(
                "  d window · r refresh · outcomes of merges rampant made",
                muted,
            )),
            Line::default(),
        ];
        if let Some(error) = &self.error {
            lines.push(Line::from(Span::styled(format!("  {error}"), muted)));
            return lines;
        }
        let Some(report) = &self.report else {
            lines.push(Line::from(Span::styled("  Counting…", muted)));
            return lines;
        };
        if report.projects.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("  No merges in the last {} days.", report.days),
                muted,
            )));
            return lines;
        }
        for p in &report.projects {
            lines.push(Line::from(Span::styled(format!("  {}", p.name), accent)));
            lines.push(Line::from(Span::styled(header(), muted)));
            lines.push(Line::from(Span::styled(row("all", &p.total), text)));
            if p.by_harness.len() > 1 {
                for (harness, o) in &p.by_harness {
                    let name = if harness.is_empty() { "?" } else { harness };
                    lines.push(Line::from(Span::styled(row(name, o), text)));
                }
            }
            let merges: Vec<u32> = p.weeks.iter().map(|w| w.merges).collect();
            lines.push(Line::from(vec![
                Span::styled("    merges per week ", muted),
                Span::styled(spark(&merges), accent),
            ]));
            lines.push(Line::default());
        }
        for (project, why) in &report.failed {
            lines.push(Line::from(Span::styled(
                format!("  {}: history unread, {why}", project.0),
                muted,
            )));
        }
        lines
    }
}

fn header() -> String {
    format!(
        "    {:<10} {:>6} {:>8} {:>8} {:>8} {:>4} {:>10} {:>9}",
        "agent", "merges", "lead", "reverted", "reworked", "ci", "tokens", "cost"
    )
}

fn row(name: &str, o: &Outcomes) -> String {
    format!(
        "    {:<10} {:>6} {:>8} {:>8} {:>8} {:>4} {:>10} {:>9}",
        name,
        o.merges,
        o.lead_median_ms.map_or("-".into(), duration),
        o.reverted,
        o.reworked,
        o.ci_rounds,
        tokens(o.tokens),
        o.cost_usd.map_or("-".into(), |c| format!("${c:.2}")),
    )
}

fn tokens(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{}k", n / 1_000),
        n => n.to_string(),
    }
}

/// A lead time as the largest unit or two that say it.
fn duration(ms: i64) -> String {
    let mins = ms / 60_000;
    match mins {
        m if m < 60 => format!("{m}m"),
        m if m < 48 * 60 => format!("{}h{:02}m", m / 60, m % 60),
        m => format!("{}d{}h", m / (24 * 60), m / 60 % 24),
    }
}

/// Values as bars of one row, the highest full.
fn spark(values: &[u32]) -> String {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    (values.iter())
        .map(|&v| match v {
            0 => ' ',
            v => BARS[((v as usize * BARS.len()).div_ceil(max as usize) - 1).min(7)],
        })
        .collect()
}

impl View for MetricsView {
    fn title(&self, _: &Ctx) -> String {
        "Metrics".to_owned()
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        self.ask(out);
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        Paragraph::new(self.lines(ctx)).render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "d") {
            self.window = (self.window + 1) % METRICS_WINDOWS.len();
            self.report = None;
            self.ask(out);
        } else if is(p, "r") {
            self.ask(out);
        } else if is(p, "escape") || is(p, "q") {
            out.ui(Ui::FocusSidebar);
        } else {
            return false;
        }
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.waiting && matches!(req, FetchReq::Metrics { .. }) {
            self.waiting = false;
            self.asked = Some(id);
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        match body {
            Ok(FetchBody::Metrics { report }) => {
                self.error = None;
                self.report = Some((**report).clone());
            }
            Err(FetchError::Superseded {}) => {}
            Err(FetchError::Internal { message } | FetchError::InvalidInput { message }) => {
                self.error = Some(message.clone());
            }
            Err(_) => self.error = Some("rampantd can't tell".into()),
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests;
