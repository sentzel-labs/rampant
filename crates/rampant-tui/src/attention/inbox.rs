//! A project's GitHub inbox, as the desktop app's popover has it: the
//! repository's open issues and pull requests rampantd last read, those
//! new since the user last looked first (`i` on the project). Each can be
//! marked seen, or its link copied; "Mark all seen" marks what it lists,
//! as closing the desktop app's popover does.

use rampant_protocol::{
    Action, Checks, FetchBody, FetchError, FetchId, FetchReq, GithubItem, Involves, ProjectId,
    SeenItem,
};
use ratatui::text::Span;

use rampant_model::config::GithubAction;

use super::sheet::{Act, Entry, Sheet, Source};
use crate::shell::Pick;
use crate::status::bar::checks_glyph;
use crate::views::{Ctx, Out, View};

pub struct Inbox {
    pub project: ProjectId,
    asked: Option<FetchId>,
    came: Option<Result<Vec<GithubItem>, String>>,
}

pub fn open(project: ProjectId) -> Box<dyn View> {
    Box::new(Sheet::new(Inbox {
        project,
        asked: None,
        came: None,
    }))
}

fn seen(item: &GithubItem) -> SeenItem {
    SeenItem {
        number: item.number,
        involved: item.involves.is_some(),
    }
}

impl Inbox {
    fn mark(&self, items: Vec<SeenItem>, what: String) -> Act {
        Act::Send {
            action: Action::MarkGithubSeen {
                project: self.project.clone(),
                items,
            },
            what,
        }
    }

    fn line(&self, item: &GithubItem, ctx: &Ctx) -> Entry {
        let theme = ctx.theme;
        let kind = if item.pr { "PR" } else { "issue" };
        let mut spans = vec![
            Span::styled(format!("#{} ", item.number), theme.accent()),
            Span::styled(item.title.clone(), theme.text()),
            Span::styled(format!("  {kind} by {}", item.author), theme.muted()),
        ];
        if item.draft {
            spans.push(Span::styled(" · draft", theme.muted()));
        }
        if let Some(checks) = item.checks {
            let (glyph, style) = checks_glyph(checks, theme);
            spans.push(Span::styled(format!(" {glyph}"), style));
            if checks == Checks::Failing {
                spans.push(Span::styled(" failing", style));
            }
        }
        if let Some(involves) = &item.involves {
            let why = match involves {
                Involves::Review => "review requested",
                Involves::Assigned => "assigned to you",
                Involves::Mentioned => "mentions you",
            };
            spans.push(Span::styled(
                format!(" · {why}"),
                theme.fg(theme.scheme.wait),
            ));
        }
        let mut menu = vec![
            Entry::text("Open on GitHub", theme.text())
                .act(Act::Pick(Pick::OpenUrl(item.url.clone()))),
        ];
        if let Some((at, name)) = worktree_of(ctx, &self.project, item) {
            menu.push(
                Entry::text(format!("Go to {name}"), theme.text())
                    .act(Act::Open(crate::sidebar::Item::Worktree(at))),
            );
        }
        // Each starts an agent on it, in a new worktree unless the action
        // says the main checkout, of its harness, model and effort; its
        // prompt is filled in, and sent if it says so.
        for action in actions(ctx, item.pr) {
            let label = match action.send {
                true => action.name.clone(),
                false => format!("{}…", action.name),
            };
            let start = Pick::StartOnGithub {
                project: self.project.clone(),
                prefill: Box::new(rampant_view::intent::Prefill::github(item, &action)),
                seen: item.new.then(|| seen(item)),
            };
            menu.push(Entry::text(label, theme.accent()).act(Act::Pick(start)));
        }
        menu.push(Entry::text("Copy its link", theme.text()).act(Act::Copy {
            text: item.url.clone(),
            what: format!("the link to #{}", item.number),
        }));
        if item.new {
            menu.push(
                Entry::text("Mark it seen", theme.text())
                    .act(self.mark(vec![seen(item)], format!("Marked #{} seen", item.number))),
            );
        }
        Entry::spans(spans).act(Act::Choose(
            format!("#{} {}", item.number, item.title),
            menu,
        ))
    }
}

/// The configured actions for a pull request, or an issue; without any,
/// Review or Look into, as the desktop app offers.
fn actions(ctx: &Ctx, pr: bool) -> Vec<GithubAction> {
    let config = ctx.sync.workspace().and_then(|w| w.config.as_ref());
    let configured = config.map(|c| match pr {
        true => c.github_pr_actions.clone(),
        false => c.github_issue_actions.clone(),
    });
    configured.filter(|a| !a.is_empty()).unwrap_or_else(|| {
        let (name, prompt) = match pr {
            true => ("Review", "Review {url}"),
            false => ("Look into", "Look into {url}"),
        };
        vec![GithubAction {
            name: name.into(),
            prompt: prompt.into(),
            main: false,
            send: false,
            harness: None,
            model: None,
            effort: None,
        }]
    })
}

/// The worktree of `project` that `item` is in: the one that has the pull
/// request checked out, or was made for the issue; and its name.
fn worktree_of(
    ctx: &Ctx,
    project: &ProjectId,
    item: &GithubItem,
) -> Option<(rampant_protocol::WorktreeRef, String)> {
    let group = ctx.sidebar.projects.iter().find(|p| p.id == *project)?;
    let w = group.worktrees.iter().find(|w| match item.pr {
        false => w.issue.as_ref().is_some_and(|i| i.number == item.number),
        // By its URL: its base doesn't say the host.
        true => (w.pr.as_ref()).is_some_and(|pr| pr.url.eq_ignore_ascii_case(&item.url)),
    })?;
    let at = rampant_protocol::WorktreeRef {
        project: project.clone(),
        path: w.path.clone(),
    };
    Some((at, w.label.clone()))
}

