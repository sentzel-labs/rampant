//! An image a tool call showed the agent, full size over the chat: rampantd
//! is asked where it keeps it ([`FetchReq::ToolImage`]), and the picture
//! viewer shows it from there, as the desktop's image viewer does.

use rampant_model::{ItemId, SessionId};
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use crate::external::picture::Viewer;
use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct ToolImage {
    session: SessionId,
    item: ItemId,
    index: u32,
    /// The fetch on its way, once sent.
    asked: Option<FetchId>,
    shown: Option<Viewer>,
    failed: Option<String>,
}

impl ToolImage {
    pub fn new(session: SessionId, item: ItemId, index: u32) -> Self {
        Self {
            session,
            item,
            index,
            asked: None,
            shown: None,
            failed: None,
        }
    }

    fn req(&self) -> FetchReq {
        FetchReq::ToolImage {
            session: self.session,
            item: self.item.clone(),
            index: self.index,
        }
    }
}

impl View for ToolImage {
    fn title(&self, ctx: &Ctx) -> String {
        match &self.shown {
            Some(viewer) => viewer.title(ctx),
            None => "Image".into(),
        }
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        out.fetch(self.req());
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        if let Some(viewer) = &self.shown {
            return viewer.render(ctx, area, buf);
        }
        let styles = ctx.styles;
        let line = match &self.failed {
            Some(why) => Line::from(vec![
                Span::styled(format!(" Couldn't load the image: {why}"), styles.muted()),
                Span::styled("  Esc closes", styles.faint()),
            ]),
            None => Line::from(Span::styled(" Loading the image…", styles.faint())),
        };
        buf.set_line(area.x, area.y, &line, area.width);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if let Some(viewer) = &mut self.shown {
            return viewer.key(ctx, key, out);
        }
        if is(key.pressed, "escape") || is(key.pressed, "q") {
            out.ui(Ui::Close);
        }
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.asked.is_none() && *req == self.req() {
            self.asked = Some(id);
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        _: &mut Out,
    ) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        match body {
            Ok(FetchBody::ToolImage { path }) => {
                self.shown = Some(Viewer::new(ctx.env.pictures.load(path)));
            }
            Ok(_) => self.failed = Some("rampantd answered something else".into()),
            Err(FetchError::NotFound {}) => self.failed = Some("it is gone".into()),
            Err(e) => self.failed = Some(format!("{e:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use rampant_model::ItemId;
    use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq};

    use super::ToolImage;
    use crate::app::Effect;
    use crate::chat::tests::{World, live};
    use crate::testing::sid;
    use crate::views::{Out, View};

    fn screen(w: &World, v: &ToolImage) -> String {
        let area = ratatui::layout::Rect::new(0, 0, 80, 6);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        v.render(&w.ctx(), area, &mut buf);
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn it_asks_where_the_image_is_and_shows_it_or_why_not() {
        let w = World::new(live(), Vec::new());
        let mut v = ToolImage::new(sid(1), ItemId::user("t1"), 0);
        let mut out = Out::default();
        v.opened(&w.ctx(), &mut out);
        let [Effect::Fetch(req)] = out.effects.as_slice() else {
            panic!("no fetch");
        };
        assert!(matches!(req, FetchReq::ToolImage { index: 0, .. }));
        v.fetch_sent(FetchId(4), req);
        assert!(screen(&w, &v).contains("Loading the image"));
        let failed: Result<FetchBody, FetchError> = Err(FetchError::NotFound {});
        v.fetched(&w.ctx(), FetchId(4), &failed, &mut Out::default());
        assert!(screen(&w, &v).contains("Couldn't load the image"));
        // Found, it shows in the viewer.
        let mut v = ToolImage::new(sid(1), ItemId::user("t1"), 0);
        v.fetch_sent(FetchId(5), &req.clone());
        let path = std::env::temp_dir().join("tool-image-missing.png");
        let found = Ok(FetchBody::ToolImage { path });
        v.fetched(&w.ctx(), FetchId(5), &found, &mut Out::default());
        assert!(screen(&w, &v).contains("Esc closes"));
        assert_eq!(v.title(&w.ctx()), "tool-image-missing.png");
    }

    #[test]
    fn i_on_a_call_that_showed_an_image_opens_it() {
        let mut call = crate::chat::tests::call(1, "screenshot", "");
        if let rampant_model::ItemBody::ToolCall {
            result: Some(result),
            ..
        } = &mut call.item.body
        {
            result.images = vec![rampant_model::ToolImage {
                from: rampant_model::ImageFrom::File {
                    path: "/w/1.png".into(),
                },
                size: Some((800, 600)),
                of: None,
            }];
        }
        let mut w = World::new(crate::chat::tests::running(live()), vec![call]);
        let text = w.screen(100, 24);
        assert!(text.contains("[image 800×600]  i opens it"), "{text}");
        w.code(crossterm::event::KeyCode::Tab);
        for _ in 0..4 {
            w.code(crossterm::event::KeyCode::Up);
            if let Some(rampant_view::chat::model::RowKey::Item(..)) = w.chat.timeline.cursor {
                break;
            }
        }
        w.press(crate::chat::tests::Press::char('i'));
        let opened = (w.out.ui.iter()).find_map(|u| match u {
            crate::views::Ui::Overlay(view) => Some(view.title(&w.ctx())),
            _ => None,
        });
        assert_eq!(opened.as_deref(), Some("Image"));
    }
}

#[cfg(test)]
mod thumbnails {
    use rampant_protocol::{FetchBody, FetchId, FetchReq};
    use ratatui_image::picker::ProtocolType;

    use crate::app::Effect;
    use crate::chat::tests::{World, live, running};
    use crate::external::picture::Pictures;
    use crate::views::{Out, View};

    fn showed_an_image() -> rampant_protocol::TimelineRow {
        let mut call = crate::chat::tests::call(1, "screenshot", "");
        if let rampant_model::ItemBody::ToolCall {
            result: Some(result),
            ..
        } = &mut call.item.body
        {
            result.images = vec![rampant_model::ToolImage {
                from: rampant_model::ImageFrom::File {
                    path: "/w/1.png".into(),
                },
                size: Some((64, 48)),
                of: None,
            }];
        }
        call
    }

    #[test]
    fn a_terminal_with_graphics_shows_a_call_s_image_in_the_transcript() {
        let mut w = World::new(running(live()), Vec::new());
        w.parts.env.pictures = Pictures::with(ProtocolType::Kitty);
        w.serve_timeline(vec![showed_an_image()], None);
        let req = (w.out.effects.iter())
            .find_map(|e| match e {
                Effect::Fetch(req @ FetchReq::ToolImage { index: 0, .. }) => Some(req.clone()),
                _ => None,
            })
            .expect("where the image is asked");
        let before = w.screen(100, 30);
        assert!(before.contains("[image 64×48]"), "{before}");
        w.chat.fetch_sent(FetchId(3), &req);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        image::DynamicImage::new_rgb8(64, 48).save(&path).unwrap();
        let body = Ok(FetchBody::ToolImage { path });
        let mut out = Out::default();
        w.chat.fetched(&w.parts.ctx(), FetchId(3), &body, &mut out);
        let after = w.screen(100, 30);
        assert_ne!(
            before, after,
            "the picture is drawn over the room left for it"
        );
    }

    #[test]
    fn without_graphics_a_call_s_image_is_its_label_alone() {
        let w = World::new(running(live()), vec![showed_an_image()]);
        let asked =
            (w.out.effects.iter()).any(|e| matches!(e, Effect::Fetch(FetchReq::ToolImage { .. })));
        assert!(!asked);
        assert!(w.screen(100, 30).contains("[image 64×48]  i opens it"));
    }
}
