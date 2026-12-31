//! Annotations in source pixel coordinates, and the vector outlines both the
//! screen and the PNG export draw from. Strokes use butt caps and miter joins
//! in both backends; round ends are explicit dots, so the two match. Text and
//! step numbers are bitmaps from `labels`, placed by `Mark::label_at`.

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const fn new(x: f32, y: f32) -> Self {
        Pt { x, y }
    }

    pub fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }

    pub fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }

    pub fn scale(self, k: f32) -> Pt {
        Pt::new(self.x * k, self.y * k)
    }

    pub fn mid(self, o: Pt) -> Pt {
        self.add(o).scale(0.5)
    }

    pub fn dist(self, o: Pt) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }

    pub fn len(self) -> f32 {
        self.x.hypot(self.y)
    }

    pub fn unit(self) -> Pt {
        let len = self.len();
        if len > f32::EPSILON {
            self.scale(1. / len)
        } else {
            Pt::new(1., 0.)
        }
    }

    /// Rotated a quarter turn counterclockwise on screen (y points down).
    pub fn perp(self) -> Pt {
        Pt::new(self.y, -self.x)
    }

    pub fn min(self, o: Pt) -> Pt {
        Pt::new(self.x.min(o.x), self.y.min(o.y))
    }

    pub fn max(self, o: Pt) -> Pt {
        Pt::new(self.x.max(o.x), self.y.max(o.y))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Marker,
    Highlighter,
    Arrow,
    Curve,
    Rect,
    Ellipse,
    Redact,
    Text,
    Step,
    Lens,
}

