//! The photo stage: the picture, its marks clipped to the picture as the
//! saved copy clips them, and the selected mark's box and handles on top.

use std::{ops::Range, sync::Arc};

use gpui::{
    canvas, div, fill, point, prelude::*, px, quad, size, BorderStyle, Bounds, ContentMask,
    Context, Corners, CursorStyle, DispatchPhase, Hsla, MouseButton, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, RenderImage, SharedString, TextRun, Window,
};

use super::edit::{self, Grip};
use super::marks::{self, Cmd, Label, Mark, Pt, Shape, Tool};
use super::{atlas, export, resolve, Drag, Hover, Photo, TexKey, View};
use crate::ui::preview::viewer_bar::FRAME_R;
use crate::ui::surface;
use crate::ui::widgets::body_text;

/// Side of a magnifier texture at most. Larger lenses are drawn scaled up.
const LENS_TEXTURE_PX: u32 = 768;
/// The same while the lens moves and every move redraws it.
const MOVING_LENS_PX: u32 = 256;
const GRIP_SIDE: f32 = 10.;
const ZOOM_KNOB: Rgb8 = (0x30, 0xa4, 0x6c);

type Rgb8 = (u8, u8, u8);

/// What one paint of the stage draws.
struct Surface {
    texture: Arc<RenderImage>,
    img: (f32, f32),
    view: Option<View>,
    items: Vec<Item>,
    overlay: Overlay,
    accent: Hsla,
}

struct Item {
    lens: Option<(Pt, f32, Arc<RenderImage>)>,
    redaction: Option<marks::Redaction>,
    outlines: Vec<marks::Outline>,
    label: Option<(Pt, (f32, f32), Arc<RenderImage>)>,
}

/// Selection and hover decorations, in source pixels.
#[derive(Default)]
struct Overlay {
    hover: Option<(Pt, Pt)>,
    frame: Option<(Pt, Pt)>,
    grips: Vec<(Grip, Pt)>,
    badge: Option<(Pt, SharedString)>,
}

