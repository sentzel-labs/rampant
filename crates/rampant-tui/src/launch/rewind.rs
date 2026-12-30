//! Rewind, as the desktop app's dock does it: the session's prompts, the
//! newest first under "Now"; for the one chosen, what rewinding there does
//! (`RewindPreview`); and Enter rewinds (`Rewind`), restoring the files
//! too after Tab where they can be.

use rampant_core::fmt::plural;
use rampant_model::{ActionId, ItemId, SessionId};
use rampant_protocol::{
    ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, PromptSummary, RewindFiles,
    RewindPreview, TimelinePos,
};
use rampant_view::actions::draft::describe;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};
use crate::worktree::fetch_error;
use crate::worktree::sheet::{self, Kind};

/// The names a line lists before "and n more".
const NAMED: usize = 3;

/// "3 prompts and their replies go; this one returns to the composer."
pub fn removed_line(after: usize) -> String {
    match after {
        1 => "This prompt and its reply go; the prompt returns to the composer.".into(),
        _ => format!("{after} prompts and their replies go; this one returns to the composer."),
    }
}

/// How `agent` goes on from before the prompt.
pub fn agent_line(agent: &str, preview: &RewindPreview) -> String {
    if preview.joined_turn {
        return format!(
            "{agent} goes back to before the turn this prompt joined; your next prompt \
             carries that turn up to here."
        );
    }
    match preview.context {
        true => {
            format!("{agent} starts a new session; your next prompt carries the conversation kept.")
        }
        false => format!("{agent} continues from before this prompt, with no memory of what goes."),
    }
}

/// "a, b, c" and " and 2 more".
fn named<'a>(names: impl Iterator<Item = &'a str>, total: usize) -> (String, String) {
    let named: Vec<&str> = names.take(NAMED).collect();
    let rest = match total.saturating_sub(named.len()) {
        0 => String::new(),
        rest => format!(" and {rest} more"),
    };
    (named.join(", "), rest)
}

/// "Stopping the agent ends 4 background tasks: a, b, c and 1 more."
pub fn tasks_line(tasks: &[String]) -> String {
    let (names, rest) = named(tasks.iter().map(String::as_str), tasks.len());
    format!(
        "Stopping the agent ends {}: {names}{rest}.",
        plural(tasks.len(), "background task", "background tasks")
    )
}

/// What restoring the files does to them, and to the commits made since.
pub fn restored_line(commits_since: u64) -> String {
    match commits_since {
        0 => "Restored to how they were before this prompt.".into(),
        n => format!(
            "Restored to before this prompt; the branch keeps its {}.",
            plural(n as usize, "commit", "commits")
        ),
    }
}

/// The files' lines: what changed since, and what becomes of it.
pub fn files_lines(preview: &RewindPreview, restore: bool) -> Vec<(Kind, String)> {
    match &preview.files {
        RewindFiles::Available { changed: 0, .. } => {
            vec![(Kind::Faint, "None changed since this prompt.".into())]
        }
        RewindFiles::Unavailable { reason } if reason.is_empty() => {
            vec![(Kind::Faint, "Kept as they are.".into())]
        }
        RewindFiles::Unavailable { reason } => vec![(
            Kind::Faint,
            format!("Kept as they are; they can't be restored: {reason}"),
        )],
        RewindFiles::Available {
            paths,
            changed,
            commits_since,
            sharing,
        } => {
            let names = paths.iter().map(|(_, p)| rampant_view::paths::basename(p));
            let (names, rest) = named(names, *changed as usize);
            let files = plural(*changed as usize, "file", "files");
            let line = format!("{files} changed since: {names}{rest}.");
            if !restore {
                return vec![(Kind::Muted, format!("{line} They stay as they are."))];
            }
            let mut lines = vec![
                (Kind::Muted, line),
                (Kind::Text, restored_line(*commits_since)),
            ];
            if !sharing.is_empty() {
                lines.push((
                    Kind::Wait,
                    format!(
                        "Restoring can also undo edits by {} in this worktree.",
                        sharing.join(", ")
                    ),
                ));
            }
            lines
        }
    }
}

fn restorable(preview: &RewindPreview) -> bool {
    matches!(preview.files, RewindFiles::Available { changed, .. } if changed > 0)
}

enum Preview {
    Loading,
    Ready(RewindPreview),
    Unavailable(String),
}

/// The rewind sheet of a session.
pub struct Rewind {
    session: SessionId,
    agent: String,
    prompts: Option<Result<Vec<PromptSummary>, String>>,
    /// 0 is "Now"; then the prompts, the newest first.
    pub selected: usize,
    previews: Vec<(ItemId, Preview)>,
    asking: Vec<FetchReq>,
    asked: Vec<(FetchId, FetchReq)>,
    pub files: bool,
    rewinding: Option<ActionId>,
    /// The prompt it rewinds to before, as its toast names it.
    rewinding_to: String,
    error: Option<String>,
}