impl Tool {
    pub const ALL: [Tool; 11] = [
        Tool::Select,
        Tool::Marker,
        Tool::Highlighter,
        Tool::Arrow,
        Tool::Curve,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Redact,
        Tool::Text,
        Tool::Step,
        Tool::Lens,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select, move and pan (V)",
            Tool::Marker => "Pen (P)",
            Tool::Highlighter => "Highlighter (H)",
            Tool::Arrow => "Arrow (A)",
            Tool::Curve => "Curved arrow (C)",
            Tool::Rect => "Rectangle (R)",
            Tool::Ellipse => "Ellipse (O)",
            Tool::Redact => "Redact with a solid box (X)",
            Tool::Text => "Text (T)",
            Tool::Step => "Numbered step (N)",
            Tool::Lens => "Magnifier (M)",
        }
    }

    pub fn shortcut(self) -> char {
        match self {
            Tool::Select => 'v',
            Tool::Marker => 'p',
            Tool::Highlighter => 'h',
            Tool::Arrow => 'a',
            Tool::Curve => 'c',
            Tool::Rect => 'r',
            Tool::Ellipse => 'o',
            Tool::Redact => 'x',
            Tool::Text => 't',
            Tool::Step => 'n',
            Tool::Lens => 'm',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Opaque coverage of every source pixel touched by a redaction.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Redaction {
    pub x: Range<i32>,
    pub y: Range<i32>,
    pub color: Rgb,
}

impl Redaction {
    fn new(a: Pt, b: Pt, color: Rgb) -> Self {
        let (lo, hi) = (a.min(b), a.max(b));
        Self {
            x: lo.x.floor() as i32..hi.x.ceil() as i32,
            y: lo.y.floor() as i32..hi.y.ceil() as i32,
            color,
        }
    }

    fn outline(&self) -> Vec<Cmd> {
        rect(
            Pt::new(self.x.start as f32, self.y.start as f32),
            Pt::new(self.x.end as f32, self.y.end as f32),
        )
    }
}

impl Rgb {
    /// Black or white, whichever reads better on this color.
    pub fn contrast(self) -> Rgb {
        let luma =
            0.299 * f32::from(self.0) + 0.587 * f32::from(self.1) + 0.114 * f32::from(self.2);
        if luma > 150. {
            Rgb(0x14, 0x16, 0x1a)
        } else {
            Rgb(0xff, 0xff, 0xff)
        }
    }
}

pub const COLORS: [(&str, Rgb); 6] = [
    ("Red", Rgb(0xe5, 0x48, 0x4d)),
    ("Yellow", Rgb(0xf5, 0xc5, 0x18)),
    ("Green", Rgb(0x30, 0xa4, 0x6c)),
    ("Blue", Rgb(0x2f, 0x7f, 0xd8)),
    ("Black", Rgb(0x1f, 0x23, 0x29)),
    ("White", Rgb(0xff, 0xff, 0xff)),
];

/// Stroke widths in source pixels per 1000 pixels of the image's long side,
/// so a mark looks the same on a screenshot and on a 24 MP photo.
pub const WIDTHS: [(&str, f32); 3] = [("Thin", 2.5), ("Medium", 5.), ("Thick", 10.)];

pub const LENS_ZOOM: f32 = 2.5;
pub const LENS_ZOOM_RANGE: (f32, f32) = (1.25, 8.);
pub const TEXT_PX_RANGE: (f32, f32) = (6., 512.);

const HIGHLIGHT_ALPHA: f32 = 0.4;
pub const HIGHLIGHT_SCALE: f32 = 3.5;
/// Ellipse control point distance for a quarter circle of radius 1.
const KAPPA: f32 = 0.552_284_8;

fn unit(w: u32, h: u32) -> f32 {
    (w.max(h) as f32 / 1000.).max(1.)
}

/// Stroke width in source pixels for width choice `level` on a `w`x`h` image.
pub fn stroke_width(level: usize, w: u32, h: u32) -> f32 {
    WIDTHS[level].1 * unit(w, h)
}

/// Font size in source pixels for size choice `level`.
pub fn text_size(level: usize, w: u32, h: u32) -> f32 {
    (stroke_width(level, w, h) * 4.).clamp(TEXT_PX_RANGE.0, TEXT_PX_RANGE.1)
}

pub fn step_radius(level: usize, w: u32, h: u32) -> f32 {
    (stroke_width(level, w, h) * 3.).max(8.)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Marker(Vec<Pt>),
    Highlight(Vec<Pt>),
    /// A quadratic curve; straight while `ctrl` sits on the line between the
    /// ends.
    Arrow {
        from: Pt,
        ctrl: Pt,
        to: Pt,
    },
    Rect(Pt, Pt),
    Ellipse(Pt, Pt),
    /// A solid box that hides what is under it.
    Redact(Pt, Pt),
    /// Shows the pixels within `radius / zoom` of `center`, enlarged.
    Lens {
        center: Pt,
        radius: f32,
        zoom: f32,
    },
    /// One line of text with its bitmap's top-left corner at `at`.
    Text {
        at: Pt,
        text: String,
        size: f32,
    },
    /// A filled circle with the number `n`.
    Step {
        center: Pt,
        radius: f32,
        n: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub color: Rgb,
    pub width: f32,
}

/// A bitmap of text from `labels::raster`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Label {
    pub text: String,
    pub px: u32,
    pub color: Rgb,
}

/// The mark a drag through `points` makes with a path or box tool, or `None`
/// when the drag is shorter than `min_len` source pixels or the tool places
/// marks some other way.
pub fn build(tool: Tool, points: &[Pt], color: Rgb, width: f32, min_len: f32) -> Option<Mark> {
    let (&start, &end) = (points.first()?, points.last()?);
    let long_enough = start.dist(end) >= min_len;
    let shape = match tool {
        Tool::Marker => Shape::Marker(points.to_vec()),
        Tool::Highlighter => Shape::Highlight(points.to_vec()),
        Tool::Arrow if long_enough => Shape::Arrow {
            from: start,
            ctrl: start.mid(end),
            to: end,
        },
        Tool::Curve if long_enough => Shape::Arrow {
            from: start,
            ctrl: bend(points),
            to: end,
        },
        Tool::Rect if long_enough => Shape::Rect(start, end),
        Tool::Ellipse if long_enough => Shape::Ellipse(start, end),
        Tool::Redact if long_enough => Shape::Redact(start, end),
        _ => return None,
    };
    Some(Mark {
        shape,
        color,
        width,
    })
}

/// The control point of the quadratic curve from the first to the last point
/// that passes through the drawn point farthest from the straight line. A
/// nearly straight drag still bows, by a fifth of its length, so the curve
/// tool never makes a straight arrow.
fn bend(points: &[Pt]) -> Pt {
    let (start, end) = (points[0], points[points.len() - 1]);
    let chord = end.sub(start);
    let side = |p: &Pt| {
        let d = p.sub(start);
        d.x * chord.unit().y - d.y * chord.unit().x
    };
    let far = points
        .iter()
        .copied()
        .max_by(|a, b| side(a).abs().total_cmp(&side(b).abs()))
        .unwrap_or(start);
    if side(&far).abs() < chord.len() * 0.05 {
        let peak = start.mid(end).add(chord.perp().scale(0.2));
        return ctrl_through(start, peak, end);
    }
    ctrl_through(start, far, end)
}

/// The control point that makes a quadratic from `a` to `b` pass through
/// `mid` halfway along.
pub fn ctrl_through(a: Pt, mid: Pt, b: Pt) -> Pt {
    mid.scale(2.).sub(a.mid(b))
}

/// The point halfway along a quadratic.
pub fn quad_mid(a: Pt, ctrl: Pt, b: Pt) -> Pt {
    a.add(b).scale(0.25).add(ctrl.scale(0.5))
}

pub fn quad_at(a: Pt, ctrl: Pt, b: Pt, t: f32) -> Pt {
    let u = 1. - t;
    a.scale(u * u)
        .add(ctrl.scale(2. * u * t))
        .add(b.scale(t * t))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Move(Pt),
    Line(Pt),
    Quad { ctrl: Pt, to: Pt },
    Cubic { c1: Pt, c2: Pt, to: Pt },
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Stroke(f32),
    Fill,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub cmds: Vec<Cmd>,
    pub paint: Paint,
    pub color: Rgb,
    pub alpha: f32,
}

impl Mark {
    pub fn redaction(&self) -> Option<Redaction> {
        match self.shape {
            Shape::Redact(a, b) => Some(Redaction::new(a, b, self.color)),
            _ => None,
        }
    }

    /// The tool that draws this kind of mark, for the toolbar's pickers.
    pub fn tool(&self) -> Tool {
        match self.shape {
            Shape::Marker(_) => Tool::Marker,
            Shape::Highlight(_) => Tool::Highlighter,
            Shape::Arrow { .. } => Tool::Arrow,
            Shape::Rect(..) => Tool::Rect,
            Shape::Ellipse(..) => Tool::Ellipse,
            Shape::Redact(..) => Tool::Redact,
            Shape::Lens { .. } => Tool::Lens,
            Shape::Text { .. } => Tool::Text,
            Shape::Step { .. } => Tool::Step,
        }
    }

    /// The bitmap this mark shows, drawn after its outlines.
    pub fn label(&self) -> Option<Label> {
        match &self.shape {
            Shape::Text { text, size, .. } => Some(Label {
                text: text.clone(),
                px: size.round() as u32,
                color: self.color,
            }),
            Shape::Step { radius, n, .. } => Some(Label {
                text: n.to_string(),
                px: (radius * 1.15).round().max(1.) as u32,
                color: self.color.contrast(),
            }),
            _ => None,
        }
    }

    /// Top-left corner of this mark's label bitmap of size `dims`.
    pub fn label_at(&self, dims: (f32, f32)) -> Pt {
        match self.shape {
            Shape::Step { center, .. } => center.sub(Pt::new(dims.0, dims.1).scale(0.5)),
            Shape::Text { at, .. } => at,
            _ => Pt::default(),
        }
    }

    /// What to draw, in order. A lens's pixels come first and labels last;
    /// each backend draws those itself.
    pub fn outlines(&self) -> Vec<Outline> {
        let (w, color) = (self.width, self.color);
        let stroke = |cmds| Outline {
            cmds,
            paint: Paint::Stroke(w),
            color,
            alpha: 1.,
        };
        let fill = |cmds| Outline {
            cmds,
            paint: Paint::Fill,
            color,
            alpha: 1.,
        };
        let dot = |p: Pt| fill(ellipse(p, w / 2., w / 2.));
        match &self.shape {
            Shape::Marker(points) => {
                let (first, last) = (points[0], points[points.len() - 1]);
                let mut out = vec![dot(first)];
                if points.len() > 1 {
                    out.push(stroke(freehand(points)));
                    out.push(dot(last));
                }
                out
            }
            Shape::Highlight(points) => {
                let w = w * HIGHLIGHT_SCALE;
                let cmds = if points.len() > 1 {
                    freehand(points)
                } else {
                    // A click leaves a short square dab.
                    let p = points[0];
                    vec![
                        Cmd::Move(p.sub(Pt::new(w / 2., 0.))),
                        Cmd::Line(p.add(Pt::new(w / 2., 0.))),
                    ]
                };
                vec![Outline {
                    cmds,
                    paint: Paint::Stroke(w),
                    color,
                    alpha: HIGHLIGHT_ALPHA,
                }]
            }
            Shape::Arrow { from, ctrl, to } => {
                let (from, ctrl, to) = (*from, *ctrl, *to);
                let straight = is_straight(from, ctrl, to);
                let dir = to.sub(if straight { from } else { ctrl }).unit();
                let head = (w * 4.5).min(from.dist(to) * 0.6);
                let base = to.sub(dir.scale(head));
                let side = dir.perp().scale(head * 0.55);
                // The shaft ends inside the head so its square end doesn't show.
                let shaft_end = base.add(dir.scale(head * 0.3));
                let shaft = if straight {
                    vec![Cmd::Move(from), Cmd::Line(shaft_end)]
                } else {
                    vec![
                        Cmd::Move(from),
                        Cmd::Quad {
                            ctrl,
                            to: shaft_end,
                        },
                    ]
                };
                vec![
                    dot(from),
                    stroke(shaft),
                    fill(vec![
                        Cmd::Move(to),
                        Cmd::Line(base.add(side)),
                        Cmd::Line(base.sub(side)),
                        Cmd::Close,
                    ]),
                ]
            }
            Shape::Rect(a, b) => vec![stroke(rect(*a, *b))],
            Shape::Ellipse(a, b) => {
                let r = b.sub(*a).scale(0.5);
                vec![stroke(ellipse(a.mid(*b), r.x.abs(), r.y.abs()))]
            }
            Shape::Redact(a, b) => vec![fill(Redaction::new(*a, *b, color).outline())],
            Shape::Lens { center, radius, .. } => {
                // A colored rim between two contrasting edges reads on any
                // picture.
                let rim = (w * 0.8).max(2.);
                let ring = ellipse(*center, *radius, *radius);
                vec![
                    Outline {
                        cmds: ring.clone(),
                        paint: Paint::Stroke(rim * 2.),
                        color: color.contrast(),
                        alpha: 0.85,
                    },
                    Outline {
                        cmds: ring,
                        paint: Paint::Stroke(rim),
                        color,
                        alpha: 1.,
                    },
                ]
            }
            Shape::Text { .. } => Vec::new(),
            Shape::Step { center, radius, .. } => vec![
                fill(ellipse(*center, *radius, *radius)),
                Outline {
                    cmds: ellipse(*center, *radius, *radius),
                    paint: Paint::Stroke((radius * 0.12).max(1.)),
                    color: color.contrast(),
                    alpha: 0.9,
                },
            ],
        }
    }
}

/// Whether the curve is close enough to its chord to draw as a line.
pub fn is_straight(from: Pt, ctrl: Pt, to: Pt) -> bool {
    let chord = to.sub(from);
    let d = ctrl.sub(from);
    (d.x * chord.unit().y - d.y * chord.unit().x).abs() < 0.5
}

fn rect(a: Pt, b: Pt) -> Vec<Cmd> {
    vec![
        Cmd::Move(a),
        Cmd::Line(Pt::new(b.x, a.y)),
        Cmd::Line(b),
        Cmd::Line(Pt::new(a.x, b.y)),
        Cmd::Close,
    ]
}

/// A smooth curve through the midpoints of `points`, which hides mouse jitter.
fn freehand(points: &[Pt]) -> Vec<Cmd> {
    let mut cmds = vec![Cmd::Move(points[0])];
    for pair in points[1..].windows(2) {
        cmds.push(Cmd::Quad {
            ctrl: pair[0],
            to: pair[0].mid(pair[1]),
        });
    }
    cmds.push(Cmd::Line(points[points.len() - 1]));
    cmds
}

pub fn ellipse(c: Pt, rx: f32, ry: f32) -> Vec<Cmd> {
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let p = |x: f32, y: f32| Pt::new(c.x + x, c.y + y);
    vec![
        Cmd::Move(p(rx, 0.)),
        Cmd::Cubic {
            c1: p(rx, ky),
            c2: p(kx, ry),
            to: p(0., ry),
        },
        Cmd::Cubic {
            c1: p(-kx, ry),
            c2: p(-rx, ky),
            to: p(-rx, 0.),
        },
        Cmd::Cubic {
            c1: p(-rx, -ky),
            c2: p(-kx, -ry),
            to: p(0., -ry),
        },
        Cmd::Cubic {
            c1: p(kx, -ry),
            c2: p(rx, -ky),
            to: p(rx, 0.),
        },
        Cmd::Close,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = COLORS[0].1;

    fn arrow(tool: Tool, drag: &[Pt]) -> (Pt, Pt, Pt) {
        match build(tool, drag, RED, 4., 1.).unwrap().shape {
            Shape::Arrow { from, ctrl, to } => (from, ctrl, to),
            s => panic!("not an arrow: {s:?}"),
        }
    }

    #[test]
    fn curved_arrow_passes_through_the_drawn_bend() {
        let drag = [
            Pt::new(0., 0.),
            Pt::new(40., 30.),
            Pt::new(50., 40.),
            Pt::new(100., 0.),
        ];
        let (from, ctrl, to) = arrow(Tool::Curve, &drag);
        assert!(quad_mid(from, ctrl, to).dist(Pt::new(50., 40.)) < 1e-3);
    }

    #[test]
    fn a_straight_drag_with_the_curve_tool_still_bends() {
        let (from, ctrl, to) = arrow(Tool::Curve, &[Pt::new(0., 0.), Pt::new(100., 0.)]);
        assert!(!is_straight(from, ctrl, to));
        assert!((quad_mid(from, ctrl, to).y.abs() - 20.).abs() < 1e-3);
        let (from, ctrl, to) = arrow(Tool::Arrow, &[Pt::new(0., 0.), Pt::new(100., 0.)]);
        assert!(is_straight(from, ctrl, to));
    }

    #[test]
    fn short_drags_make_no_shape_but_a_click_makes_a_dot() {
        let click = [Pt::new(5., 5.)];
        for tool in [
            Tool::Arrow,
            Tool::Curve,
            Tool::Rect,
            Tool::Ellipse,
            Tool::Redact,
            Tool::Lens,
            Tool::Select,
            Tool::Text,
        ] {
            assert!(build(tool, &click, RED, 4., 2.).is_none(), "{tool:?}");
        }
        let dot = build(Tool::Marker, &click, RED, 4., 2.).unwrap();
        assert_eq!(dot.outlines().len(), 1);
    }

    #[test]
    fn step_numbers_center_in_a_contrasting_color() {
        let step = Mark {
            shape: Shape::Step {
                center: Pt::new(50., 40.),
                radius: 20.,
                n: 3,
            },
            color: COLORS[1].1,
            width: 4.,
        };
        let label = step.label().unwrap();
        assert_eq!(label.text, "3");
        assert_eq!(label.color, COLORS[1].1.contrast());
        assert_ne!(label.color, COLORS[1].1);
        assert_eq!(step.label_at((10., 20.)), Pt::new(45., 30.));
    }

    #[test]
    fn sizes_follow_the_long_side() {
        assert_eq!(stroke_width(1, 640, 480), 5.);
        assert_eq!(stroke_width(1, 3000, 6000), 30.);
        assert_eq!(text_size(1, 640, 480), 20.);
        assert_eq!(text_size(2, 16000, 100), TEXT_PX_RANGE.1);
    }
}
