//! The photo editor's fixed-height toolbar. In a narrow window the color
//! and size pickers fold into one button each that unfolds in place.

use gpui::{canvas, div, point, prelude::*, px, Context, Div, ElementId, MouseButton, Stateful};

use super::edit::Order;
use super::marks::{self, Cmd, Pt, Tool, COLORS, LENS_ZOOM, WIDTHS};
use super::stage::{paint_cmds, rgb};
use super::{Photo, Picker, ZOOM_STEP};
use crate::ui::preview::viewer_bar::{divider, tool};
use crate::ui::surface;
use crate::ui::widgets::controls::button;
use crate::ui::widgets::tip;

/// Below this width the pickers fold.
const COMPACT_W: f32 = 640.;

impl Photo {
    pub(in crate::ui::preview) fn toolbar(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let compact = width < COMPACT_W;
        let ready = self.picture().is_some();
        let selected = self.selected.is_some();
        let can_undo = ready && self.history.can_undo();
        let can_redo = ready && self.history.can_redo();
        let can_save = ready && !self.history.marks.is_empty() && !self.saving;
        let zoom = self.current_view().map(|v| v.zoom);
        // The pickers style the selected mark, or else the next one drawn.
        let subject = self
            .selected
            .and_then(|i| self.history.marks.get(i))
            .map_or(self.tool, marks::Mark::tool);

        let tools = group().children(Tool::ALL.iter().enumerate().map(|(i, &tool)| {
            self.button(
                ("photo-tool", i),
                tool.label(),
                Glyph::Tool(tool),
                self.tool == tool,
                true,
            )
            .on_click(cx.listener(move |p, _, _, cx| {
                p.set_tool(tool);
                cx.notify();
            }))
        }));

        let fold = |picker: Picker| compact && self.unfolded != Some(picker);
        let swatch = |i: usize, folded: bool| {
            let (name, c) = COLORS[i];
            let on = !folded && i == self.color;
            // The ring a chosen tag wears in the menus.
            let chosen = vec![
                surface::ring(t.fg, 3.5),
                surface::ring(t.glass(false).0, 2.),
            ];
            tool(("photo-color", i), false, true, t)
                .child(
                    div()
                        .size(px(16.))
                        .rounded_full()
                        .bg(rgb(c))
                        .border_1()
                        .border_color(t.line)
                        .when(on, |d| d.shadow(chosen)),
                )
                .tooltip(tip(if folded { "Color" } else { name }, t))
                .on_click(cx.listener(move |p, _, _, cx| {
                    if folded {
                        p.unfolded = Some(Picker::Colors);
                    } else {
                        p.set_color(i);
                    }
                    cx.notify();
                }))
        };
        let colors = if fold(Picker::Colors) {
            group().child(swatch(self.color, true))
        } else {
            group().children((0..COLORS.len()).map(|i| swatch(i, false)))
        };

        let size_names: [&'static str; 3] = match subject {
            Tool::Text => ["Small text", "Medium text", "Large text"],
            Tool::Step => ["Small", "Medium", "Large"],
            _ => WIDTHS.map(|w| w.0),
        };
        let width_button = |i: usize, folded: bool| {
            self.button(
                ("photo-width", i),
                if folded { "Size" } else { size_names[i] },
                Glyph::Width(i),
                !folded && i == self.width,
                true,
            )
            .on_click(cx.listener(move |p, _, _, cx| {
                if folded {
                    p.unfolded = Some(Picker::Widths);
                } else {
                    p.set_width(i);
                }
                cx.notify();
            }))
        };
        let sizes = if fold(Picker::Widths) {
            group().child(width_button(self.width, true))
        } else {
            group().children((0..WIDTHS.len()).map(|i| width_button(i, false)))
        };
        let lens_zoom = group()
            .child(
                self.button(
                    "photo-lens-less",
                    "Magnify less",
                    Glyph::ZoomOut,
                    false,
                    true,
                )
                .on_click(cx.listener(|p, _, _, cx| {
                    p.step_lens_zoom(1. / ZOOM_STEP);
                    cx.notify();
                })),
            )
            .child(
                self.label_button("photo-lens-zoom", format!("{:.1}×", self.lens_zoom()))
                    .tooltip(tip("Magnification (click for 2.5×)", t))
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.set_lens_zoom(LENS_ZOOM);
                        cx.notify();
                    })),
            )
            .child(
                self.button(
                    "photo-lens-more",
                    "Magnify more",
                    Glyph::ZoomIn,
                    false,
                    true,
                )
                .on_click(cx.listener(|p, _, _, cx| {
                    p.step_lens_zoom(ZOOM_STEP);
                    cx.notify();
                })),
            );
        let style = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .when(subject != Tool::Select, |d| d.child(colors))
            .when(
                !matches!(subject, Tool::Select | Tool::Redact | Tool::Lens),
                |d| d.child(sizes),
            )
            .when(subject == Tool::Lens, |d| d.child(lens_zoom));

        let action = |id: &'static str, label: &'static str, g: Glyph, enabled: bool| {
            self.button(id, label, g, false, enabled)
        };
        let history = div()
            .flex()
            .flex_none()
            .child(
                action("photo-undo", "Undo (Ctrl+Z)", Glyph::Undo, can_undo).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.step_history(true);
                        cx.notify();
                    },
                )),
            )
            .child(
                action("photo-redo", "Redo (Ctrl+Shift+Z)", Glyph::Redo, can_redo).on_click(
                    cx.listener(|p, _, _, cx| {
                        p.step_history(false);
                        cx.notify();
                    }),
                ),
            );
        let arrange = div()
            .flex()
            .flex_none()
            .child(
                action(
                    "photo-duplicate",
                    "Duplicate (Ctrl+D)",
                    Glyph::Duplicate,
                    true,
                )
                .on_click(cx.listener(|p, _, _, cx| {
                    p.duplicate_selected();
                    cx.notify();
                })),
            )
            .child(
                action("photo-front", "Bring to front", Glyph::Front, true).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.arrange_selected(Order::Front);
                        cx.notify();
                    },
                )),
            )
            .child(
                action("photo-back", "Send to back", Glyph::Back, true).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.arrange_selected(Order::Back);
                        cx.notify();
                    },
                )),
            )
            .child(
                action("photo-delete", "Delete (Del)", Glyph::Delete, true).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.delete_selected();
                        cx.notify();
                    },
                )),
            );

        let percent = zoom.map_or("–".to_string(), |z| format!("{:.0}%", z * 100.));
        let zooms = div()
            .flex()
            .flex_none()
            .items_center()
            .child(
                action("photo-zoom-out", "Zoom out", Glyph::ZoomOut, ready).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.zoom_by(1. / ZOOM_STEP, None);
                        cx.notify();
                    },
                )),
            )
            .child(
                self.label_button("photo-actual", percent)
                    .tooltip(tip("Actual size", t))
                    .on_click(cx.listener(|p, _, _, cx| {
                        if let Some(v) = p.current_view() {
                            p.zoom_by(1. / v.zoom, None);
                            cx.notify();
                        }
                    })),
            )
            .child(
                action("photo-zoom-in", "Zoom in", Glyph::ZoomIn, ready).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.zoom_by(ZOOM_STEP, None);
                        cx.notify();
                    },
                )),
            )
            .child(
                self.button(
                    "photo-fit",
                    "Fit to window",
                    Glyph::Fit,
                    self.view.is_none() && ready,
                    ready,
                )
                .on_click(cx.listener(|p, _, _, cx| {
                    p.view = None;
                    cx.notify();
                })),
            );

        let label = if self.saving {
            "Saving…"
        } else {
            "Save copy"
        };
        let save = button("photo-save", label, true, can_save, t)
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .when(can_save, |d| {
                d.active(|d| d.opacity(0.76))
                    .on_click(cx.listener(|p, _, _, cx| p.save(cx)))
            })
            .tooltip(tip(
                "Save a full-size PNG copy next to the original (Ctrl+S)",
                t,
            ));

        let row = |id| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(32.))
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .child(crate::ui::scroll::horizontal(
                row("photo-drawing-tools").child(tools).child(style),
                None,
                t.fg,
            ))
            .child(crate::ui::scroll::horizontal(
                row("photo-preview-actions")
                    .child(history)
                    .when(selected, |d| d.child(divider(t)).child(arrange))
                    .child(div().flex_1())
                    .child(zooms)
                    .child(save),
                None,
                t.fg,
            ))
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        g: Glyph,
        on: bool,
        enabled: bool,
    ) -> Stateful<Div> {
        let t = &self.theme;
        tool(id, on, enabled, t)
            .tooltip(tip(label, t))
            .child(glyph(g))
    }

    fn label_button(&self, id: &'static str, text: String) -> Stateful<Div> {
        tool(id, false, true, &self.theme)
            .min_w(px(44.))
            .px(px(4.))
            .child(text)
    }
}

