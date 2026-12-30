//! The theme picker (`select-theme`), as the desktop app's
//! `theme_picker.rs`: the themes for a setting ([`Target`]), the kinds
//! offered first ([`Kinds`], Tab for the next), each shown on the whole
//! TUI as it is highlighted and in a sample beside the list. Enter keeps
//! it ([`super::keep`]); Escape goes back to the theme there was.

use rampant_keymap::Cmd;
use rampant_model::config::ThemeId;
use rampant_protocol::AppConfig;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::{Kinds, Preview, Target};
use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::theme::Theme;
use crate::views::{Ctx, Key, Out, Ui, View};

/// What the picker offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// `ui.theme: system`: the light or the dark theme as the terminal's
    /// background is.
    System,
    Theme(ThemeId),
}

pub struct Picker {
    target: Target,
    kinds: Kinds,
    list: FuzzyList<Choice>,
    custom: Vec<ThemeId>,
    /// Whether the terminal's background is light.
    light: bool,
    /// What is highlighted, as last shown.
    shown: Option<Choice>,
}

impl Picker {
    /// The picker for `target`, what it is set to highlighted.
    pub fn new(target: Target, config: Option<&AppConfig>, light: bool) -> Self {
        let custom = config.map(|c| c.custom_themes.clone()).unwrap_or_default();
        let mut picker = Self {
            target,
            kinds: target.kinds(),
            list: FuzzyList::new("› ", "Find a theme…"),
            custom,
            light,
            shown: None,
        };
        picker.fill();
        let current = match config.map(|c| super::chosen(c, target)) {
            Some(Some(id)) => Choice::Theme(id),
            Some(None) => Choice::System,
            None => Choice::Theme(crate::theme::configured(None, light)),
        };
        picker.list.select_where(|c| match (c, current) {
            (Choice::Theme(a), Choice::Theme(b)) => a.same_name(b),
            (a, b) => *a == b,
        });
        picker.shown = picker.list.selected().copied();
        picker
    }

    pub fn target(&self) -> Target {
        self.target
    }

    pub fn kinds(&self) -> Kinds {
        self.kinds
    }

    fn fill(&mut self) {
        let mut entries = Vec::new();
        if self.target == Target::Theme && self.kinds == Kinds::All {
            entries.push(
                Entry::new(Choice::System, "System")
                    .detail("light or dark as the terminal is")
                    .keywords("system auto appearance follow"),
            );
        }
        for id in super::order(&self.custom) {
            if !self.kinds.has(id) {
                continue;
            }
            let slug = id.as_str();
            let mut entry = Entry::new(Choice::Theme(id), id.label())
                .keywords(format!(
                    "{} {} {}",
                    slug.replace(['-', '_'], " "),
                    super::section(id),
                    if id.is_custom() { "custom yours" } else { "" }
                ))
                .group(super::section(id));
            if id.is_custom() {
                entry = entry.detail(slug);
            }
            entries.push(entry);
        }
        let selected = self.list.selected().copied();
        self.list.set_entries(entries);
        if let Some(selected) = selected {
            self.list.select_where(|c| *c == selected);
        }
    }

    /// The theme `choice` shows.
    fn theme_of(&self, choice: Choice, config: Option<&AppConfig>) -> ThemeId {
        match choice {
            Choice::Theme(id) => id,
            Choice::System => match config {
                Some(c) if self.light => c.light_theme,
                Some(c) => c.dark_theme,
                None => crate::theme::configured(None, self.light),
            },
        }
    }

    /// Shows what is highlighted, if it changed.
    fn follow(&mut self, ctx: &Ctx, out: &mut Out) {
        let now = self.list.selected().copied();
        if now != self.shown {
            self.shown = now;
            if let Some(choice) = now {
                let config = config(ctx);
                out.ui(Ui::Theme(Preview::Show(self.theme_of(choice, config))));
            }
        }
    }
}

