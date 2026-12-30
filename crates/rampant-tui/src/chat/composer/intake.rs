//! What a paste brings into the composer, as the desktop app's paste and
//! drop do. A terminal has no clipboard of files: a file dragged onto it
//! or copied in a file manager arrives as its path, typed or pasted, often
//! quoted or with its spaces escaped. So a paste that is only paths of
//! files that exist is taken as those files: images become attachments,
//! videos attachments by their path, and every other path its `@`
//! mention, which the composer shows as a chip. In a chat on a server,
//! where a path of this machine's names nothing, every other file is an
//! attachment too, copied there. A paste over [`LARGE_PASTE`] characters
//! becomes an attachment of its own; any other text is typed.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use rampant_core::channel::ChannelPaths;
use rampant_model::Attachment;
use rampant_view::chat::attachments::import_image;
use rampant_view::chat::mentions;

/// A paste longer than this many characters goes as an attachment, as
/// the desktop app's does.
pub const LARGE_PASTE: usize = 5_000;

/// What a paste brings.
#[derive(Debug, PartialEq)]
pub enum Intake {
    /// Text to type, as it is.
    Text(String),
    /// Files: those to attach, and mentions to type for the others.
    Files {
        attach: Vec<Pending>,
        mentions: String,
    },
    /// A long text, to attach.
    Large(String),
}

/// An attachment to make, as the desktop app's are.
#[derive(Debug, PartialEq)]
pub enum Pending {
    /// An image's bytes, as the clipboard holds one.
    Image {
        bytes: Vec<u8>,
        name: Option<String>,
    },
    ImageFile(PathBuf),
    /// A video, attached by its path.
    Video(PathBuf),
    /// Any other file, to be copied to a server.
    File(PathBuf),
    Text(String),
}

/// Makes `pending`'s attachment, storing what it holds in the channel's
/// store.
pub fn import(paths: &ChannelPaths, pending: Pending) -> Result<Attachment, String> {
    match pending {
        Pending::Image { bytes, name } => import_image::bytes(paths, bytes, name),
        Pending::ImageFile(path) => image(paths, &path),
        Pending::Video(path) => video(&path).map(|mut attachment| {
            // A still from its start, to show, as the desktop's.
            if let Attachment::Video { poster, .. } = &mut attachment {
                *poster = rampant_view::chat::attachments::still::poster(paths, &path);
            }
            attachment
        }),
        Pending::File(path) => file(&path),
        Pending::Text(t) => text(paths, &t),
    }
}

/// What pasting `text` brings, `home` standing for `~`, in a chat on a
/// server if `remote`.
pub fn pasted(text: &str, home: Option<&Path>, remote: bool) -> Intake {
    if let Some(paths) = paths(text, home) {
        let mut attach = Vec::new();
        let mut others = Vec::new();
        for p in paths {
            if is_image(&p) {
                attach.push(Pending::ImageFile(p));
            } else if is_video(&p) && is_plain_file(&p) {
                attach.push(Pending::Video(p));
            } else if remote {
                attach.push(Pending::File(p));
            } else {
                others.push(p);
            }
        }
        let mentions = others
            .iter()
            .map(|p| mention(p))
            .collect::<Vec<_>>()
            .join(" ");
        let mentions = if mentions.is_empty() {
            mentions
        } else {
            format!("{mentions} ")
        };
        return Intake::Files { attach, mentions };
    }
    if text.chars().count() > LARGE_PASTE {
        return Intake::Large(text.to_owned());
    }
    Intake::Text(text.to_owned())
}

/// `paths` written as a paste of them would be, each quoted, for what
/// [`pasted`] takes them back as: files picked to attach.
pub fn quoted(paths: &[PathBuf]) -> String {
    let quote = |p: &PathBuf| {
        let p = p.to_string_lossy();
        format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\""))
    };
    paths.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// The files `text` names, if it names nothing else: words separated by
