//! The guides for agents using rampant: `rampant skill` prints [`BODY`], and the
//! agents rampant runs get it as the `rampant` skill, [`SKILL_MD`], through
//! rampantd's plugin. [`COORDINATOR`] teaches running work across agents,
//! also a skill, [`COORDINATOR_SKILL_MD`]; [`MERGE`] is the steps a worker
//! follows to merge its own branch, which a coordinator tells it to read
//! with `rampant skill merge`. The guide keeps what an agent must know before
//! it would look further, and points to [`BROWSER`] and [`TERMINAL`] for
//! the rest on those; [`WATCH`] is how to add a background
//! watch, which the guide points to as `rampant skill watch`, and
//! [`STATUSBAR`] how to make a status bar item. [`MERGE`],
//! [`REBASE`], [`PR`], [`WORKTREE`] and [`COORDINATOR_ROLE`] are also what
//! rampantd puts ahead of a typed `/merge`, `/rebase`, `/pr`, `/worktree` or
//! `/coordinator`.

/// The guide.
pub const BODY: &str = include_str!("skill.md");

/// What every agent rampant runs is told as it starts, resumes or forks, in
/// its system prompt where its harness has one: that it runs in rampant, and
/// where to learn what that gives it. The skill, which a harness loads
/// when its description matches the task, has the detail.
pub const HINT: &str =
    "You run inside rampant. The `rampant` command reaches the other agents and the \
user's terminal tabs; the rampant skill has details, and the rampant-coordinator skill \
covers running work across several agents.\n\
- When asked to monitor CI (a PR's, or a branch pushed without one) or waiting on it, finish pushing, run \
`rampant agent ci watch --success` (add `--head <full-sha>` after pushing), handle the result, \
then yield if waiting. Unwatch when done with `rampant agent ci unwatch`.
- To come back to something later (a deploy, a job), don't sleep in your turn: \
`rampant agent heartbeat add \"<what to check>\" --in 10m` (or --every). \
If a cheap lookup can tell whether there is work, add a watch, which wakes you only \
then: `rampant skill watch`.\n\
- When the user asks to continue this conversation or its work in a worktree, or another \
one, run `rampant agent move --branch <name>` (or `--worktree <name>`) and end your turn: \
you go on there by yourself. Don't create the worktree or copy files first. Add \
`--with-changes` only if they asked to bring uncommitted changes.\n\
- To show the user an image or video you made or found (a screenshot, a chart, a \
recording), embed it with its absolute path, `![what it shows](/abs/path.png)` or \
`![what it shows](/abs/path.mp4)`; the chat draws images and plays videos.\n\
- Use a question card only when the question is clear on its own. If it needs explaining, \
or the user answered with a question of their own, explain in a normal reply, ask at the \
end and end your turn.";

/// The guide as a skill file: [`BODY`] under the frontmatter that tells
/// an agent when to load it.
pub const SKILL_MD: &str = concat!(
    "---\n",
    "name: rampant\n",
    "description: See, message and start other rampant agents, read \
     past sessions of any agent, wake yourself later, run dev servers, \
     watchers and other commands in terminal tabs or splits, and read \
     running terminals' screen and scrollback. Open local web \
     previews beside your chat, and read, click through and script them \
     to check your work. Set a project's icon in the sidebar. Move this \
     conversation to another worktree. Make a status bar item. \
     Use when the user wants to continue in a worktree, \
     or when the user wants a preview, a project icon or something shown \
     in the status bar, \
     mentions other agents, worktrees or terminal tabs, asks what an \
     agent did or said, wants work handed to another agent, or a process \
     should outlive your turn; when a source should be checked periodically, \
     to report or act on what changed; or when you must wait on CI, a deploy or a \
     long job and want rampant to wake you later instead of polling.\n",
    "---\n\n",
    include_str!("skill.md"),
);

/// The coordinator guide.
pub const COORDINATOR: &str = include_str!("skill_coordinator.md");

/// How to show a page to the user, and read and use it in the headless browser.
pub const BROWSER: &str = include_str!("skill_browser.md");

/// How to run commands in terminals, and list, read and close them.
pub const TERMINAL: &str = include_str!("skill_terminal.md");

/// How to add and manage a background watch.
pub const WATCH: &str = include_str!("skill_watch.md");

/// How to write a program that puts an item in the user's status bar.
pub const STATUSBAR: &str = include_str!("skill_statusbar.md");

/// How to use the simulator of one's worktree.
pub const DEVICE: &str = include_str!("skill_device.md");

/// What [`BODY`] says of [`DEVICE`] at its end, and [`HINT`] in a line,
/// where `devices.enabled` is on.
pub const DEVICE_GUIDE: &str = include_str!("skill_guide_device.md");
pub const DEVICE_HINT: &str = "\n- This worktree can have an iOS Simulator of its own. Before you \
build, run or test an iOS app, run `rampant skill device`; don't use the user's simulators.";

/// The steps a worker follows to merge its own branch.
pub const MERGE: &str = include_str!("skill_merge.md");

/// The steps for rebasing the current worktree with its local edits.
pub const REBASE: &str = include_str!("skill_rebase.md");

/// The steps for opening a pull request for the current worktree's
/// branch, confirming with the user before anything is published.
pub const PR: &str = include_str!("skill_pr.md");

/// The steps for starting tasks in new worktrees, each with its own agent.
pub const WORKTREE: &str = include_str!("skill_worktree.md");

/// The role a typed `/coordinator` gives the agent: coordinating the
/// project's work for the user, with [`COORDINATOR`] for the mechanics.
pub const COORDINATOR_ROLE: &str = include_str!("skill_coordinator_role.md");

/// Instructions rampant puts ahead of a typed skill invocation.
pub fn prompt_prefix(text: &str) -> &'static str {
    let command = text.split(char::is_whitespace).next().unwrap_or_default();
    match command {
        "/merge" => concat!(include_str!("skill_merge.md"), "\nUser invocation: "),
        "/rebase" => concat!(include_str!("skill_rebase.md"), "\nUser invocation: "),
        "/pr" => concat!(include_str!("skill_pr.md"), "\nUser invocation: "),
        "/worktree" => concat!(include_str!("skill_worktree.md"), "\nUser invocation: "),
        "/coordinator" => concat!(
            include_str!("skill_coordinator_role.md"),
            "\nUser invocation: "
        ),
        _ => "",
    }
}

/// [`COORDINATOR`] as a skill file.
pub const COORDINATOR_SKILL_MD: &str = concat!(
    "---\n",
    "name: rampant-coordinator\n",
    "description: Split work across agents, give workers responsibility for \
     checks and merges, and track dependencies through automatic reports. \
     Use when the user asks to parallelise work, dispatch or \
     coordinate agents, run phases, or merge agents' worktrees.\n",
    "---\n\n",
    include_str!("skill_coordinator.md"),
);

#[cfg(test)]
mod tests {
    /// A harness reads each frontmatter line as plain YAML, where `: ` or
    /// ` #` would end the value early.
    #[test]
    fn skill_descriptions_are_plain_yaml_scalars() {
        for skill in [super::SKILL_MD, super::COORDINATOR_SKILL_MD] {
            let front = skill.split("---\n").nth(1).unwrap();
            for line in front.lines() {
                let (key, value) = line.split_once(": ").unwrap();
                assert!(["name", "description"].contains(&key), "{line}");
                assert!(!value.contains(": ") && !value.contains(" #"), "{line}");
            }
        }
    }
}
