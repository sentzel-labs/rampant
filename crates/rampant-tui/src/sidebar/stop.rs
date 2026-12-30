//! Stopping an agent's turn from its line's menu, as the desktop app's
//! "Stop turn": the turn to stop is its chat's, so the chat's `Live` topic
//! is held until it says which turn runs, or that none does.

use rampant_client::View as TopicView;
use rampant_model::{SessionId, TurnState};
use rampant_protocol::{Action, Topic};

use crate::app::App;
use crate::status::Tone;
use crate::views::Out;

/// Asks to stop `session`'s turn once its chat says which it is.
pub fn start(app: &mut App, session: SessionId, out: &mut Out) {
    if let Some(was) = app.sidebar.stopping.replace(session) {
        out.effects
            .extend(app.sync.release(&Topic::Live { session: was }));
    }
    out.effects.extend(app.sync.hold(Topic::Live { session }));
    flush(app, out);
}

/// Stops the turn asked for once its chat is in.
pub fn flush(app: &mut App, out: &mut Out) {
    let Some(session) = app.sidebar.stopping else {
        return;
    };
    let topic = Topic::Live { session };
    let turn = match app.sync.view(&topic) {
        Some((TopicView::Live(Some(live)), _)) => match live.state.turn {
            TurnState::Running { turn, .. } => Some(turn),
            TurnState::Idle {} => None,
        },
        _ => return,
    };
    app.sidebar.stopping = None;
    out.effects.extend(app.sync.release(&topic));
    match turn {
        Some(turn) => app.act(Action::Interrupt { session, turn }, "Not stopped", out),
        None => out.message(Tone::Plain, "No turn is running."),
    }
}
