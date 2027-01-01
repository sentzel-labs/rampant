//! The agent's goal over the composer, as the desktop's strip: while it
//! has one not yet met, what it stands at, its objective and what it has
//! spent. The chat's controls (`m`) set, pause, resume and clear it.

use rampant_model::{Goal, GoalStatus, TurnState};
use rampant_view::chat::goal::{label, preview, spent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::Data;
use crate::style::Styles;

/// The goal the banner shows: one not yet met.
pub fn shown<'a>(data: &Data<'a>) -> Option<&'a Goal> {
    let goal = data.live?.state.goal.as_ref()?;
    (goal.status != GoalStatus::Complete).then_some(goal)
}

/// Draws the banner in `area`'s first row.
pub fn render(data: &Data, styles: &Styles, area: Rect, buf: &mut Buffer) {
    let Some(goal) = shown(data) else {
        return;
    };
    let working = data
        .live
        .is_some_and(|l| matches!(l.state.turn, TurnState::Running { .. }));
    let s = styles.colors;
    let tint = styles.fg(match goal.status {
        GoalStatus::Active => s.accent,
        GoalStatus::Complete => s.run,
        GoalStatus::Paused => s.muted,
        GoalStatus::Blocked | GoalStatus::UsageLimited | GoalStatus::BudgetLimited => s.wait,
    });
    let mut spans = vec![
        Span::styled(" ◎ ", tint),
        Span::styled(label(goal.status, working), tint),
        Span::styled(format!(" · {}", preview(&goal.objective)), styles.text()),
    ];
    if let Some(spent) = spent(goal) {
        spans.push(Span::styled(format!(" · {spent}"), styles.faint()));
    }
    let keys = [
        Span::styled("  m", styles.key()),
        Span::styled(" pause, resume or clear ", styles.faint()),
    ];
    let used: usize = spans.iter().map(Span::width).sum();
    let keys_w: usize = keys.iter().map(Span::width).sum();
    let width = usize::from(area.width);
    if used + keys_w <= width {
        spans.push(Span::raw(" ".repeat(width - used - keys_w)));
        spans.extend(keys);
    }
    buf.set_line(area.x, area.y, &Line::from(spans), area.width);
}