impl Photo {
    pub(super) fn stage(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cursor = self.cursor();
        let message = match &self.state {
            super::State::Loading => Some(("Loading…".into(), false)),
            super::State::Failed(e) => Some((e.clone(), true)),
            super::State::Ready(_) => None,
        };
        self.want_original(window.scale_factor(), cx);
        let surface = self.surface(window);
        let field = self.text_field_at();
        let hint = self.hint();
        let notice = self.notice.as_ref().map(|n| (n.text.clone(), n.error));
        let stage = self.stage.clone();
        let dragging = self.drag.is_some().then(|| cx.entity().downgrade());
        let t = &self.theme;

        div()
            .id("photo-stage")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, e, window, cx| p.press(e, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|p, e, window, cx| p.press(e, window, cx)),
            )
            .on_mouse_move(cx.listener(|p, e, _, cx| p.hover_at(e, cx)))
            .on_hover(cx.listener(|p, hovered: &bool, _, cx| {
                if !hovered && p.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|p, e, _, cx| p.wheel(e, cx)))
            .child(
                canvas(
                    move |bounds, window, _| {
                        // The toolbar's zoom was drawn for the old size.
                        if stage.replace(bounds).size != bounds.size {
                            window.request_animation_frame();
                        }
                    },
                    move |bounds, (), window, cx| {
                        if let Some(surface) = surface {
                            surface.paint(bounds, window, cx);
                        }
                        let Some(this) = dragging else {
                            return;
                        };
                        let moved = this.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                moved.update(cx, |p, cx| p.drag_to(e, cx)).ok();
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                this.update(cx, |p, cx| p.release(cx)).ok();
                            }
                        });
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when_some(message, |d, (text, error)| {
                d.child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(px(24.))
                        .text_color(if error { t.error } else { t.fg2 })
                        .child(body_text("photo-message", text, t)),
                )
            })
            .when_some(field, |d, (x, y)| {
                let field = self.typing.as_ref().map(|typing| {
                    typing
                        .field
                        .render(t, true, "Type a label", cx, |p: &mut Photo| {
                            p.typing.as_mut().map(|t| &mut t.field)
                        })
                });
                d.child(
                    div()
                        .id("photo-text")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(FIELD_W))
                        .h(px(FIELD_H))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded(px(5.))
                        .bg(t.window_bg)
                        .border_1()
                        .border_color(t.focus)
                        .text_size(px(13.))
                        .text_color(t.fg)
                        .cursor(CursorStyle::IBeam)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|p, e: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(t) = &mut p.typing {
                                    t.field.mouse_down(
                                        e.position.x,
                                        e.click_count,
                                        e.modifiers.shift,
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .children(field),
                )
            })
            .when_some(
                notice.or(hint.map(|h| (h.into(), false))),
                |d, (text, error)| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(10.))
                            .w_full()
                            .px(px(12.))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id("photo-notice")
                                    .max_w(px(560.))
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(5.))
                                    .bg(t.window_bg)
                                    .shadow(surface::raise(t))
                                    .text_size(px(12.))
                                    .text_color(if error { t.error } else { t.fg })
                                    .truncate()
                                    // Keep drawing clicks from landing behind it.
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(body_text("photo-notice-text", text, t)),
                            ),
                    )
                },
            )
    }

    fn cursor(&self) -> CursorStyle {
        match &self.drag {
            Some(Drag::Pan { .. } | Drag::Label { .. } | Drag::Shape { grip: None, .. }) => {
                CursorStyle::ClosedHand
            }
            Some(Drag::Shape { grip: Some(g), .. }) => grip_cursor(*g),
            Some(Drag::Draw(_)) => CursorStyle::Crosshair,
            None => match self.hover {
                Some(Hover::Grip(g)) => grip_cursor(g),
                Some(Hover::Mark(_)) => CursorStyle::OpenHand,
                None => self.tool_cursor(),
            },
        }
    }

    fn tool_cursor(&self) -> CursorStyle {
        match self.tool {
            Tool::Select => CursorStyle::Arrow,
            Tool::Text => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        }
    }

    /// A short tip for what the pointer or selection allows.
    fn hint(&self) -> Option<&'static str> {
        if self.typing.is_some() {
            return Some("Type your text, then press Enter or Esc");
        }
        if self.drag.is_some() {
            return None;
        }
        if let Some(m) = self.selected.and_then(|i| self.history.marks.get(i)) {
            return Some(match m.shape {
                Shape::Lens { .. } => {
                    "Drag the lens to look elsewhere · corner knob resizes · green knob zooms"
                }
                Shape::Arrow { .. } => "Drag the ends to aim · drag the middle dot to bend",
                Shape::Text { .. } => "Double-click or Enter to edit · corners resize",
                _ => "Drag to move · handles reshape · arrows nudge · Delete removes",
            });
        }
        matches!(self.hover, Some(Hover::Mark(_)))
            .then_some("Click to select and reshape, or drag to move")
    }

    /// Where the field for the label being typed goes: under the label, or
    /// above it near the bottom of the stage.
    fn text_field_at(&self) -> Option<(f32, f32)> {
        let typing = self.typing.as_ref()?;
        let view = self.current_view()?;
        let m = self.history.marks.get(typing.index)?;
        let (lo, hi) = edit::frame(m, &|l| self.measure(l))?;
        let (stage_w, stage_h) = self.stage_size();
        let (left, top) = view.to_local(lo);
        let (_, bottom) = view.to_local(hi);
        let y = if bottom + 8. + FIELD_H <= stage_h {
            bottom + 8.
        } else {
            top - 8. - FIELD_H
        };
        let x = left.clamp(4., (stage_w - FIELD_W - 4.).max(4.));
        Some((x, y.clamp(4., (stage_h - FIELD_H - 4.).max(4.))))
    }

    fn surface(&mut self, window: &Window) -> Option<Surface> {
        let picture = self.picture()?;
        let (texture, img, image) = (
            picture.texture.clone(),
            picture.dims(),
            picture.pixels().cloned(),
        );
        let view = self.current_view()?;
        let scale = window.scale_factor();
        let draft = self.draft();
        let marks: Vec<Mark> = self
            .history
            .marks
            .iter()
            .chain(draft.as_ref())
            .cloned()
            .collect();
        let redactions: Vec<_> = marks.iter().filter_map(Mark::redaction).collect();
        let moving = match self.drag {
            Some(Drag::Shape { index, .. }) => Some(index),
            Some(Drag::Draw(_)) => Some(self.history.marks.len()),
            _ => None,
        };
        let items = marks
            .iter()
            .enumerate()
            .map(|(i, m)| Item {
                lens: match m.shape {
                    Shape::Lens {
                        center,
                        radius,
                        zoom,
                    } => {
                        let most = if moving == Some(i) {
                            MOVING_LENS_PX
                        } else {
                            LENS_TEXTURE_PX
                        };
                        // Steps of two, so zooming seldom needs a new one.
                        let side = (2. * radius * view.zoom * scale).ceil() as u32;
                        let side = side.clamp(16, most).next_power_of_two().min(most);
                        let hidden = export::redactions_in(&redactions, center, radius, zoom);
                        let key = [center.x, center.y, radius, zoom].map(f32::to_bits);
                        let key =
                            TexKey::Lens([key[0], key[1], key[2], key[3], side], hidden.clone());
                        let image = image.as_ref();
                        self.textures
                            .get(key, || {
                                atlas::texture(export::lens_pixels(
                                    image?, &hidden, center, radius, zoom, side,
                                ))
                            })
                            .map(|t| (center, radius, t))
                    }
                    _ => None,
                },
                redaction: m.redaction(),
                outlines: m.outlines(),
                label: m.label().and_then(|l| self.label_texture(m, l)),
            })
            .collect();
        Some(Surface {
            texture,
            img,
            view: self.view,
            items,
            overlay: self.overlay(),
            accent: self.theme.accent,
        })
    }

    fn label_texture(
        &mut self,
        m: &Mark,
        label: Label,
    ) -> Option<(Pt, (f32, f32), Arc<RenderImage>)> {
        let bitmap = self.label_bitmap(&label);
        let dims = (bitmap.width() as f32, bitmap.height() as f32);
        let texture = self.textures.get(TexKey::Label(label), || {
            atlas::texture(atlas::screen_copy(&bitmap))
        })?;
        Some((m.label_at(dims), dims, texture))
    }

    fn overlay(&self) -> Overlay {
        let measure = |l: &Label| self.measure(l);
        let mut overlay = Overlay::default();
        if let Some(Hover::Mark(i)) = self.hover {
            if self.selected != Some(i) && self.drag.is_none() {
                overlay.hover = self.history.marks.get(i).map(|m| edit::bounds(m, &measure));
            }
        }
        let Some(m) = self.selected.and_then(|i| self.history.marks.get(i)) else {
            return overlay;
        };
        overlay.frame = edit::frame(m, &measure);
        overlay.grips = edit::grips(m, &measure);
        if let Shape::Lens { zoom, .. } = m.shape {
            let knob = overlay.grips.iter().find(|(g, _)| *g == Grip::Zoom);
            overlay.badge = knob.map(|&(_, p)| (p, format!("{zoom:.1}×").into()));
        }
        overlay
    }
}

