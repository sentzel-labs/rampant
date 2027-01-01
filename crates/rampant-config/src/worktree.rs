//! Shared worktree settings and strict, project-only YAML validation.
use super::{Kind, Node, yaml};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Defaults {
    pub main_branch: Option<String>,
    pub base_branch: Option<String>,
    pub rebase: Option<bool>,
    pub copy: Vec<String>,
    pub symlink: Vec<String>,
    pub post_create: Vec<String>,
    pub pre_merge: Vec<String>,
    pub pre_remove: Vec<String>,
    pub panes: Vec<Pane>,
    pub directory: Option<String>,
    pub basename: bool,
    pub prefix: String,
    pub hook_shell: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaneKind {
    Agent,
    Terminal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Split {
    Right,
    Down,
}

/// What a pane's terminal runs after the pane's command: the user's login
/// shell in its place. `"$SHELL"` reads the same in POSIX shells and fish.
pub const THEN_SHELL: &str = "\nexec \"$SHELL\" -l";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pane {
    pub kind: PaneKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub focus: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub zoom: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Split>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<usize>,
}

/// What a project's simulators may go without, by the names `devices.keep`
/// takes.
pub const DEVICE_FEATURES: &[&str] = &[
    "app-clips",
    "healthkit",
    "homekit",
    "icloud",
    "push",
    "screen-time",
    "siri",
    "spotlight",
    "storekit",
    "universal-links",
    "wallet",
    "watch",
    "widgets",
];

/// `devices`: how a project's worktrees' simulators are set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Devices {
    /// `devices.slim`: whether they run without the system services few
    /// apps need. Default `true`.
    pub slim: bool,
    /// `devices.keep`: which of [`DEVICE_FEATURES`] work all the same.
    pub keep: BTreeSet<String>,
    /// `devices.probe`: whether the project's own debug builds are launched
    /// with the library that tells which code made what is on the screen.
    /// Default `true`.
    pub probe: bool,
    /// `devices.exact_lines`: whether `rampant device build` compiles the app
    /// so that each SwiftUI view leads to the line that wrote it. Default
    /// `false`.
    pub exact_lines: bool,
}

impl Default for Devices {
    fn default() -> Self {
        Self {
            slim: true,
            keep: BTreeSet::new(),
            probe: true,
            exact_lines: false,
        }
    }
}

/// When a check of `checks.ladder` runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckOn {
    /// After each turn an agent ends in the worktree.
    TurnEnd,
    /// In the merge gate, after the `pre_merge` hooks.
    Merge,
    Both,
}

impl CheckOn {
    pub fn turn_end(self) -> bool {
        matches!(self, Self::TurnEnd | Self::Both)
    }
    pub fn merge(self) -> bool {
        matches!(self, Self::Merge | Self::Both)
    }
}

/// One rung of `checks.ladder`: a shell command rampantd runs in the
/// worktree's config directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// `name`: unique in the ladder.
    pub name: String,
    /// `run`: the command, run with `worktree.hook_shell`.
    pub run: String,
    /// `on`: `turn-end` (default), `merge` or `both`.
    pub on: CheckOn,
    /// `timeout`: how long it may run, else `worktree.hook_timeout`.
    pub timeout: Option<std::time::Duration>,
    /// `junit`: a JUnit XML report it writes, relative to the config
    /// directory, read for per-test results.
    pub junit: Option<String>,
}

/// `checks`: the project's check ladder, cheapest first. Either a list of
/// checks, or a mapping with `ladder` (that list) and `max_rounds`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Checks {
    /// `checks.max_rounds`: failed rounds in a row before the worktree
    /// needs a human; else `agents.max_check_rounds`.
    pub max_rounds: Option<u8>,
    pub ladder: Vec<Check>,
}

