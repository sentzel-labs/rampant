//! Adding a project root (`add-project-root`): a folder's path typed, its
//! folders completed by Tab, with what adding it would list as it is
//! typed ([`FetchReq::RootPreview`]); Enter adds it to `project_roots` in
//! the config file ([`Action::AddProjectRoot`]).

use rampant_model::ActionId;
use rampant_protocol::{ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, RootPreview};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::list::{Entry, Filter, FuzzyList, Outcome};
use super::path::{Paths, fetch_error, is_path};
use crate::status::Tone;
use crate::style::Styles;
use crate::views::{Ctx, Key, Out, Ui, View};

/// A path previewed, the fetch's ID once sent, and its answer.
type Asked = (String, Option<FetchId>, Option<Result<RootPreview, String>>);

pub struct AddRoot {
    list: FuzzyList<String>,
    paths: Paths,
    /// The path previewed, the fetch's ID once sent, and its answer.
    preview: Option<Asked>,
    sent: Option<(ActionId, String)>,
}

/// The path `typed` names, expanded, without a trailing `/`.
fn path_of(paths: &Paths, typed: &str) -> Option<String> {
    let typed = typed.trim();
    if !is_path(typed) {
        return None;
    }
    let path = paths.expand(typed);
    let trimmed = path.trim_end_matches('/');
    Some(if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.into()
    })
}

impl AddRoot {
    pub fn new(out: &mut Out) -> Self {
        let mut list = FuzzyList::new("Folder: ", "~/code").filter(Filter::AsGiven);
        list.empty = "Type a folder's path, from / or ~".into();
        let mut picker = Self {
            list,
            paths: Paths::new(out),
            preview: None,
            sent: None,
        };
        picker.list.set_query("~/");
        picker.fill(out);
        picker
    }

    fn fill(&mut self, out: &mut Out) {
        let typed = self.list.query().to_owned();
        self.paths.want(&typed, out);
        let entries = (self.paths.entries(&typed).into_iter())
            .map(|e| Entry::new(e.value.clone(), e.text).hits(e.hits))
            .collect();
        self.list.set_entries(entries);
        // One preview at a time: the path typed meanwhile is asked for
        // once the one before is answered, as typing a path would fill
        // rampantd's queue otherwise.
        let in_flight = matches!(self.preview, Some((_, _, None)));
        if let Some(path) = path_of(&self.paths, &typed)
            && !in_flight
            && self.preview.as_ref().is_none_or(|(p, ..)| *p != path)
        {
            out.fetch(FetchReq::RootPreview { path: path.clone() });
            self.preview = Some((path, None, None));
        }
        self.list.status = Some(match (&self.sent, &self.preview) {
            (Some((_, path)), _) => format!("Adding {}…", self.paths.shorten(path)),
            (None, Some((path, _, Some(answer)))) => {
                format!("{}: {}", self.paths.shorten(path), summary(answer))
            }
            (None, Some((path, _, None))) => format!("{}: looking…", self.paths.shorten(path)),
            (None, None) => "Enter adds the folder · Tab completes it".into(),
        });
    }

