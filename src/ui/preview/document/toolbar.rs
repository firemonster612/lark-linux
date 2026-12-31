//! The floating page and zoom toolbar and the pills it is built from.

use gpui::{
    div, point, prelude::*, px, BoxShadow, Context, Div, FontWeight, MouseButton, Stateful,
};

use crate::ui::theme::Theme;
use crate::ui::widgets::icon_button::button_frame;
use crate::ui::widgets::line_icon;

use super::{Document, Zoom, ZOOM_STEPS};

impl Document {
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let count = self.sizes().len();
        let page = self.current_page();
        let percent = self.zoom_percent();
        let fit = self.zoom == Zoom::Fit;
        let divider = || div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(t.line);
        let label = |text: String, w: f32| {
            div()
                .w(px(w))
                .flex()
                .justify_center()
                .text_size(px(12.))
                .text_color(t.fg)
                .whitespace_nowrap()
                .child(text)
        };
        floating().bottom(px(16.)).child(
            pill(t)
                .child(
                    control(
                        "document-prev",
                        line_icon("sort-up", 16., t.fg2),
                        page > 0,
                        t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_page(-1, cx))),
                )
                .child(label(format!("{} / {count}", page + 1), 64.))
                .child(
                    control(
                        "document-next",
                        line_icon("sort-down", 16., t.fg2),
                        page + 1 < count,
                        t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_page(1, cx))),
                )
                .child(divider())
                .child(
                    control(
                        "document-zoom-out",
                        glyph("−", t),
                        percent > ZOOM_STEPS[0] * 1.01,
                        t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_step(false, cx))),
                )
                .child(label(format!("{:.0}%", percent * 100.), 48.))
                .child(
                    control(
                        "document-zoom-in",
                        glyph("+", t),
                        percent < ZOOM_STEPS[ZOOM_STEPS.len() - 1] * 0.99,
                        t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_step(true, cx))),
                )
                .child(
                    control(
                        "document-fit",
                        div()
                            .px(px(8.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if fit { t.accent_text } else { t.fg2 })
                            .child("Fit"),
                        true,
                        t,
                    )
                    .when(fit, |b| b.bg(t.segment_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let zoom = if this.zoom == Zoom::Fit {
                            Zoom::Percent(1.)
                        } else {
                            Zoom::Fit
                        };
                        this.set_zoom(zoom, cx)
                    })),
                ),
        )
    }
}

pub(super) fn floating() -> Div {
    div().absolute().left_0().right_0().flex().justify_center()
}

pub(super) fn pill(t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .h(px(40.))
        .px(px(6.))
        .rounded(px(12.))
        .bg(t.preview_bg)
        .border_1()
        .border_color(t.popup_border)
        .shadow(vec![BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.22),
            offset: point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(-8.),
        }])
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn glyph(text: &'static str, t: &Theme) -> Div {
    div().text_size(px(17.)).text_color(t.fg2).child(text)
}

/// A toolbar button holding any content.
pub(super) fn control(
    id: &'static str,
    content: impl IntoElement,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    button_frame(id, enabled, t).child(content)
}