impl Rewind {
    pub fn new(session: SessionId, agent: String, out: &mut Out) -> Self {
        let mut sheet = Self {
            session,
            agent,
            prompts: None,
            selected: 0,
            previews: Vec::new(),
            asking: Vec::new(),
            asked: Vec::new(),
            files: false,
            rewinding: None,
            rewinding_to: String::new(),
            error: None,
        };
        sheet.ask(
            FetchReq::SessionPrompts {
                session,
                before: TimelinePos(u64::MAX),
            },
            out,
        );
        sheet
    }

    fn ask(&mut self, req: FetchReq, out: &mut Out) {
        self.asking.push(req.clone());
        out.fetch(req);
    }

    /// The prompts, the newest first.
    fn listed(&self) -> Vec<&PromptSummary> {
        match &self.prompts {
            Some(Ok(p)) => p.iter().rev().collect(),
            _ => Vec::new(),
        }
    }

    fn chosen(&self) -> Option<&PromptSummary> {
        self.selected
            .checked_sub(1)
            .and_then(|at| self.listed().get(at).copied())
    }

    fn preview(&self) -> Option<&Preview> {
        let id = &self.chosen()?.id;
        self.previews.iter().find(|(i, _)| i == id).map(|(_, p)| p)
    }

    /// Asks what rewinding to the chosen prompt does, if it isn't known.
    fn look(&mut self, out: &mut Out) {
        let Some(chosen) = self.chosen() else {
            return;
        };
        let id = chosen.id.clone();
        if !chosen.rewindable || self.previews.iter().any(|(i, _)| *i == id) {
            return;
        }
        self.previews.push((id.clone(), Preview::Loading));
        let session = self.session;
        self.ask(FetchReq::RewindPreview { session, to: id }, out);
    }

    fn step(&mut self, by: isize, out: &mut Out) {
        let n = self.listed().len() + 1;
        self.selected = (self.selected as isize + by).clamp(0, n as isize - 1) as usize;
        self.error = None;
        self.look(out);
    }

    /// The lines of the chosen row.
    fn lines(&self) -> Vec<(Kind, String)> {
        let mut lines = Vec::new();
        match &self.prompts {
            None => lines.push((Kind::Faint, "Loading…".into())),
            Some(Err(why)) => lines.push((Kind::Bad, format!("It can't be rewound: {why}"))),
            Some(Ok(_)) => {}
        }
        let Some(chosen) = self.chosen() else {
            if matches!(self.prompts, Some(Ok(_))) {
                lines.push((
                    Kind::Faint,
                    "Nothing is rewound yet. ↑ steps back through your prompts.".into(),
                ));
            }
            return lines;
        };
        if !chosen.rewindable {
            lines.push((
                Kind::Faint,
                "It can't be rewound to before this prompt.".into(),
            ));
            return lines;
        }
        match self.preview() {
            None | Some(Preview::Loading) => {
                lines.push((Kind::Faint, "Looking at what changed since…".into()))
            }
            Some(Preview::Unavailable(why)) => lines.push((Kind::Bad, why.clone())),
            Some(Preview::Ready(p)) if p.refused.is_some() => lines.push((
                Kind::Bad,
                format!(
                    "It can't be rewound: {}",
                    p.refused.as_deref().unwrap_or_default()
                ),
            )),
            Some(Preview::Ready(p)) => {
                lines.push((Kind::Text, removed_line(p.prompts as usize)));
                lines.push((Kind::Text, agent_line(&self.agent, p)));
                if !p.tasks.is_empty() {
                    lines.push((Kind::Wait, tasks_line(&p.tasks)));
                }
                lines.extend(files_lines(p, self.files));
            }
        }
        if let Some(error) = &self.error {
            lines.push((Kind::Bad, error.clone()));
        }
        lines
    }

    fn can_rewind(&self) -> Option<(ItemId, bool)> {
        let Some(Preview::Ready(p)) = self.preview() else {
            return None;
        };
        if p.refused.is_some() || self.rewinding.is_some() {
            return None;
        }
        let id = self.chosen()?.id.clone();
        Some((id, self.files && restorable(p)))
    }
}

