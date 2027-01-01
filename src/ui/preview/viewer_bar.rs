//! What every viewer shares: the frame's radius, the bar of controls docked
//! along its foot, where it never covers what is being read, and the buttons
//! in it.

use gpui::{div, prelude::*, px, transparent_black, Div, ElementId, MouseButton, Stateful, Svg};

use crate::ui::theme::Theme;
use crate::ui::widgets::controls::STRONG;
use crate::ui::widgets::icon_button::BUTTON;
use crate::ui::widgets::{line_icon, CONTROL_GLYPH};

pub(super) const FRAME_R: f32 = 6.;
pub(super) const BAR_H: f32 = 40.;
const TOOL: &str = "viewer-tool";

pub(super) fn bar(t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .h(px(BAR_H))
        .px(px((BAR_H - BUTTON) / 2.))
        .rounded_b(px(FRAME_R))
        .border_t_1()
        .border_color(t.line)
        .bg(t.window_bg)
        .text_size(px(12.))
        .text_color(t.fg2)
}

/// A button around a glyph or a short label. A press leaves the keyboard with
/// the viewer. Callers attach `on_click` only when `enabled`.
pub(super) fn tool(id: impl Into<ElementId>, on: bool, enabled: bool, t: &Theme) -> Stateful<Div> {
    let (ink, ring, hover) = (t.fg, t.focus, t.hover);
    div()
        .id(id)
        .group(TOOL)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(BUTTON))
        .h(px(BUTTON))
        .rounded(px(5.))
        .border_2()
        .border_color(transparent_black())
        .whitespace_nowrap()
        .text_size(px(12.))
        .text_color(if on { ink } else { t.fg2 })
        .tab_index(0)
        .tab_stop(enabled)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .focus(move |s| s.border_color(ring))
        .when(on, |d| d.bg(ink.opacity(0.12)).font_weight(STRONG))
        .when(enabled && !on, |d| {
            d.hover(move |s| s.bg(hover).text_color(ink))
        })
        .when(enabled, |d| d.active(move |s| s.bg(ink.opacity(0.2))))
        .when(!enabled, |d| d.opacity(0.38))
}

/// A tool's theme icon, which inks with its button.
pub(super) fn tool_icon(name: &str, enabled: bool, t: &Theme) -> Svg {
    let ink = t.fg;
    line_icon(name, CONTROL_GLYPH, t.fg2)
        .when(enabled, |i| i.group_hover(TOOL, move |s| s.text_color(ink)))
}

pub(super) fn divider(t: &Theme) -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).mx(px(4.)).bg(t.line)
}
