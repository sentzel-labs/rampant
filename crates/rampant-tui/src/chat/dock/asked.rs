//! Nonblocking (async) questions: an assistant message's questions that an
//! ordinary prompt answers. Which can still be answered follows from the
//! transcript, as the desktop's chat has it: a structured reply settles its
//! question, any other prompt moves the conversation on.

use std::collections::HashMap;

use rampant_client::TimelineView;
use rampant_model::async_questions::replies;
use rampant_model::{AsyncQuestion, ItemBody};

/// Where a question stands.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AsyncState {
    /// Waiting for an answer.
    Open,
    /// Answered, with the reply not yet in the transcript.
    Sending(String),
    /// The transcript shows the reply.
    Answered(String),
    /// A regular follow-up moved the conversation on first.
    Skipped,
}

/// The state of each question in `view`, given the prompts on their way
/// that the transcript doesn't show yet (`on_the_way`).
pub fn states(view: &TimelineView, on_the_way: &[String]) -> HashMap<String, AsyncState> {
    let pending: HashMap<String, String> = (on_the_way.iter())
        .filter_map(|t| replies(t))
        .flatten()
        .map(|r| (r.id, r.answer))
        .collect();
    let mut out = HashMap::new();
    let mut answered = HashMap::new();
    let mut moved_on = on_the_way.iter().any(|t| replies(t).is_none());
    for row in view.rows.values().rev() {
        match &row.item.body {
            ItemBody::UserMessage { text, .. } => match replies(text) {
                Some(batch) => {
                    for r in batch {
                        answered.entry(r.id).or_insert(r.answer);
                    }
                }
                None => moved_on = true,
            },
            ItemBody::AsyncQuestions { questions, .. } => {
                for q in questions {
                    let state = if let Some(a) = answered.get(&q.id) {
                        AsyncState::Answered(a.clone())
                    } else if let Some(a) = pending.get(&q.id) {
                        AsyncState::Sending(a.clone())
                    } else if moved_on {
                        AsyncState::Skipped
                    } else {
                        AsyncState::Open
                    };
                    out.entry(q.id.clone()).or_insert(state);
                }
            }
            _ => {}
        }
    }
    out
}

/// The question digit keys answer: the first open one of the newest
/// message that has one.
pub fn keyed(view: &TimelineView, states: &HashMap<String, AsyncState>) -> Option<AsyncQuestion> {
    view.rows
        .values()
        .rev()
        .find_map(|row| match &row.item.body {
            ItemBody::AsyncQuestions { questions, .. } => questions
                .iter()
                .find(|q| states.get(&q.id) == Some(&AsyncState::Open))
                .cloned(),
            _ => None,
        })
}
