//! The 30px button that holds a glyph: the top strip, the window controls,
//! tile headers and viewer toolbars. The glyph is pencil and inks on hover,
//! over the hover fill. A disabled button fades to .38 and leaves the tab
//! order. Enter or Space clicks it, and its focus ring is the 2px accent
//! border inside its edge. Pressing it leaves keyboard focus where it was,
//! so the files keep their keys and the ring shows only for keys.

use gpui::{div, prelude::*, px, transparent_black, Div, MouseButton, Stateful};

use super::{line_icon, CONTROL_GLYPH};
use crate::ui::theme::Theme;

/// The side of a glyph button, and its least width.
pub(in crate::ui) const BUTTON: f32 = 30.;

/// A glyph button holding one line icon. Callers attach `on_click` only
/// when `enabled`.
pub(in crate::ui) fn icon_button(
    id: &'static str,
    icon: &str,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    let ink = t.fg;
    button_frame(id, enabled, t).child(
        line_icon(icon, CONTROL_GLYPH, t.fg2)
            .when(enabled, |i| i.group_hover(id, move |s| s.text_color(ink))),
    )
}

/// The button around content other than one line icon, such as a short
/// label. It grows past 30px to fit.
pub(in crate::ui) fn button_frame(id: &'static str, enabled: bool, t: &Theme) -> Stateful<Div> {
    let (accent, hover) = (t.accent, t.hover);
    div()
        .id(id)
        .group(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(BUTTON))
        .h(px(BUTTON))
        .rounded(px(5.))
        .border_2()
        .border_color(transparent_black())
        .tab_index(0)
        .tab_stop(enabled)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .focus(move |s| s.border_color(accent))
        .map(|d| {
            if enabled {
                d.hover(move |s| s.bg(hover))
            } else {
                d.opacity(0.38)
            }
        })
}
