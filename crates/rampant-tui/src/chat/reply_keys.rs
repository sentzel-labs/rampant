//! The approve and deny commands from anywhere, as the desktop's: where
//! no chat has the keyboard (a terminal pane has it, say), they answer the
//! approval of the one agent in view that waits for one. Several waiting
//! ask for one to be picked first.

use std::time::Instant;

use rampant_keymap::Cmd;

use crate::app::App;
use crate::status::Tone;
use crate::views::{Out, View};

/// Answers the approval `cmd` names in the one chat in view that waits for
/// it, or says why it can't.
pub fn run(app: &mut App, cmd: Cmd, out: &mut Out) {
    let now = Instant::now();
    let in_panes = app.shown_window().is_some();
    let mut panes = std::mem::take(&mut app.panes);
    let mut main = std::mem::replace(&mut app.main, Box::new(crate::views::Home));
    {
        let ctx = app.ctx(true, now);
        let mut shown: Vec<&mut Box<dyn View>> = match in_panes {
            true => panes.views_mut().collect(),
            false => vec![&mut main],
        };
        shown.retain(|v| v.approval_waits(&ctx));
        match shown.as_mut_slice() {
            [] => out.message(Tone::Plain, "No agent in view is waiting for approval."),
            [view] => {
                view.command(&ctx, cmd, out);
            }
            _ => out.message(
                Tone::Plain,
                "Several agents in view are waiting for approval. Select one first.",
            ),
        }
    }
    app.main = main;
    app.panes = panes;
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rampant_client::{Event as SyncEvent, TopicHandle};
    use rampant_keymap::Cmd;
    use rampant_protocol::{Action, ServerMsg, SessionStatus, SubId, Topic, TopicSnapshot};

    use crate::app::{App, Effect};
    use crate::chat::tests::{bash, live, request, running};
    use crate::event::Event;
    use crate::testing::{layout_rows, session, sid};
    use crate::views::{Out, Ui};

    /// Two agents side by side, the right one's pane selected.
    fn split() -> App {
        let mut rows = crate::app::tests::rows();
        rows.push(session(
            3,
            Some(("p1", "/a")),
            "review",
            SessionStatus::Idle {},
        ));
        crate::app::tests::connected_with(rows, layout_rows("p1", "/a", 1, Some(3)))
    }

    fn serve(app: &mut App, n: u8, snapshot: rampant_protocol::LiveSnapshot, now: Instant) {
        let topic = Topic::Live { session: sid(n) };
        let handle = TopicHandle(40 + u32::from(n));
        app.subscribed(topic, handle);
        let sub = SubId(40 + u32::from(n));
        for event in [
            SyncEvent::Resubscribed { handle, sub },
            SyncEvent::Topic {
                handle,
                msg: ServerMsg::Snapshot {
                    sub,
                    seq: 0,
                    body: TopicSnapshot::Live {
                        live: Box::new(snapshot),
                    },
                },
            },
        ] {
            app.update(Event::Sync(event), now);
        }
        app.flush(now);
    }

    fn said(out: &Out) -> Vec<String> {
        (out.ui.iter())
            .filter_map(|u| match u {
                Ui::Message(_, text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_keys_answer_the_one_agent_in_view_that_waits() {
        let mut app = split();
        let mut out = Out::default();
        super::run(&mut app, Cmd::ApproveRequest, &mut out);
        assert_eq!(said(&out), ["No agent in view is waiting for approval."]);
        // The left pane's agent asks; the right one has the keyboard.
        let mut asks = running(live());
        asks.state.open_requests.push(request("r1", bash("ls")));
        serve(&mut app, 1, asks, Instant::now());
        crate::screen(&app, 120, 30);
        std::thread::sleep(crate::chat::dock::SETTLE + Duration::from_millis(50));
        let mut out = Out::default();
        super::run(&mut app, Cmd::ApproveRequest, &mut out);
        let answered = (out.effects.iter()).any(|e| {
            matches!(e, Effect::Act { action: Action::Approve { session, .. }, .. }
                if *session == sid(1))
        });
        assert!(answered, "{:?} {:?}", said(&out), out.effects);
    }
}
