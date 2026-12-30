//! The archived sessions, to restore one (`restore-session`, the
//! sidebar's "Archived" in the desktop app): the latest archived first,
//! matched by title and project as typed. Enter restores the session and
//! shows it; ⌃O reads its transcript without restoring it. The last entry
//! opens History on every archived session, those rampantd no longer
//! lists here included.

use rampant_model::{ActionId, SessionId};
use rampant_protocol::{ActResult, Action};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::keys::is;
use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::pickers::project::{ago, now_ms};
use crate::sidebar::{Item, SidebarModel};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// What an entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Session(SessionId),
    /// Opens History on the archived sessions.
    History,
}

pub struct Restore {
    pub list: FuzzyList<Choice>,
    profile: Option<String>,
    sent: Option<(ActionId, SessionId)>,
}

impl Restore {
    pub fn new(model: &SidebarModel, profile: Option<String>) -> Self {
        let mut list = FuzzyList::new("› ", "Restore an archived session…").ungrouped();
        list.empty = "No archived session matches".into();
        let now = now_ms();
        let mut rows: Vec<_> = model.archived.iter().collect();
        rows.sort_by_key(|r| r.archive_order());
        let mut entries: Vec<Entry<Choice>> = rows
            .into_iter()
            .map(|row| {
                let project = (row.project.as_ref())
                    .and_then(|p| crate::sidebar::project(model, p))
                    .map_or_else(
                        || rampant_view::paths::basename(&row.cwd).to_owned(),
                        |p| p.name.clone(),
                    );
                let mut detail = vec![project, row.harness.display_name().to_owned()];
                detail.extend(
                    row.archived_ms()
                        .map(|ms| format!("archived {}", ago(now, ms))),
                );
                Entry::new(Choice::Session(row.id), row.title.clone())
                    .detail(detail.join(" · "))
                    .dim(row.stop.as_ref().map(|_| "still stopping".to_owned()))
            })
            .collect();
        let n = entries.len();
        entries.push(
            Entry::new(Choice::History, "Every archived session in History…")
                .keywords("history all more"),
        );
        list.set_entries(entries);
        list.status = Some(match n {
            0 => "Nothing is archived".to_owned(),
            1 => "1 archived session · ↵ restore · ⌃O read".to_owned(),
            n => format!("{n} archived sessions · ↵ restore · ⌃O read"),
        });
        Self {
            list,
            profile,
            sent: None,
        }
    }
}

impl View for Restore {
    fn title(&self, _: &Ctx) -> String {
        "Restore an archived session".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if is(key.pressed, "ctrl-o") {
            if let Some(Choice::Session(session)) = self.list.selected().copied() {
                out.ui(Ui::Close);
                out.ui(Ui::Open(Box::new(super::archive::ArchiveView::new(
                    session,
                ))));
                out.ui(Ui::FocusMain);
            }
            return true;
        }
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose if self.sent.is_none() => match self.list.selected_entry() {
                Some(e) if e.dim.is_some() => {}
                Some(e) => match e.value {
                    Choice::Session(session) => {
                        let id = out.act(Action::Restore { session });
                        self.sent = Some((id, session));
                        self.list.status = Some("Restoring…".into());
                    }
                    Choice::History => {
                        out.ui(Ui::Close);
                        let view = super::HistoryView::archived(self.profile.clone());
                        out.ui(Ui::Open(Box::new(view)));
                        out.ui(Ui::FocusMain);
                    }
                },
                None => {}
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((_, session)) = self.sent.take_if(|(sent, _)| *sent == id) else {
            return;
        };
        match result {
            ActResult::Done { .. } => {
                out.ui(Ui::Close);
                out.ui(Ui::Select(Item::Session(session)));
            }
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Bad, format!("Can't restore it: {why}"));
                self.list.status = Some(why);
            }
        }
    }
}