#[derive(Debug, Default)]
pub struct Project {
    pub defaults: Defaults,
    pub notify_success: bool,
    pub devices: Devices,
    pub checks: Checks,
    /// `protected`: glob patterns, relative to the config's directory, of
    /// paths agents must not change, such as tests and CI config. A change
    /// under one flags the worktree, and its merge then needs a human.
    pub protected: Vec<String>,
    /// `ledger.max_running`: how many of the project's ledger tasks run
    /// at once, each its own agent in its own worktree; 0, the default,
    /// leaves the dispatcher off.
    pub ledger_max_running: u32,
    /// `review`: the independent evaluator of agents' finished work.
    pub review: Review,
    pub keys: BTreeSet<String>,
}

/// `review`: an evaluator, a fresh session that judges a worktree's change
/// from the task, the evidence and the diff alone, after an agent's turn
/// whose turn-end checks passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    /// `review.evaluator`: `on` or `off` (default).
    pub evaluator: bool,
    /// `review.harness`: `claude` (default) or `pi`.
    pub harness: rampant_model::Harness,
    /// `review.model`: the evaluator's model, else the harness's default.
    pub model: Option<String>,
    /// `review.provider`: Pi's provider for `model`.
    pub provider: Option<String>,
    /// `review.feedback`: a rejection's reasons are sent to the agent.
    pub feedback: bool,
}

impl Default for Review {
    fn default() -> Self {
        Self {
            evaluator: false,
            harness: rampant_model::Harness::Claude,
            model: None,
            provider: None,
            feedback: false,
        }
    }
}

/// `review`, a mapping.
pub(crate) fn review(n: &Node) -> Result<Review, String> {
    let Kind::Map(fields) = &n.kind else {
        return Err("expected a mapping with evaluator, harness, model, provider, feedback".into());
    };
    let mut out = Review::default();
    let mut seen = BTreeSet::new();
    for f in fields {
        if !seen.insert(f.key.as_str()) {
            return Err(format!("{}: duplicate key, keep one value", f.key));
        }
        if f.value.is_null() {
            continue;
        }
        let key = f.key.as_str();
        let at = |e: String| format!("{key}: {e}");
        match key {
            "evaluator" => {
                out.evaluator = match &f.value.kind {
                    Kind::Scalar { text, plain: true } => match text.as_str() {
                        "on" | "true" => true,
                        "off" | "false" => false,
                        _ => return Err(at("use on or off".into())),
                    },
                    _ => return Err(at("use on or off".into())),
                }
            }
            "harness" => {
                out.harness = match nonempty(&f.value).map_err(at)?.as_str() {
                    "claude" => rampant_model::Harness::Claude,
                    "pi" => rampant_model::Harness::Pi,
                    _ => return Err(at("use claude or pi".into())),
                }
            }
            "model" => out.model = Some(nonempty(&f.value).map_err(at)?),
            "provider" => out.provider = Some(nonempty(&f.value).map_err(at)?),
            "feedback" => out.feedback = flag(&f.value).map_err(at)?,
            k => {
                return Err(format!(
                    "unknown key {k}, use evaluator, harness, model, provider or feedback"
                ));
            }
        }
    }
    if out.provider.is_some() && out.harness != rampant_model::Harness::Pi {
        return Err("provider: only Pi takes a provider, set harness: pi".into());
    }
    Ok(out)
}

