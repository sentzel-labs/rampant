//! `rampant task`: the factory ledger of a project, for people and agents.
//! An agent adding a task is named as the one that added it.

use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use rampant_core::channel::ChannelPaths;
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchReq, ProjectId, Task, TaskCall, TaskState,
};

use crate::rampantd::Rampantd;

#[derive(Args)]
pub struct TaskCmd {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Add a task to the project's ledger. Its description is `--body`, else
    /// standard input when that isn't a terminal
    Add {
        #[arg(long)]
        title: String,
        /// What to do; `-` reads standard input
        #[arg(long)]
        body: Option<String>,
        /// What must hold for it to be done
        #[arg(long)]
        accept: Option<String>,
        /// A task it comes after; repeat for more
        #[arg(long = "after", value_name = "ID")]
        after: Vec<String>,
        /// Higher goes first among ready tasks
        #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
        priority: i32,
        #[command(flatten)]
        project: ProjectArg,
        #[arg(long)]
        json: bool,
    },
    /// List the project's tasks, or every project's with --all
    List {
        #[command(flatten)]
        project: ProjectArg,
        #[arg(long, conflicts_with = "project")]
        all: bool,
        /// Only tasks in this state: ready, running, needs_human, blocked,
        /// done or dropped
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show a task
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Drop a task that isn't done; its worktree is left as it is
    Drop { id: String },
    /// Mark a task done by hand; the tasks after it may start
    Done { id: String },
    /// Send a task that needs a human, or was dropped, back to its worker
    Retry {
        id: String,
        /// Told to the worker
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Args)]
struct ProjectArg {
    /// A directory in the project; by default the current one
    #[arg(long, value_name = "DIR")]
    project: Option<PathBuf>,
}

impl ProjectArg {
    fn id(&self, paths: &ChannelPaths) -> Result<ProjectId> {
        let dir = match &self.project {
            Some(p) => p.clone(),
            None => std::env::current_dir()?,
        };
        crate::act::project_id(paths, &dir)
    }
}

/// `12` or `#12`.
fn id(s: &str) -> Result<u64> {
    match s.trim().trim_start_matches('#').parse() {
        Ok(id) => Ok(id),
        Err(_) => bail!("{s} is not a task id"),
    }
}

pub fn run(paths: &ChannelPaths, cmd: TaskCmd) -> Result<ExitCode> {
    match cmd.command {
        Command::Add {
            title,
            body,
            accept,
            after,
            priority,
            project,
            json,
        } => {
            let body = match body.as_deref() {
                Some("-") => stdin()?,
                Some(b) => b.to_owned(),
                None if !std::io::IsTerminal::is_terminal(&std::io::stdin()) => stdin()?,
                None => String::new(),
            };
            let after = after.iter().map(|a| id(a)).collect::<Result<Vec<_>>>()?;
            let call = TaskCall::Add {
                project: project.id(paths)?,
                title,
                body,
                accept: accept.unwrap_or_default(),
                priority,
                after,
                from: crate::agent::me(),
            };
            let mut rampantd = Rampantd::connect(paths)?;
            match call_ledger(&mut rampantd, call)? {
                Some(Created::Task { id }) => {
                    if json {
                        println!("{}", serde_json::json!({ "id": id }));
                    } else {
                        let task = get(&mut rampantd, id)?;
                        println!("added task {id}, {}", task.state.as_str());
                    }
                }
                other => bail!(crate::unexpected("result", other)),
            }
        }
        Command::List {
            project,
            all,
            state,
            json,
        } => {
            let state = match state.as_deref() {
                Some(s) => Some(TaskState::parse(s).ok_or_else(|| {
                    anyhow::anyhow!(
                        "unknown state {s}: use ready, running, needs_human, blocked, done or \
                         dropped"
                    )
                })?),
                None => None,
            };
            let project = match all {
                true => None,
                false => Some(project.id(paths)?),
            };
            let mut rampantd = Rampantd::connect(paths)?;
            let mut tasks = list(&mut rampantd, project)?;
            tasks.retain(|t| state.is_none_or(|s| t.state == s));
            if json {
                println!("{}", serde_json::to_string_pretty(&tasks)?);
            } else {
                print!("{}", table(&tasks));
            }
        }
        Command::Show { id: which, json } => {
            let mut rampantd = Rampantd::connect(paths)?;
            let task = get(&mut rampantd, id(&which)?)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&task)?);
            } else {
                print!("{}", show(&task));
            }
        }
        Command::Drop { id: which } => {
            let mut rampantd = Rampantd::connect(paths)?;
            call_ledger(&mut rampantd, TaskCall::Drop { id: id(&which)? })?;
        }
        Command::Done { id: which } => {
            let mut rampantd = Rampantd::connect(paths)?;
            call_ledger(&mut rampantd, TaskCall::Done { id: id(&which)? })?;
        }
        Command::Retry { id: which, note } => {
            let mut rampantd = Rampantd::connect(paths)?;
            call_ledger(
                &mut rampantd,
                TaskCall::Retry {
                    id: id(&which)?,
                    note,
                },
            )?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn stdin() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

fn call_ledger(rampantd: &mut Rampantd<'_>, call: TaskCall) -> Result<Option<Created>> {
    match rampantd.act(Action::Task(call))? {
        ActResult::Done { created, .. } => Ok(created),
        ActResult::Rejected { reason } => bail!("{}", crate::fmt::rejection(&reason)),
    }
}

fn list(rampantd: &mut Rampantd<'_>, project: Option<ProjectId>) -> Result<Vec<Task>> {
    match rampantd.fetch(FetchReq::Tasks { project })? {
        Ok(FetchBody::Tasks { tasks }) => Ok(tasks),
        Ok(other) => bail!(crate::unexpected("fetch result", other)),
        Err(e) => bail!("rampantd couldn't list tasks: {e:?}"),
    }
}

fn get(rampantd: &mut Rampantd<'_>, id: u64) -> Result<Task> {
    match list(rampantd, None)?.into_iter().find(|t| t.id == id) {
        Some(t) => Ok(t),
        None => bail!("there is no task {id}"),
    }
}

/// The tasks as a table, by state, running first.
pub(crate) fn table(tasks: &[Task]) -> String {
    if tasks.is_empty() {
        return "no tasks\n".to_owned();
    }
    let mut out = format!("{:>4}  {:<11} {:>4}  {}\n", "id", "state", "prio", "title");
    for state in TaskState::ALL {
        for t in tasks.iter().filter(|t| t.state == state) {
            out.push_str(&format!(
                "{:>4}  {:<11} {:>4}  {}",
                t.id,
                t.state.as_str(),
                t.priority,
                t.title
            ));
            if !t.after.is_empty() {
                let after: Vec<String> = t.after.iter().map(u64::to_string).collect();
                out.push_str(&format!("  (after {})", after.join(", ")));
            }
            if let Some(w) = &t.worktree {
                out.push_str(&format!("  {w}"));
            }
            out.push('\n');
        }
    }
    out
}

fn show(t: &Task) -> String {
    let mut out = format!("task {}: {}\nstate: {}\n", t.id, t.title, t.state.as_str());
    if let Some(note) = &t.note {
        out.push_str(&format!("note: {note}\n"));
    }
    out.push_str(&format!("priority: {}\n", t.priority));
    if !t.after.is_empty() {
        let after: Vec<String> = t.after.iter().map(u64::to_string).collect();
        out.push_str(&format!("after: {}\n", after.join(", ")));
    }
    if let Some(w) = &t.worktree {
        out.push_str(&format!("worktree: {w}\n"));
    }
    if let Some(s) = &t.session {
        out.push_str(&format!("session: {s}\n"));
    }
    if !t.body.is_empty() {
        out.push_str(&format!("\n{}\n", t.body));
    }
    if !t.accept.is_empty() {
        out.push_str(&format!("\nacceptance criteria:\n{}\n", t.accept));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: u64, state: TaskState) -> Task {
        Task {
            id,
            project: ProjectId("p".into()),
            title: format!("t{id}"),
            body: String::new(),
            accept: String::new(),
            priority: 0,
            after: Vec::new(),
            state,
            note: None,
            worktree: None,
            session: None,
            added_by: None,
            created_ms: 0,
            updated_ms: 0,
            started_ms: None,
            finished_ms: None,
        }
    }

    #[test]
    fn ids_take_a_hash() {
        assert_eq!(id("#12").unwrap(), 12);
        assert_eq!(id("3").unwrap(), 3);
        assert!(id("x").is_err());
    }

    #[test]
    fn the_table_lists_running_first() {
        let mut b = task(2, TaskState::Blocked);
        b.after = vec![1];
        let mut a = task(1, TaskState::Running);
        a.worktree = Some("/w".into());
        let text = table(&[b, a]);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[1].contains("running") && lines[1].ends_with("/w"),
            "{text}"
        );
        assert!(lines[2].contains("(after 1)"), "{text}");
    }
}
