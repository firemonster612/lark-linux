//! The sidebar's right edge. Dragging it resizes the sidebar live, and
//! releasing the mouse saves the width.

use gpui::{
    div, prelude::*, px, Context, CursorStyle, Div, DragMoveEvent, EmptyView, MouseButton,
    MouseUpEvent, Stateful, Window,
};

use crate::browse::settings::SIDEBAR_WIDTHS;
use crate::ui::browser::Browser;

/// The drag in progress. The edge's cursor also marks it, which is how a
/// release tells it apart from other drags.
struct Resize;

impl Browser {
    /// Saves the width a released drag of the sidebar's edge or a list
    /// column's left behind.
    pub(in crate::ui) fn save_resize(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.active_drag_cursor_style() == Some(CursorStyle::ResizeLeftRight) {
            self.save_settings(cx);
        }
    }

    pub(super) fn sidebar_edge(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("sidebar-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(5.))
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(self.theme.accent.opacity(0.3)))
            .on_drag(Resize, |_, _, _, cx| cx.new(|_| EmptyView))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Resize>, _, cx| {
                let left = e.bounds.right() - this.sidebar_width();
                let (min, max) = (*SIDEBAR_WIDTHS.start(), *SIDEBAR_WIDTHS.end());
                let width = f32::from(e.event.position.x - left).round();
                let width = (width.max(0.) as u16).clamp(min, max);
                if this.saved.settings.sidebar_width != width {
                    this.saved.settings.sidebar_width = width;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::save_resize))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::save_resize))
    }
}