fn string(n: &Node) -> Result<String, String> {
    match &n.kind {
        Kind::Scalar { text, plain }
            if !n.is_null()
                && !(*plain
                    && (matches!(text.as_str(), "true" | "false")
                        || text.parse::<f64>().is_ok_and(f64::is_finite))) =>
        {
            Ok(text.clone())
        }
        _ => Err("expected a string, quote literal numbers or booleans".into()),
    }
}
fn nonempty(n: &Node) -> Result<String, String> {
    let text = string(n)?;
    if text.trim().is_empty() || text.contains('\0') {
        return Err("expected a nonempty string without NUL".into());
    }
    Ok(text)
}
fn flag(n: &Node) -> Result<bool, String> {
    if let Kind::Scalar { text, plain: true } = &n.kind
        && let Ok(v) = text.parse()
    {
        return Ok(v);
    }
    Err("expected true or false without quotes".into())
}
fn integer(n: &Node) -> Result<usize, String> {
    if let Kind::Scalar { text, plain: true } = &n.kind
        && let Ok(v) = text.parse()
    {
        return Ok(v);
    }
    Err("expected a nonnegative integer".into())
}
fn sequence(n: &Node) -> Result<&[Node], String> {
    if let Kind::Seq(nodes) = &n.kind {
        Ok(nodes)
    } else {
        Err("expected a list, use [] to clear it".into())
    }
}
fn strings(n: &Node) -> Result<Vec<String>, String> {
    sequence(n)?.iter().map(nonempty).collect()
}
fn pane(n: &Node, i: usize) -> Result<Pane, String> {
    let Kind::Map(fields) = &n.kind else {
        return Err("expected a pane mapping".into());
    };
    let mut names = BTreeSet::new();
    let mut p = Pane {
        kind: PaneKind::Terminal,
        name: None,
        command: None,
        focus: false,
        zoom: false,
        split: None,
        percent: None,
        target: None,
    };
    let mut kind = false;
    for field in fields {
        let k = field.key.as_str();
        if !names.insert(k) {
            return Err(format!("duplicate {k}, keep one value"));
        }
        let v = &field.value;
        if ![
            "kind", "name", "command", "focus", "zoom", "split", "percent", "target",
        ]
        .contains(&k)
        {
            return Err(format!(
                "unknown key {k}, use kind, name, command, focus, zoom, split, percent or target"
            ));
        }
        if v.is_null() {
            continue;
        };
        match k {
            "kind" => {
                kind = true;
                p.kind = match string(v)?.as_str() {
                    "agent" => PaneKind::Agent,
                    "terminal" => PaneKind::Terminal,
                    _ => return Err("kind must be agent or terminal".into()),
                }
            }
            "name" => p.name = Some(nonempty(v)?),
            "command" => p.command = Some(nonempty(v)?),
            "focus" => p.focus = flag(v)?,
            "zoom" => p.zoom = flag(v)?,
            "split" | "target" | "percent" if i == 0 => {
                return Err(format!("only subsequent panes can set {k}"));
            }
            "split" => {
                p.split = Some(match string(v)?.as_str() {
                    "right" => Split::Right,
                    "down" => Split::Down,
                    _ => return Err("split must be right or down".into()),
                })
            }
            "percent" => {
                let value = integer(v)?;
                if !(1..=99).contains(&value) {
                    return Err("percent must be 1–99".into());
                }
                p.percent = Some(value as u8)
            }
            "target" => {
                let target = integer(v)?;
                if target >= i {
                    return Err("target must index an earlier pane from zero".into());
                }
                p.target = Some(target)
            }
            _ => unreachable!(),
        }
    }
    if !kind {
        return Err("set kind to agent or terminal".into());
    }
    if p.kind == PaneKind::Agent && p.command.is_some() {
        return Err("only a terminal accepts command".into());
    }
    Ok(p)
}

fn panes(n: &Node) -> Result<Vec<Pane>, String> {
    let mut out: Vec<Pane> = Vec::new();
    for (i, node) in sequence(n)?.iter().enumerate() {
        let p = pane(node, i).map_err(|e| format!("[{i}] line {}: {e}", node.line))?;
        if out.iter().any(|a| {
            a.kind == PaneKind::Agent && p.kind == PaneKind::Agent
                || a.focus && p.focus
                || a.zoom && p.zoom
        }) {
            return Err(format!(
                "[{i}] use at most one agent, one focus and one zoom"
            ));
        }
        out.push(p);
    }
    Ok(out)
}

