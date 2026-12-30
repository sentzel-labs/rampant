//! Watches the chat's tests build, as the app's watch tests build them.

use rampant_model::{Harness, SessionId};
use rampant_protocol::{
    WatchId, WatchLifetime, WatchModel, WatchState, WatchSummary, WatchTrigger,
};

pub(crate) fn summary(id: &str, state: WatchState) -> WatchSummary {
    WatchSummary {
        id: WatchId(id.into()),
        session: chat_session(1),
        profile: "default".into(),
        title: format!("Crash reports {id}"),
        state,
        trigger: WatchTrigger::New {},
        lifetime: WatchLifetime::Ongoing {},
        repeat: rampant_protocol::Repeat::Every { every_ms: 900_000 },
        model: Some(WatchModel {
            harness: Harness::Claude,
            model: "haiku".into(),
        }),
        created_ms: 0,
        next_ms: None,
        last_attempt_ms: None,
        last_ok_ms: None,
        attempts: 0,
        failures: 0,
        max_runs: None,
        expires_ms: None,
        findings: 0,
        baselined: false,
    }
}

/// A session as the chat's own tests number them.
pub(crate) fn chat_session(n: u8) -> SessionId {
    format!("{:026}", n).parse().unwrap()
}