const FIELD_W: f32 = 220.;
const FIELD_H: f32 = 28.;

fn grip_cursor(g: Grip) -> CursorStyle {
    match g {
        Grip::Corner(0 | 2) | Grip::Radius => CursorStyle::ResizeUpLeftDownRight,
        Grip::Corner(_) => CursorStyle::ResizeUpRightDownLeft,
        Grip::Edge(0 | 2) | Grip::Zoom => CursorStyle::ResizeUpDown,
        Grip::Edge(_) => CursorStyle::ResizeLeftRight,
        Grip::From | Grip::To | Grip::Bend => CursorStyle::Crosshair,
    }
}

impl Surface {
    fn paint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
        let stage = (bounds.size.width.into(), bounds.size.height.into());
        let v = resolve(self.view, self.img, stage);
        let o = bounds.origin;
        let to_screen = |p: Pt| point(o.x + px(v.x + p.x * v.zoom), o.y + px(v.y + p.y * v.zoom));
        let picture = Bounds::new(
            to_screen(Pt::new(0., 0.)),
            size(px(self.img.0 * v.zoom), px(self.img.1 * v.zoom)),
        );
        let texture_size = self.texture.size(0);
        let scale = window.scale_factor();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // The saved copy ends at the picture's edges, so marks do too.
            window.with_content_mask(Some(ContentMask { bounds: picture }), |window| {
                window
                    .paint_image(picture, Corners::all(px(FRAME_R)), self.texture, 0, false)
                    .ok();
                for item in self.items {
                    if let Some(redaction) = item.redaction {
                        // Cover every texture sample that can contain a redacted pixel,
                        // including the thumbnail and GPU filters at the box edges.
                        let span = |range: Range<i32>,
                                    source: f32,
                                    texels: i32,
                                    origin: Pixels,
                                    length: Pixels| {
                            let texels = texels as f32;
                            let first = (range.start as f32 * texels / source).floor() - 0.5;
                            let last = (range.end as f32 * texels / source).ceil() + 0.5;
                            let left = (f32::from(origin) * scale).floor();
                            let step = (f32::from(length) * scale).ceil() / texels;
                            (
                                px((left + first * step).floor() / scale),
                                px((left + last * step).ceil() / scale),
                            )
                        };
                        let (left, right) = span(
                            redaction.x,
                            self.img.0,
                            texture_size.width.0,
                            picture.origin.x,
                            picture.size.width,
                        );
                        let (top, bottom) = span(
                            redaction.y,
                            self.img.1,
                            texture_size.height.0,
                            picture.origin.y,
                            picture.size.height,
                        );
                        let cover = Bounds::new(point(left, top), size(right - left, bottom - top));
                        window.paint_quad(fill(cover, rgb(redaction.color)));
                        continue;
                    }
                    if let Some((center, radius, image)) = item.lens {
                        let r = radius * v.zoom;
                        let c = to_screen(center);
                        let square = Bounds::new(
                            point(c.x - px(r), c.y - px(r)),
                            size(px(2. * r), px(2. * r)),
                        );
                        window
                            .paint_image(square, Corners::all(px(r)), image, 0, false)
                            .ok();
                    }
                    for outline in item.outlines {
                        let paint = match outline.paint {
                            marks::Paint::Stroke(w) => marks::Paint::Stroke((w * v.zoom).max(0.75)),
                            fill => fill,
                        };
                        let color = Hsla::from(rgb(outline.color)).opacity(outline.alpha);
                        paint_cmds(window, &outline.cmds, paint, color, &to_screen);
                    }
                    if let Some((at, dims, image)) = item.label {
                        let area = Bounds::new(
                            to_screen(at),
                            size(px(dims.0 * v.zoom), px(dims.1 * v.zoom)),
                        );
                        window
                            .paint_image(area, Corners::default(), image, 0, false)
                            .ok();
                    }
                }
            });
            self.overlay.paint(self.accent, &to_screen, window, cx);
        });
    }
}

