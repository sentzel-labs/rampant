//! The commands of settings, themes, diagnostics, support and updates, as
//! the desktop app binds them.

use rampant_keymap::Cmd;
use rampant_protocol::Action;

use super::{Section, Settings};
use crate::app::{App, Effect};
use crate::diagnostics::{self, Diagnostics, Mode, support};
use crate::status::Tone;
use crate::themes::{self, Picker, Preview, Target};
use crate::views::{Out, Ui};

/// Runs `cmd` if it is one of these. Returns whether it was.
pub fn run(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    let config = app.sync.workspace().and_then(|w| w.config.clone());
    let paths = app.env.paths.clone();
    match cmd {
        Cmd::ShowSettings => {
            out.ui(Ui::Open(Box::new(Settings::new(Section::Agents))));
            out.ui(Ui::FocusMain);
        }
        Cmd::SelectTheme => {
            let picker = Picker::new(Target::Theme, config.as_ref(), app.light());
            out.ui(Ui::Overlay(Box::new(picker)));
        }
        Cmd::StepTheme { forward } => step_theme(app, forward, out),
        Cmd::OpenConfig => match diagnostics::config_path(config.as_ref()) {
            Some(path) => diagnostics::open_file(&path, None, out),
            None => out.message(Tone::Bad, "No config file is known"),
        },
        Cmd::ShowDiagnostics => {
            let page = Diagnostics::new(Mode::Page, paths, config);
            out.ui(Ui::Overlay(Box::new(page)));
        }
        Cmd::CopySupportInfo => {
            let page = Diagnostics::new(Mode::SupportInfo, paths, config);
            out.ui(Ui::Overlay(Box::new(page)));
        }
        Cmd::RevealLogs => support::reveal_logs(paths.as_ref(), out),
        Cmd::OpenDaemonLog => support::open_daemon_log(paths.as_ref(), out),
        Cmd::RevealDataFolder => support::reveal_data_folder(paths.as_ref(), out),
        Cmd::RevealCrashReports => support::reveal_crash_reports(paths.as_ref(), out),
        Cmd::CopyDebugInfo => match app.session_targets().as_slice() {
            [session] => {
                let view = diagnostics::debug_info::DebugInfo::new(*session);
                out.ui(Ui::Overlay(Box::new(view)));
            }
            _ => out.message(Tone::Plain, "Choose one agent first"),
        },
        Cmd::CopySessionLink => match app.session_targets().as_slice() {
            [session] => {
                let channel = paths.as_ref().map(|p| p.channel.to_string());
                let link = diagnostics::debug_info::session_link(channel.as_deref(), *session);
                out.effect(Effect::Copy(link));
                out.message(Tone::Good, "Session link copied");
            }
            _ => out.message(Tone::Plain, "Choose one agent first"),
        },
        Cmd::CheckForUpdates => app.env.updates.check_for_updates(),
        Cmd::WhatsNew => app.env.updates.whats_new(),
        _ => return false,
    }
    true
}

/// Shows the theme after or before the one shown, says which, and writes
/// it as `ui.theme`.
fn step_theme(app: &mut App, forward: bool, out: &mut Out) {
    let config = app.sync.workspace().and_then(|w| w.config.as_ref());
    let custom = config.map(|c| c.custom_themes.clone()).unwrap_or_default();
    let id = themes::step(app.theme.id(), forward, &custom);
    out.message(Tone::Plain, themes::announce(id, &custom));
    if !app.sync.state().connected() {
        out.ui(Ui::Theme(Preview::Show(id)));
        return;
    }
    let action = out.act(Action::SetConfig {
        key: Target::Theme.key().to_owned(),
        value: Some(id.as_str().to_owned()),
    });
    out.ui(Ui::Theme(Preview::Hold { id, action }));
}
