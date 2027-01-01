//! Rampant's processes, from rampantd's `Jobs` topic: each
//! worktree's jobs by who started them, with their memory, CPU, the ports
//! they listen on and whether they run away; processes Rampant didn't
//! start that work in a worktree; those left in removed worktrees.
//!
//! A job's line lists what can be done to it: stop it, stop flagging it,
//! copy a port's address, go to its agent or shell. While the sheet shows,
//! rampantd samples what it lists often (`WatchJobs`).

use rampant_client::JobsWatch;
use rampant_client::View as TopicView;
use rampant_protocol::{Action, Job, JobOwner, JobRole, JobsSnapshot, Topic, WorktreeRef};
use rampant_view::fmt::bytes;
use rampant_view::resources::{Chip, Memory, cpu, stop_label, stoppable, to_stop, under_pressure};
use ratatui::text::Span;

use super::sheet::{Act, Entry, Sheet, Source};
use crate::sidebar::Item;
use crate::views::{Ctx, View};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every worktree's, by worktree.
    All,
    /// One worktree's, as its hover card shows them.
    Worktree(WorktreeRef),
    /// Those that can be stopped, runaways first, as "Stop process…" lists
    /// them.
    ToStop,
    /// The ports Rampant's processes listen on, to copy one's address.
    Ports,
}

pub struct Processes {
    pub scope: Scope,
}

pub fn open(scope: Scope) -> Box<dyn View> {
    Box::new(Sheet::new(Processes { scope }))
}

fn jobs<'a>(ctx: &Ctx<'a>) -> Option<&'a JobsSnapshot> {
    match ctx.sync.view(&Topic::Jobs {})? {
        (TopicView::Jobs(s), _) => Some(s),
        _ => None,
    }
}

/// Who started `job`, as the sidebar names them.
fn owner(ctx: &Ctx, job: &Job) -> String {
    match &job.owner {
        JobOwner::Agent { session } => {
            (ctx.sidebar.agent(*session)).map_or_else(|| "an agent".to_owned(), |a| a.title.clone())
        }
        JobOwner::Terminal { terminal } => (ctx.sidebar.shells())
            .find(|s| s.id == *terminal)
            .map_or_else(|| "a shell".to_owned(), |s| s.name().to_owned()),
        JobOwner::Stray {} => "outside Rampant".to_owned(),
    }
}

fn role(job: &Job) -> &'static str {
    match job.role {
        JobRole::Runtime {} => "runtime",
        JobRole::Command {} => "command",
        JobRole::Foreground {} => "running",
        JobRole::Shell {} => "shell",
        JobRole::Stray {} => "process",
    }
}

/// A worktree as the sidebar labels it: its project and branch.
fn worktree_label(ctx: &Ctx, at: &WorktreeRef) -> String {
    match ctx.sidebar.worktree(at) {
        Some((project, group)) => format!("{} · {}", project.name, group.label),
        None => at.path.rsplit('/').next().unwrap_or(&at.path).to_owned(),
    }
}

/// `job`'s line, and what can be done to it.
fn line(ctx: &Ctx, s: &JobsSnapshot, job: &Job, now_ms: i64) -> Entry {
    let styles = ctx.styles;
    let mut spans = vec![
        Span::styled(format!("{:>8}", bytes(job.footprint)), styles.text()),
        Span::styled(
            format!("{:>6}  ", job.cpu.map(cpu).unwrap_or_default()),
            styles.muted(),
        ),
        Span::styled(owner(ctx, job), styles.text()),
        Span::styled(
            format!(" · {} · {}", role(job), job.command),
            styles.muted(),
        ),
    ];
    for port in &job.ports {
        spans.push(Span::styled(format!(" :{}", port.port), styles.accent()));
    }
    if !job.dismissed
        && let Some(chip) = Chip::of(s, job, now_ms)
    {
        let color = if chip.red {
            styles.colors.fail
        } else {
            styles.colors.wait
        };
        spans.push(Span::styled(
            format!("  ⚠ {}", chip.label),
            styles.fg(color),
        ));
    }
    Entry::spans(spans).act(Act::Choose(job.command.clone(), menu(ctx, job)))
}