/// spaces or lines, each quoted, escaped or bare, each a file or folder
/// that exists, by an absolute path or one from `~`.
pub fn paths(text: &str, home: Option<&Path>) -> Option<Vec<PathBuf>> {
    let words = words(text.trim())?;
    if words.is_empty() {
        return None;
    }
    words
        .into_iter()
        .map(|w| {
            let w = w.strip_prefix("file://").unwrap_or(&w).to_owned();
            let path = match w.strip_prefix("~/") {
                Some(rest) => home?.join(rest),
                None => PathBuf::from(&w),
            };
            (path.is_absolute() && path.exists()).then_some(path)
        })
        .collect()
}

/// `text` split as a shell splits words: on unquoted whitespace, with
/// quotes and backslashes taken off. `None` for an open quote.
fn words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                word.push(chars.next()?);
                started = true;
            }
            '\'' | '"' => {
                started = true;
                loop {
                    match chars.next()? {
                        q if q == c => break,
                        '\\' if c == '"' => word.push(chars.next()?),
                        other => word.push(other),
                    }
                }
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    Some(words)
}

/// Whether `path` names an image by its extension.
pub fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "tif" | "tiff" | "bmp"
        )
    })
}

/// Whether `path` names a video by its extension.
pub fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" | "mpg" | "mpeg" | "3gp" | "qt"
        )
    })
}

/// Whether `path` is an existing regular file, after links, that isn't
/// marked executable.
pub fn is_plain_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && !executable(&m))
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    false
}

/// Attaches the video at `path`, which must be an absolute path to a
/// regular file, by its path, as the desktop app does: its size and, where
/// its header says, its duration. [`import`] adds a still from its start.
pub fn video(path: &Path) -> Result<Attachment, String> {
    let name = path.display();
    if !path.is_absolute() {
        return Err(format!("{name} is not an absolute path"));
    }
    let shown = path
        .to_str()
        .ok_or_else(|| format!("{name} is not UTF-8"))?;
    if shown.contains(['\n', '\r']) {
        return Err(format!("{name} has a line break in its path"));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name} is not a file"));
    }
    Ok(Attachment::Video {
        path: shown.to_owned(),
        bytes: meta.len(),
        duration_ms: File::open(path).ok().and_then(|mut f| duration_ms(&mut f)),
        poster: None,
        origin: None,
    })
}

/// Attaches the file at `path`, to be copied to a server.
pub fn file(path: &Path) -> Result<Attachment, String> {
    let name = path.file_name().unwrap_or(path.as_os_str()).display();
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {name}: {e}"))?;
    if meta.is_dir() {
        return Err(format!("{name} is a folder"));
    }
    if !meta.is_file() {
        return Err(format!("{name} is not a file"));
    }
    let path = path.to_str().filter(|p| !p.contains(['\n', '\r']));
    Ok(Attachment::File {
        path: path
            .ok_or_else(|| format!("{name} has a name that can't be sent"))?
            .to_owned(),
        bytes: meta.len(),
        origin: None,
    })
}

/// The duration of an MP4 or QuickTime file: its `moov/mvhd` box's, or
/// for a fragmented file whose `mvhd` leaves it at 0, its
/// `moov/mvex/mehd` box's. It reads only box headers on the way, seeking
/// past the media. A duration of 0 or all ones is unknown.
fn duration_ms(file: &mut (impl Read + Seek)) -> Option<u64> {
    let end = file.seek(SeekFrom::End(0)).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let moov_end = find_box(file, end, b"moov")?;
    let moov = file.stream_position().ok()?;
    let mvhd = find_box(file, moov_end, b"mvhd")?;
    // Version and flags, then creation and modification times of a width
    // by version, the timescale and the duration.
    let width = match uint(file, mvhd, 4)? >> 24 {
        1 => 8,
        _ => 4,
    };
    uint(file, mvhd, width)?;
    uint(file, mvhd, width)?;
    let scale = uint(file, mvhd, 4)?;
    let mut duration = uint(file, mvhd, width)?;
    if duration == 0 {
        file.seek(SeekFrom::Start(moov)).ok()?;
        let mvex = find_box(file, moov_end, b"mvex")?;
        let mehd = find_box(file, mvex, b"mehd")?;
        let width = match uint(file, mehd, 4)? >> 24 {
            1 => 8,
            _ => 4,
        };
        duration = uint(file, mehd, width)?;
    }
    let unknown = [0, u32::MAX as u64, u64::MAX].contains(&duration);
    (scale > 0 && !unknown).then(|| (duration as u128 * 1000 / scale as u128) as u64)
}

