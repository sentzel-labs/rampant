//! The answers being written in a chat's dock, none of them sent: kept as
//! the chat goes, for its session's next chat, here or after a restart
//! ([`crate::kept`]). Private forms and secrets are never kept.

use rampant_model::RequestId;
use serde::{Deserialize, Serialize};

use super::field::Field;
use super::{Dock, Form, Typing};

/// The field that had the keys, and what it held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeptTyping {
    Feedback(RequestId),
    Own(RequestId, usize),
    Async(String),
}

/// Answers to a session's open requests and questions, none of them sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptAnswers {
    picks: Vec<(RequestId, Vec<Vec<String>>)>,
    /// Each form's open question and own answers.
    forms: Vec<(RequestId, Option<usize>, Vec<String>)>,
    typing: Option<(KeptTyping, String)>,
}

impl KeptAnswers {
    /// Feedback being written to request `n` of run 1, for tests.
    #[cfg(test)]
    pub fn with_feedback(n: &str, text: &str) -> Self {
        let id = RequestId {
            run: rampant_model::RunSeq(1),
            provider: n.into(),
        };
        Self {
            typing: Some((KeptTyping::Feedback(id), text.into())),
            ..Self::default()
        }
    }
}

impl Dock {
    /// The answers being written, if there are any.
    pub fn kept(&self) -> Option<KeptAnswers> {
        let mut picks: Vec<_> = (self.picks.iter())
            .filter(|(_, p)| p.iter().any(|p| !p.is_empty()))
            .map(|(id, p)| (id.clone(), p.clone()))
            .collect();
        picks.sort_by(|a, b| a.0.cmp(&b.0));
        let mut forms: Vec<_> = (self.forms.iter())
            .filter(|(_, f)| f.open.is_some() || f.own.iter().any(|o| !o.trim().is_empty()))
            .map(|(id, f)| (id.clone(), f.open, f.own.clone()))
            .collect();
        forms.sort_by(|a, b| a.0.cmp(&b.0));
        let typing = match &self.typing {
            Some(Typing::Feedback(r)) => Some(KeptTyping::Feedback(r.clone())),
            Some(Typing::Own(r, qi)) => Some(KeptTyping::Own(r.clone(), *qi)),
            Some(Typing::Async(q)) => Some(KeptTyping::Async(q.clone())),
            Some(Typing::Input(..) | Typing::Secret) | None => None,
        }
        .map(|t| (t, self.field.text.clone()));
        let kept = KeptAnswers {
            picks,
            forms,
            typing,
        };
        (kept != KeptAnswers::default()).then_some(kept)
    }

    /// Takes up what [`Self::kept`] gave in an earlier chat. Those of
    /// requests no longer open go at the next [`Dock::sync`].
    pub fn take_up(&mut self, kept: KeptAnswers) {
        for (id, picks) in kept.picks {
            self.picks.insert(id, picks);
        }
        for (id, open, own) in kept.forms {
            self.forms.insert(id, Form { open, own });
        }
        if let Some((typing, text)) = kept.typing {
            self.typing = Some(match typing {
                KeptTyping::Feedback(r) => Typing::Feedback(r),
                KeptTyping::Own(r, qi) => Typing::Own(r, qi),
                KeptTyping::Async(q) => Typing::Async(q),
            });
            self.field = Field::new(&text);
        }
    }
}
