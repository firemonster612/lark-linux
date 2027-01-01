//! The 30px button that holds a glyph: the top strip, the window controls,
//! tile headers and viewer toolbars. The glyph is pencil and inks on hover,
//! over the hover fill, which deepens while the button is held. A toggle that
//! is on keeps an ink glyph on a faint ink chip. A disabled button fades to
//! .38 and leaves the tab order. Enter or Space clicks it, and its focus ring
//! is a 2px border inside its edge. Pressing it leaves keyboard focus where it
//! was, so the files keep their keys and the ring shows only for keys.

use gpui::{div, prelude::*, px, transparent_black, Div, Hsla, MouseButton, Stateful};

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

/// A glyph button for something that is on or off.
pub(in crate::ui) fn icon_toggle(
    id: &'static str,
    icon: &str,
    on: bool,
    t: &Theme,
) -> Stateful<Div> {
    if !on {
        return icon_button(id, icon, true, t);
    }
    frame(id, true, t.line, t.fg.opacity(0.16), t).child(line_icon(icon, CONTROL_GLYPH, t.fg))
}

/// The button around content other than one line icon, such as a short
/// label. It grows past 30px to fit.
pub(in crate::ui) fn button_frame(id: &'static str, enabled: bool, t: &Theme) -> Stateful<Div> {
    frame(id, enabled, transparent_black(), t.hover, t)
}

fn frame(id: &'static str, enabled: bool, rest: Hsla, hover: Hsla, t: &Theme) -> Stateful<Div> {
    let (ring, pressed) = (t.focus, t.pressed());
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
        .bg(rest)
        .tab_index(0)
        .tab_stop(enabled)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .focus(move |s| s.border_color(ring))
        .map(|d| {
            if enabled {
                d.hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed))
            } else {
                d.opacity(0.38)
            }
        })
}