/// Reads the big-endian number in the next `width` bytes, at most 8, of a
/// box that ends at `end`.
fn uint(file: &mut (impl Read + Seek), end: u64, width: usize) -> Option<u64> {
    if file.stream_position().ok()? + width as u64 > end {
        return None;
    }
    let mut bytes = [0u8; 8];
    file.read_exact(&mut bytes[..width]).ok()?;
    Some(bytes[..width].iter().fold(0, |n, &b| n << 8 | b as u64))
}

/// Seeks to the body of the first box of `kind` from here up to `end`,
/// giving where that box ends.
fn find_box(file: &mut (impl Read + Seek), end: u64, kind: &[u8; 4]) -> Option<u64> {
    loop {
        let start = file.stream_position().ok()?;
        if start + 8 > end {
            return None;
        }
        let mut header = [0u8; 8];
        file.read_exact(&mut header).ok()?;
        let size = u32::from_be_bytes(header[..4].try_into().ok()?) as u64;
        let (size, body) = match size {
            0 => (end - start, start + 8),
            1 => {
                let mut large = [0u8; 8];
                file.read_exact(&mut large).ok()?;
                (u64::from_be_bytes(large), start + 16)
            }
            n => (n, start + 8),
        };
        let box_end = start.checked_add(size)?;
        if size < body - start || box_end > end {
            return None;
        }
        if &header[4..] == kind {
            return Some(box_end);
        }
        file.seek(SeekFrom::Start(box_end)).ok()?;
    }
}

/// `ms` as a clock: "0:07", "12:30", "1:02:03", or in tenths of a
/// second under one, so a short clip never reads "0:00": "0.3s".
pub fn clock(ms: u64) -> String {
    if ms < 950 {
        return format!("0.{}s", ((ms + 50) / 100).max(1));
    }
    let s = (ms + 500) / 1000;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// The mention of a pasted `path`, as the desktop app writes a dropped
/// one's: `@path`, or `@"path"`, ending in `/` for a folder.
pub fn mention(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if path.is_dir() && !text.ends_with('/') {
        text.push('/');
    }
    match mentions::needs_quotes(&text) {
        true => format!("@\"{text}\""),
        false => format!("@{text}"),
    }
}

/// Stores the image at `path` in the channel's attachment store, as the
/// desktop app does, and returns its attachment.
pub fn image(paths: &ChannelPaths, path: &Path) -> Result<Attachment, String> {
    import_image::file(paths, path)
}

/// Stores `text`, a long paste, in the attachment store.
pub fn text(paths: &ChannelPaths, text: &str) -> Result<Attachment, String> {
    let id = rampant_core::attachments::store(paths, text.as_bytes())
        .map_err(|e| format!("cannot store the text: {e}"))?;
    Ok(Attachment::Text {
        blob: id.parse()?,
        bytes: text.len() as u64,
        lines: text.lines().count().max(1) as u32,
        terminal: None,
    })
}

/// What an attachment's chip says.
pub fn label(a: &Attachment) -> String {
    let size = |bytes: u64| match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / f64::from(1 << 20)),
        b if b >= 1 << 10 => format!("{} KB", b >> 10),
        b => format!("{b} B"),
    };
    match a {
        Attachment::Image {
            name,
            width,
            height,
            ..
        } => match name {
            Some(name) => format!("image {name} {width}×{height}"),
            None => format!("image {width}×{height}"),
        },
        Attachment::Text {
            lines, terminal, ..
        } => match terminal {
            Some(t) => format!("{} · {lines} lines", t.label()),
            None => format!("pasted text · {lines} lines"),
        },
        Attachment::Video {
            path,
            bytes,
            duration_ms,
            ..
        } => {
            let detail = duration_ms.map_or_else(|| size(*bytes), clock);
            format!("{} · {detail}", file_name(a.origin().unwrap_or(path)))
        }
        Attachment::File { path, bytes, .. } => {
            format!(
                "{} · {}",
                file_name(a.origin().unwrap_or(path)),
                size(*bytes)
            )
        }
    }
}