fn patterns(n: &Node) -> Result<Vec<String>, String> {
    let patterns = strings(n)?;
    for pattern in &patterns {
        use std::path::{Component, Path};
        if Path::new(pattern).components().any(|c| {
            matches!(
                c,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        }) {
            return Err(format!(
                "use a relative pattern inside the config directory, got {pattern:?}"
            ));
        }
        glob::Pattern::new(pattern.trim_end_matches('/'))
            .map_err(|e| format!("fix glob {pattern:?}: {e}"))?;
    }
    Ok(patterns)
}

fn features(n: &Node) -> Result<BTreeSet<String>, String> {
    let names = strings(n)?;
    match names
        .iter()
        .find(|f| !DEVICE_FEATURES.contains(&f.as_str()))
    {
        Some(unknown) => Err(format!(
            "unknown feature {unknown}, use {}",
            DEVICE_FEATURES.join(", ")
        )),
        None => Ok(names.into_iter().collect()),
    }
}

fn check(n: &Node) -> Result<Check, String> {
    let Kind::Map(fields) = &n.kind else {
        return Err("expected a check mapping with name and run".into());
    };
    let mut seen = BTreeSet::new();
    let (mut name, mut run) = (None, None);
    let mut c = Check {
        name: String::new(),
        run: String::new(),
        on: CheckOn::TurnEnd,
        timeout: None,
        junit: None,
    };
    for field in fields {
        let k = field.key.as_str();
        if !seen.insert(k) {
            return Err(format!("duplicate {k}, keep one value"));
        }
        let v = &field.value;
        match k {
            "name" => name = Some(nonempty(v)?),
            "run" => run = Some(nonempty(v)?),
            "on" => {
                c.on = match string(v)?.as_str() {
                    "turn-end" => CheckOn::TurnEnd,
                    "merge" => CheckOn::Merge,
                    "both" => CheckOn::Both,
                    _ => return Err("on: use turn-end, merge or both".into()),
                }
            }
            "timeout" => c.timeout = Some(crate::duration(v).map_err(|e| format!("timeout: {e}"))?),
            "junit" => {
                let path = nonempty(v)?;
                if std::path::Path::new(&path).is_absolute() || path.split('/').any(|p| p == "..") {
                    return Err("junit: use a path inside the config directory".into());
                }
                c.junit = Some(path)
            }
            _ => {
                return Err(format!(
                    "unknown key {k}, use name, run, on, timeout or junit"
                ));
            }
        }
    }
    c.name = name.ok_or("give the check a name")?;
    c.run = run.ok_or("give the check a command to run")?;
    Ok(c)
}

fn ladder(n: &Node) -> Result<Vec<Check>, String> {
    let mut out: Vec<Check> = Vec::new();
    for (i, node) in sequence(n)?.iter().enumerate() {
        let c = check(node).map_err(|e| format!("[{i}] {e}"))?;
        if out.iter().any(|o| o.name == c.name) {
            return Err(format!("[{i}] another check is named {}", c.name));
        }
        out.push(c);
    }
    Ok(out)
}

/// `checks`, as a list or a mapping of `ladder` and `max_rounds`.
pub(crate) fn checks(n: &Node) -> Result<Checks, String> {
    if let Kind::Seq(_) = &n.kind {
        return Ok(Checks {
            max_rounds: None,
            ladder: ladder(n)?,
        });
    }
    let Kind::Map(fields) = &n.kind else {
        return Err("expected a list of checks, or a mapping with ladder and max_rounds".into());
    };
    let mut out = Checks::default();
    let mut seen = BTreeSet::new();
    for f in fields {
        if !seen.insert(f.key.as_str()) {
            return Err(format!("{}: duplicate key, keep one value", f.key));
        }
        if f.value.is_null() {
            continue;
        }
        match f.key.as_str() {
            "ladder" => out.ladder = ladder(&f.value).map_err(|e| format!("ladder: {e}"))?,
            "max_rounds" => {
                let n = integer(&f.value).map_err(|e| format!("max_rounds: {e}"))?;
                out.max_rounds = Some(
                    u8::try_from(n)
                        .ok()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or("max_rounds: use a number from 1 to 100")?,
                );
            }
            k => return Err(format!("unknown key {k}, use ladder or max_rounds")),
        }
    }
    Ok(out)
}

pub(crate) fn set(d: &mut Defaults, path: &str, n: &Node) -> Result<(), String> {
    match path {
        "worktree.main_branch" => d.main_branch = Some(nonempty(n)?),
        "worktree.base_branch" => d.base_branch = Some(nonempty(n)?),
        "worktree.rebase" => d.rebase = Some(flag(n)?),
        "worktree.files.copy" => d.copy = patterns(n)?,
        "worktree.files.symlink" => d.symlink = patterns(n)?,
        "worktree.hooks.post_create" => d.post_create = strings(n)?,
        "worktree.hooks.pre_merge" => d.pre_merge = strings(n)?,
        "worktree.hooks.pre_remove" => d.pre_remove = strings(n)?,
        "worktree.panes" => d.panes = panes(n)?,
        "worktree.directory" => d.directory = Some(nonempty(n)?),
        "worktree.prefix" => d.prefix = string(n)?,
        "worktree.naming" => {
            d.basename = match string(n)?.as_str() {
                "basename" => true,
                "full" => false,
                _ => return Err("use full or basename".into()),
            }
        }
        "worktree.hook_shell" => {
            let shell = strings(n)?;
            if shell.is_empty() {
                return Err("provide a shell executable".into());
            }
            d.hook_shell = shell
        }
        _ => return Err("unknown setting".into()),
    }
    Ok(())
}

pub fn parse_project(text: &str, defaults: &Defaults) -> Result<Project, String> {
    let (root, more) = yaml::parse_project(text).map_err(|e| {
        format!(
            "{}: project: {} (check YAML syntax)",
            e.line.unwrap_or(1),
            e.message
        )
    })?;
    if more {
        return Err("1: project: use one YAML document".into());
    }
    let mut project = Project {
        defaults: defaults.clone(),
        ..Project::default()
    };
    if let Some(node) = root.filter(|n| !n.is_null()) {
        project.mapping("", &node)?
    }
    Ok(project)
}
/// The settings a project's file takes under `parent`, or at its top if that
/// is empty.
fn settings(parent: &str) -> &'static [&'static str] {
    match parent {
        "" => &[
            "checks",
            "ci",
            "devices",
            "ledger",
            "protected",
            "review",
            "worktree",
        ],
        "ledger" => &["max_running"],
        "ci" => &["notify_success"],
        "devices" => &["slim", "keep", "probe", "exact_lines"],
        "worktree" => &[
            "main_branch",
            "base_branch",
            "rebase",
            "files",
            "hooks",
            "panes",
        ],
        "worktree.files" => &["copy", "symlink"],
        "worktree.hooks" => &["post_create", "pre_merge", "pre_remove"],
        _ => &[],
    }
}

