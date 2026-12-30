//! What the desktop app shows in pills under the composer, as one line:
//! the agent, its model, its mode and its reasoning effort for the next
//! turn, and the keys that change them. The composer's `cycle-agent` key
//! (⇧Tab) steps through the modes, `increase-effort` and
//! `decrease-effort` (⌥↑ ⌥↓) the efforts, and the keymap's
//! `choose-model`, `choose-mode` and `choose-effort` open a picker of
//! each over the composer ([`Picker`]).

use rampant_model::{AgentMode, Harness, ModelOption};
use rampant_protocol::{Action, LiveSnapshot};
use rampant_view::chat::facts::Facts;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use crate::theme::Theme;

/// What the next turn runs with, as the pills show it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub harness: Option<Harness>,
    /// The model's ID and the name shown for it.
    pub model: Option<(String, String)>,
    pub mode: Option<AgentMode>,
    pub effort: Option<String>,
    /// The models it can switch to.
    pub models: Vec<ModelOption>,
    pub modes: Vec<AgentMode>,
    pub efforts: Vec<String>,
    /// The speed chosen, other than standard.
    pub speed: Option<String>,
    /// How full the context is, in percent, once both its size and the
    /// model's window are known.
    pub context: Option<u8>,
}

impl Settings {
    /// The session's, from its `Index` row and `Live`.
    pub fn of(facts: Option<&Facts>, live: Option<&LiveSnapshot>) -> Self {
        let Some(facts) = facts else {
            return Self::default();
        };
        let models = live.map_or_else(Vec::new, |l| l.models().to_vec());
        let id = (facts.model.clone())
            .or_else(|| live?.state.model.clone())
            .or_else(|| facts.defaults.model.as_ref().map(|p| p.value().to_owned()));
        let listed = match &id {
            Some(id) => ModelOption::find(&models, id),
            None => models.iter().find(|m| m.default),
        };
        let model = match (listed, id) {
            (Some(m), _) => Some((m.id.clone(), m.name.clone())),
            (None, Some(id)) => Some((id.clone(), id)),
            (None, None) => None,
        };
        let mode = (facts.mode)
            .or_else(|| live?.state.mode.as_deref().and_then(AgentMode::parse))
            .or_else(|| (facts.defaults.mode.as_ref()).and_then(|p| AgentMode::parse(p.value())));
        let effort = (facts.effort.clone())
            .or_else(|| live?.state.effort.clone())
            .or_else(|| facts.defaults.effort.as_ref().map(|p| p.value().to_owned()))
            .or_else(|| listed?.default_effort.clone());
        let efforts = match listed {
            Some(m) => m.efforts.clone(),
            None => (facts.harness.efforts().iter())
                .map(|e| (*e).to_owned())
                .collect(),
        };
        let auto_off = live.is_some_and(|l| l.state.auto_unavailable.is_some());
        let modes = mode_cycle(facts.harness, auto_off);
        let speed = (live.and_then(|l| l.speed.tier.as_deref()))
            .filter(|t| *t != rampant_model::STANDARD)
            .map(|tier| {
                (listed.into_iter().flat_map(|m| &m.speeds))
                    .find(|s| s.id == tier)
                    .map_or_else(|| tier.to_owned(), |s| s.name.clone())
            });
        let context = live.and_then(|l| context_percent(&l.state));
        Self {
            harness: Some(facts.harness),
            model,
            mode,
            effort,
            models,
            modes,
            efforts,
            speed,
            context,
        }
    }

    /// The mode after the one in force, as ⇧Tab steps: from one out of
    /// the cycle, the first. `None` for a harness without two modes.
    pub fn next_mode(&self) -> Option<AgentMode> {
        if self.modes.len() < 2 {
            return None;
        }
        let at = (self.mode)
            .and_then(|m| self.modes.iter().position(|c| *c == m))
            .unwrap_or(self.modes.len() - 1);
        Some(self.modes[(at + 1) % self.modes.len()]).filter(|m| Some(*m) != self.mode)
    }

