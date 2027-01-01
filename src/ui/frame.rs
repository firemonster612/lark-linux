//! Client-side decorations. The compositor performs the actual move and resize.
use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, Bounds, Corners, CursorStyle, Div,
    MouseButton, Pixels, ResizeEdge, Window,
};

use super::{
    scroll::Edge,
    theme::{Theme, FONT, TAB_BAR_H},
    widgets::icon_button::{icon_button, BUTTON},
    widgets::tip_below,
};

/// The radius of a floating window's corners.
pub(super) const RADIUS: f32 = 12.;

/// The glass a whole window is drawn on.
pub(super) fn glass(window: &Window, t: &Theme, blurred: bool) -> Div {
    let (top, bottom) = t.glass(blurred);
    div()
        .size_full()
        .relative()
        .overflow_hidden()
        .when(floats(window), |d| d.rounded(px(RADIUS)))
        .bg(linear_gradient(
            170.,
            linear_color_stop(top, 0.),
            linear_color_stop(bottom, 1.),
        ))
        .font_family(FONT)
        .text_size(px(14.))
        .text_color(t.fg)
}

/// How a view on that glass marks an edge that hides content.
pub(super) fn edge(t: &Theme, blurred: bool) -> Edge {
    if blurred {
        Edge::Rule(t.line)
    } else {
        let (top, bottom) = t.glass(false);
        Edge::Fade(top, bottom)
    }
}

/// The window's own rounding at the corners of it that `bounds` reaches. GPUI
/// clips a window's contents to a rectangle.
pub(super) fn corners(bounds: Bounds<Pixels>, window: &Window) -> Corners<Pixels> {
    if !floats(window) {
        return Corners::default();
    }
    let size = window.viewport_size();
    let (left, right) = (bounds.left() <= px(0.), bounds.right() >= size.width);
    let (top, bottom) = (bounds.top() <= px(0.), bounds.bottom() >= size.height);
    let radius = |reached| if reached { px(RADIUS) } else { px(0.) };
    Corners {
        top_left: radius(top && left),
        top_right: radius(top && right),
        bottom_left: radius(bottom && left),
        bottom_right: radius(bottom && right),
    }
}

/// Whether the window has free edges, which round its corners and resize it.
pub(super) fn floats(window: &Window) -> bool {
    !window.is_maximized() && !window.is_fullscreen()
}

/// Paint behind the controls. Their hitboxes occlude this surface so a click
/// on a breadcrumb or a press in the editor cannot start a window move.
pub(super) fn drag_surface() -> Div {
    div()
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            window.prevent_default();
            if event.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            window.show_window_menu(event.position);
        })
}

const GAP: f32 = 2.;

/// The width of `controls`.
pub(super) fn controls_width(window: &Window) -> Pixels {
    let available = window.window_controls();
    let n = 1. + f32::from(u8::from(available.minimize)) + f32::from(u8::from(available.maximize));
    px(n * BUTTON + (n - 1.) * GAP)
}

/// Minimize, maximize and close, as the window manager allows: pencil
/// glyphs that ink on hover.
pub(super) fn controls(window: &Window, theme: &Theme) -> Div {
    let available = window.window_controls();
    let (zoom, zoom_label) = if window.is_maximized() {
        ("unmaximize", "Restore")
    } else {
        ("maximize", "Maximize")
    };
    let button = |name: &'static str, label: &'static str| {
        icon_button(name, name, true, theme).tooltip(tip_below(label, TAB_BAR_H, theme))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(GAP))
        .occlude()
        .when(available.minimize, |d| {
            d.child(button("minimize", "Minimize").on_click(|_, w, _| w.minimize_window()))
        })
        .when(available.maximize, |d| {
            d.child(button(zoom, zoom_label).on_click(|_, w, _| w.zoom_window()))
        })
        .child(button("close", "Close").on_click(|_, w, _| w.remove_window()))
}

/// Corners paint last so they win over the adjoining edge hitboxes.
pub(super) fn resize_handles() -> impl Iterator<Item = Div> {
    use ResizeEdge::*;
    [
        Top,
        Bottom,
        Left,
        Right,
        TopLeft,
        TopRight,
        BottomLeft,
        BottomRight,
    ]
    .into_iter()
    .map(|edge| {
        let strip = div().absolute().occlude();
        let corner = || div().absolute().occlude().size(px(9.));
        let (handle, cursor) = match edge {
            Top => (strip.top_0().w_full().h(px(4.)), CursorStyle::ResizeUpDown),
            Bottom => (
                strip.bottom_0().w_full().h(px(4.)),
                CursorStyle::ResizeUpDown,
            ),
            Left => (
                strip.left_0().h_full().w(px(4.)),
                CursorStyle::ResizeLeftRight,
            ),
            Right => (
                strip.right_0().h_full().w(px(4.)),
                CursorStyle::ResizeLeftRight,
            ),
            TopLeft => (
                corner().top_0().left_0(),
                CursorStyle::ResizeUpLeftDownRight,
            ),
            TopRight => (
                corner().top_0().right_0(),
                CursorStyle::ResizeUpRightDownLeft,
            ),
            BottomLeft => (
                corner().bottom_0().left_0(),
                CursorStyle::ResizeUpRightDownLeft,
            ),
            BottomRight => (
                corner().bottom_0().right_0(),
                CursorStyle::ResizeUpLeftDownRight,
            ),
        };
        handle
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
    })
}
