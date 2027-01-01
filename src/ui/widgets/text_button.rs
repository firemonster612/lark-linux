//! The 28px button of one or two words that sits beside content on the glass:
//! Undo, the tray's verbs and the queue's choices. A faint fill that deepens
//! on hover and again while held. Its focus ring and its handling of the
//! mouse match `icon_button`.

use gpui::{
    div, prelude::*, px, transparent_black, Div, ElementId, Hsla, MouseButton, SharedString,
    Stateful,
};

use super::{controls::STRONG, tip};
use crate::ui::theme::Theme;

pub(in crate::ui) fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    worded(id, label, t.fg, (t.line, t.fg), t.pressed(), t)
}

/// The one that replaces or destroys something: a red label, which fills with
/// red under the pointer.
pub(in crate::ui) fn danger_text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let (fill, ink) = t.danger();
    let pressed = fill.blend(gpui::black().opacity(0.18));
    worded(id, label, t.glass_error(), (fill, ink), pressed, t)
}

/// A button that can't be used here, and why.
pub(in crate::ui) fn disabled_text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    why: &'static str,
    t: &Theme,
) -> Stateful<Div> {
    frame(id, label)
        .text_color(t.glass_fg2)
        .tooltip(tip(why, t))
}

fn worded(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    ink: Hsla,
    (hover, over): (Hsla, Hsla),
    pressed: Hsla,
    t: &Theme,
) -> Stateful<Div> {
    let ring = t.focus;
    frame(id, label)
        .tab_index(0)
        .bg(t.hover)
        .text_color(ink)
        .hover(move |s| s.bg(hover).text_color(over))
        .active(move |s| s.bg(pressed).text_color(over))
        .focus(move |s| s.border_color(ring))
}

fn frame(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(8.))
        .rounded(px(5.))
        .border_2()
        .border_color(transparent_black())
        .text_size(px(12.5))
        .font_weight(STRONG)
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(label.into())
}
