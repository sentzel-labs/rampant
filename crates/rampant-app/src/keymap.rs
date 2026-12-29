//! The effective key bindings, [`rampant_keymap`]'s [`Keymap`], as the
//! window uses them.
//!
//! The prefix's next key, or the key after a sequence's first, is looked
//! up in the keymap ([`Keymap::step`]) as gpui's keystroke made a
//! [`Pressed`] ([`pressed`]); the prefix key, the direct keys and the
//! composer's are bound in gpui ([`apply`]), which rebuilds all of gpui's
//! bindings, so a changed config leaves nothing of the old one.

use std::rc::Rc;

use gpui::{
    Action, App, Global, KeyBinding as GpuiBinding, KeyBindingContextPredicate, Keystroke,
    NoAction, OperatingSystem, SharedString,
};
pub use rampant_config::display_key;
use rampant_config::keys::Canonical;
use rampant_config::{canonical, parse_key};
pub use rampant_keymap::{Bound, Call, Keymap, Leader, Lost, Pressed, PromptKeys, Step};

use crate::prefix::{ArmPrefix, Cmd, Run};

pub const KEY_OS: OperatingSystem =
    rampant_editor::by_platform!(OperatingSystem::Mac, OperatingSystem::Linux);

/// `keystroke` as the keymap takes a key: gpui's key and modifiers, and
/// what it types.
pub fn pressed(keystroke: &Keystroke) -> Pressed {
    let m = keystroke.modifiers;
    Pressed {
        key: Canonical {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
            cmd: m.platform,
            fn_: m.function,
            key: keystroke.key.clone(),
        },
        typed: keystroke.key_char.clone(),
    }
}

/// Where a key bound by [`apply`] works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// The shell, a terminal included, the composer and History's search.
    Everywhere,
    /// The same but a terminal, whose program owns ⌃ and ⌥ chords, and
    /// the composer's completion menu.
    NotTerminal,
}

/// Binds `key`, as the config spells it, to `action` in `context`; a key
/// or context gpui can't read binds nothing.
fn bind<A: Action>(cx: &mut App, key: &str, action: A, context: &str) {
    bind_boxed(cx, key, Box::new(action), context);
}

/// Gives `key` back to whatever had it before a binding took it: the editor's
/// own action in an editor, nothing elsewhere.
fn unbind(cx: &mut App, key: &str, context: &str) {
    let editor = (context.ends_with("> Editor"))
        .then(|| Keystroke::parse_with_os(key, KEY_OS).ok())
        .flatten()
        .and_then(|k| rampant_editor::action_for(&k));
    bind_boxed(
        cx,
        key,
        editor.unwrap_or_else(|| Box::new(NoAction)),
        context,
    );
}

fn bind_boxed(cx: &mut App, key: &str, action: Box<dyn Action>, context: &str) {
    let Ok(predicate) = KeyBindingContextPredicate::parse(context) else {
        return;
    };
    let binding = GpuiBinding::load(key, action, Some(Rc::new(predicate)), false, None, cx);
    if let Ok(binding) = binding {
        cx.bind_keys([binding]);
    }
}

/// The keymap in force, for the hints that name a key.
struct Current(Keymap);

impl Global for Current {}

/// How `cmd`'s key is shown in a hint, as the keymap in force has it; `None`
/// if no key runs it.
pub fn shortcut(cmd: Cmd, cx: &App) -> Option<String> {
    cx.try_global::<Current>()?.0.shortcut(cmd)
}

/// How `cmd`'s direct chord is shown in a hint, as the keymap in force has
/// it; `None` if no chord runs it.
pub fn direct_shortcut(cmd: Cmd, cx: &App) -> Option<String> {
    with_current(cx, |map| map.direct_shortcut(cmd))
}

/// Use the built-in keys until the window has installed its keymap.
fn with_current<T>(cx: &App, f: impl FnOnce(&Keymap) -> T) -> T {
    match cx.try_global::<Current>() {
        Some(current) => f(&current.0),
        None => f(&Keymap::default()),
    }
}

pub fn composer_shortcut(name: &str, cx: &App) -> Option<String> {
    with_current(cx, |map| map.composer_shortcut(name))
}

pub fn prompt_keys(cx: &App) -> PromptKeys {
    with_current(cx, Keymap::prompt_keys)
}

pub use rampant_config::RESTART_KEY;

