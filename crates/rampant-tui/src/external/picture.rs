//! Pictures in the terminal, with `ratatui-image`: the terminal's own
//! graphics where it has them (kitty's, iTerm2's or sixel), asked of it
//! once at start ([`Pictures::query`]), else half blocks, two pixels to a
//! cell. A picture the TUI can't decode (SVG, HEIC…) says so; the viewer
//! ([`Viewer`]) shows one picture over everything and opens it in the
//! system's viewer, where it can zoom, as the desktop app's viewer did.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, StatefulWidget, Widget, Wrap};
use ratatui_image::picker::{Picker, ProtocolType, cap_parser::QueryStdioOptions};
use ratatui_image::protocol::StatefulProtocol;
use ratatui_image::{Resize, StatefulImage};

use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// How long the terminal has to say what graphics it has.
const QUERY_MS: i32 = 500;
/// The largest picture file decoded, in bytes.
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// How the terminal draws pictures. Half blocks until asked otherwise, as
/// in tests and headless.
#[derive(Clone, Debug)]
pub struct Pictures {
    picker: Picker,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            picker: Picker::halfblocks(),
        }
    }
}

impl Pictures {
    /// Asks the terminal what graphics it has and the size of its cells.
    /// Before anything else reads the terminal's input, which would take
    /// its answer for keys.
    pub fn query() -> Self {
        let options = QueryStdioOptions {
            timeout_ms: QUERY_MS,
            ..Default::default()
        };
        match Picker::from_query_stdio_with_options(options) {
            Ok(picker) => Self { picker },
            Err(_) => Self::default(),
        }
    }

    /// Pictures drawn with `protocol`, as a test asks of a terminal that
    /// has graphics.
    #[cfg(test)]
    pub fn with(protocol: ProtocolType) -> Self {
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(protocol);
        Self { picker }
    }

    /// Whether the terminal draws pictures in its own graphics, rather
    /// than half blocks.
    pub fn has_graphics(&self) -> bool {
        self.picker.protocol_type() != ProtocolType::Halfblocks
    }

    /// The graphics pictures are drawn with, for diagnostics.
    pub fn graphics(&self) -> &'static str {
        match self.picker.protocol_type() {
            ProtocolType::Halfblocks => "half blocks",
            ProtocolType::Sixel => "sixel",
            ProtocolType::Kitty => "kitty",
            ProtocolType::Iterm2 => "iTerm2",
        }
    }

    /// The picture at `path`, decoded now.
    pub fn load(&self, path: &Path) -> Picture {
        let decoded = decode(path).map(|image| {
            let size = (image.width(), image.height());
            (self.picker.new_resize_protocol(image), size)
        });
        let (state, size) = match decoded {
            Ok((protocol, size)) => (Ok(protocol), Some(size)),
            Err(why) => (Err(why), None),
        };
        Picture {
            path: path.to_owned(),
            state: RefCell::new(state),
            size,
        }
    }
}

/// Whether `path` names a picture by its extension, as the desktop app
/// tells them.
pub fn is_picture(path: &str) -> bool {
    const PICTURES: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "avif", "svg",
    ];
    let extension =
        (path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())).unwrap_or_default();
    PICTURES.contains(&extension.as_str())
}

/// Where the chat's links name an image attachment: the attachment store
/// has no extensions to tell a picture by.
const ATTACHMENT: &str = "attachment:";

/// The link of the image attachment `blob`, which [`local`] reads.
pub fn attachment_link(blob: &str) -> String {
    format!("{ATTACHMENT}{blob}")
}

/// The picture on this machine a chat's link names, if it names one: an
/// image attachment in the channel's store, or a picture's file by its
/// path or `file://` URL, if it is there.
pub fn local(link: &str, paths: Option<&rampant_core::channel::ChannelPaths>) -> Option<PathBuf> {
    if let Some(blob) = link.strip_prefix(ATTACHMENT) {
        let paths = paths?;
        let path = rampant_core::attachments::path(paths, blob);
        return path.is_file().then_some(path);
    }
    let path = Path::new(link.strip_prefix("file://").unwrap_or(link));
    (path.is_absolute() && is_picture(link) && path.is_file()).then(|| path.to_owned())
}

