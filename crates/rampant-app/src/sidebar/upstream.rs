//! The main checkout's count of commits behind its remote branch, as its
//! line draws it; what it says is in [`rampant_view::sidebar::upstream`].

pub(crate) use rampant_view::sidebar::upstream::*;

use super::model::WorktreeGroup;
use super::*;

/// `group`'s count with the room of a line that leaves `room` px beside its
/// name, and the room it takes.
pub(super) fn tag(
    group: &WorktreeGroup,
    worktree: &WorktreeRef,
    room: f32,
    cx: &Ctx,
) -> Option<(Div, f32)> {
    let (upstream, behind) = behind(group)?;
    let text = text(behind, room);
    let takes = width_of(&text) + GAP;
    let tip = SharedString::from(tooltip(&group.label, upstream, behind));
    let id = format!("behind-{}", group.path);
    let on_event = cx.on_event.clone();
    let update = worktree.clone();
    let tag = div()
        .id(SharedString::from(id.clone()))
        .debug_selector({
            let id = id.clone();
            move || id.clone()
        })
        .group(SharedString::from(id.clone()))
        .relative()
        .flex()
        .items_center()
        .gap(style::r(3.))
        .whitespace_nowrap()
        .cursor_pointer()
        .text_color(style::muted())
        .hover(|s| s.text_color(style::text()))
        .child(
            icon(Icon::ArrowDown, style::icon::I12)
                .text_color(style::muted())
                .group_hover(SharedString::from(id), |s| s.text_color(style::text())),
        )
        .child(
            div()
                .child(SharedString::from(text))
                .beside(style::ty::CAPTION, style::ty::CAPTION.mono()),
        )
        .children(crate::dev_control::maybe_target(|| {
            format!("behind-{behind}-{}", crate::paths::basename(&group.path))
        }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_: &ClickEvent, window, cx| {
            cx.stop_propagation();
            on_event(SidebarEvent::UpdateMain(update.clone()), window, cx)
        })
        .tooltip_beside(move |_, cx| crate::tooltip::text(tip.clone(), cx));
    // Its tooltip, not the heading's card.
    let tag = worktree_hover::controls(div().flex_none().child(tag), &cx.props.peek.worktree);
    Some((tag, takes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_protocol::UpstreamRow;

    fn upstream(behind: Option<u64>, ahead: u64) -> UpstreamRow {
        UpstreamRow {
            name: "origin/main".into(),
            behind,
            ahead,
            failed: false,
            checked_ms: None,
        }
    }
    #[test]
    fn the_card_tells_of_a_failed_check_and_never_an_old_count() {
        let said = |up: UpstreamRow| {
            let mut group = crate::sidebar::stats::tests::group("main", None, None, 0);
            group.upstream = Some(up);
            assert_eq!(
                behind(&group).is_some(),
                group.upstream.as_ref().unwrap().behind > Some(0)
            );
            summary(&group, 7_200_000)
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(said(upstream(None, 0)), None);
        assert_eq!(
            said(upstream(Some(0), 0)),
            some("Up to date with origin/main")
        );
        assert_eq!(
            said(upstream(Some(0), 2)),
            some("2 commits ahead of origin/main")
        );
        assert_eq!(
            said(upstream(Some(3), 0)),
            some("3 commits behind origin/main")
        );
        assert_eq!(
            said(upstream(Some(3), 1)),
            some("1 ahead of origin/main, 3 behind")
        );
        let failed = |checked_ms| UpstreamRow {
            failed: true,
            checked_ms,
            ..upstream(None, 0)
        };
        assert_eq!(said(failed(None)), some("Couldn't check origin/main"));
        assert_eq!(
            said(failed(Some(0))),
            some("Couldn't check origin/main, last checked 2h ago")
        );
    }
}
