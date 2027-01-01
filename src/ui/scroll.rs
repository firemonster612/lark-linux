//! Scrollbars, touchpad glides and eased wheel notches for GPUI scroll views.
//!
//! Wrap a scrolling view with [`vertical`], [`horizontal`] or [`list`]. The
//! wrapper reuses the view's layout node, so the view keeps its own styles.
//! It draws a draggable proportional thumb for each overflowing axis.
//!
//! GPUI's own listener applies every wheel and touchpad delta, and this
//! module reads the offsets it produces. Touchpad distance defaults to the
//! Qt Widgets conversion for the same compositor input.
//! When the fingers lift, the view glides on at the release speed and slows
//! at a constant [`kinetic::DECELERATION`] until it stops or reaches an edge. The
//! vendored Wayland backend marks the lift with a `TouchPhase::Ended` event.
//! Backends that never send one (X11) get a pause of [`kinetic::LIFT`] instead.
//! A wheel notch eases to its target on a spring instead of jumping.
//! A press, a wheel notch, new touchpad motion, fingers resting on the
//! touchpad or keyboard navigation stops a glide.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    fill, linear_color_stop, linear_gradient, point, prelude::*, px, size, Along, AnyElement, App,
    Axis, Bounds, DispatchPhase, Div, ElementId, Global, GlobalElementId, Hitbox, HitboxBehavior,
    Hsla, InspectorElementId, IsZero, LayoutId, LinuxScrollSettings, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, ScrollWheelEvent, Stateful,
    UniformList, UniformListScrollHandle, Window,
};

use crate::browse::settings::Scrolling;

use super::{frame, motion};

mod kinetic;
use kinetic::Kinetic;

#[derive(Clone, Copy, Default)]
struct ScrollConfig {
    settings: Scrolling,
    plasma_lines: Option<u16>,
}

impl Global for ScrollConfig {}

impl ScrollConfig {
    fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    fn platform(self) -> LinuxScrollSettings {
        LinuxScrollSettings {
            lines_per_notch: f32::from(self.settings.lines_per_notch(self.plasma_lines)),
            trackpad_speed: f32::from(self.settings.trackpad_speed) / 100.,
        }
    }

    fn apply(self, cx: &mut App) {
        self.platform().apply();
        cx.set_global(self);
    }
}

pub(super) fn settings(cx: &App) -> Scrolling {
    ScrollConfig::get(cx).settings
}

pub(super) fn set_settings(settings: Scrolling, cx: &mut App) {
    ScrollConfig {
        settings,
        ..ScrollConfig::get(cx)
    }
    .apply(cx);
}

pub(super) fn set_plasma_lines(plasma_lines: Option<u16>, cx: &mut App) {
    ScrollConfig {
        plasma_lines,
        ..ScrollConfig::get(cx)
    }
    .apply(cx);
}

/// Width of the strip along the edge that takes scrollbar presses.
const HIT: f32 = 12.;
const THIN: f32 = 4.;
const WIDE: f32 = 8.;
const INSET: f32 = 2.;
const MIN_THUMB: f32 = 24.;
/// How far in from an edge `Edge::Fade` reaches.
pub(super) const FADE: f32 = 24.;

thread_local! {
    /// Set while one wheel event bubbles once a vertical view has taken it,
    /// so an enclosing horizontal view doesn't turn it into sideways motion.
    static CLAIMED: Cell<bool> = const { Cell::new(false) };
}

/// A div that scrolls vertically, with a scrollbar and kinetic scrolling.
/// `handle` is the view's scroll handle, or `None` to keep one internally.
pub fn vertical(view: Stateful<Div>, handle: Option<&ScrollHandle>, color: Hsla) -> Scroll {
    let id = Element::id(&view).expect("Stateful has an id");
    let view = View::Div(view.overflow_y_scroll(), handle.cloned());
    Scroll::new(id, view, &[Axis::Vertical], color)
}

/// A div that scrolls horizontally. A vertical wheel scrolls it sideways,
/// unless a vertical view inside it takes the wheel.
pub fn horizontal(view: Stateful<Div>, handle: Option<&ScrollHandle>, color: Hsla) -> Scroll {
    let id = Element::id(&view).expect("Stateful has an id");
    let mut view = view.overflow_x_scroll();
    // This module maps the vertical wheel itself, after inner views claim it.
    view.style().restrict_scroll_to_axis = Some(true);
    Scroll::new(
        id,
        View::Div(view, handle.cloned()),
        &[Axis::Horizontal],
        color,
    )
}

