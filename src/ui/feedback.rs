//! Short notices in the top strip. Keep the keyboard in this region when
//! a focused action disappears, so a late Enter cannot open the selected file.
use super::{
    browser::Browser,
    motion::Presence,
    widgets::text_button::text_button,
    widgets::{body_text, line_icon, tip},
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
    /// It says how to paste, which a paste makes old news.
    until_paste: bool,
}

#[cfg(test)]
impl Notice {
    pub fn text(&self) -> &str {
        &self.text
    }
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

    /// Says what was copied and how to paste it, until it is pasted.
    pub(super) fn show_paste_hint(&mut self, text: String, cx: &mut Context<Self>) {
        self.show_notice(text, false, cx);
        if let Some(notice) = &mut self.notice {
            notice.until_paste = true;
        }
    }

    pub(super) fn end_paste_hint(&mut self, cx: &mut Context<Self>) {
        if let Some(notice) = self.notice.as_mut().filter(|n| n.until_paste) {
            notice.presence.hide();
            cx.notify();
        }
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
            until_paste: false,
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
        let link = self.queue_link(cx);
        let mut row = div()
            .id("notice")
            // With the strip's own gap, 8 px before Settings.
            .when(link.is_some() || self.notice.is_some(), |d| d.mr(px(4.)))
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(10.))
            .text_size(px(13.))
            .when(
                self.ops.failure_id().is_none() && self.queue_feedback().is_none(),
                |d| d.track_focus(&self.regions.feedback),
            )
            .children(link);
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
                    .when(n.error, |d| {
                        d.child(line_icon("cloud-error", 16., t.glass_error()))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(if n.error { t.glass_error() } else { t.fg })
                            .child(body_text("notice-text", n.text.clone(), t)),
                    )
                    .when_some(n.undo, |d, order| {
                        d.child(text_button(("notice-undo", order), "Undo", t).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.notice = None;
                                this.undo_order(order, cx);
                                window.focus(&this.files_focus);
                            }),
                        ))
                    }),
            );
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::test_window;

    #[test]
    fn the_hint_to_paste_leaves_once_pasted() {
        if !test_window::alone("ui::feedback::tests::the_hint_to_paste_leaves_once_pasted") {
            return;
        }
        let dir = test_window::folder(&["a.txt"]);
        std::fs::create_dir(dir.join("inside")).unwrap();
        let mut app = gpui::TestAppContext::single();
        let (browser, window) = test_window::open(&mut app, dir);
        let hint = |window: &mut gpui::VisualTestContext| {
            browser.read_with(window, |browser, _| {
                browser.notice.as_ref().is_some_and(|n| {
                    n.text.ends_with("Paste with Ctrl+V.") && n.presence.is_shown()
                })
            })
        };
        window.simulate_keystrokes("end ctrl-c home enter");
        assert!(hint(window));
        window.simulate_keystrokes("ctrl-v");
        assert!(!hint(window));
    }
}
