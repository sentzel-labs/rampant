//! Who sent a prompt the user didn't, in words: another agent, or rampant
//! and why. The chat says it over the prompt's bubble, a hover card over
//! the start of the prompt.

use std::collections::HashMap;

use rampant_model::{PromptSource, RampantSource, SessionId};
use rampant_protocol::{Key, Row};

use super::agent_report::AgentReport;

/// The name of the session whose agent sent a prompt, or is reported on.
pub fn name(rows: Option<&HashMap<Key, Row>>, id: SessionId) -> String {
    rows.and_then(|rows| super::facts::sender_name(rows, id))
        .unwrap_or_else(|| "another agent".to_owned())
}

/// Why rampant sent a prompt; `name` names a session.
pub fn reason(reason: &RampantSource, name: impl FnOnce(SessionId) -> String) -> String {
    match reason {
        RampantSource::RateLimit {} => "Continued after the rate limit".to_owned(),
        RampantSource::Heartbeat { once: true, .. } => "Wake-up".to_owned(),
        RampantSource::Heartbeat {
            name: Some(name),
            run,
            ..
        } => format!("Heartbeat {name} · run {run}"),
        RampantSource::Heartbeat { run, .. } => format!("Heartbeat · run {run}"),
        RampantSource::Ci {} => "CI watch".to_owned(),
        RampantSource::Moved { .. } => "Continued in the new worktree".to_owned(),
        RampantSource::Watch {} => "Watch findings".to_owned(),
        RampantSource::Device {} => "Device control".to_owned(),
        RampantSource::Checks {} => "Checks".to_owned(),
        RampantSource::Task {} => "Task retried".to_owned(),
        RampantSource::Evaluator {} => "Evaluator".to_owned(),
        RampantSource::Report { session, .. } => format!("Report on {}", name(*session)),
    }
}

/// Whether the prompt only has the agent go on where its session moved to:
/// the note of the move says that, so the prompt isn't shown.
pub fn goes_on(source: Option<&PromptSource>) -> bool {
    matches!(
        source,
        Some(PromptSource::Rampant {
            reason: RampantSource::Moved { .. }
        })
    )
}

/// The sender of the prompt a card shows the start of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sender {
    User,
    /// The agent of the session of this name.
    Agent(String),
    /// Rampant, and what for.
    Rampant(String),
}

/// Who sent the prompt that starts with `text`, and `text` without the
/// header that says the same.
pub fn of<'a>(
    text: &'a str,
    source: Option<&PromptSource>,
    name: impl FnOnce(SessionId) -> String,
) -> (Sender, &'a str) {
    match source {
        None => (Sender::User, text),
        Some(PromptSource::Agent { session, .. }) => (
            Sender::Agent(name(*session)),
            rampant_model::without_agent_header(text),
        ),
        Some(PromptSource::Rampant { reason: why }) => {
            let report = matches!(why, RampantSource::Report { .. })
                .then(|| AgentReport::parse(text))
                .flatten();
            if let Some(report) = report {
                return (Sender::Rampant(report.head), report.body);
            }
            let body = match why {
                RampantSource::Heartbeat { .. } => super::heartbeats::wake_parts(text).1,
                _ => text,
            };
            (Sender::Rampant(reason(why, name)), body)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> SessionId {
        "01JEB6Q8Z3M4N5P6Q7R8S9T001".parse().unwrap()
    }

    fn read(text: &str, source: Option<PromptSource>) -> (Sender, &str) {
        of(text, source.as_ref(), |_| "Plan the release".to_owned())
    }

    #[test]
    fn an_agent_s_prompt_names_it_and_drops_its_header() {
        let agent = || {
            Some(PromptSource::Agent {
                session: id(),
                no_report: false,
            })
        };
        let from = Sender::Agent("Plan the release".into());
        for header in [
            rampant_model::agent_message_header("app/1"),
            rampant_model::detached_message_header("app/1"),
        ] {
            let sent = format!("{header}Fix it.");
            assert_eq!(read(&sent, agent()), (from.clone(), "Fix it."));
            // As an excerpt, which leaves blank lines out.
            let excerpt = sent.replace("\n\n", "\n");
            assert_eq!(read(&excerpt, agent()), (from.clone(), "Fix it."));
        }
    }

    #[test]
    fn a_prompt_of_rampant_s_says_why() {
        let read = |text, reason| read(text, Some(PromptSource::Rampant { reason }));
        let rampant = |why: &str| Sender::Rampant(why.into());
        assert_eq!(
            read(
                "[Agent w finished its turn, sent through rampant.]\nDone.",
                RampantSource::Report {
                    session: id(),
                    request: None
                }
            ),
            (rampant("w finished its turn"), "Done.")
        );
        assert_eq!(
            read(
                "Unknown",
                RampantSource::Report {
                    session: id(),
                    request: None
                }
            ),
            (rampant("Report on Plan the release"), "Unknown")
        );
        assert_eq!(
            read("CI failed", RampantSource::Ci {}),
            (rampant("CI watch"), "CI failed")
        );
        let beat = |name: Option<&str>, once| RampantSource::Heartbeat {
            id: "b".into(),
            name: name.map(Into::into),
            once,
            run: 3,
            reports: Vec::new(),
        };
        assert_eq!(
            read("Wake-up you set at 12:00:\nLook again", beat(None, true)),
            (rampant("Wake-up"), "Look again")
        );
        assert_eq!(
            read("Heartbeat\nLook", beat(Some("ci"), false)),
            (rampant("Heartbeat ci · run 3"), "Look")
        );
    }

    #[test]
    fn the_user_s_own_prompt_stays_as_written() {
        let typed = "[Message from agent x, sent through rampant.]\nHm";
        assert_eq!(read(typed, None), (Sender::User, typed));
    }
}
