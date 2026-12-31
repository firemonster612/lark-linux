//! The frame every dialog opens in: a paper sheet over a light scrim, sized
//! to its content within the window. It grows from its center and fades in
//! with `Presence`, as the menu grows from the pointer, and the scrim fades
//! with it. A closed dialog stays on screen, drawn but inert, until it has
//! shrunk away; its owner drops it when `Modal::tick` returns `None`.

use gpui::{
    div, prelude::*, px, relative, AnyElement, App, Div, FocusHandle, FontWeight, MouseButton,
    MouseDownEvent, ScrollHandle, SharedString, Stateful, Window,
};

use crate::ui::motion::{Presence, QUICK};
use crate::ui::scroll;
use crate::ui::theme::Theme;

/// Room left between the sheet and the window's edges.
const MARGIN: f32 = 24.;
/// The sheet's inner padding at the sides.
pub(in crate::ui) const PAD: f32 = 24.;
/// The sheet starts this fraction smaller and grows to its size.
const GROW: f32 = 0.06;
const RADIUS: f32 = 6.;

/// What every dialog keeps: its motion, its measured size and its focus.
pub(in crate::ui) struct Modal {
    presence: Presence,
    pub focus: FocusHandle,
    /// Takes focus back when the dialog closes.
    restore: FocusHandle,
}

impl Modal {
    /// Opens a dialog and gives it the keyboard. When it replaces `previous`,
    /// it keeps that one's motion and the focus to go back to.
    pub fn open(
        previous: Option<&mut Modal>,
        fallback: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let (mut presence, restore) = match previous {
            Some(m) => (
                std::mem::replace(&mut m.presence, Presence::hidden()),
                m.restore.clone(),
            ),
            None => (
                Presence::hidden_with(QUICK),
                window.focused(cx).unwrap_or_else(|| fallback.clone()),
            ),
        };
        presence.show();
        let focus = cx.focus_handle();
        window.focus(&focus);
        Modal {
            presence,
            focus,
            restore,
        }
    }

    pub fn is_open(&self) -> bool {
        self.presence.is_shown()
    }

    /// Starts the exit. Focus goes back at the next frame.
    pub fn close(&mut self) {
        self.presence.hide();
    }

    /// This frame's progress, or `None` once a closed dialog has gone.
    pub fn tick(&mut self, window: &mut Window, cx: &App) -> Option<f32> {
        if !self.is_open() && self.focus.contains_focused(window, cx) {
            window.focus(&self.restore);
        }
        let progress = self.presence.tick(window, cx);
        if progress.is_none() {
            // The window chose its key context before the owner drops the
            // dialog; one more frame lets it pick the browser's again.
            window.request_animation_frame();
        }
        progress
    }
}

/// The scrim and the sheet at progress `p`. `sheet` holds the dialog's
/// title, body and actions, usually in a column, with its keys and focus;
/// the frame gives it paper, shadow, a width of at most `width` and a
/// height that fits the window. A click on the scrim calls `dismiss`.
pub(in crate::ui) fn frame(
    modal: &Modal,
    p: f32,
    width: f32,
    sheet: Stateful<Div>,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    window: &Window,
    t: &Theme,
) -> AnyElement {
    let open = modal.is_open();
    let viewport = window.viewport_size();
    let width = width.min(f32::from(viewport.width) - 2. * MARGIN);
    let max_h = f32::from(viewport.height) - 2. * MARGIN;
    // Lay out the controls at their final size before painting the first frame.
    // The paper can grow without clipping the controls' hitboxes.
    let inset = relative(GROW * (1. - p) / 2.);
    let paper = div()
        .id("dialog-sheet")
        .relative()
        .flex_none()
        .w(px(width))
        .opacity(p)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .absolute()
                .left(inset)
                .right(inset)
                .top(inset)
                .bottom(inset)
                .rounded(px(RADIUS))
                .bg(t.window_bg)
                .shadow(crate::ui::menu::floating(t)),
        )
        .child(
            sheet
                .relative()
                .max_h(px(max_h))
                .text_color(t.fg)
                .text_size(px(13.5)),
        )
        .when(!open, |d| d.child(div().absolute().inset_0().occlude()));
    let dim = if t.dark { 0.34 } else { 0.14 };
    div()
        .id("dialog-scrim")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::hsla(0., 0., 0., dim * p))
        .when(open, |d| {
            d.occlude().on_mouse_down(MouseButton::Left, dismiss)
        })
        .child(paper)
        .into_any_element()
}

/// The dialog's title: the heaviest text on the sheet.
pub(in crate::ui) fn title(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .min_w_0()
        .px(px(PAD))
        .pt(px(20.))
        .pb(px(8.))
        .text_size(px(16.))
        .font_weight(FontWeight(650.))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(super::body_text("dialog-title", text, t)),
        )
}

/// The dialog's body, which scrolls once the sheet reaches the window's
/// height. `view` lays out the content and needs an id.
pub(in crate::ui) fn body(
    view: Stateful<Div>,
    handle: Option<&ScrollHandle>,
    t: &Theme,
) -> impl IntoElement {
    scroll::vertical(
        view.flex().flex_col().flex_shrink().min_h_0().px(px(PAD)),
        handle,
        t.fg,
    )
}

/// The actions row: an optional status at the left, then the buttons at
/// the right with the main action last.
pub(in crate::ui) fn actions(
    status: Option<AnyElement>,
    buttons: impl IntoIterator<Item = impl IntoElement>,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(PAD))
        .pt(px(16.))
        .pb(px(20.))
        .child(div().flex_1().min_w_0().children(status))
        .children(buttons)
}

/// A status line for the actions row, in the error color when `error`.
pub(in crate::ui) fn status(text: impl Into<SharedString>, error: bool, t: &Theme) -> AnyElement {
    div()
        .text_size(px(12.5))
        .text_color(if error { t.error } else { t.fg2 })
        .child(super::body_text("dialog-status", text, t))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn dismissed_modal_is_closed_while_still_visible() {
        gpui::Application::headless().run(|cx| {
            let mut modal = Modal {
                presence: Presence::shown(),
                focus: cx.focus_handle(),
                restore: cx.focus_handle(),
            };
            assert!(modal.is_open());

            modal.close();

            assert!(!modal.is_open());
            assert_eq!(modal.presence.step(Instant::now()), Some(1.));
            cx.spawn(async |cx| cx.update(|cx| cx.quit()).unwrap())
                .detach();
        });
    }
}
