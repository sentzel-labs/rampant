//! Back and forward through the chats and terminals shown, as the
//! desktop app's `navigate-back` and `navigate-forward` retrace them.
//!
//! Each [`App::show`](crate::app::App::show) of something other than what
//! the main area shows puts that on the way back and forgets the way
//! forward; going back or forward skips what is gone.

use rampant_view::workspace::Selection;

use crate::app::App;
use crate::status::Tone;
use crate::views::Out;

/// How many places back are remembered.
const KEPT: usize = 50;

#[derive(Debug, Default)]
pub struct Visits {
    back: Vec<Selection>,
    forward: Vec<Selection>,
    /// A step back or forward is showing its place, which isn't a visit.
    stepping: bool,
}

impl Visits {
    /// `from` was shown and `to` is about to be.
    pub fn visit(&mut self, from: Option<Selection>, to: Selection) {
        if self.stepping {
            return;
        }
        let Some(from) = from.filter(|f| *f != to) else {
            return;
        };
        if self.back.last() != Some(&from) {
            self.back.push(from);
        }
        if self.back.len() > KEPT {
            self.back.remove(0);
        }
        self.forward.clear();
    }
}

/// Shows the place before this one (`forward` false) or after it, saying
/// so where there is none.
pub fn step(app: &mut App, forward: bool, out: &mut Out) {
    let here = app.shown_selection();
    let to = loop {
        let visits = &mut app.shell.visits;
        let next = match forward {
            true => visits.forward.pop(),
            false => visits.back.pop(),
        };
        match next {
            None => {
                let say = match forward {
                    true => "Nothing to go forward to",
                    false => "Nothing to go back to",
                };
                return out.message(Tone::Plain, say);
            }
            Some(s) if Some(s) == here || !exists(app, s) => continue,
            Some(s) => break s,
        }
    };
    if let Some(here) = here {
        let visits = &mut app.shell.visits;
        match forward {
            true => visits.back.push(here),
            false => visits.forward.push(here),
        }
    }
    app.shell.visits.stepping = true;
    app.select_and_show(to, out);
    app.shell.visits.stepping = false;
}

fn exists(app: &App, selection: Selection) -> bool {
    match selection {
        Selection::Agent(id) => app.sidebar.model.agent(id).is_some(),
        Selection::Terminal(_) => app
            .sidebar
            .model
            .selected_worktree(Some(selection))
            .is_some(),
    }
}
