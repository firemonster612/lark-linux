//! An interactive 3D preview of OBJ, STL and glTF meshes. A worker loads and
//! normalizes the mesh, and another renders it in software at the view's
//! device size. One render runs at a time: input during a render marks the
//! frame stale and the next render starts when it lands. Dragging renders
//! at one sample per pixel, and a still view refines to 2x2 supersampling.
//!
//! Left drag orbits, Shift, middle or right drag pans, the wheel zooms and a
//! double click resets. The parent owns keyboard shortcuts.

mod math;
mod mesh;
mod raster;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, px, Bounds, Context, Corners, DispatchPhase, Entity, Hsla,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, Rgba,
    ScrollWheelEvent, SharedString, Task, Window,
};
use image::{Frame, RgbaImage};

use super::retired::Retired;
use super::viewer_bar::{bar, tool, FRAME_R};
use crate::ui::theme::Theme;
use crate::ui::widgets::body_text;
use mesh::Mesh;
use raster::{Camera, Style};

/// How long the view stays still before it renders at full quality.
const REFINE_AFTER: Duration = Duration::from_millis(140);
/// Largest rendered side in device pixels.
const MAX_SIDE: f32 = 4096.0;

enum State {
    Loading,
    Failed(SharedString),
    Ready(Arc<Mesh>),
}

struct Drag {
    last: Point<Pixels>,
    pan: bool,
}

/// The render on a worker, if one runs.
enum RenderJob {
    Idle,
    /// `stale` asks for another render when this one lands.
    Running {
        stale: bool,
        task: Task<()>,
    },
}

pub(super) struct Model {
    pub(super) theme: Theme,
    state: State,
    camera: Camera,
    /// The camera has been fitted to the mesh and view since the last reset.
    fitted: bool,
    wireframe: bool,
    /// The latest finished frame, shown stretched to the view until the next.
    frame: Option<Arc<RenderImage>>,
    retired: Retired,
    /// The view's size in device pixels and logical height, from the last layout.
    view: Option<((u32, u32), f32)>,
    /// Supersample the next render. Cleared by input, set once input stops.
    fine: bool,
    drag: Option<Drag>,
    render: RenderJob,
    /// Tells a running render that the preview closed. A running load ends by
    /// itself.
    cancel: Arc<AtomicBool>,
    _load: Task<()>,
    refine_task: Option<Task<()>>,
}

