//! Review, evidence first: the worktrees whose agents finished changes
//! nothing merged yet, the riskiest first ([`rank`]), each opening on
//! what rampantd saw of it (`FetchReq::Evidence`: checks, reward-hacking
//! signals, CI, the diff's size, cost, screenshots) before its diff.
//!
//! Opened by `review` in the palette or `v` on the sidebar. From a
//! worktree's evidence:
//!
//! - **approve** merges it, as the merge command does, asking first when
//!   it has signals;
//! - **reject** sends a note to its agent as a prompt, then offers to
//!   **make it a rule** ([`rule`]): a new agent writes a lint rule or a
//!   test that catches the mistake;
//! - **open** its changes or its agent.
//!
//! Below the worktrees, corrections the user repeated across a project's
//! sessions (`FetchReq::RuleSuggestions`), each of which can be made a
//! rule too; `suggest-rules` in the palette lists them afresh.

pub mod rank;
pub mod rule;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::rc::Rc;

use rampant_model::SessionId;
use rampant_protocol::{
    Action, Evidence, FetchBody, FetchError, FetchId, FetchReq, ProjectId, RuleSuggestion,
    SendMode, WorktreeRef,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::attention::sheet::{Act, Entry, Sheet, Source};
use crate::attention::wrap;
use crate::pickers::input::Input;
use crate::shell::Pick;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};
use crate::worktree::Do;

/// How wide evidence is wrapped.
const WIDTH: usize = crate::attention::WIDTH;
/// Files a worktree's evidence lists at most.
const FILES: usize = 8;

/// The review queue, with the repeated corrections under it.
pub fn open() -> Box<dyn View> {
    Box::new(Sheet::new(Queue::new(false)))
}

/// The repeated corrections alone, looked for again now.
pub fn suggest_rules() -> Box<dyn View> {
    Box::new(Sheet::new(Queue::new(true)))
}

/// A worktree's evidence and what to do about it.
pub fn detail(worktree: WorktreeRef) -> Box<dyn View> {
    Box::new(Sheet::new(Detail::new(worktree)))
}

/// What a fetch of the queue was for.
#[derive(Clone, Debug)]
enum For {
    Evidence(String),
    Rules(ProjectId),
}

/// The queue's source: the waiting worktrees, ranked with their evidence
/// as it comes, and each project's repeated corrections.
pub struct Queue {
    /// Only the corrections, looked for again.
    rules_only: bool,
    evidence: HashMap<String, Evidence>,
    suggestions: Vec<(ProjectId, RuleSuggestion)>,
    asked: Vec<(FetchReq, For)>,
    sent: HashMap<FetchId, For>,
}

impl Queue {
    fn new(rules_only: bool) -> Self {
        Self {
            rules_only,
            evidence: HashMap::new(),
            suggestions: Vec::new(),
            asked: Vec::new(),
            sent: HashMap::new(),
        }
    }

    fn ask(&mut self, req: FetchReq, what: For, out: &mut Out) {
        self.asked.push((req.clone(), what));
        out.fetch(req);
    }
}

/// The line offering to make `correction` a rule in `project`.
fn rule_entry(ctx: &Ctx, project: &ProjectId, correction: &str, context: Option<&str>) -> Act {
    let _ = ctx;
    let (project, correction) = (project.clone(), correction.to_owned());
    let context = context.map(str::to_owned);
    Act::Sheet(Rc::new(move || {
        Box::new(rule::Dispatch::new(
            project.clone(),
            correction.clone(),
            context.clone(),
        ))
    }))
}

fn quoted(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    let cut: String = line.chars().take(WIDTH - 12).collect();
    if cut.len() < text.len() {
        format!("“{cut}…”")
    } else {
        format!("“{cut}”")
    }
}

