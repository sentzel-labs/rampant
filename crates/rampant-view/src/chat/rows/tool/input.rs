//! A tool call's input as its card shows it: the questions of a question
//! tool, an unknown tool's fields, or its JSON.

use rampant_model::{ItemBody, ToolKind};

/// Claude's tool that loads the tools it holds back, by a `query` of
/// `select:Name` or keywords.
pub const TOOL_SEARCH: &str = "ToolSearch";

/// Each question of a question tool as its card shows it: the question,
/// numbered when there are several, and its options on a line, empty if
/// it has none.
pub fn question_lines(questions: &[ToolQuestion]) -> impl Iterator<Item = (String, String)> + '_ {
    let numbered = questions.len() > 1;
    questions.iter().enumerate().map(move |(i, q)| {
        let text = match numbered {
            true => format!("{}. {}", i + 1, q.text),
            false => q.text.clone(),
        };
        let mut options = q.options.join(" · ");
        if q.multi {
            options = match options.is_empty() {
                true => "Pick any".to_owned(),
                false => format!("{options} · pick any"),
            };
        }
        (text, options)
    })
}

/// One question a question tool asks: its text, its options' labels and
/// whether it takes any number of them.
pub struct ToolQuestion {
    pub text: String,
    options: Vec<String>,
    multi: bool,
}

/// The questions of a question tool's input, `{"questions": [{"question",
/// "options", …}]}`, its options labels or `{"label"}`s (agy's
/// `ask_question`, Claude's `AskUserQuestion`); `None` for other input,
/// including input with more than its questions.
/// Whether `body` is a call asking the user questions, still waiting
/// on the answer.
pub fn asks(body: &ItemBody) -> bool {
    matches!(
        body,
        ItemBody::ToolCall { input, result: None, .. } if tool_questions(input).is_some()
    )
}

pub fn tool_questions(input: &serde_json::Value) -> Option<Vec<ToolQuestion>> {
    let input = input.as_object().filter(|o| o.len() == 1)?;
    let questions = input.get("questions")?.as_array()?;
    let questions = questions
        .iter()
        .map(|q| {
            Some(ToolQuestion {
                text: q.get("question")?.as_str()?.to_owned(),
                options: q
                    .get("options")
                    .and_then(|o| o.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|o| o.as_str().or_else(|| o.get("label")?.as_str()))
                    .map(str::to_owned)
                    .collect(),
                multi: ["is_multi_select", "multiSelect"]
                    .iter()
                    .any(|k| q.get(k).and_then(|v| v.as_bool()) == Some(true)),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!questions.is_empty()).then_some(questions)
}

/// A one-line summary of questions: the question, or how many there are
/// and the first.
pub fn questions_summary<'a>(questions: impl IntoIterator<Item = &'a str>) -> String {
    let questions: Vec<&str> = questions.into_iter().collect();
    match questions.as_slice() {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first, ..] => format!("{} questions · {first}", questions.len()),
    }
}

/// Whether an open card shows a call's input in a well of its own, rather
/// than its header saying all of it.
pub fn input_well_shown(tool: ToolKind, name: &str, input: &serde_json::Value) -> bool {
    let told = matches!(
        tool,
        ToolKind::Bash
            | ToolKind::Read
            | ToolKind::Glob
            | ToolKind::Grep
            | ToolKind::WebFetch
            | ToolKind::WebSearch
    );
    // A tool search's header says what it looked for.
    !told && name != TOOL_SEARCH && !no_input(input)
}

/// Whether a call has no input to show: none has streamed in yet, or it
/// takes none.
pub fn no_input(input: &serde_json::Value) -> bool {
    match input {
        serde_json::Value::Null => true,
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// An MCP call's or another unknown tool's input as its card lists it:
/// each argument's key and value, a string as it is, lines and all, and
/// anything else as JSON on a line. `None` for input that isn't an object
/// with keys.
pub fn input_fields(input: &serde_json::Value) -> Option<Vec<(String, String)>> {
    fields_with(input, |key, value| {
        Some((
            key.to_owned(),
            field_value(value, |s| s.trim_end().to_owned()),
        ))
    })
}

pub fn fields_with(
    input: &serde_json::Value,
    mut field: impl FnMut(&str, &serde_json::Value) -> Option<(String, String)>,
) -> Option<Vec<(String, String)>> {
    let map = input.as_object().filter(|m| !m.is_empty())?;
    Some(
        map.iter()
            .filter_map(|(key, value)| field(key, value))
            .collect(),
    )
}

pub fn field_value(value: &serde_json::Value, string: impl FnOnce(&str) -> String) -> String {
    match value {
        serde_json::Value::String(s) => string(s),
        value => value.to_string(),
    }
}

/// A tool call's input as its card shows it.
pub fn input_json(input: &serde_json::Value) -> String {
    serde_json::to_string_pretty(input).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A question tool's questions, for agy's options as labels and
    /// Claude's as objects.
    #[test]
    fn a_question_tool_lists_its_questions_and_options() {
        let agy = serde_json::json!({"questions": [
            {"is_multi_select": false, "options": ["Red", "Blue"], "question": "Red or blue?"},
            {"is_multi_select": true, "options": ["Cats", "Dogs"], "question": "Which pets?"},
        ]});
        let questions = tool_questions(&agy).unwrap();
        assert_eq!(questions[1].options, ["Cats", "Dogs"]);
        assert!(questions[1].multi);
        let claude = serde_json::json!({"questions": [{"question": "Ship it?",
            "header": "Ship", "multiSelect": false,
            "options": [{"label": "Yes", "description": "now"}, {"label": "No"}]}]});
        assert_eq!(tool_questions(&claude).unwrap()[0].options, ["Yes", "No"]);
        assert!(tool_questions(&serde_json::json!({"questions": "none"})).is_none());
        let more = serde_json::json!({"questions": [{"question": "Ship?"}], "publish": true});
        assert!(tool_questions(&more).is_none());
    }
}