impl Source for Inbox {
    fn title(&self, ctx: &Ctx) -> String {
        let name = (ctx.sidebar.projects.iter())
            .find(|p| p.id == self.project)
            .map_or_else(|| self.project.0.clone(), |p| p.name.clone());
        format!("GitHub · {name}")
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        out.fetch(FetchReq::GithubInbox {
            project: self.project.clone(),
        });
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.asked.is_none()
            && let FetchReq::GithubInbox { project } = req
            && *project == self.project
        {
            self.asked = Some(id);
        }
    }

    fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        if self.asked != Some(id) {
            return;
        }
        self.came = Some(match body {
            Ok(FetchBody::GithubInbox { items }) => Ok(items.clone()),
            Ok(_) => Err("rampantd answered something else".to_owned()),
            Err(e) => Err(format!("{e:?}")),
        });
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let theme = ctx.theme;
        let items = match &self.came {
            None => return vec![Entry::text("Reading…", theme.faint())],
            Some(Err(why)) => {
                return vec![Entry::text(
                    format!("Couldn't read the inbox: {why}"),
                    theme.fg(theme.scheme.fail),
                )];
            }
            Some(Ok(items)) => items,
        };
        if items.is_empty() {
            return vec![Entry::text(
                "Nothing open, or the project isn't on GitHub.",
                theme.muted(),
            )];
        }
        let mut out = Vec::new();
        let new: Vec<&GithubItem> = items.iter().filter(|i| i.new).collect();
        if !new.is_empty() {
            out.push(
                Entry::text(format!("Mark all {} new seen", new.len()), theme.accent()).act(
                    self.mark(
                        new.iter().map(|i| seen(i)).collect(),
                        "Marked the inbox seen".to_owned(),
                    ),
                ),
            );
            out.push(Entry::blank());
            out.push(Entry::heading("New", ctx));
            out.extend(new.iter().map(|i| self.line(i, ctx)));
        }
        let rest: Vec<&GithubItem> = items.iter().filter(|i| !i.new).collect();
        if !rest.is_empty() {
            out.push(Entry::blank());
            out.push(Entry::heading("Open", ctx));
            out.extend(rest.iter().map(|i| self.line(i, ctx)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(number: u64, new: bool) -> GithubItem {
        GithubItem {
            pr: number.is_multiple_of(2),
            number,
            url: format!("https://github.com/o/r/issues/{number}"),
            title: format!("thing {number}"),
            author: "someone".into(),
            created_ms: 0,
            draft: false,
            checks: None,
            involves: None,
            new,
        }
    }

    #[test]
    fn new_items_come_first_and_can_all_be_marked_seen() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let ctx = app.ctx(true, std::time::Instant::now());
        let mut inbox = Inbox {
            project: ProjectId("p1".into()),
            asked: None,
            came: None,
        };
        let req = FetchReq::GithubInbox {
            project: ProjectId("p1".into()),
        };
        inbox.fetch_sent(FetchId(1), &req);
        inbox.fetched(
            FetchId(1),
            &Ok(FetchBody::GithubInbox {
                items: vec![item(1, false), item(2, true)],
            }),
        );
        let entries = inbox.entries(&ctx);
        let lines: Vec<_> = entries.iter().map(Entry::plain).collect();
        assert_eq!(lines[0], "Mark all 1 new seen");
        let new = lines.iter().position(|l| l == "New").unwrap();
        let open = lines.iter().position(|l| l == "Open").unwrap();
        assert!(lines[new + 1].starts_with("#2 thing 2"), "{lines:?}");
        assert!(lines[open + 1].starts_with("#1 thing 1"), "{lines:?}");
        let Some(Act::Send { action, .. }) = &entries[0].act else {
            panic!("marks");
        };
        assert_eq!(
            *action,
            Action::MarkGithubSeen {
                project: ProjectId("p1".into()),
                items: vec![SeenItem {
                    number: 2,
                    involved: false
                }],
            }
        );
    }

    #[test]
    fn an_item_starts_an_agent_on_it_in_a_new_worktree() {
        let mut h = crate::worktree::tests::Harness::new(rampant_protocol::SessionStatus::Idle {});
        let ctx = h.app.ctx(true, std::time::Instant::now());
        let mut inbox = Inbox {
            project: ProjectId("p1".into()),
            asked: None,
            came: Some(Ok(vec![item(3, true)])),
        };
        let entries = inbox.entries(&ctx);
        let line = entries
            .iter()
            .find(|e| e.plain().starts_with("#3"))
            .unwrap();
        let Some(Act::Choose(_, menu)) = &line.act else {
            panic!("a menu");
        };
        let labels: Vec<_> = menu.iter().map(Entry::plain).collect();
        assert_eq!(
            labels,
            [
                "Open on GitHub",
                "Look into…",
                "Copy its link",
                "Mark it seen"
            ]
        );
        let Some(Act::Pick(start)) = menu[1].act.clone() else {
            panic!("starts");
        };
        let Pick::StartOnGithub { prefill, .. } = &start else {
            panic!("{start:?}");
        };
        assert_eq!(prefill.prompt, "Look into https://github.com/o/r/issues/3");
        assert!(prefill.worktree);
        assert_eq!(prefill.issue.as_ref().map(|i| i.number), Some(3));
        inbox.came = None;
        h.ui(crate::views::Ui::Shell(start));
        // It is seen, and the launch sheet opens on a new worktree of the
        // main checkout with the prompt.
        h.sent(|a| matches!(a, Action::MarkGithubSeen { items, .. } if items[0].number == 3));
        h.sent(|a| matches!(a, Action::Layout(_)));
    }
}