/// A `uniform_list`, with a scrollbar for each axis it overflows.
pub fn list(view: UniformList, handle: Option<&UniformListScrollHandle>, color: Hsla) -> Scroll {
    let id = Element::id(&view).expect("uniform_list has an id");
    let view = View::List(view, handle.cloned());
    Scroll::new(id, view, &[Axis::Vertical, Axis::Horizontal], color)
}

/// How a view on the glass marks an edge that hides content.
#[derive(Clone, Copy)]
pub(super) enum Edge {
    /// Fades into the opaque glass at the view's start and at its end.
    Fade(Hsla, Hsla),
    /// A hairline, where the desktop shows through and no fade can match it.
    Rule(Hsla),
}

pub struct Scroll {
    id: ElementId,
    view: Option<View>,
    axes: &'static [Axis],
    color: Hsla,
    bars: bool,
    edge: Option<Edge>,
}

enum View {
    Div(Stateful<Div>, Option<ScrollHandle>),
    List(UniformList, Option<UniformListScrollHandle>),
}

impl Scroll {
    fn new(inner: ElementId, view: View, axes: &'static [Axis], color: Hsla) -> Self {
        Self {
            id: ElementId::NamedChild(Box::new(inner), "scroll".into()),
            view: Some(view),
            axes,
            color,
            bars: true,
            edge: None,
        }
    }

    /// Scrolls without a scrollbar, where one would cover what it scrolls.
    pub fn without_bars(self) -> Self {
        Self {
            bars: false,
            ..self
        }
    }

    /// Marks each edge that hides content.
    pub(super) fn marking(self, edge: Edge) -> Self {
        Self {
            edge: Some(edge),
            ..self
        }
    }

    fn paint_edges(&self, bounds: Bounds<Pixels>, handle: &ScrollHandle, window: &mut Window) {
        let Some(edge) = self.edge else {
            return;
        };
        let axis = self.axes[0];
        let (from, length) = (
            f32::from(bounds.origin.along(axis)),
            bounds.size.along(axis),
        );
        let across = axis.invert();
        let (side, breadth) = (
            f32::from(bounds.origin.along(across)),
            f32::from(bounds.size.along(across)),
        );
        let scrolled = -f32::from(handle.offset().along(axis));
        let left = f32::from(handle.max_offset().along(axis)) - scrolled;
        let (hides_start, hides_end) = (scrolled > 0.5, left > 0.5);
        let end = from + f32::from(length);
        match edge {
            Edge::Fade(first, last) => {
                let (start_angle, end_angle) = match axis {
                    Axis::Vertical => (180., 0.),
                    Axis::Horizontal => (90., 270.),
                };
                for (hides, at, angle, color) in [
                    (hides_start, from, start_angle, first),
                    (hides_end, end - FADE, end_angle, last),
                ] {
                    if hides {
                        let gradient = linear_gradient(
                            angle,
                            linear_color_stop(color, 0.),
                            linear_color_stop(color.opacity(0.), 1.),
                        );
                        let band = rect(axis, (at, FADE), (side, breadth));
                        let corners = frame::corners(band, window);
                        window.paint_quad(fill(band, gradient).corner_radii(corners));
                    }
                }
            }
            Edge::Rule(color) => {
                let across = (side + frame::RADIUS, breadth - 2. * frame::RADIUS);
                for (hides, at) in [(hides_start, from), (hides_end, end - 1.)] {
                    if hides {
                        window.paint_quad(fill(rect(axis, (at, 1.), across), color));
                    }
                }
            }
        }
    }
}

/// State kept across frames.
#[derive(Default)]
struct Shared {
    own_div: Option<ScrollHandle>,
    own_list: Option<UniformListScrollHandle>,
    kinetic: Kinetic,
    /// The offset before GPUI applied the current wheel event.
    wheel_from: Point<f32>,
    /// The thumb being dragged, and where in it the pointer grabbed it.
    drag: Option<(Axis, f32)>,
    /// The track that was under the pointer at the last paint.
    hot: Option<Axis>,
}