    /// The effort `step` levels from the one in force, if there is one.
    pub fn stepped_effort(&self, step: isize) -> Option<String> {
        let at = self
            .efforts
            .iter()
            .position(|e| Some(e) == self.effort.as_ref())?;
        at.checked_add_signed(step)
            .and_then(|i| self.efforts.get(i))
            .cloned()
    }

    /// The footer's text, left to right.
    fn pills(&self) -> Vec<String> {
        let mut pills = Vec::new();
        if let Some(h) = self.harness {
            pills.push(h.display_name().to_owned());
        }
        if let Some((_, name)) = &self.model {
            pills.push(name.clone());
        }
        if let Some(m) = self.mode {
            pills.push(m.label().to_owned());
        }
        if let Some(e) = &self.effort {
            pills.push(format!("{e} effort"));
        }
        if let Some(speed) = &self.speed {
            pills.push(speed.clone());
        }
        pills
    }

    /// Draws the footer on the first row of `area`: the pills, and `hint`
    /// on the right.
    pub fn render(&self, theme: &Theme, hint: &str, area: Rect, buf: &mut Buffer) {
        let mut spans = Vec::new();
        for (i, pill) in self.pills().into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", theme.faint()));
            }
            spans.push(Span::styled(pill, theme.muted()));
        }
        if let Some(pct) = self.context {
            // As the desktop's ring: muted, then waiting past 70 %,
            // failing past 90 %.
            let s = theme.scheme;
            let tone = match pct {
                91.. => s.fail,
                71..=90 => s.wait,
                _ => s.muted,
            };
            spans.push(Span::styled(" · ", theme.faint()));
            spans.push(Span::styled(format!("◔ {pct}% context"), theme.fg(tone)));
        }
        let left: usize = spans.iter().map(Span::width).sum();
        let room = usize::from(area.width).saturating_sub(left + 2);
        if !hint.is_empty() && room >= hint.chars().count() {
            let pad = room - hint.chars().count() + 2;
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(hint.to_owned(), theme.faint()));
        }
        Paragraph::new(Line::from(spans)).render(area, buf);
    }
}

/// How full the context of `state` is, in percent.
pub fn context_percent(state: &rampant_model::LiveState) -> Option<u8> {
    let context = state.context.as_ref()?;
    let (tokens, window) = (context.tokens?, context.window.filter(|w| *w > 0)?);
    let pct = (tokens as f64 / window as f64).min(1.);
    Some((pct * 100.).round() as u8)
}

/// The modes ⇧Tab steps through for `harness`: Auto not while it is
/// unavailable, and bypassing permissions only for Claude.
pub fn mode_cycle(harness: Harness, auto_off: bool) -> Vec<AgentMode> {
    (harness.modes().iter().copied())
        .filter(|m| match m {
            AgentMode::Auto => !auto_off,
            AgentMode::Bypass => harness == Harness::Claude,
            _ => true,
        })
        .collect()
}

/// Which setting a picker chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Model,
    Mode,
    Effort,
}

/// A picker of a setting's values over the composer.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub setting: Setting,
    /// Each value and its label.
    pub choices: Vec<(String, String)>,
    pub selected: usize,
}

impl Picker {
    /// The picker of `setting`, at the value in force; `None` with
    /// nothing to choose from.
    pub fn of(setting: Setting, settings: &Settings) -> Option<Self> {
        let (choices, now): (Vec<(String, String)>, Option<String>) = match setting {
            Setting::Model => (
                (settings.models.iter())
                    .map(|m| (m.id.clone(), m.name.clone()))
                    .collect(),
                settings.model.as_ref().map(|(id, _)| id.clone()),
            ),
            Setting::Mode => (
                (settings.modes.iter())
                    .map(|m| (m.as_str().to_owned(), m.label().to_owned()))
                    .collect(),
                settings.mode.map(|m| m.as_str().to_owned()),
            ),
            Setting::Effort => (
                (settings.efforts.iter())
                    .map(|e| (e.clone(), e.clone()))
                    .collect(),
                settings.effort.clone(),
            ),
        };
        if choices.is_empty() {
            return None;
        }
        let selected = (choices.iter())
            .position(|(v, _)| Some(v) == now.as_ref())
            .unwrap_or(0);
        Some(Self {
            setting,
            choices,
            selected,
        })
    }