fn decode(path: &Path) -> Result<image::DynamicImage, String> {
    let name = name_of(path);
    let meta = std::fs::metadata(path).map_err(|e| format!("Can't read {name}: {e}"))?;
    if meta.len() > MAX_FILE {
        return Err(format!("{name} is too big to draw here"));
    }
    let reader = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| format!("Can't read {name}: {e}"))?;
    if reader.format().is_none() {
        return Err(format!("The TUI can't draw pictures like {name}"));
    }
    reader
        .decode()
        .map_err(|e| format!("Can't draw {name}: {e}"))
}

fn name_of(path: &Path) -> String {
    (path.file_name()).map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// A decoded picture, drawn fitted to the area it is given, or why it
/// can't be.
pub struct Picture {
    path: PathBuf,
    /// Its encoding for the terminal, kept between draws: it is encoded
    /// again only when the area changes.
    state: RefCell<Result<StatefulProtocol, String>>,
    size: Option<(u32, u32)>,
}

impl Picture {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its width and height in pixels, once decoded.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.size
    }

    /// Why it can't be drawn, if it can't.
    pub fn error(&self) -> Option<String> {
        self.state.borrow().as_ref().err().cloned()
    }

    /// Draws it in `area`, fitted and never enlarged; or says why it
    /// can't, in `style`. Where it opens outside is the caller's to say.
    pub fn render(&self, area: Rect, buf: &mut Buffer, style: ratatui::style::Style) {
        match &mut *self.state.borrow_mut() {
            Ok(protocol) => {
                StatefulImage::default()
                    .resize(Resize::Fit(None))
                    .render(area, buf, protocol);
            }
            Err(why) => {
                let text = format!(" {why}.");
                Paragraph::new(Span::styled(text, style))
                    .wrap(Wrap { trim: false })
                    .render(area, buf);
            }
        }
    }
}

/// One picture over everything: `o` opens it in the system's viewer, `y`
/// copies its path, Esc closes.
pub struct Viewer {
    picture: Picture,
    /// The picture on its way to the clipboard, on a thread of its own.
    copying: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}

impl Viewer {
    pub fn new(picture: Picture) -> Self {
        Self {
            picture,
            copying: None,
        }
    }

    /// Opens the viewer on the picture at `path`.
    pub fn open(ctx: &Ctx, path: &Path, out: &mut Out) {
        let picture = ctx.env.pictures.load(path);
        out.ui(Ui::Overlay(Box::new(Self::new(picture))));
    }
}

impl View for Viewer {
    fn title(&self, _: &Ctx) -> String {
        name_of(self.picture.path())
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let mut head = Vec::new();
        if let Some((w, h)) = self.picture.size() {
            head.push(Span::styled(format!(" {w}×{h}"), theme.muted()));
        }
        head.push(Span::styled(
            "  o opens it · c copies it · y copies its path · Esc closes",
            theme.faint(),
        ));
        Paragraph::new(Line::from(head)).render(Rect { height: 1, ..area }, buf);
        let body = Rect {
            y: area.y + 1,
            height: area.height.saturating_sub(1),
            ..area
        };
        self.picture.render(body, buf, theme.muted());
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let path = self.picture.path().to_string_lossy().into_owned();
        if is(key.pressed, "o") || is(key.pressed, "enter") {
            out.effect(Effect::OpenUrl(path));
        } else if is(key.pressed, "c") {
            // As the desktop app's viewer copies the picture itself.
            let at = self.picture.path().to_path_buf();
            self.copying = Some(crate::remote::files::spawn(
                "rampant-tui-copy-image",
                &ctx.env.waker,
                move || super::clipboard::copy_image(&at),
            ));
        } else if is(key.pressed, "y") {
            out.effect(Effect::Copy(path));
            out.message(Tone::Good, "Copied the picture's path");
        } else if is(key.pressed, "escape") || is(key.pressed, "q") {
            out.ui(Ui::Close);
        }
        true
    }

    fn poll(&mut self, _: &Ctx, out: &mut Out) -> bool {
        let Some(copying) = &self.copying else {
            return false;
        };
        let copied = match copying.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("Couldn't copy it".into()),
            Ok(copied) => copied,
        };
        self.copying = None;
        match copied {
            Ok(()) => out.message(Tone::Good, "Copied the picture"),
            Err(why) => out.message(Tone::Bad, why),
        }
        true
    }
}