/// The last part of `path`.
fn file_name(path: &str) -> String {
    (Path::new(path).file_name())
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_split_as_a_shell_splits_them() {
        assert_eq!(
            words(r#"/a\ b '/c d' "/e\"f" g"#).unwrap(),
            ["/a b", "/c d", "/e\"f", "g"]
        );
        assert_eq!(words("'open"), None);
    }

    #[test]
    fn a_paste_of_existing_paths_is_files_and_anything_else_text() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("shot one.png");
        std::fs::write(&png, b"x").unwrap();
        let notes = dir.path().join("notes.md");
        std::fs::write(&notes, b"x").unwrap();
        let pasted_text = format!(
            "'{}' {}",
            png.display(),
            notes.display().to_string().replace(' ', "\\ ")
        );
        let Intake::Files { attach, mentions } = pasted(&pasted_text, None, false) else {
            panic!("{pasted_text}");
        };
        assert_eq!(attach, [Pending::ImageFile(png.clone())]);
        assert_eq!(mentions, format!("@{} ", notes.display()));
        // On a server, where the path names nothing, the file goes along.
        let Intake::Files { attach, mentions } = pasted(&pasted_text, None, true) else {
            panic!("{pasted_text}");
        };
        let files = [
            Pending::ImageFile(png.clone()),
            Pending::File(notes.clone()),
        ];
        assert_eq!((attach, mentions.as_str()), (files.into(), ""));
        // Picked files come back as a paste of them does.
        let picked = quoted(&[png.clone(), notes.clone()]);
        assert!(
            matches!(pasted(&picked, None, true), Intake::Files { attach, .. } if attach.len() == 2)
        );
        // A path that isn't there, or words among them, are text.
        let missing = format!("{} /no/such/file", png.display());
        assert_eq!(pasted(&missing, None, false), Intake::Text(missing.clone()));
        assert_eq!(pasted("hello", None, false), Intake::Text("hello".into()));
        let long = "x".repeat(LARGE_PASTE + 1);
        assert_eq!(pasted(&long, None, false), Intake::Large(long.clone()));
    }

    #[test]
    fn a_folder_s_mention_ends_in_a_slash() {
        let dir = tempfile::tempdir().unwrap();
        let m = mention(dir.path());
        assert!(m.starts_with('@') && m.ends_with('/'), "{m}");
    }

    #[test]
    fn a_video_goes_by_its_path_with_its_duration() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mov");
        // An `ftyp` box, then `moov` holding `mvhd`: version 0, times,
        // a timescale of 1000 and a duration of 7500.
        let mut mvhd = vec![0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2];
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend(7500u32.to_be_bytes());
        let mut bytes = Vec::new();
        bytes.extend(16u32.to_be_bytes());
        bytes.extend(b"ftypqt  \0\0\0\0");
        bytes.extend((8 + 8 + mvhd.len() as u32).to_be_bytes());
        bytes.extend(b"moov");
        bytes.extend((8 + mvhd.len() as u32).to_be_bytes());
        bytes.extend(b"mvhd");
        bytes.extend(&mvhd);
        std::fs::write(&clip, &bytes).unwrap();
        let Intake::Files { attach, .. } = pasted(&clip.to_string_lossy(), None, false) else {
            panic!("not a file");
        };
        assert_eq!(attach, [Pending::Video(clip.clone())]);
        let made = video(&clip).unwrap();
        assert_eq!(label(&made), "clip.mov · 0:08");
        assert!(matches!(
            made,
            Attachment::Video {
                duration_ms: Some(7500),
                ..
            }
        ));
        assert_eq!(clock(300), "0.3s");
        assert_eq!(clock(3_723_000), "1:02:03");
        assert!(video(Path::new("clip.mov")).is_err());
        assert_eq!(
            file(dir.path()).unwrap_err().split(' ').next_back(),
            Some("folder")
        );
    }
}
