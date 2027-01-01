//! The page and zoom controls under a document.

use gpui::{div, prelude::*, px, Context};

use super::{Document, Zoom, ZOOM_STEPS};
use crate::ui::preview::viewer_bar::{bar, divider, tool, tool_icon};
use crate::ui::widgets::tip;

impl Document {
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let count = self.sizes().len();
        let page = self.current_page();
        let percent = self.zoom_percent();
        let fit = self.zoom == Zoom::Fit;
        let label = |text: String, w: f32| {
            div()
                .min_w(px(w))
                .flex()
                .justify_center()
                .text_color(t.fg)
                .whitespace_nowrap()
                .child(text)
        };
        let button = |id: &'static str, icon: &str, name: &'static str, enabled: bool| {
            tool(id, false, enabled, t)
                .tooltip(tip(name, t))
                .child(tool_icon(icon, enabled, t))
        };
        bar(t)
            .justify_center()
            .child(
                button("document-prev", "up", "Previous page", page > 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_page(-1, cx))),
            )
            .child(label(format!("{} / {count}", page + 1), 64.))
            .child(
                button("document-next", "down", "Next page", page + 1 < count)
                    .on_click(cx.listener(|this, _, _, cx| this.step_page(1, cx))),
            )
            .child(divider(t))
            .child(
                button(
                    "document-zoom-out",
                    "zoom-out",
                    "Zoom out",
                    percent > ZOOM_STEPS[0] * 1.01,
                )
                .on_click(cx.listener(|this, _, _, cx| this.zoom_step(false, cx))),
            )
            .child(label(format!("{:.0}%", percent * 100.), 48.))
            .child(
                button(
                    "document-zoom-in",
                    "zoom-in",
                    "Zoom in",
                    percent < ZOOM_STEPS[ZOOM_STEPS.len() - 1] * 0.99,
                )
                .on_click(cx.listener(|this, _, _, cx| this.zoom_step(true, cx))),
            )
            .child(
                tool("document-fit", fit, true, t)
                    .px(px(8.))
                    .child("Fit")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let zoom = if this.zoom == Zoom::Fit {
                            Zoom::Percent(1.)
                        } else {
                            Zoom::Fit
                        };
                        this.set_zoom(zoom, cx)
                    })),
            )
    }
}
