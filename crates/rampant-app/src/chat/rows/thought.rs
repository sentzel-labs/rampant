use super::*;

impl ChatView {
    /// Thoughts in a row as one, folded unless opened. Open, they read as
    /// Markdown in a well of their own, which follows the thought while
    /// it streams and a long one scrolls in.
    pub(in crate::chat::rows) fn thoughts(
        &mut self,
        key: &RowKey,
        thoughts: &[&TimelineRow],
        ix: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.model.is_open(key);
        let streaming = (thoughts.last()).is_some_and(|t| t.item.status == ItemStatus::Streaming);
        let shown: Vec<(&rampant_model::ItemId, &str)> = (thoughts.iter())
            .filter_map(|t| match &t.item.body {
                ItemBody::Reasoning { text } => Some((&t.item.id, text.trim())),
                _ => None,
            })
            .filter(|(_, t)| !t.is_empty())
            .collect();
        // The first thought's item keys the Markdown the thoughts join in.
        let id = shown.first().map(|(id, _)| (*id).clone());
        let text = shown
            .iter()
            .map(|(_, t)| *t)
            .collect::<Vec<_>>()
            .join("\n\n");
        // A thought still being had shows a shimmering label by its
        // icon in place of the chevron; a click folds it once it has
        // text to show.
        let header = if streaming {
            fold_row(icon(Icon::Brain, style::icon::I12).text_color(style::faint()))
                .child(ui::shimmer("Thinking…"))
        } else {
            fold_row(ui::chevron(open, style::icon::I12)).child(div().child("Thought"))
        };
        let mut col = div().flex().flex_col();
        col = match id {
            Some(_) => col.child(foldable(header, cx.listener(toggle(key)))),
            None => col.child(header),
        };
        if let (true, Some(id)) = (open, id) {
            // Where the well is already scrolled to the end it stays
            // there as the thought grows; scrolled up, it stays put.
            if streaming
                && let Some(handle) = self.wells.get(&(key.clone(), Well::Thought))
                && handle.offset().y <= -handle.max_offset().y + px(2.)
            {
                handle.scroll_to_bottom();
            }
            let styles = (
                self.markup_thought.clone(),
                self.markup_thought_plain.clone(),
            );
            let body = self.markdown_body(&id, streaming, &text, ix, styles);
            let well = div().pl(style::r(22.)).pt(style::r(2.)).child(body);
            col = col.child(self.capped(key, Well::Thought, well, streaming, cx));
        }
        col.into_any_element()
    }

    /// A call managing the agent's subagents, as one quiet line: what it
    /// does to which of them, and for how long. Its input copies as JSON.
    pub(in crate::chat::rows) fn agents_line(
        &mut self,
        key: &RowKey,
        row: &TimelineRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &row.item;
        let ItemBody::ToolCall {
            name,
            input,
            result,
            ended_ms,
            ..
        } = &item.body
        else {
            return div().into_any_element();
        };
        let state = self.call_state(item.status, result.as_ref());
        let running = state == ToolState::Running;
        let outcome = match state {
            ToolState::Failed => Some(
                icon(Icon::X, style::icon::I11)
                    .text_color(style::fail())
                    .into_any_element(),
            ),
            ToolState::Interrupted => Some(
                icon(Icon::Square, style::icon::I12)
                    .text_color(style::wait())
                    .into_any_element(),
            ),
            ToolState::Running | ToolState::Done => Some(
                icon(Icon::Agent, style::icon::I12)
                    .text_color(style::faint())
                    .into_any_element(),
            ),
        };
        let slot = self.glyph_slot(&item.id, running, outcome, cx);
        let time = match ended_ms {
            _ if running => ticking(
                ElementId::Name(format!("agents-time-{}", item.id).into()),
                item.at_ms,
                |ms| {
                    if ms < 2000 {
                        String::new()
                    } else {
                        whole_secs(ms)
                    }
                },
            ),
            Some(end) => div().child(whole_secs(*end - item.at_ms)),
            None => div(),
        };
        let group = group_name("agents-call", key);
        let (id, json) = (item.id.clone(), input_json(input));
        let copy = self.copy_button(
            "copy-input",
            &group,
            CopyOf::Input(item.id.clone()),
            move |this, cx| this.copied(CopyOf::Input(id.clone()), json.clone(), cx),
            cx,
        );
        fold_row(slot)
            .group(group.clone())
            .child(Hover::probe(group.clone()))
            .child(ellipsis(agents_call(name, input, running)).min_w_0())
            .child(
                time.flex_none()
                    .text_color(style::faint())
                    .beside(style::ty::CAPTION, style::ty::LABEL),
            )
            .child(div().flex_1())
            .child(Hover::revealed(copy, &group))
            .into_any_element()
    }