/// How [`RESTART_KEY`] is shown, unless the keymap in force gives it to a
/// command, whose binding then wins.
pub fn restart_shortcut(cx: &App) -> Option<String> {
    let taken = |keymap: &Keymap| {
        keymap.takes(RESTART_KEY)
            || (keymap.composer().iter())
                .any(|(key, cmd)| cmd.is_some() && canonical(key) == RESTART_KEY)
    };
    let free = match cx.try_global::<Current>() {
        Some(current) => !taken(&current.0),
        None => !taken(&Keymap::default()),
    };
    free.then(|| display_key(RESTART_KEY))
}

/// Binds every key that doesn't depend on the config: the editor's, the
/// terminals', the lists', sheets' and dialogs', and the keys the app owns,
/// with the composer's `composer` keys among them. Bindings added later
/// win in a context both name, so the editor goes first.
pub fn bind_static(composer: &[(String, Option<&'static str>)], cx: &mut App) {
    rampant_ui::menu::init(cx);
    rampant_ui::selectable::init(cx);
    rampant_editor::init(cx);
    crate::chat::composer::bind_fixed(cx);
    // The composer's keys, over the editor's, under the completion menu's.
    let ctx = "Composer > Editor";
    for (key, command) in composer {
        match command {
            Some(name) => bind_boxed(cx, key, crate::chat::composer::action(name), ctx),
            // A key the file gave back is the editor's own action again.
            None => unbind(cx, key, ctx),
        }
    }
    crate::chat::composer::bind_menu(cx);
    crate::chat::find::init(cx);
    crate::chat::launch::init(cx);
    crate::chat::viewer::init(cx);
    crate::chat::markup::init(cx);
    crate::chat::output_view::init(cx);
    crate::chat::minimap::init(cx);
    crate::remove_worktree::init(cx);
    crate::cleanup::init(cx);
    crate::chat::rewind::init(cx);
    crate::close_project::init(cx);
    crate::rebase_busy::init(cx);
    crate::shell::init_replace_device(cx);
    crate::prompt::init(cx);
    crate::open_folder::init(cx);
    crate::root_sheet::init(cx);
    crate::servers::init(cx);
    crate::updates::sheet::init(cx);
    crate::changes::init(cx);
    crate::chooser::init(cx);
    crate::file_search_window::init(cx);
    crate::theme_picker::init(cx);
    crate::transfer::sheet::init(cx);
    crate::history::init(cx);
    crate::settings::init(cx);
    crate::usage::init(cx);
    crate::history::delete::init(cx);
    crate::tabs::init(cx);
    crate::shell::bind_static(cx);
    rampant_terminal_view::bind_keys(cx);
}

/// Rebuilds gpui's key bindings for `keymap`: all of them cleared, the
/// static ones bound again, then the prefix key, the direct keys and the
/// composer's. Nothing of an earlier keymap survives, and an armed prefix
/// is left to the caller to cancel.
pub fn apply(keymap: &Keymap, cx: &mut App) {
    cx.set_global(Current(keymap.clone()));
    // A terminal's find bar names the keys of the app's find commands.
    cx.set_global(rampant_terminal_view::FindKeys {
        older: keymap.shortcut(Cmd::FindNext),
        newer: keymap.shortcut(Cmd::FindPrev),
    });
    cx.clear_key_bindings();
    bind_static(keymap.composer(), cx);
    // ⌘ and ⌃ shortcuts and the prefix don't run while the prefix is armed,
    // its next key being its own, or while the chooser is open.
    let guarded = format!(
        "Shell && !{} && !{} && !{}",
        crate::prefix::KEY_CONTEXT,
        crate::chooser::KEY_CONTEXT,
        crate::switcher::KEY_CONTEXT
    );
    let anywhere = format!(
        "Shell && !{} && !{}",
        crate::prefix::KEY_CONTEXT,
        crate::switcher::KEY_CONTEXT
    );
    let history_field = format!("{} > Editor", crate::history::KEY_CONTEXT);
    let not_terminal = format!("{guarded} && !{}", rampant_terminal_view::KEY_CONTEXT);
    let contexts = |reach: Reach| -> Vec<String> {
        match reach {
            Reach::Everywhere => vec![
                guarded.clone(),
                "Composer > Editor".to_owned(),
                history_field.clone(),
            ],
            Reach::NotTerminal => vec![
                not_terminal.clone(),
                "Composer && !Completion > Editor".to_owned(),
            ],
        }
    };
    for (key, cmd) in keymap.direct_keys() {
        let reach = if rampant_config::terminal_direct(key) {
            Reach::Everywhere
        } else {
            Reach::NotTerminal
        };
        for ctx in contexts(reach) {
            bind(cx, key, Run(cmd), &ctx);
        }
        // Pressed again in the window chooser, its key lists every
        // profile's windows, or the profile shown's again.
        if cmd == Cmd::ChooseWindow {
            let field = format!("{} > Editor", crate::chooser::KEY_CONTEXT);
            for ctx in [crate::chooser::KEY_CONTEXT, field.as_str()] {
                bind(cx, key, crate::chooser::ToggleProfiles, ctx);
            }
        }
        // And in the project picker, its key goes to the next machine.
        if cmd == Cmd::OpenProject {
            let field = format!("{} > Editor", crate::chooser::KEY_CONTEXT);
            for ctx in [crate::chooser::KEY_CONTEXT, field.as_str()] {
                bind(cx, key, crate::chooser::NextMachine, ctx);
            }
        }
        // In the file picker and the search of the files, the editor's key
        // opens what is chosen there.
        if cmd == Cmd::OpenInEditor
            && let Ok(pressed) = parse_key(key)
        {
            let contexts = (crate::file_picker::EDIT_CONTEXTS.iter())
                .chain(&crate::file_search_window::CONTEXTS);
            for ctx in contexts {
                let edit = crate::file_picker::EditFile(pressed.key.clone());
                bind(cx, key, edit, ctx);
            }
        }
    }

    crate::shell::bind_browser_keys(|key| keymap.takes(key), |key| keymap.file_binds(key), cx);

    // The prefix key, in editors too. Without one, ⌃F and the rest are the
    // editor's and the terminals' again.
    if let Some(key) = keymap.prefix_key.as_deref() {
        bind(cx, key, ArmPrefix, &anywhere);
        for ctx in ["Composer > Editor", history_field.as_str()] {
            bind(cx, key, ArmPrefix, ctx);
        }
    }

    // The keys the menu bar shows, which GPUI reads from the bindings.
    for (key, action) in crate::menu_bar::shortcuts(keymap) {
        bind_boxed(cx, &key, action, crate::menu_bar::KEY_CONTEXT);
    }
    crate::menu_bar::refresh(cx);
}

/// How a prefix key is named in the bar: `⌃F`.
pub fn prefix_label(keymap: &Keymap) -> SharedString {
    keymap.prefix_label().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_editor::by_platform;
    use rampant_protocol::layout::Direction;
    use rampant_protocol::{Interaction, SendMode};

    /// `s` as gpui parses a keystroke, made the keymap's key.
    #[cfg(not(target_os = "macos"))]
    fn ks(s: &'static str) -> Pressed {
        pressed(&Keystroke::parse(s).unwrap())
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn linux_bindings_respect_shell_and_editor_keys() {
        let map = Keymap::default();
        for (key, _) in map.direct_keys() {
            // Alt chords are the running program's.
            let alt = parse_key(key).is_ok_and(|k| k.alt && !k.ctrl);
            assert_eq!(rampant_config::terminal_direct(key), !alt, "{key}");
            assert!(
                rampant_editor::action_for(&Keystroke::parse_with_os(key, KEY_OS).unwrap())
                    .is_none(),
                "{key}"
            );
            assert!(!parse_key(key).unwrap().cmd);
            assert!(!rampant_config::PANE_KEYS.contains(&key));
        }
        let map = configured(
            "keys:\n  prefix_key: shift-ctrl-f\n  direct:\n    shift-ctrl-d: search\n  composer:\n    ctrl-shift-d: send\n",
        );
        assert_eq!(map.shortcut(Cmd::Find), None);
        assert_eq!(map.direct_command(&ks("ctrl-shift-d")), Some(Cmd::Search));
        assert_eq!(map.composer_shortcut("send").as_deref(), Some("Alt+↵"));
        assert_eq!(map.command(&ks("ctrl-shift-f")), Some(Cmd::SendPrefix));
        for key in [
            "ctrl-c",
            "ctrl-v",
            "ctrl-z",
            "ctrl-y",
            "ctrl-f",
            "alt-left",
            "alt-b",
            "ctrl-shift-c",
            "ctrl-shift-v",
        ] {
            assert!(!rampant_config::terminal_direct(key), "{key}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn find_hint_names_a_binding_available_in_the_query_field(cx: &mut gpui::TestAppContext) {
        let parsed = rampant_config::parse(
            "keys:\n  direct:\n    ctrl-shift-g: none\n    ctrl-g: find-next\n",
            "",
            std::path::Path::new("/"),
        );
        let map = Keymap::new(&Interaction {
            keys: parsed.config.unwrap().keys,
            ..Default::default()
        });
        cx.update(|cx| {
            apply(&map, cx);
            assert_eq!(
                cx.global::<rampant_terminal_view::FindKeys>()
                    .older
                    .as_deref(),
                Some("Ctrl+G")
            );
        });
    }

    /// The keymap of a config file.
    /// The keymap `yaml` makes, which must parse without a diagnostic.
    fn configured(yaml: &str) -> Keymap {
        let parsed = rampant_config::parse(yaml, "", std::path::Path::new("/"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let config = parsed.config.unwrap();
        Keymap::new(&Interaction {
            keys: config.keys,
            scripts: config.scripts,
            popups: config.popups,
            popup_sizes: config.popup_sizes,
            ..Default::default()
        })
    }

    const SWAPPED: &str = "keys:\n  composer:\n    enter: send\n    alt-enter: steer\n";

    fn assert_send(cx: &mut gpui::VisualTestContext, key: &str, body: &str, mode: SendMode) {
        cx.simulate_keystrokes(key);
        cx.update(|_, cx| {
            let sends: Vec<_> = crate::sync::SyncHub::global(cx)
                .read(cx)
                .acted()
                .iter()
                .filter_map(|(_, action)| match action {
                    rampant_protocol::Action::Send { text, mode, .. } => {
                        Some((text.as_str(), *mode))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(sends, [(body, mode)]);
        });
    }

    fn running_composer(
        cx: &mut gpui::TestAppContext,
        map: Keymap,
    ) -> &mut gpui::VisualTestContext {
        use crate::chat::tests::{asked, running_live};
        let (_, cx) = asked(cx, running_live());
        cx.update(|_, cx| apply(&map, cx));
        cx.simulate_input("one");
        cx
    }

    #[gpui::test]
    fn enter_steers_and_shift_enter_inserts_a_newline(cx: &mut gpui::TestAppContext) {
        let cx = running_composer(cx, Keymap::default());
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("two");
        assert_send(cx, "enter", "one\ntwo", SendMode::Steer);
    }

    #[gpui::test]
    fn option_enter_queues_a_follow_up(cx: &mut gpui::TestAppContext) {
        let cx = running_composer(cx, Keymap::default());
        assert_send(cx, "alt-enter", "one", SendMode::Queue);
    }

    #[gpui::test]
    fn command_enter_also_steers(cx: &mut gpui::TestAppContext) {
        let cx = running_composer(cx, Keymap::default());
        assert_send(
            cx,
            rampant_editor::secondary!("enter"),
            "one",
            SendMode::Steer,
        );
    }

    #[gpui::test]
    fn idle_enter_sends_a_normal_prompt(cx: &mut gpui::TestAppContext) {
        use crate::chat::tests::{asked, live};
        let (_, cx) = asked(cx, live(1, ""));
        cx.update(|_, cx| apply(&Keymap::default(), cx));
        cx.simulate_input("one");
        assert_send(cx, "enter", "one", SendMode::Queue);
    }

    #[gpui::test]
    fn sending_reserves_room_for_the_stop_shortcut(cx: &mut gpui::TestAppContext) {
        use crate::chat::tests::{asked, live};
        let (_, cx) = asked(cx, live(1, ""));
        let map = configured(
            "keys:\n  composer:\n    escape: none\n    ctrl-alt-shift-backspace: stop\n",
        );
        cx.update(|_, cx| apply(&map, cx));
        cx.simulate_input("one");
        let slot = cx.debug_bounds("composer-action").unwrap();
        cx.simulate_keystrokes("enter");
        assert_eq!(cx.debug_bounds("composer-action"), Some(slot));
    }

    #[gpui::test]
    fn swapped_enter_queues(cx: &mut gpui::TestAppContext) {
        let cx = running_composer(cx, configured(SWAPPED));
        assert_send(cx, "enter", "one", SendMode::Queue);
    }

    #[gpui::test]
    fn swapped_option_enter_steers(cx: &mut gpui::TestAppContext) {
        let cx = running_composer(cx, configured(SWAPPED));
        assert_send(cx, "alt-enter", "one", SendMode::Steer);
    }

    #[gpui::test]
    fn unbound_enter_edits_and_a_custom_key_sends(cx: &mut gpui::TestAppContext) {
        let map = configured(
            "keys:\n  composer:\n    enter: none\n    alt-enter: none\n    cmd-enter: send\n",
        );
        let cx = running_composer(cx, map);
        cx.simulate_keystrokes("enter alt-enter");
        cx.simulate_input("two");
        assert_send(cx, "cmd-enter", "one\ntwo", SendMode::Queue);
    }

    #[test]
    fn every_built_in_key_is_one_gpui_reads() {
        for (key, _) in rampant_config::DEFAULT_DIRECT {
            assert!(Keystroke::parse_with_os(key, KEY_OS).is_ok(), "{key}");
        }
        let keymap = Keymap::default();
        assert_eq!(
            keymap.direct_keys().count(),
            rampant_config::DEFAULT_DIRECT.len(),
            "every direct key names a command the app has"
        );
    }

    #[test]
    fn applying_a_keymap_replaces_the_bindings_instead_of_adding_to_them() {
        let cx = gpui::TestAppContext::single();
        let count =
            |cx: &gpui::TestAppContext| cx.update(|cx| cx.key_bindings().borrow().bindings().len());
        cx.update(|cx| apply(&Keymap::default(), cx));
        let with_prefix = count(&cx);
        cx.update(|cx| apply(&Keymap::default(), cx));
        assert_eq!(count(&cx), with_prefix, "the same keymap binds the same");
        // No prefix: ⌃F is nobody's but the editor's and the terminal's.
        cx.update(|cx| apply(&configured("keys:\n  prefix_key: none\n"), cx));
        let without = count(&cx);
        assert!(without < with_prefix);
        cx.update(|cx| apply(&Keymap::default(), cx));
        assert_eq!(count(&cx), with_prefix, "turning it back on binds it again");
    }

    /// The shell with a focused terminal in it whose key-down listener
    /// takes every key, as a program reading raw input would.
    struct ShellOverTerminal {
        focus: gpui::FocusHandle,
        ran: Vec<Cmd>,
        typed: Vec<String>,
    }

    impl gpui::Render for ShellOverTerminal {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement, Styled};
            gpui::div()
                .key_context("Shell")
                .size_full()
                .on_action(cx.listener(|this, run: &Run, _, _| this.ran.push(run.0)))
                .child(
                    gpui::div()
                        .key_context(rampant_terminal_view::KEY_CONTEXT)
                        .track_focus(&self.focus)
                        .size_full()
                        .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                            this.typed.push(e.keystroke.key.clone());
                            cx.stop_propagation();
                        })),
                )
        }
    }

    #[gpui::test]
    fn a_focused_terminal_leaves_the_direct_focus_keys_to_the_shell(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| apply(&Keymap::default(), cx));
        let (view, vcx) = cx.add_window_view(|_, cx| ShellOverTerminal {
            focus: cx.focus_handle(),
            ran: Vec::new(),
            typed: Vec::new(),
        });
        vcx.update(|window, cx| {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        #[cfg(not(target_os = "macos"))]
        let keys = [
            ("ctrl-shift-h", Direction::Left),
            ("ctrl-shift-j", Direction::Down),
            ("ctrl-shift-k", Direction::Up),
            ("ctrl-shift-l", Direction::Right),
        ];
        #[cfg(target_os = "macos")]
        let keys = [
            ("ctrl-cmd-h", Direction::Left),
            ("ctrl-cmd-j", Direction::Down),
            ("ctrl-cmd-k", Direction::Up),
            ("ctrl-cmd-l", Direction::Right),
            ("ctrl-cmd-left", Direction::Left),
            ("ctrl-cmd-down", Direction::Down),
            ("ctrl-cmd-up", Direction::Up),
            ("ctrl-cmd-right", Direction::Right),
            ("alt-cmd-up", Direction::Up),
        ];
        for (key, _) in keys {
            vcx.simulate_keystrokes(key);
        }
        vcx.simulate_keystrokes(by_platform!("cmd-[ cmd-] alt-cmd-[ alt-cmd-] shift-cmd-[ shift-cmd-]","ctrl-pageup ctrl-pagedown ctrl-shift-pageup ctrl-shift-pagedown ctrl-shift-tab ctrl-tab"));
        vcx.simulate_keystrokes(
            "k alt-up alt-down enter alt-enter ctrl-c ctrl-v ctrl-z ctrl-y ctrl-r ctrl-w alt-b alt-pageup alt-pagedown",
        );
        view.read_with(vcx, |view, _| {
            let mut want: Vec<Cmd> = keys.iter().map(|(_, d)| Cmd::Focus(*d)).collect();
            want.extend([
                Cmd::Navigate { forward: false },
                Cmd::Navigate { forward: true },
                Cmd::Cycle { forward: false },
                Cmd::Cycle { forward: true },
                Cmd::StepTab { forward: false },
                Cmd::StepTab { forward: true },
            ]);
            assert_eq!(view.ran, want);
            assert_eq!(
                view.typed,
                [
                    "k", "up", "down", "enter", "enter", "c", "v", "z", "y", "r", "w", "b",
                    "pageup", "pagedown"
                ]
            );
        });
    }
}
