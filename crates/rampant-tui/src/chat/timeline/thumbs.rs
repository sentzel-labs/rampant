//! Pictures in the transcript, as the desktop's thumbnails: the images a
//! call showed the agent, those a prompt was sent with and a video's still.
//! Only where the terminal has graphics of its own (kitty's, iTerm2's or
//! sixel): a row leaves blank lines for each ([`Spot`]) and the transcript
//! draws the picture over them once all of them are in view. Half blocks
//! would be too coarse to tell anything by, so without graphics a picture
//! is its label alone, which `i` or a link hint opens in the viewer.
//!
//! An attachment's picture is read from the channel's store; a call's is
//! asked of rampantd ([`FetchReq::ToolImage`]) once its row shows, and in
//! a chat on a server copied here first ([`ServerFiles::copy`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use rampant_model::{ItemId, SessionId};
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::event::Waker;
use crate::external::picture::{Picture, Pictures};
use crate::remote::files::{ServerFiles, Stop};

/// The lines a thumbnail takes.
pub const HEIGHT: usize = 8;
/// The most cells a thumbnail is wide.
pub const WIDTH: u16 = 32;

/// What a thumbnail shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Of {
    /// Image `index` that call `item` showed the agent.
    Tool(ItemId, u32),
    /// A picture in the attachment store, by its blob.
    Blob(String),
}

/// Where a row draws a thumbnail: over its lines `line..line + HEIGHT`,
/// `indent` cells in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub line: usize,
    pub indent: u16,
    pub of: Of,
}

enum Slot {
    /// Asked of rampantd, with the fetch's ID once known.
    Asked(Option<FetchId>),
    /// The server's picture on its way here.
    Copying {
        rx: Receiver<Result<PathBuf, rampant_remote::files::Failure>>,
        /// Stops the copy once the transcript lets go of it.
        _stop: Stop,
    },
    /// Where the picture is, not yet decoded.
    At(PathBuf),
    Shown(Box<Picture>),
    /// It can't be had: the label stands alone.
    Failed,
}

/// The transcript's thumbnails, decoded once each.
#[derive(Default)]
pub struct Thumbs {
    slots: HashMap<Of, Slot>,
}

impl Thumbs {
    /// Asks rampantd where call `item`'s image `index` is, unless that is
    /// known or on its way.
    pub fn want(&mut self, session: SessionId, item: &ItemId, index: u32) -> Option<FetchReq> {
        let of = Of::Tool(item.clone(), index);
        if self.slots.contains_key(&of) {
            return None;
        }
        self.slots.insert(of, Slot::Asked(None));
        Some(FetchReq::ToolImage {
            session,
            item: item.clone(),
            index,
        })
    }

    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let FetchReq::ToolImage { item, index, .. } = req
            && let Some(slot @ Slot::Asked(None)) =
                self.slots.get_mut(&Of::Tool(item.clone(), *index))
        {
            *slot = Slot::Asked(Some(id));
        }
    }

    /// A fetch came back; whether it said where a thumbnail's picture is.
    /// A server's is copied here on a thread, which wakes `waker` once
    /// it is.
    pub fn fetched(
        &mut self,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        server: Option<&ServerFiles>,
        waker: &Waker,
    ) -> bool {
        let Some(slot) =
            (self.slots.values_mut()).find(|s| matches!(s, Slot::Asked(Some(f)) if *f == id))
        else {
            return false;
        };
        *slot = match (body, server) {
            (Ok(FetchBody::ToolImage { path }), None) => Slot::At(path.clone()),
            (Ok(FetchBody::ToolImage { path }), Some(files)) => {
                let stop = Stop(Default::default());
                let (files, there, stopped) = (
                    files.clone(),
                    path.to_string_lossy().into_owned(),
                    stop.0.clone(),
                );
                let rx = crate::remote::files::spawn("rampant-tui-thumbnail", waker, move || {
                    files.copy(&there, &stopped)
                });
                Slot::Copying { rx, _stop: stop }
            }
            _ => Slot::Failed,
        };
        true
    }

    /// Draws `of` in `area`, decoding it the first time: a blob from
    /// `store`, a call's image once rampantd said where it is.
    pub fn draw(
        &mut self,
        of: &Of,
        pictures: &Pictures,
        store: Option<&rampant_core::channel::ChannelPaths>,
        area: Rect,
        buf: &mut Buffer,
    ) {
        if !self.slots.contains_key(of)
            && let Of::Blob(blob) = of
        {
            let link = crate::external::picture::attachment_link(blob);
            let slot = match crate::external::picture::local(&link, store) {
                Some(path) => Slot::At(path),
                None => Slot::Failed,
            };
            self.slots.insert(of.clone(), slot);
        }
        let Some(slot) = self.slots.get_mut(of) else {
            return;
        };
        if let Slot::Copying { rx, .. } = slot {
            match rx.try_recv() {
                Ok(Ok(path)) => *slot = Slot::At(path),
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    *slot = Slot::Failed
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
            }
        }
        if let Slot::At(path) = slot {
            let picture = pictures.load(path);
            *slot = match picture.error() {
                Some(_) => Slot::Failed,
                None => Slot::Shown(Box::new(picture)),
            };
        }
        if let Slot::Shown(picture) = slot {
            picture.render(area, buf, ratatui::style::Style::new());
        }
    }
}