impl Model {
    pub(super) fn supports(path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["obj", "stl", "gltf", "glb"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        })
    }

    pub(super) fn new(path: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let load = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { mesh::load(&path) })
                .await;
            this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(mesh) => State::Ready(Arc::new(mesh)),
                    Err(e) => State::Failed(e.into()),
                };
                this.request(cx);
                cx.notify();
            })
            .ok();
        });
        cx.on_release(|this, cx| {
            this.retired.release(this.frame.take(), cx);
        })
        .detach();
        Model {
            theme,
            state: State::Loading,
            camera: Camera::default(),
            fitted: false,
            wireframe: false,
            frame: None,
            retired: Retired::default(),
            view: None,
            fine: true,
            drag: None,
            render: RenderJob::Idle,
            cancel: Arc::default(),
            _load: load,
            refine_task: None,
        }
    }

    /// Input changed the view: render fast now, and finely once it settles.
    fn interact(&mut self, cx: &mut Context<Self>) {
        self.fine = false;
        self.refine_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFINE_AFTER).await;
            this.update(cx, |this, cx| {
                this.fine = true;
                this.request(cx);
            })
            .ok();
        }));
        self.request(cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.fitted = false;
        self.interact(cx);
    }

    /// Renders the model again with the current camera and theme.
    pub(super) fn request(&mut self, cx: &mut Context<Self>) {
        match &mut self.render {
            RenderJob::Running { stale, .. } => *stale = true,
            RenderJob::Idle => self.start_render(cx),
        }
    }

    fn start_render(&mut self, cx: &mut Context<Self>) {
        let (State::Ready(mesh), Some((size, _))) = (&self.state, self.view) else {
            return;
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let mesh = mesh.clone();
        if !self.fitted {
            self.camera = Camera::fitted(&mesh, size.0 as f32 / size.1 as f32);
            self.fitted = true;
        }
        let camera = self.camera;
        let style = Style {
            base: if self.theme.dark {
                [0.5, 0.53, 0.58]
            } else {
                [0.56, 0.58, 0.62]
            },
            wire: self.wireframe.then(|| srgb(self.theme.accent)),
        };
        let ss = if self.fine { 2 } else { 1 };
        let cancel = self.cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let frame = cx
                .background_executor()
                .spawn(async move { raster::render(&mesh, &camera, &style, size, ss, &cancel) })
                .await;
            this.update(cx, |this, cx| {
                // This task is finishing, so let it run out rather than drop it.
                let stale = match std::mem::replace(&mut this.render, RenderJob::Idle) {
                    RenderJob::Running { stale, task } => {
                        task.detach();
                        stale
                    }
                    RenderJob::Idle => false,
                };
                if let Some(f) = frame.and_then(to_image) {
                    if let Some(old) = this.frame.replace(f) {
                        this.retired.push(old);
                    }
                    cx.notify();
                }
                if stale {
                    this.start_render(cx);
                }
            })
            .ok();
        });
        self.render = RenderJob::Running { stale: false, task };
    }

    /// Records the laid-out size and renders again when it changed.
    fn layout(&mut self, bounds: Bounds<Pixels>, scale: f32, cx: &mut Context<Self>) {
        let side = |v: Pixels| (f32::from(v) * scale).round().clamp(0.0, MAX_SIDE) as u32;
        let view = Some((
            (side(bounds.size.width), side(bounds.size.height)),
            f32::from(bounds.size.height),
        ));
        if view != self.view {
            self.view = view;
            self.request(cx);
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if e.click_count == 2 && e.button == MouseButton::Left {
            return self.reset(cx);
        }
        let pan = e.button != MouseButton::Left || e.modifiers.shift;
        self.drag = Some(Drag {
            last: e.position,
            pan,
        });
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if e.pressed_button.is_none() {
            self.drag = None;
            return;
        }
        let d = e.position - drag.last;
        drag.last = e.position;
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if drag.pan {
            let height = self.view.map_or(500.0, |(_, h)| h);
            self.camera.pan(dx, dy, height);
        } else {
            self.camera.orbit(dx, dy);
        }
        self.interact(cx);
    }

    fn scroll(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
        if dy != 0.0 {
            self.camera.zoom((-dy * 0.004).exp());
            self.interact(cx);
        }
    }

    fn toggle_wireframe(&mut self, cx: &mut Context<Self>) {
        self.wireframe = !self.wireframe;
        self.request(cx);
        cx.notify();
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn srgb(color: Hsla) -> [f32; 3] {
    let c = Rgba::from(color);
    [c.r, c.g, c.b]
}

fn to_image(f: raster::Frame) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(f.width, f.height, f.bgra)?;
    Some(Arc::new(RenderImage::new([Frame::new(buffer)])))
}

/// "12,345 triangles".
fn triangles(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} {}", if n == 1 { "triangle" } else { "triangles" })
}

impl Render for Model {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.retired.next_render() {
            window.drop_image(image).ok();
        }
        let t = &self.theme;
        let entity = cx.entity();
        let width = self
            .view
            .map_or(0.0, |((w, _), _)| w as f32 / window.scale_factor());
        let message = match &self.state {
            State::Loading => Some(SharedString::from("Loading model…")),
            State::Failed(e) => Some(e.clone()),
            State::Ready(_) => None,
        };
        let stats = match &self.state {
            State::Ready(mesh) if width >= 360.0 => Some(triangles(mesh.triangles.len())),
            _ => None,
        };
        let stage = div()
            .id("model-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, _, cx| this.mouse_down(e, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, e, _, cx| this.mouse_down(e, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e, _, cx| this.mouse_down(e, cx)),
            )
            .on_scroll_wheel(cx.listener(|this, e, _, cx| this.scroll(e, cx)))
            .child(view_canvas(entity, self.frame.clone()))
            .when_some(message, |d, m| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(t.fg2)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body_text("model-message", m, t)),
                )
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(FRAME_R))
            .bg(t.paper_low)
            .child(stage)
            .when(matches!(self.state, State::Ready(_)), |d| {
                d.child(controls(t, self.wireframe, stats, width, cx))
            })
    }
}