/// What can be done to `job`.
fn menu(ctx: &Ctx, job: &Job) -> Vec<Entry> {
    let styles = ctx.styles;
    let mut out = Vec::new();
    if stoppable(job) {
        out.push(Entry::text(stop_label(job), styles.text()).act(Act::Send {
            action: Action::StopJob {
                pid: job.pid,
                start_us: job.start_us,
            },
            what: format!("Stopped {}", job.command),
        }));
    }
    if job.runaway.is_some() && !job.dismissed {
        out.push(
            Entry::text("Don't flag it while it runs", styles.text()).act(Act::Send {
                action: Action::DismissRunaway {
                    pid: job.pid,
                    start_us: job.start_us,
                },
                what: format!("{} is no longer flagged", job.command),
            }),
        );
    }
    for port in &job.ports {
        let url = port
            .named_origin()
            .map_or_else(|| format!("http://localhost:{}", port.port), str::to_owned);
        out.push(
            Entry::text(format!("Copy {url}"), styles.text()).act(Act::Copy {
                what: url.clone(),
                text: url,
            }),
        );
    }
    match &job.owner {
        JobOwner::Agent { session } => out.push(
            Entry::text("Go to its agent", styles.text()).act(Act::Open(Item::Session(*session))),
        ),
        JobOwner::Terminal { terminal } => out.push(
            Entry::text("Go to its shell", styles.text()).act(Act::Open(Item::Shell(*terminal))),
        ),
        JobOwner::Stray {} => {}
    }
    out.push(
        Entry::text(format!("Copy its pid, {}", job.pid), styles.text()).act(Act::Copy {
            text: job.pid.to_string(),
            what: format!("pid {}", job.pid),
        }),
    );
    out
}

/// Runaways first, then the heaviest.
fn order(jobs: &mut [&Job]) {
    jobs.sort_by_key(|j| {
        (
            j.runaway.is_none() || j.dismissed,
            std::cmp::Reverse(j.footprint),
        )
    });
}

