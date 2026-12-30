//! What a new agent's composer starts with, carried by the layout action
//! that opens it ([`crate::workspace::AgentIntent`]).

use std::rc::Rc;

use rampant_model::TerminalSource;
use rampant_protocol::{Harness, HistoryHit};

/// What a new chat is filled in with, such as to start on an issue or pull
/// request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefill {
    pub harness: Option<Harness>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub prompt: String,
    /// Starts in a new worktree, not where the session is.
    pub worktree: bool,
    /// The issue it is about, kept with a worktree made for it.
    pub issue: Option<Issue>,
    /// The pull request a new worktree checks out.
    pub pull: Option<Pull>,
    /// Sends the prompt at once.
    pub send: bool,
    /// Starts with the model and effort the user last picked, as a new chat
    /// does: an action configured for GitHub items starts with its own.
    pub last_picked: bool,
}

impl Prefill {
    /// What a chat started by `action` on GitHub's `item` is filled in
    /// with, as the desktop app's inbox fills it. Titles are other
    /// people's text, so the prompt never has them.
    pub fn github(
        item: &rampant_protocol::GithubItem,
        action: &rampant_model::config::GithubAction,
    ) -> Self {
        // The config checks a preset's model and effort as Claude's when
        // it names no harness.
        let chosen = action.model.is_some() || action.effort.is_some();
        Self {
            harness: (action.harness).or(chosen.then_some(Harness::Claude)),
            model: action.model.clone(),
            effort: action.effort.clone(),
            prompt: action.prompt_for(&item.url, item.number),
            worktree: !action.main,
            issue: (!item.pr).then(|| Issue {
                number: item.number,
                title: item.title.clone(),
            }),
            pull: (item.pr && !action.main).then(|| Pull {
                url: item.url.clone(),
                number: item.number,
                title: item.title.clone(),
            }),
            send: action.send,
            last_picked: false,
        }
    }

    /// Whether it chooses a model or an effort of its own.
    pub fn chooses(&self) -> bool {
        self.model.is_some() || self.effort.is_some()
    }
}

/// An issue to make a worktree for, whose branch is named after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
}

/// A pull request to check out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub url: String,
    pub number: u64,
    pub title: String,
}

/// Text selected in a terminal, on its way into a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedText {
    pub text: String,
    pub from: TerminalSource,
}

/// A message a search found, in the past session a chat runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundMessage {
    pub harness: Harness,
    pub native_id: String,
    pub message: i64,
    /// What matched in it, as written there: the most telling first.
    pub find: Vec<String>,
}

impl FoundMessage {
    /// The message `hit` was found by; `None` for a session found by its
    /// title, project or branch only.
    pub fn of(hit: &HistoryHit) -> Option<Rc<Self>> {
        let snippet = hit.snippet.as_ref()?;
        let message = snippet.message.filter(|_| !snippet.find.is_empty())?;
        Some(Rc::new(Self {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
            message,
            find: snippet.find.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(pr: bool) -> rampant_protocol::GithubItem {
        rampant_protocol::GithubItem {
            pr,
            number: 7,
            url: "https://github.com/o/r/pull/7".into(),
            title: "Fix it".into(),
            author: "someone".into(),
            created_ms: 0,
            draft: false,
            checks: None,
            involves: None,
            new: true,
        }
    }

    fn action(main: bool) -> rampant_model::config::GithubAction {
        rampant_model::config::GithubAction {
            name: "Review".into(),
            prompt: "Review {url}".into(),
            main,
            send: true,
            harness: None,
            model: Some("opus".into()),
            effort: None,
        }
    }

    #[test]
    fn a_pull_request_in_a_new_worktree_checks_it_out() {
        let prefill = Prefill::github(&item(true), &action(false));
        assert_eq!(prefill.prompt, "Review https://github.com/o/r/pull/7");
        assert_eq!(prefill.harness, Some(Harness::Claude));
        assert!(prefill.worktree && prefill.send && prefill.chooses());
        assert_eq!(prefill.pull.map(|p| p.number), Some(7));
        assert_eq!(prefill.issue, None);
    }

    #[test]
    fn an_issue_is_kept_with_its_worktree_and_the_main_checkout_checks_out_nothing() {
        let issue = Prefill::github(&item(false), &action(false));
        assert_eq!(
            issue.issue.map(|i| (i.number, i.title)),
            Some((7, "Fix it".into()))
        );
        let main = Prefill::github(&item(true), &action(true));
        assert!(!main.worktree);
        assert_eq!(main.pull, None);
    }
}
