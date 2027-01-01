//! A row in a list of places to go: the places column and the Settings
//! sections. A glyph and a name, 36px high, on a raised paper chip in weight
//! 650 when current. Hover tints every row, the chip included: the tint mixes
//! into its paper, which must stay opaque over its own shadow. A held row is darker. The 2px border
//! stays clear until the keyboard focuses the row or files are dragged over
//! it, so neither moves the content.
//!
//! A row is a tab stop that opens on release, and Enter or Space opens it
//! too. Pressing it leaves keyboard focus where it was, so the ring shows
//! only for keys. Callers add the rest: `on_click`, drop targets, an aside,
//! a button at the end or a taller second line.

use gpui::{
    div, prelude::*, px, transparent_black, Div, ElementId, Hsla, MouseButton, SharedString,
    Stateful,
};

use super::controls::STRONG;
use super::line_icon;
use crate::ui::surface;
use crate::ui::theme::Theme;

/// As tall as a desk in the top strip, so the first place lines up with it.
pub(in crate::ui) const NAV_ROW_H: f32 = 36.;
const GLYPH: f32 = 16.;

/// The row's frame: focus, hover and the current row's chip.
pub(in crate::ui) fn nav_row(id: impl Into<ElementId>, on: bool, t: &Theme) -> Stateful<Div> {
    let ring = t.focus;
    let over = |tint: Hsla| if on { t.window_bg.blend(tint) } else { tint };
    let (hover, pressed) = (over(t.hover), over(t.pressed()));
    div()
        .id(id.into())
        .focusable()
        .tab_index(0)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(NAV_ROW_H))
        .gap(px(11.))
        .px(px(6.))
        .rounded(px(6.))
        .border_2()
        .border_color(transparent_black())
        .text_size(px(13.5))
        .when(on, |d| {
            d.bg(t.window_bg)
                .shadow(surface::sheet(t))
                .font_weight(STRONG)
        })
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .focus(move |s| s.border_color(ring))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// A row's glyph, centered in a 20px box as in the icon theme's grid: the
/// accent on the current row, softened ink on the others.
pub(in crate::ui) fn nav_glyph(icon: &'static str, on: bool, t: &Theme) -> Div {
    glyph_in(icon, if on { t.accent } else { glyph_ink(t) })
}

/// A glyph in `color`, boxed as `nav_glyph` is, for a quiet row.
pub(in crate::ui) fn glyph_in(icon: &'static str, color: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .child(line_icon(icon, GLYPH, color))
}

/// The ink of a glyph on a row that isn't current.
pub(in crate::ui) fn glyph_ink(t: &Theme) -> Hsla {
    t.fg.opacity(0.78)
}

/// One line of text, cut with an ellipsis.
pub(in crate::ui) fn nav_label(text: impl Into<SharedString>) -> Div {
    div()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .child(text.into())
}