    fn render_preview(&self, styles: &Styles, area: Rect, buf: &mut Buffer) {
        let Some((path, _, answer)) = &self.preview else {
            return;
        };
        let mut lines = vec![Line::from(Span::styled(
            self.paths.shorten(path),
            styles.strong(),
        ))];
        match answer {
            None => lines.push(Line::from(Span::styled("Looking…", styles.muted()))),
            Some(Ok(RootPreview::Found { repos })) if !repos.is_empty() => {
                lines.push(Line::from(Span::styled(
                    "Adding it lists these repositories:",
                    styles.muted(),
                )));
                lines.extend(repos.iter().map(|r| Line::from(format!("  {r}"))));
            }
            Some(answer) => lines.push(Line::from(Span::styled(summary(answer), styles.muted()))),
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }
}

/// What a preview says, in a line.
pub fn summary(answer: &Result<RootPreview, String>) -> String {
    match answer {
        Ok(RootPreview::Found { repos }) => match repos.len() {
            0 => "no repositories yet; new projects can be made in it".into(),
            1 => format!("1 repository: {}", repos[0]),
            n => format!("{n} repositories"),
        },
        Ok(RootPreview::Already {}) => "a project root already".into(),
        Ok(RootPreview::Missing {}) => "no such folder".into(),
        Ok(RootPreview::Unreadable { message }) => format!("can't be read: {message}"),
        Ok(RootPreview::Home {}) => "the home folder is too broad to be a root".into(),
        Err(why) => why.clone(),
    }
}

impl View for AddRoot {
    fn title(&self, _: &Ctx) -> String {
        "Add project root".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let preview = |_: &Entry<String>, area: Rect, buf: &mut Buffer| {
            self.render_preview(ctx.styles, area, buf)
        };
        self.list.render(ctx.styles, area, buf, Some(&preview));
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose if self.sent.is_none() => {
                if let Some(path) = path_of(&self.paths, self.list.query()) {
                    let id = out.act(Action::AddProjectRoot { path: path.clone() });
                    self.sent = Some((id, path));
                    self.fill(out);
                }
            }
            Outcome::Complete => {
                if let Some(path) = self.list.selected().cloned() {
                    let typed = self.list.query().to_owned();
                    self.list.set_query(self.paths.complete(&typed, &path));
                    self.fill(out);
                }
            }
            Outcome::Typed => self.fill(out),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, out: &mut Out) -> bool {
        self.list.paste(text);
        self.fill(out);
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let FetchReq::RootPreview { path } = req
            && let Some((asked, sent, _)) = &mut self.preview
            && asked == path
        {
            *sent = Some(id);
        }
        self.paths.fetch_sent(id, req);
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if let Some((_, Some(sent), answer)) = &mut self.preview
            && *sent == id
        {
            *answer = Some(match body {
                Ok(FetchBody::RootPreview { preview }) => Ok(preview.clone()),
                Ok(_) => Err("rampantd answered something else".into()),
                Err(e) => Err(fetch_error(e)),
            });
            self.fill(out);
        } else if self.paths.fetched(id, body) {
            self.fill(out);
        }
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((sent, path)) = &self.sent else {
            return;
        };
        if *sent != id {
            return;
        }
        let shown = self.paths.shorten(path);
        self.sent = None;
        match result {
            ActResult::Done { .. } => {
                out.ui(Ui::Close);
                out.message(Tone::Plain, format!("Added {shown} to the project roots"));
            }
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Plain, format!("Can't add {shown}: {why}"));
                self.fill(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Effect;
    use crate::pickers::testing::Parts;

    #[test]
    fn it_previews_the_typed_folder_and_adds_it() {
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        let mut picker = AddRoot::new(&mut out);
        // The home's preview is asked for first; the next waits for it.
        let first = (out.effects.iter())
            .find_map(|e| match e {
                Effect::Fetch(req @ FetchReq::RootPreview { .. }) => Some(req.clone()),
                _ => None,
            })
            .unwrap();
        picker.fetch_sent(FetchId(1), &first);
        picker.list.set_query("/code");
        let mut out = Out::default();
        picker.fill(&mut out);
        assert!(
            !(out.effects.iter()).any(|e| matches!(e, Effect::Fetch(FetchReq::RootPreview { .. })))
        );
        let home = Ok(FetchBody::RootPreview {
            preview: RootPreview::Home {},
        });
        picker.fetched(&ctx, FetchId(1), &home, &mut out);
        let req = FetchReq::RootPreview {
            path: "/code".into(),
        };
        assert!(
            out.effects.contains(&Effect::Fetch(req.clone())),
            "{:?}",
            out.effects
        );
        picker.fetch_sent(FetchId(3), &req);
        let found = RootPreview::Found {
            repos: vec!["alpha".into()],
        };
        picker.fetched(
            &ctx,
            FetchId(3),
            &Ok(FetchBody::RootPreview { preview: found }),
            &mut out,
        );
        assert_eq!(
            picker.list.status.as_deref(),
            Some("/code: 1 repository: alpha")
        );
        let mut out = Out::default();
        let enter = crate::pickers::list::tests::p("enter");
        let event = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter);
        picker.key(
            &ctx,
            &Key {
                event: &event,
                pressed: &enter,
            },
            &mut out,
        );
        let Some(Effect::Act { id, action }) = out.effects.first().cloned() else {
            panic!("{:?}", out.effects)
        };
        assert_eq!(
            action,
            Action::AddProjectRoot {
                path: "/code".into()
            }
        );
        let mut out = Out::default();
        picker.acked(
            &ctx,
            id,
            &ActResult::Done {
                created: None,
                draft_rev: None,
            },
            &mut out,
        );
        assert!(matches!(out.ui[0], Ui::Close));
    }
}