    /// The checklist of an agent's tasks.
    pub(in crate::chat::rows) fn render_todo_list(todos: &[rampant_model::Todo]) -> AnyElement {
        let done = todos
            .iter()
            .filter(|t| t.status == TodoStatus::Completed)
            .count();
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .ty(style::ty::LABEL)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(style::space::S9)
                    .min_h(style::height::H24)
                    .pl(style::space::S2)
                    .text_color(style::muted())
                    .child("Tasks")
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if done == todos.len() {
                                style::run()
                            } else {
                                style::faint()
                            })
                            .child(format!("{done}/{}", todos.len()))
                            .beside(style::ty::CAPTION, style::ty::LABEL),
                    ),
            )
            .children(todos.iter().map(|t| {
                let (glyph, color, glyph_color) = match t.status {
                    TodoStatus::Completed => (Icon::Check, style::text2(), style::muted()),
                    TodoStatus::InProgress => (Icon::Dot, style::strong(), style::run()),
                    TodoStatus::Pending => (Icon::Circle, style::text2(), style::faint()),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(style::height::H22)
                    .pl(style::space::S2)
                    .text_color(color)
                    .child(icon(glyph, style::icon::I12).text_color(glyph_color))
                    .child(ellipsis(t.content.clone()))
            }))
            .into_any_element()
    }

    /// A plan, with how it was answered when the agent asked to carry it
    /// out: `answer` is its request's resolution, `None` while open. Where
    /// `markdown` is only its start, it is `total` bytes long whole.
    pub(in crate::chat::rows) fn render_plan(
        &mut self,
        item: &Item,
        markdown: &str,
        total: Option<u64>,
        answer: Option<Option<&Resolution>>,
        ix: usize,
        me: &WeakEntity<ChatView>,
    ) -> AnyElement {
        let whole = item.status != ItemStatus::Streaming && !markdown.trim().is_empty();
        let copy = whole.then(|| {
            let of = match total {
                Some(_) => CopyOf::Output(item.id.clone()),
                None => CopyOf::Plan(item.id.clone()),
            };
            self.copy_action("copy-plan", "Copy plan", of, total, markdown.to_owned(), me)
                // Its glyph ends where the text does, and its room beyond
                // the line's height adds none.
                .my(style::r(-4.))
                .mr(style::r(-5.))
        });
        let status = answer.map(plan_status);
        let feedback = match answer {
            Some(Some(Resolution::Denied {
                message: Some(message),
                ..
            })) if message.trim() != rampant_model::DENIED_WITHOUT_MESSAGE => Some(message.clone()),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p(style::r(12.))
            .border_1()
            .border_color(style::border())
            .rounded(style::radius::R8)
            .bg(style::panel())
            .debug_selector(|| "plan-card".into())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .ty(style::ty::CAPTION)
                    .child(div().text_color(style::faint()).child("Plan"))
                    .child(div().flex_1())
                    .children(status.map(|(glyph, tone, label)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(tone)
                            .debug_selector(|| "plan-status".into())
                            .child(glyph)
                            .child(label)
                    }))
                    .children(copy),
            )
            .child(self.markdown(item, markdown, ix))
            .children(feedback.map(|feedback| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt(style::space::S8)
                    .border_t_1()
                    .border_color(style::border())
                    .child(
                        div()
                            .ty(style::ty::CAPTION)
                            .text_color(style::faint())
                            .child("Feedback"),
                    )
                    .child(div().text_color(style::soft()).child(feedback))
            }))
            .into_any_element()
    }
}

pub(in crate::chat::rows) use rampant_view::chat::rows::thought::{
    agent_names, agents_call, thought_line,
};
