//! What the TUI knows of rampantd: [`SyncState`] (the connection's status
//! and the topic views) and which topics are held, by whom.
//!
//! Topics are held by count: the app holds [`APP_TOPICS`] for as long as
//! it runs, and each main-pane view the topics its
//! [`View::topics`](crate::views::View::topics) names while it is open.
//! The first hold asks the runtime to subscribe ([`Effect::Subscribe`]),
//! which hands the handle back through [`Sync::subscribed`]; the last
//! release asks it to unsubscribe. No I/O happens here.

use std::collections::HashMap;

use rampant_client::sync::state::{Changes, SyncState};
use rampant_client::{Desync, Event, TopicHandle, View, WorkspaceView};
use rampant_protocol::{Key, Row, Topic};

use crate::app::Effect;

/// What the whole window is drawn from, held from the start: the sidebar's
/// rows and the workspace (the sidebar's projects, the active profile and
/// the config, keys and theme included).
pub const APP_TOPICS: [Topic; 2] = [Topic::Index {}, Topic::Workspace {}];

#[derive(Debug, Default)]
pub struct Sync {
    state: SyncState,
    held: HashMap<Topic, Held>,
}

#[derive(Debug, Default)]
struct Held {
    holders: usize,
    /// `None` until the runtime subscribed it.
    handle: Option<TopicHandle>,
}

impl Sync {
    pub fn state(&self) -> &SyncState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut SyncState {
        &mut self.state
    }

    /// Holds `topic`; the first hold subscribes it.
    pub fn hold(&mut self, topic: Topic) -> Option<Effect> {
        let held = self.held.entry(topic.clone()).or_default();
        held.holders += 1;
        (held.holders == 1).then_some(Effect::Subscribe(topic))
    }

    /// Lets go of `topic`; the last release unsubscribes it.
    pub fn release(&mut self, topic: &Topic) -> Option<Effect> {
        let held = self.held.get_mut(topic)?;
        held.holders = held.holders.saturating_sub(1);
        if held.holders > 0 {
            return None;
        }
        let handle = self.held.remove(topic)?.handle;
        if let Some(handle) = handle {
            self.state.store_mut().untrack(handle);
        }
        handle.map(Effect::Unsubscribe)
    }

    /// The runtime subscribed `topic` under `handle`: its events apply from
    /// now on. A topic let go of meanwhile is unsubscribed again.
    pub fn subscribed(&mut self, topic: Topic, handle: TopicHandle) -> Option<Effect> {
        match self.held.get_mut(&topic) {
            Some(held) => {
                held.handle = Some(handle);
                self.state.store_mut().track(handle, topic);
                None
            }
            None => Some(Effect::Unsubscribe(handle)),
        }
    }

    pub fn handle(&self, topic: &Topic) -> Option<TopicHandle> {
        self.held.get(topic)?.handle
    }

    /// The topic `handle` is of, if it is held.
    pub fn topic_of(&self, handle: TopicHandle) -> Option<&Topic> {
        (self.held.iter())
            .find(|(_, h)| h.handle == Some(handle))
            .map(|(t, _)| t)
    }

    /// A held topic's view and whether it is live.
    pub fn view(&self, topic: &Topic) -> Option<(&View, bool)> {
        self.state.view(self.handle(topic)?)
    }

    /// The `Index`'s rows, once a snapshot came.
    pub fn index(&self) -> Option<&HashMap<Key, Row>> {
        match self.view(&Topic::Index {})? {
            (View::Index(rows), _) => Some(rows),
            _ => None,
        }
    }

    /// The `Workspace`, once a snapshot came.
    pub fn workspace(&self) -> Option<&WorkspaceView> {
        match self.view(&Topic::Workspace {})? {
            (View::Workspace(workspace), _) => Some(workspace),
            _ => None,
        }
    }

    /// Applies one of the client's events; a desync is for the runtime to
    /// resubscribe.
    pub fn apply(&mut self, event: Event) -> Option<Desync> {
        self.state.apply(event)
    }

    /// What changed since the last call, with each changed topic named.
    pub fn take_changes(&mut self) -> (Changes, Vec<Topic>) {
        let changes = self.state.take_changes();
        let topics = (changes.topics.keys())
            .filter_map(|h| self.topic_of(*h).cloned())
            .collect();
        (changes, topics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_hold_subscribes_and_the_last_release_unsubscribes() {
        let mut sync = Sync::default();
        let topic = Topic::Index {};
        assert_eq!(
            sync.hold(topic.clone()),
            Some(Effect::Subscribe(topic.clone()))
        );
        assert_eq!(sync.hold(topic.clone()), None);
        assert_eq!(sync.subscribed(topic.clone(), TopicHandle(7)), None);
        assert_eq!(sync.handle(&topic), Some(TopicHandle(7)));
        assert_eq!(sync.release(&topic), None);
        assert_eq!(
            sync.release(&topic),
            Some(Effect::Unsubscribe(TopicHandle(7)))
        );
        assert_eq!(sync.handle(&topic), None);
    }

    #[test]
    fn a_topic_let_go_before_it_was_subscribed_is_unsubscribed() {
        let mut sync = Sync::default();
        let topic = Topic::Workspace {};
        sync.hold(topic.clone());
        assert_eq!(sync.release(&topic), None);
        assert_eq!(
            sync.subscribed(topic, TopicHandle(3)),
            Some(Effect::Unsubscribe(TopicHandle(3)))
        );
    }
}
