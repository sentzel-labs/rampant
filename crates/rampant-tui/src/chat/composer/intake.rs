//! What a paste brings into the composer, as the desktop app's paste and
//! drop do. A terminal has no clipboard of files: a file dragged onto it
//! or copied in a file manager arrives as its path, typed or pasted, often
//! quoted or with its spaces escaped. So a paste that is only paths of
//! files that exist is taken as those files: images become attachments
//! and every other path its `@` mention, which the composer shows as a
//! chip. A paste over [`LARGE_PASTE`] characters becomes an attachment of
//! its own; any other text is typed.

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
    /// Files: images to attach, and mentions to type for the others.
    Files {
        images: Vec<PathBuf>,
        mentions: String,
    },
    /// A long text, to attach.
    Large(String),
}

/// What pasting `text` brings, `home` standing for `~`.
pub fn pasted(text: &str, home: Option<&Path>) -> Intake {
    if let Some(paths) = paths(text, home) {
        let (images, others): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| is_image(p));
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
        return Intake::Files { images, mentions };
    }
    if text.chars().count() > LARGE_PASTE {
        return Intake::Large(text.to_owned());
    }
    Intake::Text(text.to_owned())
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
        Attachment::Video { path, bytes, .. } | Attachment::File { path, bytes, .. } => {
            let name = Path::new(path)
                .file_name()
                .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
            format!("{name} · {}", size(*bytes))
        }
    }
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
        let Intake::Files { images, mentions } = pasted(&pasted_text, None) else {
            panic!("{pasted_text}");
        };
        assert_eq!(images, std::slice::from_ref(&png));
        assert_eq!(mentions, format!("@{} ", notes.display()));
        // A path that isn't there, or words among them, are text.
        let missing = format!("{} /no/such/file", png.display());
        assert_eq!(pasted(&missing, None), Intake::Text(missing.clone()));
        assert_eq!(pasted("hello", None), Intake::Text("hello".into()));
        let long = "x".repeat(LARGE_PASTE + 1);
        assert_eq!(pasted(&long, None), Intake::Large(long.clone()));
    }

    #[test]
    fn a_folder_s_mention_ends_in_a_slash() {
        let dir = tempfile::tempdir().unwrap();
        let m = mention(dir.path());
        assert!(m.starts_with('@') && m.ends_with('/'), "{m}");
    }
}