fn group() -> Div {
    div().flex().flex_none().items_center().gap(px(1.))
}

// ----- Toolbar glyphs, drawn as paths in a 16 px box -----

#[derive(Clone, Copy)]
enum Glyph {
    Tool(Tool),
    Width(usize),
    Undo,
    Redo,
    Duplicate,
    Front,
    Back,
    Delete,
    ZoomIn,
    ZoomOut,
    Fit,
}

/// Drawn in the color of the text around it, so it inks with its button.
fn glyph(g: Glyph) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let o = bounds.origin;
            let color = window.text_style().color;
            let map = |p: Pt| point(o.x + px(p.x), o.y + px(p.y));
            for (cmds, paint, alpha) in glyph_paths(g) {
                paint_cmds(window, &cmds, paint, color.opacity(alpha), &map);
            }
        },
    )
    .size(px(16.))
    .flex_none()
}

fn glyph_paths(g: Glyph) -> Vec<(Vec<Cmd>, marks::Paint, f32)> {
    use marks::Paint::{Fill, Stroke};
    let p = Pt::new;
    let line = |pts: &[(f32, f32)]| -> Vec<Cmd> {
        pts.iter()
            .enumerate()
            .map(|(i, &(x, y))| {
                if i == 0 {
                    Cmd::Move(p(x, y))
                } else {
                    Cmd::Line(p(x, y))
                }
            })
            .collect()
    };
    let s = |cmds| (cmds, Stroke(1.5), 1.);
    let shape = |pts: &[(f32, f32)]| {
        let mut cmds = line(pts);
        cmds.push(Cmd::Close);
        cmds
    };
    let fill = |pts: &[(f32, f32)]| (shape(pts), Fill, 1.);
    let square = |x: f32, y: f32, side: f32| {
        shape(&[(x, y), (x + side, y), (x + side, y + side), (x, y + side)])
    };
    let undo = || {
        vec![
            s(line(&[(5.5, 2.5), (2., 6.), (5.5, 9.5)])),
            s(vec![
                Cmd::Move(p(2.5, 6.)),
                Cmd::Line(p(10., 6.)),
                Cmd::Quad {
                    ctrl: p(14., 6.),
                    to: p(14., 9.75),
                },
                Cmd::Quad {
                    ctrl: p(14., 13.5),
                    to: p(10., 13.5),
                },
                Cmd::Line(p(6., 13.5)),
            ]),
        ]
    };
    match g {
        Glyph::Tool(Tool::Select) => vec![fill(&[
            (3.5, 1.5),
            (3.5, 13.),
            (6.5, 10.25),
            (8.75, 14.75),
            (10.5, 13.9),
            (8.3, 9.5),
            (12.5, 9.5),
        ])],
        Glyph::Tool(Tool::Marker) => vec![s(vec![
            Cmd::Move(p(2., 12.)),
            Cmd::Quad {
                ctrl: p(4.5, 3.),
                to: p(8., 8.),
            },
            Cmd::Quad {
                ctrl: p(11.5, 13.),
                to: p(14., 4.),
            },
        ])],
        Glyph::Tool(Tool::Highlighter) => vec![
            (line(&[(2., 8.), (14., 8.)]), Stroke(7.), 0.4),
            s(line(&[(4.5, 8.), (11.5, 8.)])),
        ],
        Glyph::Tool(Tool::Arrow) => vec![
            s(line(&[(2.5, 13.5), (10., 6.)])),
            fill(&[(14., 2.), (12.5, 9.), (7., 3.5)]),
        ],
        Glyph::Tool(Tool::Curve) => vec![
            s(vec![
                Cmd::Move(p(2., 14.)),
                Cmd::Quad {
                    ctrl: p(2.5, 4.5),
                    to: p(10.5, 4.5),
                },
            ]),
            fill(&[(15., 4.5), (10., 1.5), (10., 7.5)]),
        ],
        Glyph::Tool(Tool::Rect) => vec![s(shape(&[
            (2.5, 3.5),
            (13.5, 3.5),
            (13.5, 12.5),
            (2.5, 12.5),
        ]))],
        Glyph::Tool(Tool::Ellipse) => vec![s(marks::ellipse(p(8., 8.), 6., 4.75))],
        Glyph::Tool(Tool::Redact) => vec![(
            shape(&[(2., 4.), (14., 4.), (14., 12.), (2., 12.)]),
            Fill,
            1.,
        )],
        Glyph::Tool(Tool::Text) => vec![
            (line(&[(3., 3.25), (13., 3.25)]), Stroke(2.), 1.),
            (line(&[(8., 3.25), (8., 13.5)]), Stroke(2.), 1.),
            s(line(&[(5.75, 13.5), (10.25, 13.5)])),
        ],
        Glyph::Tool(Tool::Step) => vec![
            s(marks::ellipse(p(8., 8.), 6.25, 6.25)),
            s(line(&[(6.5, 6.), (8.25, 4.75), (8.25, 11.5)])),
        ],
        Glyph::Tool(Tool::Lens) => vec![
            s(marks::ellipse(p(6.5, 6.5), 4.5, 4.5)),
            (line(&[(10., 10.), (14.5, 14.5)]), Stroke(2.25), 1.),
            s(line(&[(4.5, 6.5), (8.5, 6.5)])),
            s(line(&[(6.5, 4.5), (6.5, 8.5)])),
        ],
        Glyph::Width(i) => vec![(line(&[(2., 8.), (14., 8.)]), Stroke([1.5, 3., 5.][i]), 1.)],
        Glyph::Undo => undo(),
        Glyph::Redo => undo()
            .into_iter()
            .map(|(cmds, paint, alpha)| (cmds.into_iter().map(mirror).collect(), paint, alpha))
            .collect(),
        Glyph::Duplicate => vec![
            s(square(5.5, 5.5, 8.5)),
            s(line(&[(2.5, 10.5), (2.5, 2.5), (10.5, 2.5)])),
        ],
        Glyph::Front => vec![
            (square(2.5, 2.5, 8.), Stroke(1.25), 0.55),
            (square(5.5, 5.5, 8.), Fill, 1.),
        ],
        Glyph::Back => vec![(square(2.5, 2.5, 8.), Fill, 0.55), s(square(5.5, 5.5, 8.))],
        Glyph::Delete => vec![
            s(line(&[(2.5, 4.25), (13.5, 4.25)])),
            s(line(&[(6., 4.25), (6., 2.25), (10., 2.25), (10., 4.25)])),
            s(line(&[(4., 4.25), (4.75, 14.), (11.25, 14.), (12., 4.25)])),
        ],
        Glyph::ZoomIn => vec![
            s(line(&[(3., 8.), (13., 8.)])),
            s(line(&[(8., 3.), (8., 13.)])),
        ],
        Glyph::ZoomOut => vec![s(line(&[(3., 8.), (13., 8.)]))],
        Glyph::Fit => vec![
            s(line(&[(2., 6.), (2., 2.), (6., 2.)])),
            s(line(&[(10., 2.), (14., 2.), (14., 6.)])),
            s(line(&[(14., 10.), (14., 14.), (10., 14.)])),
            s(line(&[(6., 14.), (2., 14.), (2., 10.)])),
        ],
    }
}

fn mirror(cmd: Cmd) -> Cmd {
    let m = |p: Pt| Pt::new(16. - p.x, p.y);
    match cmd {
        Cmd::Move(p) => Cmd::Move(m(p)),
        Cmd::Line(p) => Cmd::Line(m(p)),
        Cmd::Quad { ctrl, to } => Cmd::Quad {
            ctrl: m(ctrl),
            to: m(to),
        },
        Cmd::Cubic { c1, c2, to } => Cmd::Cubic {
            c1: m(c1),
            c2: m(c2),
            to: m(to),
        },
        Cmd::Close => Cmd::Close,
    }
}
