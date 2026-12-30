use crossterm::event::KeyCode;
use rampant_keymap::Cmd;
use rampant_model::config::{ThemeId, ThemeSetting};
use rampant_protocol::{ActResult, Rejection};

use super::*;
use crate::settings::tests::{ack, config, connected, defaults, key, publish, run, writes};

#[test]
fn the_order_lists_dark_then_light_and_every_theme_once() {
    let order = order(&[]);
    assert_eq!(order.len(), ThemeId::ALL.len());
    let first_light = order.iter().position(|t| !t.is_dark()).unwrap();
    assert!(order[..first_light].iter().all(|t| t.is_dark()));
    assert!(order[first_light..].iter().all(|t| !t.is_dark()));
    assert_eq!(order[0], ThemeId::Default);
    assert_eq!(step(order[0], false, &[]), *order.last().unwrap());
    assert_eq!(step(*order.last().unwrap(), true, &[]), order[0]);
}

#[test]
fn the_picker_shows_each_theme_as_it_is_highlighted_and_escape_goes_back() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::SelectTheme);
    let text = crate::screen(&app, 120, 40);
    assert!(text.contains("Theme · All"), "{text}");
    assert!(text.contains("System"), "{text}");
    assert_eq!(app.theme.id(), ThemeId::Default);
    key(&mut app, KeyCode::Down);
    let shown = app.theme.id();
    assert_ne!(shown, ThemeId::Default);
    // The sample beside the list is drawn in it too.
    let text = crate::screen(&app, 120, 40);
    assert!(text.contains(shown.label()), "{text}");
    key(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none());
    assert_eq!(app.theme.id(), ThemeId::Default);
}

#[test]
fn a_kept_theme_is_written_and_stays_until_the_config_says_it() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::SelectTheme);
    for c in "nord".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    assert_eq!(app.theme.id(), ThemeId::Nord);
    let written = writes(&key(&mut app, KeyCode::Enter));
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "ui.theme");
    assert_eq!(written[0].1.as_deref(), Some("nord"));
    assert!(app.overlay.is_none());
    // Held while rampantd writes it, and after it read it back.
    assert_eq!(app.theme.id(), ThemeId::Nord);
    let mut kept = config(defaults());
    kept.theme = ThemeSetting::Fixed(ThemeId::Nord);
    publish(&mut app, kept);
    assert_eq!(app.theme.id(), ThemeId::Nord);
    assert!(app.themes.shown().is_none());
}

#[test]
fn a_refused_theme_goes_back_to_the_configured_one() {
    let mut app = connected(config(defaults()));
    let written = writes(&run(&mut app, Cmd::StepTheme { forward: true }));
    let stepped = app.theme.id();
    assert_ne!(stepped, ThemeId::Default);
    assert_eq!(written[0].1.as_deref(), Some(stepped.as_str()));
    let said = app.messages.current().map(|m| m.text.clone()).unwrap();
    assert!(
        said.starts_with(&format!("Theme: {}", stepped.label())),
        "{said}"
    );
    ack(
        &mut app,
        written[0].2,
        ActResult::Rejected {
            reason: Rejection::CannotWriteConfig {
                reason: "no".into(),
            },
        },
    );
    assert_eq!(app.theme.id(), ThemeId::Default);
}

#[test]
fn tab_offers_the_dark_or_light_themes_first() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::SelectTheme);
    key(&mut app, KeyCode::Tab);
    let text = crate::screen(&app, 120, 40);
    assert!(text.contains("Theme · Dark"), "{text}");
    assert!(!text.contains("System"), "{text}");
    key(&mut app, KeyCode::Tab);
    let text = crate::screen(&app, 120, 40);
    assert!(text.contains("Theme · Light"), "{text}");
    assert!(!app.theme.scheme.is_dark, "a light theme is shown");
}

#[test]
fn system_follows_the_terminals_background() {
    let mut light = config(defaults());
    light.theme = ThemeSetting::System;
    let held = Held::default();
    assert_eq!(held.shown(), None);
    assert!(shows(&light, Target::Light, true));
    assert!(!shows(&light, Target::Light, false));
    assert!(shows(&light, Target::Dark, false));
    assert_eq!(chosen(&light, Target::Theme), None);
    assert_eq!(chosen(&light, Target::Light), Some(light.light_theme));
}