    pub fn step(&mut self, down: bool) {
        let len = self.choices.len();
        self.selected = match down {
            true => (self.selected + 1) % len,
            false => (self.selected + len - 1) % len,
        };
    }

    /// The action choosing the selected value sends for `session`.
    pub fn action(&self, session: rampant_model::SessionId) -> Option<Action> {
        let (value, _) = self.choices.get(self.selected)?;
        Some(match self.setting {
            Setting::Model => Action::SetModel {
                session,
                model: value.clone(),
                picked: true,
            },
            Setting::Mode => Action::SetMode {
                session,
                mode: AgentMode::parse(value)?,
            },
            Setting::Effort => Action::SetEffort {
                session,
                effort: value.clone(),
                picked: true,
            },
        })
    }

    pub fn height(&self) -> u16 {
        self.choices.len().min(super::menu::ROWS) as u16 + 1
    }

    /// Draws the picker at the bottom of `area`.
    pub fn render(&self, theme: &Theme, area: Rect, buf: &mut Buffer) {
        let height = self.height().min(area.height);
        if height == 0 {
            return;
        }
        let area = Rect::new(area.x, area.bottom() - height, area.width, height);
        Clear.render(area, buf);
        buf.set_style(area, theme.panel());
        let title = match self.setting {
            Setting::Model => "Model",
            Setting::Mode => "Mode",
            Setting::Effort => "Effort",
        };
        let head = Line::from(vec![
            Span::styled(format!(" {title} "), theme.strong()),
            Span::styled("↑↓ move · Enter choose · Esc close", theme.faint()),
        ]);
        Paragraph::new(head).render(Rect { height: 1, ..area }, buf);
        let shown = usize::from(height - 1);
        let first = self.selected.saturating_sub(shown - 1);
        for (y, (i, (_, label))) in self
            .choices
            .iter()
            .enumerate()
            .skip(first)
            .take(shown)
            .enumerate()
        {
            let lit = i == self.selected;
            let line = Line::from(vec![
                Span::styled(if lit { "› " } else { "  " }, theme.accent()),
                Span::styled(label.clone(), theme.text()),
            ]);
            let line = if lit {
                line.style(theme.selected(true))
            } else {
                line
            };
            Paragraph::new(line)
                .render(Rect::new(area.x, area.y + 1 + y as u16, area.width, 1), buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            harness: Some(Harness::Claude),
            mode: Some(AgentMode::Default),
            effort: Some("medium".into()),
            modes: mode_cycle(Harness::Claude, false),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..Settings::default()
        }
    }

    #[test]
    fn modes_step_round_and_efforts_stop_at_the_ends() {
        let s = settings();
        let next = s.next_mode().unwrap();
        assert_ne!(next, AgentMode::Default);
        assert_eq!(s.stepped_effort(1).as_deref(), Some("high"));
        assert_eq!(s.stepped_effort(-1).as_deref(), Some("low"));
        let high = Settings {
            effort: Some("high".into()),
            ..settings()
        };
        assert_eq!(high.stepped_effort(1), None);
        assert!(!mode_cycle(Harness::Codex, false).contains(&AgentMode::Bypass));
    }

    #[test]
    fn a_picker_starts_at_the_value_in_force_and_sends_its_choice() {
        let session = crate::testing::sid(1);
        let mut picker = Picker::of(Setting::Effort, &settings()).unwrap();
        assert_eq!(picker.selected, 1);
        picker.step(true);
        assert_eq!(
            picker.action(session),
            Some(Action::SetEffort {
                session,
                effort: "high".into(),
                picked: true
            })
        );
        assert_eq!(Picker::of(Setting::Model, &settings()), None);
    }
}