impl Source for Queue {
    fn title(&self, _: &Ctx) -> String {
        if self.rules_only {
            "Repeated corrections".to_owned()
        } else {
            "Review".to_owned()
        }
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        if !self.rules_only {
            for w in rank::waiting(ctx.sidebar, &self.evidence) {
                let req = FetchReq::Evidence {
                    worktree: w.worktree.clone(),
                };
                self.ask(req, For::Evidence(w.worktree.path), out);
            }
        }
        for p in &ctx.sidebar.projects {
            let req = FetchReq::RuleSuggestions {
                project: p.id.clone(),
                fresh: self.rules_only,
            };
            self.ask(req, For::Rules(p.id.clone()), out);
        }
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let styles = ctx.styles;
        let mut out = Vec::new();
        if !self.rules_only {
            let waiting = rank::waiting(ctx.sidebar, &self.evidence);
            out.push(Entry::heading("Waiting for review", ctx));
            if waiting.is_empty() {
                out.push(Entry::text(
                    "No worktree waits: none has finished changes that aren't merged.",
                    styles.muted(),
                ));
            }
            for w in waiting {
                let mut spans = vec![
                    Span::styled(w.label.clone(), styles.strong()),
                    Span::styled(format!("  {}", w.project), styles.faint()),
                    Span::styled(
                        format!(
                            "  {} · {} lines changed",
                            rampant_view::fmt::plural(w.risk.files as usize, "file", "files"),
                            w.risk.lines
                        ),
                        styles.muted(),
                    ),
                ];
                let flags = w.risk.flags();
                if !flags.is_empty() {
                    spans.push(Span::styled(
                        format!("  ⚑ {}", flags.join(", ")),
                        styles.fg(styles.colors.fail),
                    ));
                }
                let at = w.worktree.clone();
                let opens: crate::attention::sheet::Opens = Rc::new(move || detail(at.clone()));
                out.push(Entry::spans(spans).act(Act::Sheet(opens)));
            }
            out.push(Entry::blank());
        }
        out.push(Entry::heading("Repeated corrections", ctx));
        if self.suggestions.is_empty() {
            out.push(Entry::text(
                "None yet: no correction was said in three sessions of a project.",
                styles.muted(),
            ));
        }
        for (project, s) in &self.suggestions {
            let name = (ctx.sidebar.projects.iter())
                .find(|p| p.id == *project)
                .map_or(String::new(), |p| p.name.clone());
            out.push(
                Entry::spans(vec![
                    Span::styled("Make this a rule: ", styles.accent()),
                    Span::styled(quoted(&s.text), styles.text()),
                    Span::styled(
                        format!("  {name}, said in {} sessions", s.sessions),
                        styles.faint(),
                    ),
                ])
                .act(rule_entry(ctx, project, &s.text, None)),
            );
        }
        out
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asked.iter().position(|(r, _)| r == req) {
            let (_, what) = self.asked.remove(at);
            self.sent.insert(id, what);
        }
    }

    fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        match (self.sent.remove(&id), body) {
            (Some(For::Evidence(path)), Ok(FetchBody::Evidence { evidence })) => {
                self.evidence.insert(path, (**evidence).clone());
            }
            (Some(For::Rules(project)), Ok(FetchBody::RuleSuggestions { suggestions })) => {
                self.suggestions.retain(|(p, _)| *p != project);
                (self.suggestions).extend(suggestions.iter().map(|s| (project.clone(), s.clone())));
                (self.suggestions).sort_by_key(|s| std::cmp::Reverse(s.1.sessions));
            }
            _ => {}
        }
    }
}

/// A worktree's evidence, and the review's actions on it.
pub struct Detail {
    worktree: WorktreeRef,
    evidence: Option<Result<Evidence, String>>,
    asked: Option<FetchReq>,
    sent: Option<FetchId>,
}

impl Detail {
    pub fn new(worktree: WorktreeRef) -> Self {
        Self {
            worktree,
            evidence: None,
            asked: None,
            sent: None,
        }
    }
}

/// The independent evaluator's verdict on the change, where one is stored
/// with its evidence: advice, the reviewer decides.
fn verdict(e: &Evidence, ctx: &Ctx) -> Vec<Entry> {
    let Some(ev) = &e.evaluation else {
        return Vec::new();
    };
    let styles = ctx.styles;
    let s = styles.colors;
    let by = match &ev.model {
        Some(model) => format!("{}, {model}", ev.harness),
        None => ev.harness.clone(),
    };
    let mut out = vec![Entry::heading("Verdict", ctx)];
    let Some(v) = ev.verdict else {
        out.push(Entry::text(format!("  Evaluating… ({by})"), styles.muted()));
        return out;
    };
    let (glyph, word, color) = match v {
        rampant_protocol::Verdict::Approve => ("✓", "Approve", s.done),
        rampant_protocol::Verdict::Reject => ("✗", "Reject", s.fail),
        rampant_protocol::Verdict::Escalate => ("?", "Escalate", s.wait),
    };
    out.push(Entry::spans(vec![
        Span::styled(format!("  {glyph} {word}"), styles.fg(color)),
        Span::styled(
            format!("  by an independent evaluator ({by})"),
            styles.muted(),
        ),
    ]));
    for line in ev.reasons.lines().filter(|l| !l.trim().is_empty()) {
        wrapped(&mut out, line.trim(), "    ", styles.text());
    }
    out
}

