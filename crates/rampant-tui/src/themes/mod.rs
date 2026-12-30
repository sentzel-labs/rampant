//! Trying and keeping themes, as the desktop app's `themes.rs` and
//! `shell/themes.rs` do: the picker (`select-theme`), which shows each
//! theme on the whole TUI as it is highlighted ([`Picker`]); the steps
//! (`next-theme`, `previous-theme`), which show and write the next theme in
//! the picker's order; and [`Held`], the theme the app shows over the
//! configured one meanwhile. A theme is written as the settings page
//! writes a setting: `SetConfig` of `ui.theme`, `ui.light_theme` or
//! `ui.dark_theme`.
//!
//! [`background`] asks the terminal for its background colour (OSC 11),
//! which says whether `ui.theme: system` shows the light or the dark theme.

pub mod background;
mod picker;

use rampant_model::ActionId;
use rampant_model::config::{ThemeId, ThemeSetting};
use rampant_protocol::{ActResult, Action, AppConfig};
pub use rampant_view::settings::{Kinds, Target};

pub use picker::{Choice, Picker};

use crate::views::{Out, Ui};

/// A change to the theme shown over the configured one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    /// Shows `id` while the picker highlights it.
    Show(ThemeId),
    /// Shows `id`, being written as `action`, until the config says it or
    /// rampantd refuses the write.
    Hold { id: ThemeId, action: ActionId },
    /// The configured theme again, or the one being written.
    Restore,
}

/// The theme shown over the configured one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Held {
    shown: Option<ThemeId>,
    saving: Option<(ThemeId, ActionId)>,
}

impl Held {
    pub fn apply(&mut self, preview: Preview) {
        match preview {
            Preview::Show(id) => self.shown = Some(id),
            Preview::Hold { id, action } => {
                self.shown = Some(id);
                self.saving = Some((id, action));
            }
            Preview::Restore => self.shown = self.saving.map(|(id, _)| id),
        }
    }

    /// The theme shown over the configured one, if any.
    pub fn shown(&self) -> Option<ThemeId> {
        self.shown
    }

    /// The config, as rampantd read it, shows `resolved`: a theme being
    /// written that it is lets go.
    pub fn configured(&mut self, resolved: ThemeId) {
        if let Some((id, _)) = self.saving
            && id.same_name(resolved)
        {
            self.saving = None;
            if self.shown.is_some_and(|s| s.same_name(id)) {
                self.shown = None;
            }
        }
    }

    /// An action's result: a refused write of a theme lets go of it.
    /// Returns whether what is shown may have changed.
    pub fn acked(&mut self, id: ActionId, result: &ActResult) -> bool {
        match self.saving {
            Some((theme, action)) if action == id => {
                if matches!(result, ActResult::Rejected { .. }) {
                    self.saving = None;
                    if self.shown.is_some_and(|s| s.same_name(theme)) {
                        self.shown = None;
                    }
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

/// The themes in the picker's order: the user's, then the built-in ones,
/// each dark before light.
pub fn order(custom: &[ThemeId]) -> Vec<ThemeId> {
    let of = |themes: &[ThemeId]| {
        let mut themes = themes.to_vec();
        themes.sort_by_key(|t| !t.is_dark());
        themes
    };
    [of(custom), of(ThemeId::ALL)].concat()
}

/// The heading a theme is listed under.
pub fn section(id: ThemeId) -> &'static str {
    match id {
        ThemeId::Custom(_) => "Yours",
        _ if id.is_dark() => "Dark",
        _ => "Light",
    }
}

/// The theme after or before `from` in [`order`], wrapping.
pub fn step(from: ThemeId, forward: bool, custom: &[ThemeId]) -> ThemeId {
    let order = order(custom);
    let at = order.iter().position(|t| t.same_name(from)).unwrap_or(0) as isize;
    let n = order.len() as isize;
    order[(at + if forward { 1 } else { -1 }).rem_euclid(n) as usize]
}

/// What a step says: the theme and where it is in the order.
pub fn announce(id: ThemeId, custom: &[ThemeId]) -> String {
    let order = order(custom);
    let at = order.iter().position(|t| t.same_name(id)).unwrap_or(0);
    format!("Theme: {} ({} of {})", id.label(), at + 1, order.len())
}

/// What `target` is set to in `config`: `None` for `ui.theme: system`.
pub fn chosen(config: &AppConfig, target: Target) -> Option<ThemeId> {
    match target {
        Target::Theme => match config.theme {
            ThemeSetting::Fixed(id) => Some(id),
            ThemeSetting::System => None,
        },
        Target::Light => Some(config.light_theme),
        Target::Dark => Some(config.dark_theme),
    }
}

/// Whether writing `target` changes the theme shown, the terminal's
/// background `light` or not.
pub fn shows(config: &AppConfig, target: Target, light: bool) -> bool {
    match target {
        Target::Theme => true,
        Target::Light => config.theme == ThemeSetting::System && light,
        Target::Dark => config.theme == ThemeSetting::System && !light,
    }
}

/// Writes `choice` as `target`'s theme. The theme shown stays until the
/// config says it, if writing it changes what is shown; nothing is
/// written for the theme already set.
pub fn keep(config: &AppConfig, target: Target, choice: Choice, light: bool, out: &mut Out) {
    let value = match choice {
        Choice::System if config.theme == ThemeSetting::System => None,
        Choice::System => Some("system"),
        Choice::Theme(id) if chosen(config, target).is_some_and(|c| c.same_name(id)) => None,
        Choice::Theme(id) => Some(id.as_str()),
    };
    let Some(value) = value else {
        out.ui(Ui::Theme(Preview::Restore));
        return;
    };
    let action = out.act(Action::SetConfig {
        key: target.key().to_owned(),
        value: Some(value.to_owned()),
    });
    match choice {
        Choice::Theme(id) if shows(config, target, light) => {
            out.ui(Ui::Theme(Preview::Hold { id, action }));
        }
        _ => out.ui(Ui::Theme(Preview::Restore)),
    }
}

#[cfg(test)]
mod tests;
