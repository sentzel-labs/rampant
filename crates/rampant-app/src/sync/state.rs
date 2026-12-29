//! [`rampant_client::sync::state`], under the app's path, with the tests of
//! how the app reads it.

pub use rampant_client::sync::state::*;

#[cfg(test)]
pub(crate) mod tests {
    use rampant_client::{ConnState, Event, Incompatible};
    use rampant_protocol::{DaemonPhase, Refusal};

    use super::*;

    pub(crate) fn welcome(phase: DaemonPhase) -> Event {
        Event::Welcome {
            instance: "01JEB6Q8Z3M4N5P6Q7R8S9T0VW".parse().unwrap(),
            build_id: "b".into(),
            build_seq: 1,
            projection_epoch: 1,
            phase,
            store_id: String::new(),
        }
    }

    #[test]
    fn a_lost_server_stays_offline_through_automatic_attempts() {
        use crate::hosts::HostStatus;
        let status = |state: &SyncState| HostStatus::from_state(state);
        let connecting = Event::State(ConnState::Connecting);
        let negotiating = Event::State(ConnState::Negotiating);
        let gone = Event::State(ConnState::Disconnected);

        let mut state = SyncState::default();
        state.apply(connecting.clone());
        assert_eq!(status(&state), HostStatus::Connecting, "the first attempt");
        for _ in 0..2 {
            state.apply(Event::ConnectFailed("refused".into()));
            for event in [&gone, &connecting, &negotiating] {
                state.apply(event.clone());
                assert_eq!(status(&state), HostStatus::Unavailable);
            }
        }
        state.clear_error();
        assert_eq!(status(&state), HostStatus::Synchronizing, "a retry");

        state.apply(welcome(DaemonPhase::Ready {}));
        state.apply(Event::State(ConnState::Ready));
        assert_eq!(status(&state), HostStatus::Ready);
        // A connection that just ends has no error.
        for event in [&gone, &connecting] {
            state.apply(event.clone());
            assert_eq!(status(&state), HostStatus::Unavailable);
        }
    }

    #[test]
    fn a_server_in_use_is_never_offline() {
        use crate::hosts::HostStatus;
        let mut state = SyncState::default();
        for _ in 0..2 {
            for event in [
                Event::State(ConnState::Connecting),
                Event::State(ConnState::Negotiating),
                Event::Locked,
                Event::State(ConnState::Disconnected),
            ] {
                state.apply(event);
                assert!(matches!(
                    HostStatus::from_state(&state),
                    HostStatus::Connecting | HostStatus::Synchronizing
                ));
            }
        }
        let refused = Incompatible::Refused(Refusal::UiLocked {});
        state.apply(Event::State(ConnState::Incompatible(refused)));
        assert_eq!(HostStatus::from_state(&state), HostStatus::InUse);
    }
}