/// Paints the frame, records the view's size, and follows drags anywhere in
/// the window so a drag that leaves the view keeps turning the model.
fn view_canvas(entity: Entity<Model>, frame: Option<Arc<RenderImage>>) -> impl IntoElement {
    let paint_entity = entity.clone();
    canvas(
        move |bounds, window, cx| {
            let scale = window.scale_factor();
            entity.update(cx, |this, cx| this.layout(bounds, scale, cx));
        },
        move |bounds, _, window, _| {
            if let Some(frame) = frame {
                window
                    .paint_image(bounds, Corners::default(), frame, 0, false)
                    .ok();
            }
            let moves = paint_entity.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    moves.update(cx, |this, cx| this.mouse_move(e, cx));
                }
            });
            let ups = paint_entity;
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    ups.update(cx, |this, _| this.drag = None);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// The triangle count and a usage hint on the left when they fit, Reset and
/// Wireframe on the right.
fn controls(
    t: &Theme,
    wireframe: bool,
    stats: Option<String>,
    width: f32,
    cx: &mut Context<Model>,
) -> impl IntoElement {
    let hint = (width >= 640.0).then_some("Drag to turn · Shift-drag to move · Scroll to zoom");
    let info = stats.map(|s| match hint {
        Some(h) => format!("{s} · {h}"),
        None => s,
    });
    let button = |id: &'static str, label: &'static str, on: bool| {
        tool(id, on, true, t).px(px(8.)).child(label)
    };
    bar(t)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(7.))
                .truncate()
                .children(info.map(|info| body_text("model-info", info, t))),
        )
        .child(
            button("model-reset", "Reset", false)
                .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
        )
        .child(
            button("model-wireframe", "Wireframe", wireframe)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_wireframe(cx))),
        )
}

#[cfg(test)]
mod tests {
    use super::super::{Preview, Slot, Viewer, ViewerKey};
    use super::*;
    use crate::ui::theme;

    #[test]
    fn a_theme_change_shades_the_model_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.obj");
        std::fs::write(&path, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        gpui::Application::headless().run(move |cx| {
            let mut preview = Preview::new(cx);
            let model = cx.new(|cx| Model::new(path.clone(), theme::daylight(), cx));
            preview.viewer = Some(Slot {
                key: ViewerKey {
                    path,
                    viewer: Viewer::Model,
                    is_dir: false,
                    source: None,
                },
                view: Some(model.clone().into()),
                _load: Task::ready(()),
            });
            model.update(cx, |m, cx| {
                let size = gpui::size(px(64.), px(48.));
                m.layout(Bounds::new(Point::default(), size), 1., cx)
            });
            cx.spawn(async move |cx| {
                let settled = async |cx: &mut gpui::AsyncApp| loop {
                    let frame = model.read_with(cx, |m, _| {
                        let idle = matches!(m.render, RenderJob::Idle);
                        m.frame.clone().filter(|_| idle)
                    });
                    if let Some(frame) = frame.unwrap() {
                        break frame.as_bytes(0).unwrap().to_vec();
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await;
                };
                let light = settled(cx).await;
                cx.update(|cx| preview.apply_theme(&theme::graphite(), cx))
                    .unwrap();
                assert!(settled(cx).await != light);
                cx.update(|cx| cx.quit()).unwrap();
            })
            .detach();
        });
        drop(dir);
    }

    #[test]
    fn supports_model_extensions_in_any_case() {
        for name in ["a.obj", "b.STL", "c.gltf", "d.GLB"] {
            assert!(Model::supports(Path::new(name)), "{name}");
        }
        for name in ["a.mtl", "b.png", "obj", "c.fbx"] {
            assert!(!Model::supports(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn triangle_counts_group_thousands() {
        assert_eq!(triangles(1), "1 triangle");
        assert_eq!(triangles(999), "999 triangles");
        assert_eq!(triangles(12_345), "12,345 triangles");
        assert_eq!(triangles(1_234_567), "1,234,567 triangles");
    }
}
