//! Opening a worktree or a file in the user's editor as the `editor`
//! config says, as the desktop app's `open_in.rs` does.
//!
//! The editor is the config's `editor` command, else the first of
//! `VISUAL` and `EDITOR`, else `vi`. A file opens with `editor.file`, a
//! command whose placeholders are filled in, when the config has one.
//!
//! `editor.in` says where it runs: in a terminal split, a new terminal
//! tab, a popup or as a program of its own. By default a terminal editor
//! (vim, hx, emacs…) opens in a new terminal tab of the worktree and any
//! other runs as a program of its own. A popup is the TUI's own terminal:
//! the TUI steps aside until the editor ends.
//!
//! A terminal is given the editor's words in its environment, never in the
//! text its shell parses ([`terminal_command`]).

use std::ffi::OsString;
use std::path::Path;

use rampant_model::config::{Editor, Fill, Place};
use rampant_protocol::WorktreeRef;
use rampant_protocol::layout::{Axis, LayoutAction, PlaceResource, Placement, Side};
use rampant_view::workspace;

use crate::app::{App, Effect};
use crate::diagnostics::External;
use crate::status::Tone;
use crate::views::Out;

/// Commands that edit in the terminal they run in, by file name.
const TERMINAL_EDITORS: &[&str] = &[
    "vi",
    "vim",
    "nvim",
    "lvim",
    "hx",
    "helix",
    "kak",
    "nano",
    "pico",
    "micro",
    "emacs",
    "emacsclient",
    "mg",
    "ne",
    "joe",
    "jed",
    "amp",
];

/// The prefix of the environment variables holding a terminal command's
/// words.
const WORD_VAR: &str = "RAMPANT_EDIT_";

/// What [`plan`] opens.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    pub path: &'a Path,
    /// Counted from 1.
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// The worktree's root, or the file's directory outside any.
    pub root: &'a Path,
    /// It is a directory, which `editor.file` doesn't open.
    pub dir: bool,
}

/// How the editor opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opening {
    /// A program beside the TUI, or with the terminal until it ends.
    Run(External),
    /// A terminal of the worktree running `line`, `env` added to its
    /// environment, where `place` says.
    Terminal {
        place: Place,
        line: String,
        env: Vec<(String, String)>,
        /// The editor's name, for the tab.
        name: String,
    },
}

/// How `config`'s editor opens `target`, `var` reading the environment;
/// the error says why it can't.
pub fn plan(
    config: &Editor,
    var: impl Fn(&str) -> Option<String>,
    target: Target,
) -> Result<Opening, String> {
    let argv: Vec<String> = match config.file.as_ref().filter(|_| !target.dir) {
        Some(file) => (file
            .expand(Fill {
                path: target.path.as_os_str(),
                line: target.line.unwrap_or(1),
                column: target.column.unwrap_or(1),
                root: target.root.as_os_str(),
            })
            .into_iter())
        .map(|w| w.to_string_lossy().into_owned())
        .collect(),
        None => {
            let words: Vec<String> = match config.command.as_deref() {
                Some(command) => command.split_whitespace().map(str::to_owned).collect(),
                None => crate::diagnostics::editor(var),
            };
            if words.is_empty() {
                return Err("The config's editor is empty".to_owned());
            }
            let run = crate::diagnostics::edit_command(&words, target.path, target.line);
            std::iter::once(run.program).chain(run.args).collect()
        }
    };
    let Some(program) = argv.first() else {
        return Err("The config's editor.file is empty".to_owned());
    };
    let name = Path::new(program)
        .file_name()
        .map_or_else(|| program.clone(), |n| n.to_string_lossy().into_owned());
    let known = TERMINAL_EDITORS.contains(&name.as_str());
    let terminal = match config.place {
        Place::Auto => known,
        Place::App => false,
        Place::SplitRight | Place::SplitDown | Place::Tab | Place::Popup => true,
    };
    let run = |wait| External {
        program: program.clone(),
        args: argv[1..].to_vec(),
        wait,
    };
    Ok(match (terminal, config.place) {
        (false, _) => Opening::Run(run(false)),
        (true, Place::Popup) => Opening::Run(run(true)),
        (true, place) => {
            let words: Vec<OsString> = argv.iter().map(OsString::from).collect();
            let (line, env) = terminal_command(&words)?;
            Opening::Terminal {
                place,
                line,
                env,
                name,
            }
        }
    })
}

/// A terminal running `argv`, as the line its shell runs and what that
/// line reads from the environment. The line names only the variables
/// holding the words, quoted for `/bin/sh`, so whatever the user's shell
/// is, no word is parsed as shell syntax.
pub fn terminal_command(argv: &[OsString]) -> Result<(String, Vec<(String, String)>), String> {
    let mut env = Vec::new();
    let mut words = Vec::new();
    for (i, word) in argv.iter().enumerate() {
        let Some(text) = word.to_str() else {
            return Err(format!(
                "{} isn't UTF-8 text, which a terminal can't be given",
                word.to_string_lossy()
            ));
        };
        env.push((format!("{WORD_VAR}{i}"), text.to_owned()));
        words.push(format!("\"${WORD_VAR}{i}\""));
    }
    if words.is_empty() {
        return Err("The editor's command is empty".to_owned());
    }
    // The editor doesn't inherit the variables.
    let names: Vec<_> = env.iter().map(|(name, _)| name.as_str()).collect();
    let line = format!(
        "/bin/sh -c 'set -- {}; unset {}; exec \"$@\"'",
        words.join(" "),
        names.join(" ")
    );
    Ok((line, env))
}