/// Whether `.rampant.yaml` has the setting or section `path`.
pub(crate) fn has(path: &str) -> bool {
    let (parent, key) = path.rsplit_once('.').unwrap_or(("", path));
    settings(parent).contains(&key)
}

impl Project {
    fn mapping(&mut self, parent: &str, node: &Node) -> Result<(), String> {
        let allowed = settings(parent);
        let Kind::Map(fields) = &node.kind else {
            return Err(format!(
                "{}: {}: expected a mapping with {}",
                node.line,
                if parent.is_empty() { "project" } else { parent },
                allowed.join(", ")
            ));
        };
        let mut seen = BTreeSet::new();
        for f in fields {
            let key = if parent.is_empty() {
                f.key.clone()
            } else {
                format!("{parent}.{}", f.key)
            };
            if !seen.insert(&f.key) {
                return Err(format!("{}: {key}: duplicate key, keep one value", f.line));
            }
            if !allowed.contains(&f.key.as_str()) {
                if crate::has(&key) {
                    return Err(format!(
                        "{}: {key}: not a project setting, set it in Rampant's config.yaml",
                        f.line
                    ));
                }
                return Err(format!(
                    "{}: {key}: unknown project setting, use {}",
                    f.line,
                    allowed.join(", ")
                ));
            }
            if f.value.is_null() {
                continue;
            }
            match key.as_str() {
                "worktree" | "ci" | "devices" | "ledger" | "worktree.files" | "worktree.hooks" => {
                    self.mapping(&key, &f.value)?
                }
                _ => {
                    match key.as_str() {
                        "checks" => checks(&f.value).map(|v| self.checks = v),
                        "review" => review(&f.value).map(|v| self.review = v),
                        "ci.notify_success" => flag(&f.value).map(|v| self.notify_success = v),
                        "devices.slim" => flag(&f.value).map(|v| self.devices.slim = v),
                        "devices.keep" => features(&f.value).map(|v| self.devices.keep = v),
                        "devices.probe" => flag(&f.value).map(|v| self.devices.probe = v),
                        "protected" => patterns(&f.value).map(|v| self.protected = v),
                        "ledger.max_running" => integer(&f.value)
                            .and_then(|n| {
                                u32::try_from(n)
                                    .ok()
                                    .filter(|n| *n <= 100)
                                    .ok_or_else(|| "use a number from 0 to 100".to_owned())
                            })
                            .map(|v| self.ledger_max_running = v),
                        "devices.exact_lines" => {
                            flag(&f.value).map(|v| self.devices.exact_lines = v)
                        }
                        _ => set(&mut self.defaults, &key, &f.value),
                    }
                    .map_err(|e| format!("{}: {key}: {e}", f.value.line))?;
                    self.keys.insert(key);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    fn parse(text: &str) -> Result<Review, String> {
        parse_project(text, &Defaults::default()).map(|p| p.review)
    }

    #[test]
    fn review_is_off_by_default_and_reads_each_key() {
        assert_eq!(parse("").unwrap(), Review::default());
        let r = parse(
            "review:\n  evaluator: on\n  harness: pi\n  model: gpt-5\n  provider: openai\n  feedback: true\n",
        )
        .unwrap();
        assert!(r.evaluator && r.feedback);
        assert_eq!(r.harness, rampant_model::Harness::Pi);
        assert_eq!(r.model.as_deref(), Some("gpt-5"));
        assert_eq!(r.provider.as_deref(), Some("openai"));
        assert!(!parse("review: { evaluator: off }\n").unwrap().evaluator);
    }

    #[test]
    fn bad_review_is_refused() {
        for bad in [
            "review: on\n",
            "review: { evaluator: maybe }\n",
            "review: { harness: codex }\n",
            "review: { provider: openai }\n",
            "review: { grader: on }\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod check_tests {
    use super::*;

    fn parse(text: &str) -> Result<Checks, String> {
        parse_project(text, &Defaults::default()).map(|p| p.checks)
    }

    #[test]
    fn a_list_of_checks_is_the_ladder() {
        let c = parse(
            "checks:\n  - name: fmt\n    run: cargo fmt --check\n  - name: test\n    run: cargo nextest run\n    on: both\n    timeout: 5m\n    junit: target/junit.xml\n",
        )
        .unwrap();
        assert_eq!(c.max_rounds, None);
        assert_eq!(c.ladder.len(), 2);
        assert_eq!(c.ladder[0].on, CheckOn::TurnEnd);
        assert_eq!(c.ladder[1].on, CheckOn::Both);
        assert_eq!(
            c.ladder[1].timeout,
            Some(std::time::Duration::from_secs(300))
        );
        assert_eq!(c.ladder[1].junit.as_deref(), Some("target/junit.xml"));
    }

    #[test]
    fn ledger_takes_max_running() {
        let p = |t: &str| parse_project(t, &Defaults::default());
        assert_eq!(p("").unwrap().ledger_max_running, 0);
        assert_eq!(
            p("ledger:\n  max_running: 2\n").unwrap().ledger_max_running,
            2
        );
        assert!(p("ledger:\n  max_running: -1\n").is_err());
        assert!(p("ledger:\n  running: 1\n").is_err());
    }

    #[test]
    fn a_mapping_takes_max_rounds() {
        let c = parse("checks:\n  max_rounds: 2\n  ladder:\n    - { name: lint, run: make lint, on: merge }\n").unwrap();
        assert_eq!(c.max_rounds, Some(2));
        assert_eq!(c.ladder[0].on, CheckOn::Merge);
    }

    #[test]
    fn bad_checks_are_refused() {
        for bad in [
            "checks:\n  - name: a\n",
            "checks:\n  - run: x\n",
            "checks:\n  - { name: a, run: x, on: never }\n",
            "checks:\n  - { name: a, run: x }\n  - { name: a, run: y }\n",
            "checks:\n  - { name: a, run: x, junit: ../out.xml }\n",
            "checks:\n  max_rounds: 0\n",
            "checks:\n  rounds: 2\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
