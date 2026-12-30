//! What an open tool card is made of, as paragraphs of its row's selection:
//! the one enumeration drawing the card and searching it both go by, so the
//! keys they number its text with can't drift apart.

use super::*;

pub(in crate::chat::rows) use rampant_view::chat::rows::tool::card::{
    CardBody, CardHeader, InputWell, card_paragraphs, header_shows,
};

impl ChatView {
    /// The text of `edit`'s card header.
    pub(in crate::chat::rows) fn card_header(
        &self,
        edit: &Edit,
        name: &str,
        patch: Option<&Patch>,
        state: ToolState,
        under_run: bool,
        open: bool,
    ) -> CardHeader {
        let (shows_name, shows_arg) = header_shows(edit.tool, under_run, open, patch.is_some());
        let title = shows_name.then(|| match patch {
            Some(patch) => patch.summary(state),
            None => tool_call_title(edit.tool, name),
        });
        let arg = shows_arg.then(|| tool_arg(edit.tool, edit.input, &self.dirs()));
        CardHeader { title, arg }
    }

    /// What `edit`'s open card shows below its header.
    pub(in crate::chat::rows) fn card_body(
        &mut self,
        edit: &Edit,
        name: &str,
        patch: Option<&Patch>,
        state: ToolState,
        live: Option<&str>,
    ) -> CardBody {
        let (tool, input) = (edit.tool, edit.input);
        let dirs = self.dirs();
        // An edit is drawn as a diff if it has one; one with nothing to
        // diff, as a notebook edit, shows its input and output instead.
        let diffed =
            matches!(tool, ToolKind::Edit | ToolKind::Write) && self.diffs.counts(edit).is_some();
        let input_well = if let Some(patch) = patch {
            Some(InputWell::Patch(patch.text(&dirs)))
        } else if diffed {
            Some(InputWell::Diff {
                rows: self.diffs.row_count(edit),
            })
        } else if tool == ToolKind::Bash {
            // The whole command, as the header only has its first line. A
            // command with nothing to open has no card, and no well.
            input
                .get("command")
                .and_then(|c| c.as_str())
                .filter(|command| opens(tool, state, edit.result) && !command.trim().is_empty())
                .map(|command| {
                    InputWell::Command(crate::paths::tilde_in(&shown_command(command, &dirs)))
                })
        } else if input_well_shown(tool, name, input)
            || (self.harness() == rampant_model::Harness::OpenCode
                && tool == ToolKind::Read
                && input["path"].is_string())
        {
            Some(match tool_questions(input) {
                Some(questions) => InputWell::Questions(questions),
                None => match input_fields(input) {
                    Some(fields) => InputWell::Fields(fields),
                    None => InputWell::Json(input_json(input)),
                },
            })
        } else {
            None
        };
        let output_at = 2 + input_well.as_ref().map_or(0, InputWell::keys);
        // A successful edit's diff is its result.
        let output = (!(diffed && state == ToolState::Done)).then(|| {
            let live = live.filter(|_| state == ToolState::Running);
            self.output_text(edit, live, patch)
        });
        CardBody {
            input: input_well,
            output_at,
            output,
        }
    }
}