fn config<'a>(ctx: &Ctx<'a>) -> Option<&'a AppConfig> {
    ctx.sync.workspace().and_then(|w| w.config.as_ref())
}

impl View for Picker {
    fn title(&self, _: &Ctx) -> String {
        let what = match self.target {
            Target::Theme => "Theme",
            Target::Light => "Light theme",
            Target::Dark => "Dark theme",
        };
        format!(
            "{what} · {} · Tab for {}",
            self.kinds.label(),
            self.kinds.step(true).label()
        )
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let config = config(ctx);
        let depth = ctx.theme.depth;
        let sample = |entry: &Entry<Choice>, area: Rect, buf: &mut Buffer| {
            let theme = Theme::new(self.theme_of(entry.value, config), depth);
            draw_sample(&theme, area, buf);
        };
        self.list.render(ctx.theme, area, buf, Some(&sample));
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => {
                out.ui(Ui::Theme(Preview::Restore));
                out.ui(Ui::Close);
            }
            Outcome::Chose => {
                let Some(choice) = self.list.selected().copied() else {
                    return true;
                };
                out.ui(Ui::Close);
                match config(ctx) {
                    Some(config) if ctx.sync.state().connected() => {
                        super::keep(config, self.target, choice, self.light, out);
                    }
                    _ => out.message(
                        crate::status::Tone::Bad,
                        "rampantd isn't connected, so the theme can't be kept",
                    ),
                }
            }
            Outcome::Complete => {
                self.kinds = self.kinds.step(true);
                self.fill();
                self.follow(ctx, out);
            }
            Outcome::Ignored => return false,
            Outcome::Typed | Outcome::Moved => self.follow(ctx, out),
        }
        true
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        self.list.paste(text);
        self.follow(ctx, out);
        true
    }

    fn command(&mut self, _: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        if cmd == Cmd::SelectTheme {
            out.ui(Ui::Theme(Preview::Restore));
            out.ui(Ui::Close);
            return true;
        }
        false
    }
}

/// A sample of `theme`: a sidebar's rows, a reply and a diff, in its
/// colours.
pub fn draw_sample(theme: &Theme, area: Rect, buf: &mut Buffer) {
    let s = theme.scheme;
    buf.set_style(area, theme.base());
    let fg = |rgba| theme.fg(rgba);
    let lines = vec![
        Line::from(Span::styled(theme.id().label(), theme.strong())),
        Line::from(Span::styled(
            if s.is_dark { "dark" } else { "light" },
            theme.muted(),
        )),
        Line::default(),
        Line::from(vec![
            Span::styled("▾ ", theme.faint()),
            Span::styled("alpha", theme.strong()),
        ]),
        Line::from(vec![
            Span::styled("  ⎇ ", theme.muted()),
            Span::styled("main", theme.text()),
        ]),
        Line::from(vec![
            Span::styled("  ● ", fg(s.run)),
            Span::styled("fix the bug", theme.text()),
        ])
        .style(theme.selected(true)),
        Line::from(vec![
            Span::styled("  ? ", fg(s.ask)),
            Span::styled("needs you", theme.text()),
        ]),
        Line::from(vec![
            Span::styled("  ✗ ", fg(s.fail)),
            Span::styled("failed", theme.muted()),
        ]),
        Line::default(),
        Line::from(vec![
            Span::styled("› ", theme.accent()),
            Span::styled("A reply, with ", theme.text()),
            Span::styled("a link", theme.accent()),
        ]),
        Line::from(Span::styled("+ added line", fg(s.diff_added_mark))),
        Line::from(Span::styled("- removed line", fg(s.diff_removed_mark))),
        Line::default(),
        Line::from(vec![
            Span::styled(" ⌃F ", theme.key()),
            Span::styled(" keys", theme.muted()),
        ]),
    ];
    let lines: Vec<Line> = lines
        .into_iter()
        .map(|l| {
            let style = l.style;
            l.style(Style::default().patch(style))
        })
        .collect();
    Paragraph::new(lines).render(area, buf);
}