impl Source for Processes {
    fn title(&self, ctx: &Ctx) -> String {
        match &self.scope {
            Scope::All => "Processes".to_owned(),
            Scope::Worktree(at) => format!("Processes in {}", worktree_label(ctx, at)),
            Scope::ToStop => "Stop a process".to_owned(),
            Scope::Ports => "Ports".to_owned(),
        }
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Jobs {}]
    }

    fn jobs_watch(&self) -> Option<JobsWatch> {
        Some(JobsWatch {
            worktrees: match &self.scope {
                Scope::Worktree(at) => vec![at.clone()],
                _ => Vec::new(),
            },
            all_worktrees: !matches!(self.scope, Scope::Worktree(_)),
            ports: true,
        })
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let styles = ctx.styles;
        let Some(s) = jobs(ctx) else {
            return vec![Entry::text(
                "Waiting for rampantd's first sample…",
                styles.faint(),
            )];
        };
        let now_ms = rampant_core::clock::now_ms();
        let mut out = Vec::new();
        match &self.scope {
            Scope::ToStop => {
                let jobs = to_stop(s);
                if jobs.is_empty() {
                    out.push(Entry::text("Nothing to stop.", styles.muted()));
                }
                out.extend(jobs.into_iter().map(|j| line(ctx, s, j, now_ms)));
                return out;
            }
            Scope::Worktree(at) => {
                let mut jobs: Vec<&Job> = rampant_view::resources::in_worktree(s, at).collect();
                order(&mut jobs);
                let total: u64 = jobs.iter().map(|j| j.footprint).sum();
                out.push(Entry::text(
                    format!("{} in {} jobs", bytes(total), jobs.len()),
                    styles.muted(),
                ));
                if jobs.is_empty() {
                    out.push(Entry::text("Nothing runs here.", styles.muted()));
                }
                out.extend(jobs.into_iter().map(|j| line(ctx, s, j, now_ms)));
                return out;
            }
            Scope::Ports => {
                let mut jobs: Vec<&Job> = s.jobs.iter().filter(|j| !j.ports.is_empty()).collect();
                jobs.sort_by_key(|j| j.ports.first().map(|p| p.port));
                if jobs.is_empty() {
                    out.push(Entry::text(
                        "No process of Rampant's listens on a port.",
                        styles.muted(),
                    ));
                }
                out.extend(jobs.into_iter().map(|j| line(ctx, s, j, now_ms)));
                return out;
            }
            Scope::All => {}
        }
        let memory = Memory::of(s, None).summary();
        let mut head = format!(
            "Agents {} · shells {} · rampantd {}",
            memory.agents, memory.terminals, memory.daemon
        );
        if under_pressure(s) {
            head.push_str(" · the system is short of memory");
        }
        out.push(Entry::text(head, styles.muted()));
        // By worktree, in the sidebar's order; then what is in none.
        let mut places: Vec<Option<WorktreeRef>> = Vec::new();
        for job in &s.jobs {
            if !places.contains(&job.worktree) {
                places.push(job.worktree.clone());
            }
        }
        let rank = |w: &Option<WorktreeRef>| match w {
            Some(at) => (ctx.sidebar.projects.iter().enumerate())
                .find_map(|(i, p)| {
                    let j = p.worktrees.iter().position(|g| g.path == at.path)?;
                    (p.id == at.project).then_some((0, i, j))
                })
                .unwrap_or((1, 0, 0)),
            None => (2, 0, 0),
        };
        places.sort_by_key(rank);
        for place in places {
            let mut jobs: Vec<&Job> = (s.jobs.iter()).filter(|j| j.worktree == place).collect();
            order(&mut jobs);
            let total: u64 = jobs.iter().map(|j| j.footprint).sum();
            let label = match &place {
                Some(at) => worktree_label(ctx, at),
                None => "Not in a worktree".to_owned(),
            };
            out.push(Entry::blank());
            out.push(Entry::spans(vec![
                Span::styled(label, styles.strong()),
                Span::styled(format!("  {}", bytes(total)), styles.muted()),
            ]));
            out.extend(jobs.into_iter().map(|j| line(ctx, s, j, now_ms)));
        }
        for gone in &s.removed {
            let name = gone
                .branch
                .clone()
                .unwrap_or_else(|| gone.worktree.path.clone());
            out.push(Entry::blank());
            out.push(Entry::text(
                format!("Removed worktree {name}"),
                styles.strong(),
            ));
        }
        if s.jobs.is_empty() {
            out.push(Entry::text("Nothing runs.", styles.muted()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attention::tests::{job, snapshot};
    use crate::testing::sid;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn a_job_lists_what_can_be_done_to_it() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let ctx = app.ctx(true, std::time::Instant::now());
        let mut cmd = job(
            JobOwner::Agent { session: sid(1) },
            JobRole::Command {},
            42,
            300 * MB,
        );
        cmd.command = "npm run dev".into();
        cmd.ports = vec![rampant_protocol::Port {
            port: 3000,
            web: Some(true),
            named_url: None,
        }];
        let s = snapshot(vec![cmd.clone()]);
        let entry = line(&ctx, &s, &cmd, 0);
        let text = entry.plain();
        assert!(text.contains("300 MB"), "{text}");
        assert!(
            text.contains("fix the bug · command · npm run dev :3000"),
            "{text}"
        );
        let Some(Act::Choose(_, menu)) = entry.act else {
            panic!("a menu");
        };
        let labels: Vec<_> = menu.iter().map(Entry::plain).collect();
        assert_eq!(
            labels,
            [
                "Stop npm run dev · pid 42",
                "Copy http://localhost:3000",
                "Go to its agent",
                "Copy its pid, 42"
            ]
        );
    }
}
