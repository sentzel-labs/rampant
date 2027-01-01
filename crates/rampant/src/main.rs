use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use rampant_core::channel::ChannelPaths;

mod act;
mod add;
mod agent;
mod bridge;
mod browser;
mod closed_stdout;
mod complete;
mod config;
mod ctl;
mod daemon;
mod device;
mod doctor;
mod fmt;
mod fold;
mod history;
mod launch_agent;
mod layout;
mod metrics;
mod open;
mod pane;
mod peek;
mod rampantd;
mod search;
mod secret;
mod statusbar;
mod task;
mod terminal;
mod tui;
mod update;
mod watch;
mod worktree;

#[derive(Parser)]
#[command(
    name = "rampant",
    about = "Agent session manager",
    long_about = "Agent session manager. Run without a command, it opens the terminal UI \
                  (`rampant tui`)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Open a directory as a project in the running terminal UI, or start
    /// the terminal UI on it here; or open a Rampant link the same way
    Open(open::Args),
    /// Create a worktree with an agent in it, on a new branch, an existing
    /// one or a remote's (`origin/<branch>`): short for `worktree add`
    Add(add::Args),
    /// Request a temporary credential file from the current chat
    #[command(subcommand)]
    Secret(secret::Command),
    /// Inspect and control rampant from scripts, agents and tests
    #[command(subcommand)]
    Ctl(ctl::Ctl),
    /// Bridge a framed SSH stream to this channel's daemon or a terminal shim
    Bridge(bridge::BridgeCmd),
    /// List, read, message, wait on, start and control agents
    Agent(agent::AgentCmd),
    /// Search and read past sessions of every harness
    History(history::HistoryCmd),
    /// Add, list, drop and retry tasks of a project's factory ledger, which
    /// rampantd starts agents on in worktrees of their own
    Task(task::TaskCmd),
    /// Run commands in terminal tabs or splits, and list, read or close terminals
    Terminal(terminal::Terminal),
    /// Inspect and arrange the panes of a worktree
    Pane(pane::Pane),
    /// Open a chat's local web page in the user's browser, and read or use
    /// it in rampant's headless browser
    #[command(subcommand)]
    Browser(browser::Command),
    /// List, check and control your own status bar items, the programs in
    /// the `statusbar` folder
    Statusbar(statusbar::Statusbar),
    /// Use an iOS Simulator of the worktree's own, on a Mac. Off unless
    /// `devices.enabled` is set in the config file
    #[command(subcommand)]
    Device(device::Command),
    /// Create, list, rebase, merge and remove worktrees, and restore removed
    /// ones
    #[command(subcommand)]
    Worktree(worktree::UserWorktree),
    /// Find, check and show the config file, `config.yaml`
    #[command(subcommand)]
    Config(config::ConfigCmd),
    /// Check this installation and channel and print a shareable report
    Doctor(doctor::Args),
    /// Print a guide for agents using rampant: by default the main one,
    /// on agents, history and the rest; `browser` for opening, reading and
    /// using a chat's local page, `terminal` for running commands in terminals,
    /// `device` for an iOS Simulator of the worktree's own, off unless
    /// `devices.enabled` is set,
    /// `coordinator` for running work across agents,
    /// `watch` for adding a background watch,
    /// `statusbar` for making a status bar item,
    /// `merge`, `rebase` or `pr` for working on the current branch,
    /// `worktree` for starting tasks in new worktrees
    Skill {
        #[arg(value_enum)]
        topic: Option<SkillTopic>,
    },
    /// Install the latest rampant release over this installation, after
    /// showing its release notes, and restart rampantd into it; agents and
    /// terminals keep running
    Update(update::UpdateCmd),
    /// Print the release notes of this rampant and the releases before it
    Changelog(update::ChangelogCmd),
    /// Print the script that turns on Tab completion in a shell. Add its line
    /// to the shell's startup file:
    ///
    /// zsh, in ~/.zshrc after compinit: source <(rampant completions zsh)
    ///
    /// bash, in ~/.bashrc: eval "$(rampant completions bash)"
    ///
    /// fish, in ~/.config/fish/config.fish: rampant completions fish | source
    Completions {
        #[arg(value_enum)]
        shell: complete::ShellName,
    },
    /// Open the terminal UI on this channel, as `rampant` alone does.
    /// Runs `rampant-tui`, installed beside rampant
    Tui {
        /// Passed on to rampant-tui
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
        args: Vec<std::ffi::OsString>,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum Split {
    Right,
    Left,
    Up,
    Down,
}

impl From<Split> for rampant_protocol::layout::Direction {
    fn from(split: Split) -> Self {
        match split {
            Split::Right => Self::Right,
            Split::Left => Self::Left,
            Split::Up => Self::Up,
            Split::Down => Self::Down,
        }
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum SkillTopic {
    Browser,
    Terminal,
    Device,
    Coordinator,
    Watch,
    Statusbar,
    Merge,
    Rebase,
    Pr,
    Worktree,
}

fn main() -> Result<ExitCode> {
    // What the shell asks on Tab; it exits then.
    complete::answer();
    // The crash reporter resolves channel paths outside the probe deadline
    // and prints private details even for panics caught by a probe.
    if std::env::args_os().nth(1).is_some_and(|s| s == "doctor") {
        std::panic::set_hook(Box::new(|_| {}));
        return Ok(match std::panic::catch_unwind(run) {
            Ok(Ok(code)) => code,
            Ok(Err(error)) => {
                closed_stdout::check(&error);
                doctor::internal_error()
            }
            Err(_) => doctor::internal_error(),
        });
    }
    rampant_core::startup("rampant", rampant_build::BUILD_ID);
    closed_stdout::install();
    run().inspect_err(closed_stdout::check)
}

fn run() -> Result<ExitCode> {
    let command = Cli::try_parse()
        .unwrap_or_else(|error| {
            if error.use_stderr() {
                match std::env::args_os()
                    .nth(1)
                    .as_deref()
                    .and_then(|s| s.to_str())
                {
                    Some("secret") => {
                        eprintln!("usage: rampant secret request NAME --purpose PURPOSE")
                    }
                    Some("doctor") => eprintln!("usage: rampant doctor [--plain | --json]"),
                    _ => error.exit(),
                }
                std::process::exit(2);
            }
            error.exit()
        })
        .command;
    // `rampant` alone opens the terminal UI.
    let Some(command) = command else {
        return tui::run(Vec::new());
    };
    if let Commands::Secret(cmd) = command {
        return Ok(secret::run(cmd));
    }
    if let Commands::Doctor(args) = command {
        return doctor::run(args);
    }
    if let Commands::Bridge(args) = command {
        return Ok(bridge::run(args));
    }
    if let Commands::Skill { topic } = command {
        if matches!(topic, Some(SkillTopic::Device)) && !config::devices_on() {
            println!("{}", device::no_guide());
            return Ok(ExitCode::SUCCESS);
        }
        print!(
            "{}",
            match topic {
                None => rampant_core::skill::BODY,
                Some(SkillTopic::Browser) => rampant_core::skill::BROWSER,
                Some(SkillTopic::Terminal) => rampant_core::skill::TERMINAL,
                Some(SkillTopic::Device) => rampant_core::skill::DEVICE,
                Some(SkillTopic::Coordinator) => rampant_core::skill::COORDINATOR,
                Some(SkillTopic::Watch) => rampant_core::skill::WATCH,
                Some(SkillTopic::Statusbar) => rampant_core::skill::STATUSBAR,
                Some(SkillTopic::Merge) => rampant_core::skill::MERGE,
                Some(SkillTopic::Rebase) => rampant_core::skill::REBASE,
                Some(SkillTopic::Pr) => rampant_core::skill::PR,
                Some(SkillTopic::Worktree) => rampant_core::skill::WORKTREE,
            }
        );
        if topic.is_none() && config::devices_on() {
            print!("{}", rampant_core::skill::DEVICE_GUIDE);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Commands::Completions { shell } = command {
        complete::print(shell)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Commands::Changelog(cmd) = &command {
        return Ok(update::changelog(cmd));
    }
    if let Commands::Tui { args } = command {
        return tui::run(args);
    }
    let paths = ChannelPaths::current()?;
    match command {
        Commands::Open(args) => open::run(&paths, args),
        Commands::Add(args) => {
            add::run(&paths, args)?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Ctl(cmd) => ctl::run(&paths, cmd),
        Commands::Secret(_)
        | Commands::Doctor(_)
        | Commands::Bridge(_)
        | Commands::Skill { .. }
        | Commands::Completions { .. }
        | Commands::Changelog(_)
        | Commands::Tui { .. } => {
            unreachable!("handled above")
        }
        Commands::Update(cmd) => update::run(&paths, &cmd),
        Commands::Agent(cmd) => agent::run(&paths, cmd),
        Commands::History(cmd) => {
            history::run(&paths, cmd)?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Pane(p) => pane::run(&paths, p),
        Commands::Task(t) => task::run(&paths, t),
        Commands::Terminal(t) => terminal::run(&paths, t),
        Commands::Device(cmd) => device::run(&paths, cmd),
        Commands::Browser(cmd) => {
            browser::run(&paths, cmd)?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Statusbar(args) => statusbar::run(&paths, args),
        Commands::Worktree(w) => Ok(exit_code(worktree::run_user(&paths, w)?)),
        Commands::Config(c) => Ok(exit_code(config::run(&paths, c)?)),
    }
}

pub(crate) use daemon::{config, connection_event, fetch_failed, request, respond, unexpected};

fn exit_code(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `rampant` command the guides show parses.
    #[test]
    fn the_skill_s_commands_parse() {
        use clap::Parser as _;
        let guides = [
            rampant_core::skill::BODY,
            rampant_core::skill::BROWSER,
            rampant_core::skill::TERMINAL,
            rampant_core::skill::DEVICE,
            rampant_core::skill::COORDINATOR,
            rampant_core::skill::WATCH,
            rampant_core::skill::STATUSBAR,
            rampant_core::skill::MERGE,
            rampant_core::skill::REBASE,
            rampant_core::skill::PR,
            rampant_core::skill::WORKTREE,
        ];
        let mut seen = 0;
        for guide in guides {
            let mut in_block = false;
            let mut here = 0;
            for line in guide.lines() {
                let line = line.trim();
                if line.starts_with("```") {
                    in_block = !in_block;
                    continue;
                }
                if !in_block || !line.starts_with("rampant ") {
                    continue;
                }
                // Drops a trailing comment and fills in placeholders.
                let command = line
                    .split("  #")
                    .next()
                    .unwrap()
                    .replace("<terminal-id>", "01JEB6R2A1B2C3D4E5F6G7H8J0");
                let words = shlex::split(&command).unwrap_or_else(|| panic!("{line}"));
                if let Err(e) = Cli::try_parse_from(&words) {
                    panic!("{line}: {e}");
                }
                here += 1;
            }
            assert!(!in_block, "unclosed code fence");
            assert!(here > 0, "a guide shows no rampant command");
            seen += here;
        }
        assert!(seen > 20, "{seen} commands");
    }
}
