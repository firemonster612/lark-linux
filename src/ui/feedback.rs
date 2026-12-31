//! Short notices in the top strip. Keep the keyboard in this region when
//! a focused action disappears, so a late Enter cannot open the selected file.
use super::{
    browser::Browser,
    motion::Presence,
    widgets::controls::STRONG,
    widgets::{body_text, tip},
};
use gpui::{div, prelude::*, px, Context, Window};
use std::time::Duration;

pub(super) struct Notice {
    id: u64,
    presence: Presence,
    opacity: f32,
    text: String,
    error: bool,
    undo: Option<u64>,
}

impl Browser {
    pub(super) fn sync_feedback_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(notice) = &mut self.notice {
            if let Some(opacity) = notice.presence.tick(window, cx) {
                notice.opacity = opacity;
            } else {
                self.notice = None;
            }
        }
        let handle = &self.regions.feedback;
        if handle.contains_focused(window, cx)
            && !handle.is_focused(window)
            && self.regions.feedback_action != self.feedback_action()
        {
            window.focus(handle);
        }
        self.regions.feedback_action = self.feedback_action();
    }

    pub(super) fn feedback_action(&self) -> Option<(u64, bool)> {
        self.ops
            .failure_id()
            .or_else(|| self.queue_feedback())
            .map(|id| (id, false))
            .or_else(|| self.notice.as_ref()?.undo.map(|id| (id, true)))
    }
    pub(super) fn queue_feedback(&self) -> Option<u64> {
        self.ops.running_id().filter(|_| self.tabs[self.tab].queue)
    }

    // ----- Notices -----

    pub(super) fn show_notice(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        self.post_notice(text, error, None, cx);
    }

    /// An Undo button targets the same action even when jobs finish out of order.
    pub(super) fn post_notice(
        &mut self,
        text: String,
        error: bool,
        undo: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        self.notice_ids += 1;
        let id = self.notice_ids;
        let mut presence = self
            .notice
            .take()
            .map_or_else(Presence::hidden, |n| n.presence);
        presence.show();
        self.notice = Some(Notice {
            presence,
            opacity: 0.,
            text,
            error,
            undo,
            id,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(5200))
                .await;
            this.update(cx, |this, cx| {
                if let Some(n) = this.notice.as_mut().filter(|n| n.id == id) {
                    n.presence.hide();
                    n.undo = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_notice(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let mut row = div()
            .id("notice")
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(10.))
            .text_size(px(13.))
            .when(
                self.ops.failure_id().is_none() && self.queue_feedback().is_none(),
                |d| d.track_focus(&self.regions.feedback),
            )
            .children(self.queue_link(cx));
        if let Some(n) = &self.notice {
            row = row.child(
                div()
                    .id("notice-body")
                    .occlude()
                    .flex()
                    .min_w_0()
                    .max_w(px(460.))
                    .h(px(34.))
                    .relative()
                    .left(px(14. * (1. - n.opacity)))
                    .opacity(n.opacity)
                    .items_center()
                    .gap(px(10.))
                    .whitespace_nowrap()
                    .tooltip(tip(n.text.clone(), t))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(if n.error { t.error } else { t.fg })
                            .child(body_text("notice-text", n.text.clone(), t)),
                    )
                    .when_some(n.undo, |d, order| {
                        d.child(
                            div()
                                .id(("notice-undo", order))
                                .tab_index(0)
                                .flex_none()
                                .px(px(7.))
                                .py(px(4.))
                                .rounded(px(5.))
                                .font_weight(STRONG)
                                .focus(|s| s.underline())
                                .hover(|s| s.bg(t.hover))
                                .child("Undo")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.notice = None;
                                    this.undo_order(order, cx);
                                    window.focus(&this.files_focus);
                                })),
                        )
                    }),
            );
        }
        row
    }
}