impl View {
    /// The element with its scroll tracked, and the handle that tracks it.
    fn build(self, shared: &mut Shared) -> (AnyElement, ScrollHandle) {
        match self {
            View::Div(div, handle) => {
                let handle = handle.unwrap_or_else(|| {
                    shared.own_div.get_or_insert_with(ScrollHandle::new).clone()
                });
                (div.track_scroll(&handle).into_any_element(), handle)
            }
            View::List(list, handle) => {
                let handle = handle.unwrap_or_else(|| {
                    shared
                        .own_list
                        .get_or_insert_with(UniformListScrollHandle::new)
                        .clone()
                });
                let base = handle.0.borrow().base_handle.clone();
                (list.track_scroll(handle).into_any_element(), base)
            }
        }
    }
}

pub struct Frame {
    child: AnyElement,
    handle: ScrollHandle,
    shared: Rc<RefCell<Shared>>,
}

pub struct Painted {
    hitbox: Hitbox,
    bars: Vec<Bar>,
}

/// One scrollbar, measured in window pixels along its axis.
#[derive(Clone)]
struct Bar {
    axis: Axis,
    hitbox: Hitbox,
    /// Where the track starts, and its length.
    start: f32,
    track: f32,
    /// The thumb's start, relative to the track, and its length.
    thumb: (f32, f32),
    view: f32,
    max: f32,
    /// The edge the thumb sits against, on the other axis.
    edge: f32,
}

impl IntoElement for Scroll {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scroll {
    type RequestLayoutState = Frame;
    type PrepaintState = Painted;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Frame) {
        let shared = window.with_element_state(id.expect("Scroll has an id"), |state, _| {
            let shared: Rc<RefCell<Shared>> = state.unwrap_or_default();
            (shared.clone(), shared)
        });
        let view = self.view.take().expect("request_layout runs once");
        let (mut child, handle) = view.build(&mut shared.borrow_mut());
        // Advance the animation before the view lays out at its offset.
        let max = handle.max_offset();
        let glide = {
            let mut shared = shared.borrow_mut();
            let kinetic = &mut shared.kinetic;
            let settings = settings(cx);
            let enabled = if kinetic.easing_wheel() {
                settings.smooth_wheel
            } else {
                settings.momentum
            };
            if enabled && motion::enabled(cx) {
                kinetic.step(
                    Instant::now(),
                    to_f32(handle.offset()),
                    point(max.width.into(), max.height.into()),
                )
            } else {
                kinetic.stop();
                None
            }
        };
        if let Some(offset) = glide {
            handle.set_offset(point(px(offset.x), px(offset.y)));
        }
        let layout_id = child.request_layout(window, cx);
        (
            layout_id,
            Frame {
                child,
                handle,
                shared,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) -> Painted {
        frame.child.prepaint(window, cx);
        // Inserted after the view's own hitboxes so an occluding view, such
        // as a menu card, doesn't hide this one.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let max = frame.handle.max_offset();
        let offset = frame.handle.offset();
        let overflowing: Vec<Axis> = self
            .axes
            .iter()
            .copied()
            .filter(|&axis| self.bars && f32::from(max.along(axis)) >= 1.)
            .collect();
        // With two bars, each stops short of the corner the other uses.
        let corner = if overflowing.len() == 2 { HIT } else { 0. };
        let bars = overflowing
            .into_iter()
            .filter_map(|axis| {
                let start = f32::from(bounds.origin.along(axis)) + INSET;
                let track = f32::from(bounds.size.along(axis)) - 2. * INSET - corner;
                let view = f32::from(bounds.size.along(axis));
                let max = f32::from(max.along(axis));
                let scrolled = -f32::from(offset.along(axis));
                let thumb = thumb(track, view, max, scrolled)?;
                let edge = f32::from(bounds.bottom_right().along(axis.invert()));
                let strip = rect(axis, (start, track), (edge - HIT, HIT));
                let hitbox = window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll);
                Some(Bar {
                    axis,
                    hitbox,
                    start,
                    track,
                    thumb,
                    view,
                    max,
                    edge,
                })
            })
            .collect();
        Painted { hitbox, bars }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        frame: &mut Frame,
        painted: &mut Painted,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Listeners go in before the view's own, so in the bubble phase they
        // run after GPUI has applied the delta and after nested views.
        self.listen(frame, painted, window);
        frame.child.paint(window, cx);

        let mut shared = frame.shared.borrow_mut();
        let dragging = shared.drag.map(|(axis, _)| axis);
        shared.hot = painted
            .bars
            .iter()
            .find(|bar| bar.hitbox.is_hovered(window))
            .map(|bar| bar.axis);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            self.paint_edges(bounds, &frame.handle, window);
            for bar in &painted.bars {
                let hot = shared.hot == Some(bar.axis) || dragging == Some(bar.axis);
                let width = if hot { WIDE } else { THIN };
                let across = (bar.edge - INSET - width, width);
                if hot {
                    let track = rect(bar.axis, (bar.start, bar.track), across);
                    window.paint_quad(
                        fill(track, self.color.opacity(0.08)).corner_radii(px(width / 2.)),
                    );
                }
                let alpha = match (dragging == Some(bar.axis), hot) {
                    (true, _) => 0.6,
                    (false, true) => 0.45,
                    _ => 0.28,
                };
                let thumb = rect(bar.axis, (bar.start + bar.thumb.0, bar.thumb.1), across);
                window.paint_quad(
                    fill(thumb, self.color.opacity(alpha)).corner_radii(px(width / 2.)),
                );
            }
        });
        if shared.kinetic.busy() {
            window.request_animation_frame();
        }
    }
}

