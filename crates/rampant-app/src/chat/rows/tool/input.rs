use super::*;

pub(in crate::chat::rows) use rampant_view::chat::rows::tool::input::{
    ToolQuestion, asks, input_well_shown, no_input, question_lines, questions_summary,
    tool_questions,
};
pub(in crate::chat) use rampant_view::chat::rows::tool::input::{
    field_value, fields_with, input_fields, input_json,
};

/// A question tool's questions, numbered when there are several, each
/// with its options.
/// Each question and each line of options is a paragraph of `select`'s
/// body, two per question from its key on.
pub(in crate::chat::rows) fn questions_list(questions: &[ToolQuestion], select: &Select) -> Div {
    let at = |n: usize| Select {
        key: (select.key.0, select.key.1 + n),
        ..select.clone()
    };
    div()
        .flex()
        .flex_col()
        .gap(style::space::S6)
        .ty(style::ty::LABEL)
        .children(
            question_lines(questions)
                .enumerate()
                .map(|(i, (text, options))| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_color(style::soft())
                                .child(plain(text).selectable(Some(at(2 * i)))),
                        )
                        .when(!options.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_color(style::muted())
                                    .child(plain(options).selectable(Some(at(2 * i + 1)))),
                            )
                        })
                }),
        )
}

/// [`input_fields`] as a list, each key over its value, selectable as
/// paragraphs from `select`'s on, two to a field.
pub(in crate::chat) fn fields_list(fields: &[(String, String)], select: &Select) -> Div {
    let at = |n: usize| Select {
        key: (select.key.0, select.key.1 + n),
        ..select.clone()
    };
    div()
        .flex()
        .flex_col()
        .gap(style::space::S6)
        .children(fields.iter().enumerate().map(|(i, (key, value))| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .ty(style::ty::CAPTION)
                        .text_color(style::faint())
                        .child(plain(key.clone()).selectable(Some(at(2 * i)))),
                )
                .child(pre(value.clone(), at(2 * i + 1)).text_color(style::soft()))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A question tool's header names its questions rather than showing
    /// its input, for agy's options as labels and Claude's as objects.
    #[test]
    fn a_question_tool_is_summarised_by_its_questions() {
        let agy = serde_json::json!({"questions": [
            {"is_multi_select": false, "options": ["Red", "Blue"], "question": "Red or blue?"},
            {"is_multi_select": true, "options": ["Cats", "Dogs"], "question": "Which pets?"},
        ]});
        assert_eq!(
            tool_arg(ToolKind::Other, &agy, &[]),
            "2 questions · Red or blue?"
        );
        let claude = serde_json::json!({"questions": [{"question": "Ship it?",
            "header": "Ship", "multiSelect": false,
            "options": [{"label": "Yes", "description": "now"}, {"label": "No"}]}]});
        assert_eq!(tool_arg(ToolKind::Other, &claude, &[]), "Ship it?");
        // Anything else shows as its other tools' input does.
        let other = serde_json::json!({"questions": "none"});
        assert_eq!(tool_arg(ToolKind::Other, &other, &[]), "none");
        let more = serde_json::json!({"questions": [{"question": "Ship?"}], "publish": true});
        assert_eq!(tool_arg(ToolKind::Other, &more, &[]), more.to_string());
        let search = serde_json::json!({"query": "select:AskUserQuestion", "max_results": 1});
        assert_eq!(tool_arg(ToolKind::Other, &search, &[]), "AskUserQuestion");
    }
}