impl Overlay {
    fn paint(
        self,
        accent: Hsla,
        to_screen: &dyn Fn(Pt) -> Point<Pixels>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        let rect = |(lo, hi): (Pt, Pt), grow: f32| {
            let (a, b) = (to_screen(lo), to_screen(hi));
            Bounds::from_corners(
                point(a.x - px(grow), a.y - px(grow)),
                point(b.x + px(grow), b.y + px(grow)),
            )
        };
        if let Some(b) = self.hover {
            window.paint_quad(quad(
                rect(b, 3.),
                px(3.),
                gpui::transparent_black(),
                px(1.),
                accent.opacity(0.7),
                BorderStyle::Dashed,
            ));
        }
        if let Some(f) = self.frame {
            window.paint_quad(quad(
                rect(f, 0.),
                px(0.),
                gpui::transparent_black(),
                px(1.),
                accent,
                BorderStyle::Solid,
            ));
        }
        let white = gpui::white();
        for (grip, at) in self.grips {
            let c = to_screen(at);
            let (side, round, fill, border) = match grip {
                Grip::Corner(_) | Grip::Edge(_) => (GRIP_SIDE - 1., false, white, accent),
                Grip::Bend => (GRIP_SIDE + 1., true, accent, white),
                Grip::Zoom => (GRIP_SIDE + 2., true, Hsla::from(rgb8(ZOOM_KNOB)), white),
                Grip::From | Grip::To | Grip::Radius => (GRIP_SIDE, true, white, accent),
            };
            let box_at = |s: f32| {
                Bounds::new(
                    point(c.x - px(s / 2.), c.y - px(s / 2.)),
                    size(px(s), px(s)),
                )
            };
            let corner = |s: f32| px(if round { s / 2. } else { 2. });
            // A soft dark ring keeps white handles visible on white pictures.
            window.paint_quad(quad(
                box_at(side + 2.),
                corner(side + 2.),
                gpui::black().opacity(0.25),
                px(0.),
                gpui::transparent_black(),
                BorderStyle::Solid,
            ));
            window.paint_quad(quad(
                box_at(side),
                corner(side),
                fill,
                px(1.5),
                border,
                BorderStyle::Solid,
            ));
        }
        if let Some((at, text)) = self.badge {
            let c = to_screen(at);
            let style = window.text_style();
            let run = TextRun {
                color: white,
                ..style.to_run(text.len())
            };
            let line = window.text_system().shape_line(text, px(11.), &[run], None);
            let (h, pad) = (px(18.), px(6.));
            let pill = Bounds::new(
                point(c.x + px(GRIP_SIDE), c.y - h / 2.),
                size(line.width + pad * 2., h),
            );
            window.paint_quad(quad(
                pill,
                h / 2.,
                gpui::black().opacity(0.72),
                px(0.),
                gpui::transparent_black(),
                BorderStyle::Solid,
            ));
            line.paint(point(pill.origin.x + pad, pill.origin.y), h, window, cx)
                .ok();
        }
    }
}

pub(super) fn paint_cmds(
    window: &mut Window,
    cmds: &[Cmd],
    paint: marks::Paint,
    color: Hsla,
    map: &dyn Fn(Pt) -> Point<Pixels>,
) {
    let mut b = match paint {
        marks::Paint::Stroke(w) => PathBuilder::stroke(px(w)),
        marks::Paint::Fill => PathBuilder::fill(),
    };
    for cmd in cmds {
        match *cmd {
            Cmd::Move(p) => b.move_to(map(p)),
            Cmd::Line(p) => b.line_to(map(p)),
            Cmd::Quad { ctrl, to } => b.curve_to(map(to), map(ctrl)),
            Cmd::Cubic { c1, c2, to } => b.cubic_bezier_to(map(to), map(c1), map(c2)),
            Cmd::Close => b.close(),
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

pub(super) fn rgb(c: marks::Rgb) -> gpui::Rgba {
    rgb8((c.0, c.1, c.2))
}

fn rgb8((r, g, b): Rgb8) -> gpui::Rgba {
    gpui::Rgba {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a: 1.,
    }
}