impl Scroll {
    fn listen(&self, frame: &Frame, painted: &Painted, window: &mut Window) {
        let view = window.current_view();
        let line_height = window.line_height();
        let claims = self.axes.contains(&Axis::Vertical);
        let maps_wheel = self.axes == [Axis::Horizontal];

        window.on_mouse_event(|_: &ScrollWheelEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                CLAIMED.set(false);
            }
        });

        let (handle, shared, hitbox) = (
            frame.handle.clone(),
            frame.shared.clone(),
            painted.hitbox.clone(),
        );
        window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                shared.borrow_mut().wheel_from = to_f32(handle.offset());
                return;
            }
            if !hitbox.should_handle_scroll(window) {
                return;
            }
            let max = handle.max_offset();
            let delta = event.delta.pixel_delta(line_height);
            if maps_wheel && !CLAIMED.get() && delta.x.is_zero() && !delta.y.is_zero() {
                let mut offset = handle.offset();
                offset.x = (offset.x + delta.y).clamp(-max.width, px(0.));
                handle.set_offset(offset);
                cx.notify(view);
            }
            if claims && max.height > px(0.) {
                CLAIMED.set(true);
            }
            let mut shared = shared.borrow_mut();
            let offset = to_f32(handle.offset());
            let max = point(max.width.into(), max.height.into());
            let settings = settings(cx);
            let animated = motion::enabled(cx);
            match event.delta.precise() {
                true if animated && settings.momentum => {
                    let offset = clamp(offset, max);
                    shared
                        .kinetic
                        .touch(Instant::now(), event.touch_phase, offset);
                    cx.notify(view);
                }
                // GPUI has already jumped the whole notch, and nothing has
                // painted since. Put the view back and ease to the target.
                false if animated && settings.smooth_wheel => {
                    let from = shared.wheel_from;
                    let at = shared.kinetic.wheel(Instant::now(), from, offset, max);
                    handle.set_offset(point(px(at.x), px(at.y)));
                    cx.notify(view);
                }
                _ => shared.kinetic.stop(),
            }
        });

        let (handle, shared, hitbox) = (
            frame.handle.clone(),
            frame.shared.clone(),
            painted.hitbox.clone(),
        );
        let bars = painted.bars.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let mut shared = shared.borrow_mut();
            let bar = bars.iter().find(|bar| bar.hitbox.is_hovered(window));
            if bar.is_none() && !hitbox.is_hovered(window) {
                return;
            }
            // A press stops a glide, as a finger on a moving page would.
            shared.kinetic.stop();
            let Some(bar) = bar.filter(|_| event.button == MouseButton::Left) else {
                return;
            };
            cx.stop_propagation();
            let along = f32::from(event.position.along(bar.axis)) - bar.start;
            let (thumb_start, thumb_len) = bar.thumb;
            if (thumb_start..=thumb_start + thumb_len).contains(&along) {
                shared.drag = Some((bar.axis, along - thumb_start));
            } else {
                let scrolled = -f32::from(handle.offset().along(bar.axis));
                let step = bar.view * 0.9 * if along < thumb_start { -1. } else { 1. };
                set_scrolled(&handle, bar.axis, (scrolled + step).clamp(0., bar.max));
            }
            cx.notify(view);
        });

        let (handle, shared) = (frame.handle.clone(), frame.shared.clone());
        let bars = painted.bars.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let shared = shared.borrow();
            if let Some((axis, grab)) = shared.drag {
                if let Some(bar) = bars.iter().find(|bar| bar.axis == axis) {
                    let start = f32::from(event.position.along(axis)) - bar.start - grab;
                    set_scrolled(
                        &handle,
                        axis,
                        scrolled_at(start, bar.track, bar.thumb.1, bar.max),
                    );
                    cx.notify(view);
                }
                return;
            }
            let hot = bars
                .iter()
                .find(|bar| bar.hitbox.is_hovered(window))
                .map(|bar| bar.axis);
            if hot != shared.hot {
                cx.notify(view);
            }
        });

        let shared = frame.shared.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && shared.borrow_mut().drag.take().is_some() {
                cx.notify(view);
            }
        });
    }
}