/// The config's `editor`, the default one before rampantd sent the config.
fn config(app: &App) -> Editor {
    (app.sync.workspace())
        .and_then(|w| w.config.as_ref())
        .map(|c| c.editor.clone())
        .unwrap_or_default()
}

/// Opens `worktree` in the editor.
pub fn open_worktree(app: &mut App, worktree: &WorktreeRef, out: &mut Out) {
    let root = Path::new(&worktree.path);
    let target = Target {
        path: root,
        line: None,
        column: None,
        root,
        dir: true,
    };
    open(app, worktree, target, out);
}

/// Opens `path`, in `worktree`, at `line` in the editor.
pub fn open_file(
    app: &mut App,
    worktree: &WorktreeRef,
    path: &Path,
    line: Option<u32>,
    out: &mut Out,
) {
    let target = Target {
        path,
        line,
        column: None,
        root: Path::new(&worktree.path),
        dir: false,
    };
    open(app, worktree, target, out);
}

fn open(app: &mut App, worktree: &WorktreeRef, target: Target, out: &mut Out) {
    let env_var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let config = config(app);
    let opening = match plan(&config, env_var, target) {
        Ok(opening) => opening,
        Err(why) => return out.message(Tone::Bad, why),
    };
    let (place, line, env, name) = match opening {
        Opening::Run(run) => return out.effect(Effect::Run(run)),
        Opening::Terminal {
            place,
            line,
            env,
            name,
        } => (place, line, env, name),
    };
    let resource = PlaceResource::Command {
        command: line,
        cwd: Some(target.root.display().to_string()),
        remain_on_exit: config.keep,
        env,
    };
    // A split goes beside the selected pane while the worktree's tab
    // shows; else the editor gets a tab.
    let shown = app.shown_window().filter(|(w, _)| w == worktree);
    let axis = match place {
        Place::SplitRight => Some(Axis::LeftRight),
        Place::SplitDown => Some(Axis::TopBottom),
        _ => None,
    };
    let at = match (axis, shown) {
        (Some(axis), Some((_, window))) => Placement::Split {
            window: window.id,
            pane: window.selected,
            axis,
            side: Side::After,
        },
        _ => Placement::NewTab {
            name: Some(name),
            activate: true,
        },
    };
    app.layout(LayoutAction::Place {
        target: workspace::target(worktree),
        resource,
        at,
    });
    app.select_worktree(worktree.clone(), out);
    app.focus = crate::app::Focus::Main;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(command: Option<&str>, place: Place) -> Editor {
        Editor {
            command: command.map(str::to_owned),
            place,
            ..Editor::default()
        }
    }

    fn dir(path: &Path) -> Target<'_> {
        Target {
            path,
            line: None,
            column: None,
            root: path,
            dir: true,
        }
    }

    #[test]
    fn a_terminal_editor_opens_in_a_tab_and_an_app_beside_the_tui() {
        let path = Path::new("/w");
        let none = |_: &str| None;
        let Ok(Opening::Terminal {
            place, line, env, ..
        }) = plan(&editor(Some("nvim"), Place::Auto), none, dir(path))
        else {
            panic!();
        };
        assert_eq!(place, Place::Auto);
        assert!(line.contains("RAMPANT_EDIT_0"), "{line}");
        assert_eq!(
            env,
            [
                ("RAMPANT_EDIT_0".to_owned(), "nvim".to_owned()),
                ("RAMPANT_EDIT_1".to_owned(), "/w".to_owned())
            ]
        );
        let Ok(Opening::Run(run)) = plan(&editor(Some("zed"), Place::Auto), none, dir(path)) else {
            panic!();
        };
        assert_eq!((run.program.as_str(), run.wait), ("zed", false));
        // `in: app` keeps even a terminal editor apart; a popup is the
        // TUI's own terminal.
        let Ok(Opening::Run(run)) = plan(&editor(Some("vim"), Place::App), none, dir(path)) else {
            panic!();
        };
        assert!(!run.wait);
        let Ok(Opening::Run(run)) = plan(&editor(Some("zed"), Place::Popup), none, dir(path))
        else {
            panic!();
        };
        assert!(run.wait);
        // Without a command, VISUAL decides.
        let visual = |name: &str| (name == "VISUAL").then(|| "hx".to_owned());
        assert!(matches!(
            plan(&editor(None, Place::Auto), visual, dir(path)),
            Ok(Opening::Terminal { .. })
        ));
    }

    #[test]
    fn a_file_opens_with_the_template_filled_in() {
        let file = rampant_model::config::Template::parse("myedit --at {line}:{column} {path}");
        let editor = Editor {
            place: Place::App,
            file: Some(file.expect("a template")),
            ..Editor::default()
        };
        let target = Target {
            path: Path::new("/w/src/a.rs"),
            line: Some(12),
            column: None,
            root: Path::new("/w"),
            dir: false,
        };
        let Ok(Opening::Run(run)) = plan(&editor, |_| None, target) else {
            panic!();
        };
        assert_eq!(run.program, "myedit");
        assert_eq!(run.args, ["--at", "12:1", "/w/src/a.rs"]);
        // A directory isn't a file: the editor opens it.
        assert!(matches!(
            plan(&editor, |_| None, dir(Path::new("/w"))),
            Ok(Opening::Run(run)) if run.program == "vi"
        ));
    }
}
