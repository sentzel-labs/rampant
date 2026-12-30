//! Thoughts and subagent-managing calls as one line each.

/// The names of the subagents a call managing them is for.
pub fn agent_names(input: &serde_json::Value) -> Vec<String> {
    (input["names"].as_array().into_iter().flatten())
        .filter_map(|n| n.as_str())
        .map(str::to_owned)
        .collect()
}

/// What call `name` managing subagents does, by the names it gives them:
/// "Waiting for explore", "Closed docs", "Waited for 3 subagents".
pub fn agents_call(name: &str, input: &serde_json::Value, running: bool) -> String {
    let names = agent_names(input);
    let who = match names.as_slice() {
        [] => "subagents".to_owned(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        many => format!("{} subagents", many.len()),
    };
    let (doing, done) = match name {
        "wait" => ("Waiting for", "Waited for"),
        "send" => ("Sending input to", "Sent input to"),
        "close" => ("Closing", "Closed"),
        "resume" => ("Resuming", "Resumed"),
        "interrupt" => ("Interrupting", "Interrupted"),
        _ => ("Managing", "Managed"),
    };
    format!("{} {who}", if running { doing } else { done })
}

/// A thought as one line. A summary in sections that each open with a
/// bold title, as OpenAI models write them, shows its latest finished
/// title without its markers; other text shows its words.
pub fn thought_line(text: &str) -> String {
    if !text.trim_start().starts_with("**") {
        return text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    fn title(line: &str) -> Option<&str> {
        let inner = line.trim().strip_prefix("**")?.strip_suffix("**")?.trim();
        (!inner.is_empty() && !inner.contains("**")).then_some(inner)
    }
    // A title still streaming has no closing markers yet, so the one
    // before it shows until it closes.
    text.lines()
        .rev()
        .find_map(title)
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_titled_summary_shows_its_latest_title_as_its_line() {
        // OpenAI summaries: sections of a bold title, often alone.
        let titles = "**Reviewing alias mapping tests**\n\n**Running app clippy check**\n\n";
        assert_eq!(thought_line(titles), "Running app clippy check");
        let bodied =
            "**Checking tests**\n\nThe tests cover\nboth cases.\n\n**Running  checks**\n\nNext.";
        assert_eq!(thought_line(bodied), "Running checks");
        // A title still streaming leaves the one before it.
        assert_eq!(
            thought_line(&format!("{titles}**Running app pa")),
            "Running app clippy check"
        );
        assert_eq!(thought_line("**Runn"), "");
        // Other thinking reads as its words.
        assert_eq!(
            thought_line("I should **check**\n\nthe tests"),
            "I should **check** the tests"
        );
    }
}