fn set_scrolled(handle: &ScrollHandle, axis: Axis, scrolled: f32) {
    handle.set_offset(handle.offset().apply_along(axis, |_| px(-scrolled)));
}

fn to_f32(p: Point<Pixels>) -> Point<f32> {
    point(p.x.into(), p.y.into())
}

/// `offset` within a scroll range of `max` on each axis.
pub(super) fn clamp(offset: Point<f32>, max: Point<f32>) -> Point<f32> {
    point(offset.x.clamp(-max.x, 0.), offset.y.clamp(-max.y, 0.))
}

/// A rectangle spanning `along` on `axis` and `across` on the other axis,
/// each given as (start, length).
fn rect(axis: Axis, along: (f32, f32), across: (f32, f32)) -> Bounds<Pixels> {
    let (origin, extent) = match axis {
        Axis::Vertical => (point(across.0, along.0), size(across.1, along.1)),
        Axis::Horizontal => (point(along.0, across.0), size(along.1, across.1)),
    };
    Bounds::new(
        point(px(origin.x), px(origin.y)),
        size(px(extent.width), px(extent.height)),
    )
}

/// The thumb on a track of `track` px, as (start, length). `view` is the
/// visible extent, `max` the scroll range and `scrolled` the distance
/// scrolled. `None` when nothing overflows.
fn thumb(track: f32, view: f32, max: f32, scrolled: f32) -> Option<(f32, f32)> {
    if max < 1. || track <= 0. {
        return None;
    }
    let len = (track * view / (view + max)).max(MIN_THUMB).min(track);
    let start = (track - len) * (scrolled / max).clamp(0., 1.);
    Some((start, len))
}

/// The distance scrolled that puts a thumb of `len` at `start`.
fn scrolled_at(start: f32, track: f32, len: f32, max: f32) -> f32 {
    if track <= len {
        return 0.;
    }
    (start / (track - len)).clamp(0., 1.) * max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchpad_units_use_the_views_wheel_line_height() {
        let mut config = ScrollConfig::default();
        let pixels = |config: ScrollConfig, units, line_height| {
            config
                .platform()
                .touchpad_delta(units)
                .pixel_delta(px(line_height))
        };
        assert_eq!(
            pixels(config, point(10., -10.), 20.),
            point(px(60.), px(-60.))
        );
        let small = pixels(config, point(0.3, -0.3), 20.);
        assert!((f32::from(small.x) - 1.8).abs() < 0.0001);
        assert!((f32::from(small.y) + 1.8).abs() < 0.0001);
        config.settings.trackpad_speed = 150;
        config.settings.wheel_lines = Some(2);
        assert_eq!(
            pixels(config, point(5., -10.), 24.),
            point(px(36.), px(-72.))
        );
    }

    #[test]
    fn thumb_is_proportional_and_tracks_the_offset() {
        // 300 visible of 1200: a quarter of the track.
        assert_eq!(thumb(200., 300., 900., 0.), Some((0., 50.)));
        assert_eq!(thumb(200., 300., 900., 450.), Some((75., 50.)));
        assert_eq!(thumb(200., 300., 900., 900.), Some((150., 50.)));
        assert_eq!(thumb(200., 300., 0., 0.), None);
        // Huge content keeps a grabbable thumb.
        assert_eq!(thumb(200., 300., 1e6, 0.).unwrap().1, MIN_THUMB);
    }

    #[test]
    fn dragging_the_thumb_inverts_its_position() {
        let (start, len) = thumb(200., 300., 900., 300.).unwrap();
        assert!((scrolled_at(start, 200., len, 900.) - 300.).abs() < 1e-3);
        assert_eq!(scrolled_at(-40., 200., len, 900.), 0.);
        assert_eq!(scrolled_at(400., 200., len, 900.), 900.);
    }
}