fn wrapped(out: &mut Vec<Entry>, text: &str, indent: &str, style: ratatui::style::Style) {
    for line in wrap(text, WIDTH - indent.chars().count()) {
        out.push(Entry::text(format!("{indent}{line}"), style));
    }
}

/// The evidence, section by section.
fn evidence_entries(e: &Evidence, ctx: &Ctx) -> Vec<Entry> {
    let styles = ctx.styles;
    let s = styles.colors;
    let mut out = Vec::new();
    out.push(Entry::heading("Checks", ctx));
    let latest = e.latest_checks();
    if latest.is_empty() {
        out.push(Entry::text("  No checks ran.", styles.muted()));
    }
    for run in latest {
        let (glyph, color) = match run.outcome.as_str() {
            "pass" => ("✓", s.done),
            "quarantined" => ("!", s.wait),
            _ => ("✗", s.fail),
        };
        let mut lines = wrap(&run.describe(), WIDTH - 4).into_iter();
        out.push(Entry::spans(vec![
            Span::styled(format!("  {glyph} "), styles.fg(color)),
            Span::styled(lines.next().unwrap_or_default(), styles.text()),
        ]));
        out.extend(lines.map(|l| Entry::text(format!("    {l}"), styles.text())));
    }

    out.push(Entry::heading("Reward-hacking signals", ctx));
    if e.signals_checked_ms.is_none() {
        out.push(Entry::text("  Not checked.", styles.muted()));
    } else if e.signals.is_empty() {
        out.push(Entry::text("  None found.", styles.muted()));
    }
    for signal in &e.signals {
        wrapped(&mut out, &signal.describe(), "  ⚑ ", styles.fg(s.fail));
    }

    out.extend(verdict(e, ctx));

    if !e.ci.is_empty() {
        out.push(Entry::heading("CI", ctx));
        for n in &e.ci {
            wrapped(
                &mut out,
                n.text.lines().next().unwrap_or(""),
                "  ",
                styles.text(),
            );
        }
    }

    out.push(Entry::heading("Diff", ctx));
    match &e.diff {
        None => out.push(Entry::text("  Not measured.", styles.muted())),
        Some(d) => {
            out.push(Entry::text(
                format!(
                    "  {} changed, +{} -{} against {}",
                    rampant_view::fmt::plural(d.files.len(), "file", "files"),
                    d.added(),
                    d.removed(),
                    d.base
                ),
                styles.text(),
            ));
            let mut files: Vec<_> = d.files.iter().collect();
            files.sort_by_key(|f| std::cmp::Reverse(f.added + f.removed));
            for f in files.iter().take(FILES) {
                out.push(Entry::text(
                    format!("    {}  +{} -{}", f.path, f.added, f.removed),
                    styles.muted(),
                ));
            }
            if files.len() > FILES {
                out.push(Entry::text(
                    format!("    and {} more", files.len() - FILES),
                    styles.faint(),
                ));
            }
        }
    }

    if let Some(u) = &e.usage {
        out.push(Entry::heading("Cost", ctx));
        let cost = u.cost_usd.map_or(String::new(), |c| format!(", ${c:.2}"));
        out.push(Entry::text(
            format!("  {} tokens{cost}", u.tokens),
            styles.text(),
        ));
    }

    if !e.artifacts.is_empty() {
        out.push(Entry::heading("Artifacts", ctx));
        for a in &e.artifacts {
            wrapped(
                &mut out,
                &format!("{}: {}", a.kind, a.path),
                "  ",
                styles.text(),
            );
        }
    }
    out
}