impl View for Rewind {
    fn title(&self, _: &Ctx) -> String {
        "Rewind".into()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let mut body = vec![(
            Kind::Muted,
            "Choose where the conversation ends.".to_owned(),
        )];
        body.push((Kind::Text, String::new()));
        let mark = |at: usize| if at == self.selected { "›" } else { " " };
        body.push((
            if self.selected == 0 {
                Kind::Strong
            } else {
                Kind::Text
            },
            format!("{} Now  The conversation as it is", mark(0)),
        ));
        let now = rampant_view::sidebar::now_ms();
        for (at, p) in self.listed().into_iter().enumerate() {
            let text = p.text.lines().next().unwrap_or_default().trim();
            let text = match text.is_empty() {
                true => "No text",
                false => text,
            };
            let ago = match rampant_view::sidebar::ago(p.at_ms, now).as_str() {
                "now" => "now".to_owned(),
                ago => format!("{ago} ago"),
            };
            let kind = match (at + 1 == self.selected, p.rewindable) {
                (true, _) => Kind::Strong,
                (false, true) => Kind::Text,
                (false, false) => Kind::Faint,
            };
            body.push((kind, format!("{} {text}  · {ago}", mark(at + 1))));
        }
        body.push((Kind::Text, String::new()));
        body.extend(self.lines());
        let files = matches!(self.preview(), Some(Preview::Ready(p)) if restorable(p));
        if files {
            let tick = if self.files { "[x]" } else { "[ ]" };
            body.push((Kind::Text, format!("{tick} Also restore files (Tab)")));
        }
        let label = match self.files && files {
            true => "Rewind and restore files",
            false => "Rewind",
        };
        let mut buttons = vec![sheet::button("Esc", "Cancel")];
        if self.can_rewind().is_some() {
            buttons.push(match self.files && files {
                true => sheet::danger("Enter", label),
                false => sheet::button("Enter", label),
            });
        }
        sheet::draw(theme, &body, &buttons, area, buf);
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let pressed = key.pressed;
        if is(pressed, "up") || is(pressed, "ctrl-p") || is(pressed, "k") {
            self.step(1, out);
        } else if is(pressed, "down") || is(pressed, "ctrl-n") || is(pressed, "j") {
            self.step(-1, out);
        } else if is(pressed, "tab") {
            if matches!(self.preview(), Some(Preview::Ready(p)) if restorable(p)) {
                self.files = !self.files;
            }
        } else if is(pressed, "enter") {
            if self.selected == 0 {
                out.ui(Ui::Close);
            } else if let Some((to, files)) = self.can_rewind() {
                let session = self.session;
                self.error = None;
                self.rewinding_to = (self.chosen()).map_or_else(String::new, |p| p.text.clone());
                self.rewinding = Some(out.act(Action::Rewind { session, to, files }));
            }
        } else if is(pressed, "escape") {
            out.ui(Ui::Close);
        }
        true
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.rewinding != Some(id) {
            return;
        }
        self.rewinding = None;
        match result {
            // Its toast takes it back, as the notice's Undo does.
            ActResult::Done { .. } => {
                out.ui(Ui::Close);
                let prompt = rampant_model::prompt_title(&self.rewinding_to).unwrap_or_default();
                let text = match prompt.is_empty() {
                    true => "Rewound".to_owned(),
                    false => format!("Rewound to before “{prompt}”"),
                };
                let offer = crate::shell::toast::Offer::Rewind {
                    session: self.session,
                    rewind: id,
                };
                out.ui(Ui::Toast(text, offer));
            }
            ActResult::Rejected { reason } => {
                self.error = Some(format!("Not rewound: {}", describe(reason)))
            }
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asking.iter().position(|r| r == req) {
            let req = self.asking.remove(at);
            self.asked.push((id, req));
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        let Some(at) = self.asked.iter().position(|(i, _)| *i == id) else {
            return;
        };
        let (_, req) = self.asked.remove(at);
        match (req, body) {
            (FetchReq::SessionPrompts { .. }, Ok(FetchBody::SessionPrompts { prompts })) => {
                self.prompts = Some(Ok(prompts.clone()))
            }
            (FetchReq::SessionPrompts { .. }, Err(e)) => self.prompts = Some(Err(fetch_error(e))),
            (FetchReq::RewindPreview { to, .. }, body) => {
                let preview = match body {
                    Ok(FetchBody::RewindPreview { preview }) => Preview::Ready(preview.clone()),
                    Ok(_) => Preview::Unavailable("It can't be rewound: no answer".into()),
                    Err(e) => {
                        Preview::Unavailable(format!("It can't be rewound: {}", fetch_error(e)))
                    }
                };
                match self.previews.iter_mut().find(|(i, _)| *i == to) {
                    Some((_, p)) => *p = preview,
                    None => self.previews.push((to, preview)),
                }
            }
            _ => {}
        }
    }
}
