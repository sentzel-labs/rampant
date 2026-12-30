//! A project's icon (`SetProjectIcon`), as the desktop app's project menu
//! sets it: following its repository's images, its name's first letter, an
//! emoji found by name, an image of the repository or any other, or one an
//! agent is asked to make. The sidebar draws an emoji before the project's
//! name; a terminal draws no pictures, so an image or a letter shows the
//! name alone.

use std::path::Path;

use rampant_protocol::{ProjectIcon, ProjectId, ProjectKind};
use rampant_view::sidebar::emoji::CHOICES;
use rampant_view::sidebar::model::ProjectGroup;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::pickers::list::{Entry as ListEntry, FuzzyList, Outcome};
use crate::shell::Pick;
use crate::shell::menu::{Entry, Menu};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The images an icon can be, as the desktop app takes them.
const IMAGES: &[&str] = &["svg", "png", "jpg", "jpeg", "webp", "ico"];

/// The largest image an icon can be.
const MAX_BYTES: u64 = 4 << 20;

/// What the sidebar draws before `group`'s name: its emoji, if that is its
/// icon.
pub fn glyph(group: &ProjectGroup) -> Option<&str> {
    match &group.icon {
        Some(ProjectIcon::Emoji { emoji }) => Some(emoji),
        _ => None,
    }
}

/// What a chat opened to give a project of `kind` an icon is filled in
/// with. Home's files are all of the user's, so no image is looked for
/// among them.
pub fn ask_prompt(kind: ProjectKind) -> &'static str {
    match kind {
        ProjectKind::Git => {
            "Give this project an icon in Rampant's sidebar. Use a fitting image from the repository, or make one."
        }
        ProjectKind::Folder => {
            "Give this project an icon in Rampant's sidebar. Use a fitting image from the folder, or make one."
        }
        ProjectKind::Home => "Make an icon for Home in Rampant's sidebar.",
    }
}

/// The icons `group` can have, the one it has checked.
pub fn menu(group: &ProjectGroup) -> Menu {
    let id = &group.id;
    let chosen = group.icon.as_ref();
    let mark = |icon: Option<&ProjectIcon>| match chosen == icon {
        true => "✓ ",
        false => "  ",
    };
    let set = |label: String, icon: Option<ProjectIcon>| Entry {
        label: format!("{}{label}", mark(icon.as_ref())),
        disabled: None,
        pick: Pick::SetIcon(id.clone(), icon),
    };
    let inside = |path: &str| {
        let path = Path::new(path);
        (path.strip_prefix(&group.root).unwrap_or(path))
            .to_string_lossy()
            .into_owned()
    };
    let mut entries = vec![
        set("Automatic".into(), None),
        set("First letter".into(), Some(ProjectIcon::Letter {})),
    ];
    let emoji = match chosen {
        Some(ProjectIcon::Emoji { emoji }) => format!("✓ Emoji… · {emoji}"),
        _ => "  Emoji…".to_owned(),
    };
    entries.push(Entry {
        label: emoji,
        disabled: None,
        pick: Pick::ChooseEmoji(id.clone()),
    });
    entries.extend(group.images.iter().map(|image| {
        let icon = ProjectIcon::Image {
            path: image.path.clone(),
        };
        set(inside(&image.path), Some(icon))
    }));
    // An image from elsewhere, which no row above is.
    let elsewhere = matches!(chosen, Some(ProjectIcon::Image { path })
        if !group.images.iter().any(|image| image.path == *path));
    let label = match chosen {
        Some(ProjectIcon::Image { path }) if elsewhere => format!("✓ Choose image… · {path}"),
        _ => "  Choose image…".to_owned(),
    };
    entries.push(Entry {
        label,
        disabled: None,
        pick: Pick::ChooseIcon(id.clone()),
    });
    entries.push(Entry {
        label: "  Ask an agent to make one…".into(),
        disabled: None,
        pick: Pick::AskForIcon(id.clone()),
    });
    Menu::new(format!("Icon of {}", group.name), entries)
}