impl Source for Detail {
    fn title(&self, ctx: &Ctx) -> String {
        let label = (ctx.sidebar.worktree(&self.worktree))
            .map_or_else(|| self.worktree.path.clone(), |(_, w)| w.label.clone());
        format!("Review · {label}")
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        let req = FetchReq::Evidence {
            worktree: self.worktree.clone(),
        };
        self.asked = Some(req.clone());
        out.fetch(req);
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let styles = ctx.styles;
        let group = ctx.sidebar.worktree(&self.worktree).map(|(_, g)| g);
        let label = group.map_or(self.worktree.path.clone(), |g| g.label.clone());
        let agent = group.and_then(|g| g.agents.last()).map(|a| a.id);
        let into = group.and_then(|g| g.base.clone());
        let mut out = vec![
            Entry::text(
                match &into {
                    Some(into) => format!("Approve: merge into {into}"),
                    None => "Approve: merge".to_owned(),
                },
                styles.accent(),
            )
            .act(Act::Pick(Pick::Work(Box::new(Do::Merge {
                worktree: self.worktree.clone(),
                rebase_busy: false,
                allow_flagged: false,
            })))),
        ];
        if let Some(agent) = agent {
            let (at, label) = (self.worktree.clone(), label.clone());
            let opens: crate::attention::sheet::Opens =
                Rc::new(move || Box::new(Note::new(at.clone(), agent, label.clone())));
            out.push(Entry::text("Reject with a note…", styles.accent()).act(Act::Sheet(opens)));
        }
        out.push(
            Entry::text("Open the changes", styles.accent())
                .act(Act::Open(Item::Worktree(self.worktree.clone()))),
        );
        if let Some(agent) = agent {
            out.push(
                Entry::text("Open its agent", styles.accent()).act(Act::Open(Item::Session(agent))),
            );
        }
        out.push(
            Entry::text("Back to the review queue", styles.faint()).act(Act::Sheet(Rc::new(open))),
        );
        out.push(Entry::blank());
        match &self.evidence {
            None => out.push(Entry::text("Fetching its evidence…", styles.muted())),
            Some(Err(why)) => out.push(Entry::text(format!("No evidence: {why}"), styles.muted())),
            Some(Ok(e)) => out.extend(evidence_entries(e, ctx)),
        }
        out
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.asked.as_ref() == Some(req) {
            self.asked = None;
            self.sent = Some(id);
        }
    }

    fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        if self.sent != Some(id) {
            return;
        }
        self.sent = None;
        self.evidence = Some(match body {
            Ok(FetchBody::Evidence { evidence }) => Ok((**evidence).clone()),
            Ok(_) => Err("rampantd answered something else".to_owned()),
            Err(e) => Err(format!("{e:?}")),
        });
    }
}

/// The note a rejection sends the worktree's agent, typed.
pub struct Note {
    worktree: WorktreeRef,
    agent: SessionId,
    label: String,
    input: Input,
}

impl Note {
    pub fn new(worktree: WorktreeRef, agent: SessionId, label: String) -> Self {
        Self {
            worktree,
            agent,
            label,
            input: Input::default(),
        }
    }
}

/// After a rejection: make its note a rule, or not.
fn offer_rule(ctx: &Ctx, project: &ProjectId, note: &str, label: &str) -> Box<dyn View> {
    let styles = ctx.styles;
    let context = format!("rejecting the changes on `{label}` in review");
    let entries = vec![
        Entry::text("Sent the note to its agent.", styles.muted()),
        Entry::blank(),
        Entry::text("Make this a rule", styles.accent()).act(rule_entry(
            ctx,
            project,
            note,
            Some(&context),
        )),
        Entry::text(
            "  A new agent writes a lint rule or a test that catches it.",
            styles.faint(),
        ),
        Entry::blank(),
        Entry::text("Esc closes.", styles.faint()),
    ];
    crate::attention::sheet::choose(format!("Rejected · {label}"), entries)
}

impl View for Note {
    fn title(&self, _: &Ctx) -> String {
        format!("Reject · {}", self.label)
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        self.input.render(
            "› ",
            "What should the agent change?",
            styles,
            Rect { height: 1, ..area },
            buf,
        );
        let help = Line::from(Span::styled(
            " Enter sends it to the worktree's agent. Esc closes.",
            styles.faint(),
        ));
        let below = Rect {
            y: area.y + 2,
            height: area.height.saturating_sub(2),
            ..area
        };
        Paragraph::new(help).render(below, buf);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.input.cursor_at("› ", Rect { height: 1, ..area }))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "escape") {
            out.ui(Ui::Close);
        } else if crate::keys::is(key.pressed, "enter") {
            let note = self.input.text().trim().to_owned();
            if note.is_empty() {
                out.message(Tone::Plain, "Type what the agent should change");
                return true;
            }
            out.act(Action::Send {
                session: self.agent,
                text: note.clone(),
                attachments: Vec::new(),
                mode: SendMode::Queue,
                consumes_draft_rev: None,
                from: None,
                no_report: false,
            });
            out.ui(Ui::Overlay(offer_rule(
                ctx,
                &self.worktree.project,
                &note,
                &self.label,
            )));
        } else {
            self.input.key(key.pressed);
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.input.insert(text);
        true
    }
}
