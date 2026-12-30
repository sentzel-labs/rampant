//! What the dock does with a follow-up the composer sends while a request
//! waits ([`crate::chat::follow_up`]): says what sending would do to the
//! request, and answers a question in the user's own words.

use rampant_model::{OpenRequest, Request, RequestId};

use super::{Data, Dock, pick_target};
use crate::views::Out;

/// What sending the composer's text does to the request it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Does {
    /// Answers question `qi` of the request in the user's own words.
    Answer { qi: usize, typed: bool },
    /// Turns it down. With `reason` the text goes with the denial, else it
    /// goes as a prompt after it.
    Deny { plan: bool, reason: bool },
}

impl Does {
    /// What the send key does, in the composer's footer.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Answer { .. } => "answer",
            // As the plan's card says it.
            Self::Deny { plan: true, .. } => "keep planning",
            Self::Deny { .. } => "deny",
        }
    }

    /// The empty composer's text.
    pub fn placeholder(&self) -> &'static str {
        match self {
            Self::Answer { typed: true, .. } => "Type your answer",
            Self::Answer { .. } => "Type your own answer",
            Self::Deny { plan: true, .. } => "Say what to change in the plan",
            Self::Deny { reason: true, .. } => "Deny and say what to do instead",
            Self::Deny { .. } => "Deny, then say what to do instead",
        }
    }
}

/// The request a follow-up begun now is for: the first question, else the
/// first approval that keeps the agent itself waiting.
pub fn wanted<'a>(data: &Data<'a>) -> Option<&'a OpenRequest> {
    let state = &data.live?.state;
    super::key_target(&state.open_requests).or_else(|| {
        (state.open_requests.iter())
            .find(|r| matches!(r.req, Request::Approval { .. }) && state.blocks_agent(&r.req))
    })
}

impl Dock {
    /// What sending the composer's text does to `request`, if it is open
    /// and can be answered so; `attached` if the draft has attachments,
    /// which a denial's reason can't carry.
    pub fn on_send(&self, data: &Data, request: &RequestId, attached: bool) -> Option<Does> {
        let open = Self::open(data).iter().find(|r| r.id == *request)?;
        // Nothing is sent beside a request Rampant can't show.
        if Self::unsupported(data) || self.answer_taken(data, request) || !data.can_act {
            return None;
        }
        let state = &data.live?.state;
        match &open.req {
            Request::Question { questions }
                if questions.len() == 1 && !Self::is_form(data, questions) =>
            {
                let qi = pick_target(questions, self.picks.get(request), self.forms.get(request));
                let q = questions.get(qi)?;
                Some(match data.harness.takes_own_answer(q) {
                    true => Does::Answer {
                        qi,
                        typed: q.options.is_empty(),
                    },
                    false => Does::Deny {
                        plan: false,
                        reason: false,
                    },
                })
            }
            Request::Approval { .. } if state.blocks_agent(&open.req) => Some(Does::Deny {
                plan: Self::is_plan(data, open),
                reason: Self::is_claude(data) && !attached,
            }),
            _ => None,
        }
    }

    /// Answers question `qi` of `request` with `text`, as its own answer
    /// typed on the card would.
    pub fn answer_own(
        &mut self,
        data: &Data,
        request: &RequestId,
        qi: usize,
        text: String,
        out: &mut Out,
    ) {
        let form = self.forms.entry(request.clone()).or_default();
        if form.own.len() <= qi {
            form.own.resize(qi + 1, String::new());
        }
        form.own[qi] = text;
        form.open = None;
        if let Some(questions) = self.can_pick(data, request) {
            // An own answer replaces a single choice's pick.
            if !questions[qi].multi_select
                && let Some(p) = self.picks.get_mut(request).and_then(|p| p.get_mut(qi))
            {
                p.clear();
            }
            self.advance(data, request, &questions, out);
        }
    }
}
