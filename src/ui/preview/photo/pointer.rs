//! Pressing, dragging, hovering and the wheel over the picture.

use gpui::{
    px, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollDelta,
    ScrollWheelEvent, Window,
};

use crate::ui::text_field::TextField;

use super::edit::Grip;
use super::marks::{Mark, Pt, Shape, Tool, COLORS};
use super::{edit, marks, Drag, Hover, Photo, Picture, Typing, View, MIN_DRAG};

impl Photo {
    pub(super) fn press(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.current_view() else {
            return;
        };
        cx.stop_propagation();
        window.focus(&self.focus);
        self.unfolded = None;
        if e.button != MouseButton::Left {
            self.drag = Some(Drag::Pan { last: e.position });
            return cx.notify();
        }
        let at = view.to_source(self.local(e.position));
        let target = self.target_at(at, view.zoom);
        let typing = self.typing.as_ref().map(|t| t.index);
        let on_typed = matches!(target, Some(Hover::Grip(_))) || target == typing.map(Hover::Mark);
        if typing.is_some() && !on_typed {
            // A click away from the label being typed finishes it.
            self.finish_typing();
            return cx.notify();
        }
        match target {
            Some(Hover::Grip(grip)) => {
                if let Some(i) = self.selected {
                    self.grab(i, Some(grip), at);
                }
            }
            Some(Hover::Mark(i)) => self.press_mark(i, at, e.click_count),
            None => {
                self.select(None);
                self.start_tool(at, e.position);
            }
        }
        cx.notify();
    }

    pub(super) fn press_mark(&mut self, i: usize, at: Pt, clicks: usize) {
        self.select(Some(i));
        let text = matches!(self.history.marks[i].shape, Shape::Text { .. });
        let retype = clicks >= 2 || self.tool == Tool::Text;
        if text && retype && self.typing.as_ref().is_none_or(|t| t.index != i) {
            self.drag = Some(Drag::Label {
                index: i,
                start: at,
            });
        } else {
            self.grab(i, None, at);
        }
    }

    pub(super) fn grab(&mut self, index: usize, grip: Option<Grip>, start: Pt) {
        self.drag = Some(Drag::Shape {
            index,
            grip,
            start,
            original: self.history.marks[index].clone(),
            before: self.history.marks.clone(),
        });
    }

    /// A press on empty picture with the current tool.
    fn start_tool(&mut self, at: Pt, position: Point<Pixels>) {
        let Some((w, h)) = self.image_size() else {
            return;
        };
        let color = COLORS[self.color].1;
        let width = marks::stroke_width(self.width, w, h);
        let placed = match self.tool {
            Tool::Select => {
                self.drag = Some(Drag::Pan { last: position });
                return;
            }
            Tool::Text => Shape::Text {
                at,
                text: String::new(),
                size: marks::text_size(self.width, w, h),
            },
            Tool::Step => Shape::Step {
                center: at,
                radius: marks::step_radius(self.width, w, h),
                n: self.next_step(),
            },
            _ => {
                self.drag = Some(Drag::Draw(vec![at]));
                return;
            }
        };
        let before = self.history.marks.clone();
        self.history.marks.push(Mark {
            shape: placed,
            color,
            width,
        });
        let index = self.history.marks.len() - 1;
        self.selected = Some(index);
        if self.tool == Tool::Text {
            self.typing = Some(Typing {
                index,
                field: TextField::default(),
                before,
            });
        } else {
            // A step follows the pointer until the button comes up.
            self.drag = Some(Drag::Shape {
                index,
                grip: None,
                start: at,
                original: self.history.marks[index].clone(),
                before,
            });
        }
    }

    pub(super) fn next_step(&self) -> u32 {
        let last = self.history.marks.iter().filter_map(|m| match m.shape {
            Shape::Step { n, .. } => Some(n),
            _ => None,
        });
        last.max().unwrap_or(0) + 1
    }

    pub(super) fn drag_to(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if e.pressed_button.is_none() {
            // The button came up outside the window.
            return self.release(cx);
        }
        let (Some(view), Some(img)) = (self.current_view(), self.picture().map(Picture::dims))
        else {
            return;
        };
        let at = view.to_source(self.local(e.position));
        let stage = self.stage_size();
        if self.move_shape(at, view.zoom) {
            return cx.notify();
        }
        match &mut self.drag {
            Some(Drag::Pan { last }) => {
                let moved = View {
                    x: view.x + f32::from(e.position.x - last.x),
                    y: view.y + f32::from(e.position.y - last.y),
                    ..view
                };
                *last = e.position;
                self.view = Some(moved.clamped(img, stage));
            }
            Some(Drag::Draw(points)) => {
                let keeps_path =
                    matches!(self.tool, Tool::Marker | Tool::Highlighter | Tool::Curve);
                if !keeps_path && points.len() > 1 {
                    points.truncate(1);
                }
                let last = points[points.len() - 1];
                if keeps_path && at.dist(last) * view.zoom < 1.5 {
                    return;
                }
                points.push(at);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn move_shape(&mut self, at: Pt, zoom: f32) -> bool {
        if let Some(Drag::Label { index, start }) = self.drag {
            if at.dist(start) * zoom < MIN_DRAG {
                return true;
            }
            self.grab(index, None, start);
        }
        let Some(Drag::Shape {
            index,
            grip,
            start,
            original,
            ..
        }) = &self.drag
        else {
            return false;
        };
        let d = at.sub(*start);
        self.history.marks[*index] = match grip {
            None => edit::translate(original, d),
            Some(g) => edit::drag_grip(original, *g, d, &|l| self.measure(l)),
        };
        true
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        self.finish_drag();
        cx.notify();
    }

    pub(super) fn finish_drag(&mut self) {
        let draft = self.draft();
        match self.drag.take() {
            Some(Drag::Label { index, .. }) => self.start_typing(index),
            Some(Drag::Draw(_)) => {
                if let Some(mark) = draft {
                    let before = self.history.marks.clone();
                    self.history.marks.push(mark);
                    self.history.commit(before, None);
                    self.select(Some(self.history.marks.len() - 1));
                    self.notice = None;
                }
            }
            // Moving a label while typing it joins the typing step.
            Some(Drag::Shape { before, index, .. })
                if self.typing.as_ref().is_none_or(|t| t.index != index) =>
            {
                self.history.commit(before, None)
            }
            _ => {}
        }
    }

    pub(super) fn hover_at(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_some() || e.pressed_button.is_some() {
            return;
        }
        let Some(view) = self.current_view() else {
            return;
        };
        let hover = self.target_at(view.to_source(self.local(e.position)), view.zoom);
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    /// Vertical scrolling zooms about the pointer; sideways scrolling pans.
    pub(super) fn wheel(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let (factor, sideways) = match e.delta {
            ScrollDelta::Lines(d) => (1.2f32.powf(d.y), 0.),
            delta => {
                let d = delta.pixel_delta(px(20.));
                ((f32::from(d.y) * 0.005).exp(), f32::from(d.x))
            }
        };
        self.zoom_by(factor, Some(self.local(e.position)));
        let img = self.picture().map(Picture::dims);
        let stage = self.stage_size();
        if let (Some(v), Some(img)) = (self.view.as_mut(), img) {
            v.x += sideways;
            *v = v.clamped(img, stage);
        }
        cx.stop_propagation();
        cx.notify();
    }
}