/// Whether the file at `path` can be an icon, or why not.
pub fn readable(path: &str) -> Result<(), String> {
    let why = || {
        format!(
            "Rampant can't show {path} as an icon. Choose an SVG, PNG, JPEG, WebP or ICO image under 4 MB."
        )
    };
    let ext = (Path::new(path).extension()).map(|e| e.to_string_lossy().to_lowercase());
    if !ext.is_some_and(|e| IMAGES.contains(&e.as_str())) {
        return Err(why());
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_BYTES => Ok(()),
        Ok(_) => Err(why()),
        Err(err) => Err(format!("Can't read {path}: {err}")),
    }
}

/// The path typed, `~` read as the home directory.
pub fn expand(typed: &str) -> String {
    let typed = typed.trim();
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    match (typed.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            format!("{home}{rest}")
        }
        _ => typed.to_owned(),
    }
}

/// Opens a chat in `project`'s main checkout whose prompt, left for the
/// user to send, asks an agent for an icon.
pub fn ask_for_icon(app: &mut App, project: ProjectId, out: &mut Out) {
    let Some(group) = app.sidebar.model.projects.iter().find(|p| p.id == project) else {
        return;
    };
    let prompt = ask_prompt(group.kind).to_owned();
    let Some(main) = crate::worktree::main_of(&app.sidebar.model, &project) else {
        return out.message(
            Tone::Plain,
            "The project has no main checkout to start an agent in.",
        );
    };
    crate::worktree::new_agent_with(app, main, false, Some(prompt), out);
}

/// The emoji to choose a project's icon from, found by their names. All
/// but a common few are left out until searched for.
pub struct Emoji {
    project: ProjectId,
    list: FuzzyList<&'static str>,
    /// Every emoji is listed, as something is typed.
    every: bool,
}

impl Emoji {
    pub fn new(group: &ProjectGroup) -> Self {
        let chosen = match &group.icon {
            Some(ProjectIcon::Emoji { emoji }) => Some(emoji.as_str()),
            _ => None,
        };
        let mut list = FuzzyList::new("› ", "Find an emoji by name…");
        list.empty = "No emoji by that name".into();
        list.set_entries(Self::entries(chosen, false));
        if let Some(chosen) = chosen {
            list.select_where(|e| *e == chosen);
        }
        Self {
            project: group.id.clone(),
            list,
            every: false,
        }
    }

    /// The common emoji and the one chosen; searched, every one.
    fn entries(chosen: Option<&str>, every: bool) -> Vec<ListEntry<&'static str>> {
        (CHOICES.iter())
            .filter(|c| every || c.common || Some(c.emoji) == chosen)
            .map(|c| {
                let detail = match Some(c.emoji) == chosen {
                    true => "chosen",
                    false => "",
                };
                ListEntry::new(c.emoji, format!("{}  {}", c.emoji, c.name))
                    .detail(detail)
                    .keywords(c.words.as_str())
            })
            .collect()
    }
}

impl View for Emoji {
    fn title(&self, _: &Ctx) -> String {
        "Emoji".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(emoji) = self.list.selected().copied() {
                    let icon = ProjectIcon::Emoji {
                        emoji: emoji.to_owned(),
                    };
                    out.ui(Ui::Close);
                    out.ui(Ui::Shell(Pick::SetIcon(self.project.clone(), Some(icon))));
                }
            }
            Outcome::Typed => self.refill(),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        self.refill();
        true
    }
}

impl Emoji {
    /// Every emoji while something is typed, else the common few.
    fn refill(&mut self) {
        let every = !self.list.query().is_empty();
        if every != self.every {
            self.every = every;
            self.list.update_entries(Self::entries(None, every));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_image_under_four_megabytes_can_be_an_icon() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("logo.png");
        std::fs::write(&png, b"png").unwrap();
        assert_eq!(readable(png.to_str().unwrap()), Ok(()));
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, b"text").unwrap();
        let why = readable(text.to_str().unwrap()).unwrap_err();
        assert!(why.contains("Choose an SVG, PNG"), "{why}");
        assert!(readable("/nowhere/logo.png").is_err());
    }

    #[test]
    fn a_tilde_is_the_home_directory() {
        let home = std::env::var("HOME").unwrap_or_default();
        if !home.is_empty() {
            assert_eq!(expand(" ~/a.png "), format!("{home}/a.png"));
        }
        assert_eq!(expand("/a.png"), "/a.png");
        assert_eq!(expand("~x/a.png"), "~x/a.png");
    }
}
