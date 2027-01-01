//! Outcome metrics of agent work (`FetchReq::Metrics`, `rampant ctl
//! metrics`): per project and harness, the merges rampantd made over a
//! window, how long they took from work starting in the worktree, which
//! were later reverted or reworked on their base, the CI results and tokens
//! their agents had.
//!
//! Merges are recorded as they land ([`record`], the `landings` table);
//! reverts and rework are read from the base's git history when asked:
//!
//! - **Reverted**: a later commit on the base whose message says
//!   `This reverts commit <sha>` of a commit the merge landed.
//! - **Reworked**: a commit on the base of its own, not the merge's, made
//!   within [`REWORK_DAYS`] days after it, that changes a file it touched.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use rampant_catalog::Tools;
use rampant_model::SessionId;
use rampant_protocol::{
    FetchBody, FetchError, MetricsReport, Outcomes, ProjectId, ProjectMetrics, REWORK_DAYS,
    WorktreeRef,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{Shared, now_ms};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const WEEK_MS: i64 = 7 * DAY_MS;
/// Commits of a base read for reverts and rework at most.
const SCAN: usize = 20_000;

/// Records a merge that moved `into` to `head`, landing `commits` commits.
pub(crate) fn record(
    shared: &Shared,
    worktree: &WorktreeRef,
    from: Option<SessionId>,
    merged: &rampant_worktree::land::Merged,
) {
    if !merged.moved {
        return;
    }
    let result = shared.with_db(|db| {
        insert(
            db,
            &Landing {
                project: worktree.project.0.clone(),
                worktree: worktree.path.clone(),
                branch: merged.branch.clone(),
                into: merged.into.clone(),
                head: merged.head.clone(),
                commits: merged.commits.unwrap_or(0),
                from: from.map(|s| s.to_string()),
                merged_at: now_ms(),
            },
        )
    });
    if let Err(e) = result {
        eprintln!("rampantd: cannot record a merge for metrics: {e}");
    }
}

/// A merge as [`record`] is told of it.
struct Landing {
    project: String,
    worktree: String,
    branch: String,
    into: String,
    head: String,
    commits: u64,
    from: Option<String>,
    merged_at: i64,
}

/// The sessions whose directory is `worktree` or below it.
const IN_WORKTREE: &str = "(cwd = ?1 OR substr(cwd, 1, length(?1) + 1) = ?1 || '/')";

fn insert(db: &Connection, l: &Landing) -> rusqlite::Result<()> {
    let first: Option<(String, String, i64)> = db
        .query_row(
            &format!(
                "SELECT session_id, harness, created_at FROM sessions WHERE {IN_WORKTREE} \
                 ORDER BY created_at LIMIT 1"
            ),
            [&l.worktree],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let asker: Option<(String, String)> = match &l.from {
        Some(id) => db
            .query_row(
                "SELECT session_id, harness FROM sessions WHERE session_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?,
        None => None,
    };
    let (session, harness) = match (asker, &first) {
        (Some(a), _) => (Some(a.0), Some(a.1)),
        (None, Some(f)) => (Some(f.0.clone()), Some(f.1.clone())),
        (None, None) => (None, None),
    };
    db.execute(
        "INSERT INTO landings (project_id, worktree, branch, into_branch, head, commits, \
         session_id, harness, started_at, merged_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            l.project,
            l.worktree,
            l.branch,
            l.into,
            l.head,
            l.commits as i64,
            session,
            harness,
            first.map(|f| f.2),
            l.merged_at
        ],
    )?;
    Ok(())
}

/// A recorded merge, with what the database knows of its worktree.
#[derive(Clone, Debug, Default)]
struct Merge {
    id: i64,
    project: String,
    into: String,
    head: String,
    commits: u64,
    harness: String,
    started_at: Option<i64>,
    merged_at: i64,
    ci_rounds: u32,
    tokens: u64,
    cost_usd: Option<f64>,
    escalations: Option<u32>,
}

/// What the base's history says of a merge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct After {
    reverted: bool,
    rework_files: u32,
}

/// Answers `FetchReq::Metrics`.
pub(crate) fn fetch(
    shared: &Shared,
    project: Option<&ProjectId>,
    days: u32,
) -> Result<FetchBody, FetchError> {
    let internal = |message: String| FetchError::Internal { message };
    let now = now_ms();
    let days = days.clamp(1, 3650);
    let since = now - i64::from(days) * DAY_MS;
    let (merges, projects) = shared
        .with_db(|db| -> rusqlite::Result<_> {
            Ok((
                merges(db, project.map(|p| p.0.as_str()), since)?,
                project_roots(db)?,
            ))
        })
        .map_err(|e| internal(e.to_string()))?;
    let tools = crate::worktree::tools(shared).map_err(internal)?;
    let mut after = HashMap::new();
    let mut failed = Vec::new();
    let mut by_project: BTreeMap<&str, Vec<&Merge>> = BTreeMap::new();
    for m in &merges {
        by_project.entry(&m.project).or_default().push(m);
    }
    for (id, list) in &by_project {
        let Some((_, root)) = projects.get(*id) else {
            continue;
        };
        match history_after(&tools, Path::new(root), list, now) {
            Ok(found) => after.extend(found),
            Err(e) => failed.push((ProjectId((*id).to_owned()), e)),
        }
    }
    let report = report(&merges, &after, &projects, days, since);
    Ok(FetchBody::Metrics {
        report: Box::new(MetricsReport { failed, ..report }),
    })
}

fn project_roots(db: &Connection) -> rusqlite::Result<HashMap<String, (String, String)>> {
    db.prepare("SELECT project_id, name, root FROM projects")?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect()
}

fn merges(db: &Connection, project: Option<&str>, since: i64) -> rusqlite::Result<Vec<Merge>> {
    let mut stmt = db.prepare(
        "SELECT id, project_id, into_branch, head, commits, coalesce(harness, ''), started_at, \
         merged_at, worktree FROM landings WHERE merged_at >= ?1 AND (?2 IS NULL OR project_id = ?2) \
         ORDER BY merged_at",
    )?;
    let rows = stmt
        .query_map(params![since, project], |r| {
            Ok((
                Merge {
                    id: r.get(0)?,
                    project: r.get(1)?,
                    into: r.get(2)?,
                    head: r.get(3)?,
                    commits: r.get::<_, i64>(4)? as u64,
                    harness: r.get(5)?,
                    started_at: r.get(6)?,
                    merged_at: r.get(7)?,
                    ..Merge::default()
                },
                r.get::<_, String>(8)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (mut m, worktree) in rows {
        let (ci, tokens, cost): (i64, Option<i64>, Option<f64>) = db.query_row(
            &format!(
                "WITH s AS (SELECT session_id FROM sessions WHERE {IN_WORKTREE}) SELECT \
                 (SELECT count(*) FROM ci_notices WHERE session IN s AND at_ms <= ?2), \
                 (SELECT sum(input + cache_read + cache_write + output) FROM chat_usage \
                  WHERE session_id IN s), \
                 (SELECT sum(cost_usd) FROM chat_usage WHERE session_id IN s)"
            ),
            params![worktree, m.merged_at],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        m.ci_rounds = ci as u32;
        m.tokens = tokens.unwrap_or(0) as u64;
        m.cost_usd = cost;
        m.escalations = escalations(db, &worktree)?;
        out.push(m);
    }
    Ok(out)
}

/// How often the agents of `worktree` asked for a human. rampantd doesn't
/// record that yet, so `None`: a "needs human" state fills this in.
fn escalations(_db: &Connection, _worktree: &str) -> rusqlite::Result<Option<u32>> {
    Ok(None)
}

/// One commit of a base's history.
#[derive(Debug, Default)]
struct Commit {
    sha: String,
    /// Committer time, in ms.
    at: i64,
    /// The commits its message says it reverts.
    reverts: Vec<String>,
    files: Vec<String>,
}

fn git(tools: &Tools, root: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = tools.command(&tools.git);
    cmd.arg("-C").arg(root).args(args);
    let out = rampant_core::spawn::output(&mut cmd).map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git log` in records of `\x1e<sha>\x1f<committer time>\x1f<message>\x1d`,
/// each followed by the files it changed.
fn log(tools: &Tools, root: &Path, extra: &[&str]) -> Result<Vec<Commit>, String> {
    let mut args = vec![
        "log",
        "--no-color",
        "--no-renames",
        "--format=%x1e%H%x1f%ct%x1f%B%x1d",
        "--name-only",
    ];
    args.extend_from_slice(extra);
    let text = git(tools, root, &args)?;
    Ok(parse_log(&text))
}

fn parse_log(text: &str) -> Vec<Commit> {
    let mut out = Vec::new();
    for record in text.split('\x1e').skip(1) {
        let (head, files) = record.split_once('\x1d').unwrap_or((record, ""));
        let mut parts = head.splitn(3, '\x1f');
        let sha = parts.next().unwrap_or_default().trim().to_owned();
        let at = parts
            .next()
            .unwrap_or_default()
            .trim()
            .parse::<i64>()
            .unwrap_or(0)
            * 1000;
        let body = parts.next().unwrap_or_default();
        out.push(Commit {
            sha,
            at,
            reverts: reverted_shas(body),
            files: (files.lines().map(str::trim))
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect(),
        });
    }
    out
}

/// The commits `message` says it reverts, as `git revert` words it.
fn reverted_shas(message: &str) -> Vec<String> {
    const MARK: &str = "This reverts commit ";
    let mut out = Vec::new();
    let mut rest = message;
    while let Some(at) = rest.find(MARK) {
        rest = &rest[at + MARK.len()..];
        let sha: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
        if sha.len() >= 7 {
            out.push(sha.to_ascii_lowercase());
        }
    }
    out
}

/// Reverts and rework of `merges`, all of one project, from its bases'
/// histories. A merge whose head its base no longer has is left out.
fn history_after(
    tools: &Tools,
    root: &Path,
    merges: &[&Merge],
    now: i64,
) -> Result<HashMap<i64, After>, String> {
    let mut out = HashMap::new();
    let mut bases: BTreeMap<&str, Vec<&Merge>> = BTreeMap::new();
    for m in merges {
        bases.entry(&m.into).or_default().push(m);
    }
    for (into, list) in bases {
        let earliest = list.iter().map(|m| m.merged_at).min().unwrap_or(now);
        // Committer times of a fast-forward are the commits' own, so the
        // base's commits since the earliest merge, with a day's slack.
        let since = format!("--since={}", (earliest - DAY_MS) / 1000);
        let max = format!("--max-count={SCAN}");
        let base = match log(tools, root, &[&since, &max, into, "--"]) {
            Ok(base) => base,
            // The base branch went: nothing to say of its merges.
            Err(_) => continue,
        };
        for m in list {
            let landed = if m.commits == 0 {
                Vec::new()
            } else {
                let n = format!("--max-count={}", m.commits);
                match log(tools, root, &["--first-parent", &n, &m.head, "--"]) {
                    Ok(landed) => landed,
                    Err(_) => continue,
                }
            };
            out.insert(m.id, judge(&landed, &base, m.merged_at));
        }
    }
    Ok(out)
}

/// What `base`'s commits say of a merge at `merged_at` that landed `landed`.
fn judge(landed: &[Commit], base: &[Commit], merged_at: i64) -> After {
    let own: HashSet<&str> = landed.iter().map(|c| c.sha.as_str()).collect();
    let files: HashSet<&str> = (landed.iter())
        .flat_map(|c| c.files.iter().map(String::as_str))
        .collect();
    let reverted = (base.iter())
        .filter(|c| !own.contains(c.sha.as_str()))
        .flat_map(|c| &c.reverts)
        .any(|r| own.iter().any(|sha| sha.starts_with(r.as_str())));
    let until = merged_at + i64::from(REWORK_DAYS) * DAY_MS;
    let mut again = HashSet::new();
    for c in base {
        if own.contains(c.sha.as_str()) || c.at <= merged_at / 1000 * 1000 || c.at > until {
            continue;
        }
        again.extend(
            c.files
                .iter()
                .map(String::as_str)
                .filter(|f| files.contains(f)),
        );
    }
    After {
        reverted,
        rework_files: again.len() as u32,
    }
}

fn report(
    merges: &[Merge],
    after: &HashMap<i64, After>,
    projects: &HashMap<String, (String, String)>,
    days: u32,
    since: i64,
) -> MetricsReport {
    let weeks = days.div_ceil(7) as usize;
    let mut by_project: BTreeMap<&str, Vec<&Merge>> = BTreeMap::new();
    for m in merges {
        by_project.entry(&m.project).or_default().push(m);
    }
    let projects = (by_project.into_iter())
        .map(|(id, list)| {
            let mut harnesses: BTreeMap<&str, Vec<&Merge>> = BTreeMap::new();
            let mut buckets = vec![Vec::new(); weeks];
            for m in &list {
                harnesses.entry(&m.harness).or_default().push(m);
                let week = ((m.merged_at - since).max(0) / WEEK_MS) as usize;
                buckets[week.min(weeks - 1)].push(*m);
            }
            ProjectMetrics {
                project: ProjectId(id.to_owned()),
                name: projects.get(id).map(|p| p.0.clone()).unwrap_or_default(),
                total: outcomes(&list, after),
                by_harness: (harnesses.into_iter())
                    .map(|(h, l)| (h.to_owned(), outcomes(&l, after)))
                    .collect(),
                weeks: buckets.iter().map(|l| outcomes(l, after)).collect(),
            }
        })
        .collect();
    MetricsReport {
        days,
        since_ms: since,
        projects,
        failed: Vec::new(),
    }
}

fn outcomes(merges: &[&Merge], after: &HashMap<i64, After>) -> Outcomes {
    let mut leads: Vec<i64> = (merges.iter())
        .filter_map(|m| m.started_at.map(|s| (m.merged_at - s).max(0)))
        .collect();
    leads.sort_unstable();
    let median = match leads.len() {
        0 => None,
        n if n % 2 == 1 => Some(leads[n / 2]),
        n => Some((leads[n / 2 - 1] + leads[n / 2]) / 2),
    };
    let mean = (!leads.is_empty()).then(|| leads.iter().sum::<i64>() / leads.len() as i64);
    let found = |m: &&Merge| after.get(&m.id).copied().unwrap_or_default();
    let costs: Vec<f64> = merges.iter().filter_map(|m| m.cost_usd).collect();
    let escalations: Vec<u32> = merges.iter().filter_map(|m| m.escalations).collect();
    Outcomes {
        merges: merges.len() as u32,
        lead_median_ms: median,
        lead_mean_ms: mean,
        reverted: merges.iter().filter(|m| found(m).reverted).count() as u32,
        reworked: merges.iter().filter(|m| found(m).rework_files > 0).count() as u32,
        rework_files: merges.iter().map(|m| found(m).rework_files).sum(),
        ci_rounds: merges.iter().map(|m| m.ci_rounds).sum(),
        tokens: merges.iter().map(|m| m.tokens).sum(),
        cost_usd: (!costs.is_empty()).then(|| costs.iter().sum()),
        escalations: (!escalations.is_empty()).then(|| escalations.iter().sum()),
    }
}

#[cfg(test)]
mod tests;
