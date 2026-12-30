use std::path::Path;

use super::*;
use crate::pickers::testing::Parts;

fn text(buf: &Buffer) -> String {
    let area = buf.area;
    let mut out = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn report(state: State) -> Report {
    // A report as the checks give one: from a run of them on no channel.
    let mut report = starting();
    report.state = state;
    report
}

#[test]
fn the_editor_opens_at_the_line_as_it_takes_one() {
    let path = Path::new("/c/config.yaml");
    let vi = edit_command(&["nvim".into()], path, Some(7));
    assert_eq!(vi.args, ["+7", "/c/config.yaml"]);
    assert!(vi.wait);
    let code = edit_command(&["code".into(), "-w".into()], path, Some(7));
    assert_eq!(code.program, "code");
    assert_eq!(code.args, ["-w", "-g", "/c/config.yaml:7"]);
    let hx = edit_command(&["hx".into()], path, Some(2));
    assert_eq!(hx.args, ["/c/config.yaml:2"]);
    let plain = edit_command(&["nano".into()], path, None);
    assert_eq!(plain.args, ["/c/config.yaml"]);
}

#[test]
fn the_editor_is_visual_then_editor_then_vi() {
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            (vars.iter())
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    };
    assert_eq!(
        editor(env(&[("EDITOR", "nano"), ("VISUAL", "code -w")])),
        ["code", "-w"]
    );
    assert_eq!(editor(env(&[("EDITOR", "nano")])), ["nano"]);
    assert_eq!(editor(env(&[])), ["vi"]);
}

#[test]
fn the_page_says_how_the_checks_went_and_copies_the_report() {
    let parts = Parts::default();
    let ctx = parts.ctx();
    let mut page = Diagnostics::still(Mode::Page);
    let mut out = Out::default();
    page.start(&ctx.env.waker);
    let area = Rect::new(0, 0, 100, 20);
    let mut buf = Buffer::empty(area);
    page.render(&ctx, area, &mut buf);
    let shown = text(&buf);
    assert!(shown.contains("Checking…"), "{shown}");
    page.reported(report(State::Complete), &mut out);
    let mut buf = Buffer::empty(area);
    page.render(&ctx, area, &mut buf);
    let shown = text(&buf);
    assert!(shown.contains("Everything checked is fine"), "{shown}");
    let pressed = rampant_keymap::Pressed::parse("c").unwrap();
    let event = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('c'));
    let key = Key {
        event: &event,
        pressed: &pressed,
    };
    page.key(&ctx, &key, &mut out);
    assert!(
        out.effects
            .iter()
            .any(|e| matches!(e, Effect::Copy(t) if t.starts_with("Rampant "))),
        "{:?}",
        out.effects
    );
}

#[test]
fn support_info_is_copied_once_the_checks_end() {
    let mut page = Diagnostics::still(Mode::SupportInfo);
    let mut out = Out::default();
    page.reported(report(State::Running), &mut out);
    assert!(out.effects.is_empty());
    page.reported(report(State::Complete), &mut out);
    assert!(matches!(out.effects.as_slice(), [Effect::Copy(_)]));
    assert!(out.ui.iter().any(|u| matches!(u, Ui::Close)));
}

#[test]
fn show_diagnostics_opens_the_page() {
    let mut app = crate::settings::tests::connected(crate::settings::tests::config(Vec::new()));
    crate::settings::tests::run(&mut app, rampant_keymap::Cmd::ShowDiagnostics);
    assert!(crate::screen(&app, 120, 40).contains("Diagnostics"));
    crate::settings::tests::run(&mut app, rampant_keymap::Cmd::ShowDiagnostics);
    assert!(app.overlay.is_none());
}
