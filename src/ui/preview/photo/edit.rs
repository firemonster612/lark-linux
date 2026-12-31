//! Changing marks after they are drawn: finding the mark under the pointer,
//! the handles a selected mark shows, moving and reshaping from those
//! handles, stacking order, and undo history. Everything is in source pixels.

use super::marks::{
    ctrl_through, quad_at, quad_mid, Label, Mark, Pt, Shape, HIGHLIGHT_SCALE, LENS_ZOOM_RANGE,
    TEXT_PX_RANGE,
};

/// The size of a label's bitmap in source pixels.
pub type Measure<'a> = &'a dyn Fn(&Label) -> (f32, f32);

/// A handle on the selected mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    /// Box corners, clockwise from the top left.
    Corner(u8),
    /// Box edges, clockwise from the top.
    Edge(u8),
    From,
    To,
    Bend,
    Radius,
    Zoom,
}

const MIN_RADIUS: f32 = 2.;

/// The box a mark is reshaped by, for marks whose handles are box handles.
pub fn frame(m: &Mark, measure: Measure) -> Option<(Pt, Pt)> {
    match &m.shape {
        Shape::Marker(pts) | Shape::Highlight(pts) => Some(
            pts.iter()
                .fold((pts[0], pts[0]), |(lo, hi), &p| (lo.min(p), hi.max(p))),
        ),
        Shape::Rect(a, b) | Shape::Ellipse(a, b) | Shape::Redact(a, b) => {
            Some((a.min(*b), a.max(*b)))
        }
        Shape::Text { at, .. } => {
            let (w, h) = measure(&m.label()?);
            Some((*at, at.add(Pt::new(w, h))))
        }
        _ => None,
    }
}

/// The area a mark covers, including its stroke, for hover outlines.
pub fn bounds(m: &Mark, measure: Measure) -> (Pt, Pt) {
    let pad = Pt::new(m.width / 2., m.width / 2.);
    let grow = |(lo, hi): (Pt, Pt), by: Pt| (lo.sub(by), hi.add(by));
    match &m.shape {
        Shape::Highlight(_) => grow(
            frame(m, measure).unwrap_or_default(),
            pad.scale(HIGHLIGHT_SCALE),
        ),
        Shape::Arrow { from, ctrl, to } => {
            let (lo, hi) = (0..=16)
                .map(|i| quad_at(*from, *ctrl, *to, i as f32 / 16.))
                .fold((*from, *from), |(lo, hi), p| (lo.min(p), hi.max(p)));
            grow((lo, hi), pad.scale(4.5))
        }
        Shape::Lens { center, radius, .. } | Shape::Step { center, radius, .. } => {
            let r = Pt::new(*radius, *radius).add(pad);
            (center.sub(r), center.add(r))
        }
        Shape::Text { .. } | Shape::Redact(..) => frame(m, measure).unwrap_or_default(),
        _ => grow(frame(m, measure).unwrap_or_default(), pad),
    }
}

pub fn grips(m: &Mark, measure: Measure) -> Vec<(Grip, Pt)> {
    let diagonal = |c: Pt, r: f32| c.add(Pt::new(r, r).scale(std::f32::consts::FRAC_1_SQRT_2));
    match &m.shape {
        Shape::Arrow { from, ctrl, to } => vec![
            (Grip::From, *from),
            (Grip::To, *to),
            (Grip::Bend, quad_mid(*from, *ctrl, *to)),
        ],
        Shape::Lens { center, radius, .. } => vec![
            (Grip::Radius, diagonal(*center, *radius)),
            (Grip::Zoom, center.sub(Pt::new(0., *radius))),
        ],
        Shape::Step { center, radius, .. } => vec![(Grip::Radius, diagonal(*center, *radius))],
        _ => {
            let Some((lo, hi)) = frame(m, measure) else {
                return Vec::new();
            };
            let corners = [lo, Pt::new(hi.x, lo.y), hi, Pt::new(lo.x, hi.y)];
            let mut out: Vec<_> = (0..4)
                .map(|i| (Grip::Corner(i), corners[i as usize]))
                .collect();
            if !matches!(m.shape, Shape::Text { .. }) {
                out.extend((0..4u8).map(|i| {
                    let (a, b) = (corners[i as usize], corners[(i as usize + 1) % 4]);
                    (Grip::Edge(i), a.mid(b))
                }));
            }
            out
        }
    }
}

/// Whether `p` is on the mark, within `tol`. Outlined boxes and ellipses
/// count only on their line unless `inside` is set; filled marks always
/// count inside.
pub fn hit(m: &Mark, p: Pt, tol: f32, inside: bool, measure: Measure) -> bool {
    let reach = m.width / 2. + tol;
    let in_box = |(lo, hi): (Pt, Pt), pad: f32| {
        p.x >= lo.x - pad && p.x <= hi.x + pad && p.y >= lo.y - pad && p.y <= hi.y + pad
    };
    match &m.shape {
        Shape::Marker(pts) => polyline_dist(pts, p) <= reach,
        Shape::Highlight(pts) => polyline_dist(pts, p) <= m.width * HIGHLIGHT_SCALE / 2. + tol,
        Shape::Arrow { from, ctrl, to } => {
            let path: Vec<Pt> = (0..=24)
                .map(|i| quad_at(*from, *ctrl, *to, i as f32 / 24.))
                .collect();
            polyline_dist(&path, p) <= reach || p.dist(*to) <= m.width * 3. + tol
        }
        Shape::Rect(a, b) => {
            let (lo, hi) = (a.min(*b), a.max(*b));
            let corners = [lo, Pt::new(hi.x, lo.y), hi, Pt::new(lo.x, hi.y), lo];
            (inside && in_box((lo, hi), 0.)) || polyline_dist(&corners, p) <= reach
        }
        Shape::Ellipse(a, b) => {
            let (c, r) = (a.mid(*b), b.sub(*a).scale(0.5));
            let (rx, ry) = (r.x.abs().max(0.5), r.y.abs().max(0.5));
            let d = p.sub(c);
            if inside && (d.x / rx).powi(2) + (d.y / ry).powi(2) <= 1. {
                return true;
            }
            let ring: Vec<Pt> = (0..=48)
                .map(|i| {
                    let a = i as f32 / 48. * std::f32::consts::TAU;
                    c.add(Pt::new(rx * a.cos(), ry * a.sin()))
                })
                .collect();
            polyline_dist(&ring, p) <= reach
        }
        Shape::Redact(..) | Shape::Text { .. } => frame(m, measure).is_some_and(|f| in_box(f, tol)),
        Shape::Lens { center, radius, .. } | Shape::Step { center, radius, .. } => {
            p.dist(*center) <= radius + tol
        }
    }
}

fn polyline_dist(pts: &[Pt], p: Pt) -> f32 {
    if pts.len() == 1 {
        return p.dist(pts[0]);
    }
    pts.windows(2)
        .map(|s| segment_dist(s[0], s[1], p))
        .fold(f32::INFINITY, f32::min)
}

fn segment_dist(a: Pt, b: Pt, p: Pt) -> f32 {
    let ab = b.sub(a);
    let len2 = ab.x * ab.x + ab.y * ab.y;
    let t = if len2 > 0. {
        ((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len2
    } else {
        0.
    };
    p.dist(a.add(ab.scale(t.clamp(0., 1.))))
}

pub fn translate(m: &Mark, d: Pt) -> Mark {
    let mv = |p: &Pt| p.add(d);
    let shape = match &m.shape {
        Shape::Marker(pts) => Shape::Marker(pts.iter().map(mv).collect()),
        Shape::Highlight(pts) => Shape::Highlight(pts.iter().map(mv).collect()),
        Shape::Arrow { from, ctrl, to } => Shape::Arrow {
            from: mv(from),
            ctrl: mv(ctrl),
            to: mv(to),
        },
        Shape::Rect(a, b) => Shape::Rect(mv(a), mv(b)),
        Shape::Ellipse(a, b) => Shape::Ellipse(mv(a), mv(b)),
        Shape::Redact(a, b) => Shape::Redact(mv(a), mv(b)),
        Shape::Lens {
            center,
            radius,
            zoom,
        } => Shape::Lens {
            center: mv(center),
            radius: *radius,
            zoom: *zoom,
        },
        Shape::Text { at, text, size } => Shape::Text {
            at: mv(at),
            text: text.clone(),
            size: *size,
        },
        Shape::Step { center, radius, n } => Shape::Step {
            center: mv(center),
            radius: *radius,
            n: *n,
        },
    };
    Mark { shape, ..m.clone() }
}

/// `original` with `grip` dragged by `d`.
pub fn drag_grip(original: &Mark, grip: Grip, d: Pt, measure: Measure) -> Mark {
    let mut m = original.clone();
    let grip_at = grips(original, measure)
        .into_iter()
        .find(|(g, _)| *g == grip)
        .map(|(_, p)| p);
    match (&mut m.shape, grip) {
        (Shape::Arrow { from, ctrl, to }, Grip::Bend) => {
            *ctrl = ctrl_through(*from, quad_mid(*from, *ctrl, *to).add(d), *to);
        }
        (Shape::Arrow { from, ctrl, to }, Grip::From | Grip::To) => {
            // Keep the bend where it sits relative to the ends, so the curve
            // stretches instead of flattening.
            let (along, across) = chord_coords(*from, *ctrl, *to);
            if grip == Grip::From {
                *from = from.add(d);
            } else {
                *to = to.add(d);
            }
            let chord = to.sub(*from);
            *ctrl = from.add(chord.scale(along)).add(chord.perp().scale(across));
        }
        (Shape::Lens { center, radius, .. } | Shape::Step { center, radius, .. }, Grip::Radius) => {
            let knob = grip_at.unwrap_or(*center).add(d);
            *radius = knob.dist(*center).max(MIN_RADIUS);
        }
        (Shape::Lens { radius, zoom, .. }, Grip::Zoom) => {
            // Dragging up by half the radius doubles the zoom.
            let k = (-d.y / (*radius * 0.5).max(1.)).exp2();
            *zoom = (*zoom * k).clamp(LENS_ZOOM_RANGE.0, LENS_ZOOM_RANGE.1);
        }
        (_, Grip::Corner(_) | Grip::Edge(_)) => {
            let Some(old) = frame(original, measure) else {
                return m;
            };
            let new = moved_box(old, grip, d);
            m.shape = reshape(&original.shape, old, new);
        }
        _ => {}
    }
    m
}

/// Where `ctrl` sits along and across the chord, in chord lengths.
fn chord_coords(from: Pt, ctrl: Pt, to: Pt) -> (f32, f32) {
    let chord = to.sub(from);
    let len2 = (chord.x * chord.x + chord.y * chord.y).max(f32::EPSILON);
    let rel = ctrl.sub(from);
    let perp = chord.perp();
    (
        (rel.x * chord.x + rel.y * chord.y) / len2,
        (rel.x * perp.x + rel.y * perp.y) / len2,
    )
}

/// The box with the edges `grip` holds moved by `d`. It may turn inside out.
fn moved_box((lo, hi): (Pt, Pt), grip: Grip, d: Pt) -> (Pt, Pt) {
    // Which edges move: left, top, right, bottom.
    let [l, t, r, b] = match grip {
        Grip::Corner(0) => [true, true, false, false],
        Grip::Corner(1) => [false, true, true, false],
        Grip::Corner(2) => [false, false, true, true],
        Grip::Corner(_) => [true, false, false, true],
        Grip::Edge(0) => [false, true, false, false],
        Grip::Edge(1) => [false, false, true, false],
        Grip::Edge(2) => [false, false, false, true],
        _ => [true, false, false, false],
    };
    let pick = |on: bool, v: f32, dv: f32| if on { v + dv } else { v };
    (
        Pt::new(pick(l, lo.x, d.x), pick(t, lo.y, d.y)),
        Pt::new(pick(r, hi.x, d.x), pick(b, hi.y, d.y)),
    )
}

/// `shape` fitted from box `old` into box `new`.
fn reshape(shape: &Shape, (lo, hi): (Pt, Pt), (nlo, nhi): (Pt, Pt)) -> Shape {
    let axis = |v: f32, a: f32, b: f32, na: f32, nb: f32| {
        if (b - a).abs() < 1e-3 {
            v - a + na
        } else {
            na + (v - a) * (nb - na) / (b - a)
        }
    };
    let fit = |p: &Pt| {
        Pt::new(
            axis(p.x, lo.x, hi.x, nlo.x, nhi.x),
            axis(p.y, lo.y, hi.y, nlo.y, nhi.y),
        )
    };
    match shape {
        Shape::Marker(pts) => Shape::Marker(pts.iter().map(fit).collect()),
        Shape::Highlight(pts) => Shape::Highlight(pts.iter().map(fit).collect()),
        Shape::Rect(..) => Shape::Rect(nlo, nhi),
        Shape::Ellipse(..) => Shape::Ellipse(nlo, nhi),
        Shape::Redact(..) => Shape::Redact(nlo, nhi),
        Shape::Text { text, size, .. } => {
            // Text scales by height and stays pinned at the opposite corner.
            let k = ((nhi.y - nlo.y).abs() / (hi.y - lo.y).max(1.)).max(0.01);
            let new_size = (size * k).clamp(TEXT_PX_RANGE.0, TEXT_PX_RANGE.1);
            let k = new_size / size;
            let (w, h) = ((hi.x - lo.x) * k, (hi.y - lo.y) * k);
            let x = if nlo.x != lo.x { hi.x - w } else { lo.x };
            let y = if nlo.y != lo.y { hi.y - h } else { lo.y };
            Shape::Text {
                at: Pt::new(x, y),
                text: text.clone(),
                size: new_size,
            }
        }
        other => other.clone(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Forward,
    Backward,
    Front,
    Back,
}

/// Moves mark `i` in the stack and returns its new index.
pub fn arrange(marks: &mut Vec<Mark>, i: usize, order: Order) -> usize {
    let last = marks.len().saturating_sub(1);
    let to = match order {
        Order::Forward => (i + 1).min(last),
        Order::Backward => i.saturating_sub(1),
        Order::Front => last,
        Order::Back => 0,
    };
    let m = marks.remove(i);
    marks.insert(to, m);
    to
}

/// The marks, with undo and redo. Each step stores the marks before it.
#[derive(Default)]
pub struct History {
    pub marks: Vec<Mark>,
    done: Vec<(Vec<Mark>, Option<usize>)>,
    undone: Vec<Vec<Mark>>,
}

impl History {
    /// Records the change from `before` to the current marks as one step.
    /// Repeated nudges of the same mark, given as `nudge`, join one step.
    pub fn commit(&mut self, before: Vec<Mark>, nudge: Option<usize>) {
        if before == self.marks {
            return;
        }
        self.undone.clear();
        if nudge.is_some() && self.done.last().is_some_and(|(_, n)| *n == nudge) {
            return;
        }
        self.done.push((before, nudge));
    }

    pub fn undo(&mut self) {
        if let Some((before, _)) = self.done.pop() {
            self.undone.push(std::mem::replace(&mut self.marks, before));
        }
    }

    pub fn redo(&mut self) {
        if let Some(after) = self.undone.pop() {
            let before = std::mem::replace(&mut self.marks, after);
            self.done.push((before, None));
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::super::marks::{build, Rgb, Tool, LENS_ZOOM};
    use super::*;

    const RED: Rgb = Rgb(255, 0, 0);

    /// Labels measure 10 px per character by `px` tall.
    fn measure(l: &Label) -> (f32, f32) {
        (10. * l.text.len() as f32, l.px as f32)
    }

    fn mark(tool: Tool, pts: &[(f32, f32)]) -> Mark {
        let pts: Vec<Pt> = pts.iter().map(|&(x, y)| Pt::new(x, y)).collect();
        build(tool, &pts, RED, 4., 1.).unwrap()
    }

    fn text(at: Pt, size: f32) -> Mark {
        Mark {
            shape: Shape::Text {
                at,
                text: "abcd".into(),
                size,
            },
            color: RED,
            width: 4.,
        }
    }

    fn lens() -> Mark {
        Mark {
            shape: Shape::Lens {
                center: Pt::new(100., 100.),
                radius: 40.,
                zoom: LENS_ZOOM,
            },
            color: RED,
            width: 4.,
        }
    }

    #[test]
    fn outlined_boxes_hit_on_their_line_unless_selecting_inside() {
        let r = mark(Tool::Rect, &[(10., 10.), (110., 60.)]);
        assert!(hit(&r, Pt::new(60., 11.), 2., false, &measure));
        assert!(!hit(&r, Pt::new(60., 35.), 2., false, &measure));
        assert!(hit(&r, Pt::new(60., 35.), 2., true, &measure));
        assert!(!hit(&r, Pt::new(200., 35.), 2., true, &measure));
        let redact = mark(Tool::Redact, &[(10., 10.), (110., 60.)]);
        assert!(hit(&redact, Pt::new(60., 35.), 2., false, &measure));
    }

    #[test]
    fn freehand_strokes_hit_along_their_path_only() {
        let pen = mark(Tool::Marker, &[(0., 0.), (50., 0.), (50., 50.)]);
        assert!(hit(&pen, Pt::new(25., 3.), 2., true, &measure));
        assert!(hit(&pen, Pt::new(52., 30.), 2., true, &measure));
        assert!(!hit(&pen, Pt::new(25., 25.), 2., true, &measure));
    }

    #[test]
    fn moving_shifts_every_point() {
        let pen = mark(Tool::Marker, &[(0., 0.), (10., 5.)]);
        let moved = translate(&pen, Pt::new(3., -2.));
        assert_eq!(
            moved.shape,
            Shape::Marker(vec![Pt::new(3., -2.), Pt::new(13., 3.)])
        );
        assert_eq!(moved.color, pen.color);
    }

    #[test]
    fn corner_and_edge_handles_resize_boxes_and_scale_strokes() {
        let r = mark(Tool::Rect, &[(10., 10.), (110., 60.)]);
        let grown = drag_grip(&r, Grip::Corner(2), Pt::new(20., 10.), &measure);
        assert_eq!(
            grown.shape,
            Shape::Rect(Pt::new(10., 10.), Pt::new(130., 70.))
        );
        let taller = drag_grip(&r, Grip::Edge(0), Pt::new(99., -10.), &measure);
        assert_eq!(
            taller.shape,
            Shape::Rect(Pt::new(10., 0.), Pt::new(110., 60.))
        );

        let pen = mark(Tool::Marker, &[(0., 0.), (10., 10.), (20., 0.)]);
        let wide = drag_grip(&pen, Grip::Edge(1), Pt::new(20., 0.), &measure);
        assert_eq!(
            wide.shape,
            Shape::Marker(vec![Pt::new(0., 0.), Pt::new(20., 10.), Pt::new(40., 0.)])
        );
    }

    #[test]
    fn text_scales_from_the_opposite_corner() {
        let t = text(Pt::new(100., 100.), 20.);
        assert_eq!(
            frame(&t, &measure),
            Some((Pt::new(100., 100.), Pt::new(140., 120.)))
        );
        assert_eq!(grips(&t, &measure).len(), 4);
        // Dragging the top-left corner up by 20 doubles the height.
        let big = drag_grip(&t, Grip::Corner(0), Pt::new(-40., -20.), &measure);
        let Shape::Text { at, size, .. } = big.shape else {
            panic!()
        };
        assert_eq!(size, 40.);
        assert_eq!(at, Pt::new(60., 80.));
    }

    #[test]
    fn arrow_ends_keep_the_bend_and_the_bend_handle_follows_the_pointer() {
        let a = mark(Tool::Curve, &[(0., 0.), (50., -20.), (100., 0.)]);
        let Shape::Arrow { from, ctrl, to } = a.shape.clone() else {
            panic!()
        };
        let mid = quad_mid(from, ctrl, to);
        let bent = drag_grip(&a, Grip::Bend, Pt::new(0., -30.), &measure);
        let Shape::Arrow { from, ctrl, to } = bent.shape else {
            panic!()
        };
        assert!(quad_mid(from, ctrl, to).dist(mid.add(Pt::new(0., -30.))) < 1e-3);

        // Doubling the chord doubles the bulge.
        let long = drag_grip(&a, Grip::To, Pt::new(100., 0.), &measure);
        let Shape::Arrow { from, ctrl, to } = long.shape else {
            panic!()
        };
        assert_eq!(to, Pt::new(200., 0.));
        assert!((quad_mid(from, ctrl, to).y - 2. * mid.y).abs() < 1e-3);
    }

    #[test]
    fn lens_handles_change_radius_and_zoom_independently() {
        let l = lens();
        let wider = drag_grip(&l, Grip::Radius, Pt::new(10., 10.), &measure);
        let Shape::Lens { radius, zoom, .. } = wider.shape else {
            panic!()
        };
        assert!((radius - (40. + 200f32.sqrt())).abs() < 1e-3);
        assert_eq!(zoom, LENS_ZOOM);

        let closer = drag_grip(&l, Grip::Zoom, Pt::new(0., -20.), &measure);
        let Shape::Lens { radius, zoom, .. } = closer.shape else {
            panic!()
        };
        assert_eq!((radius, zoom), (40., LENS_ZOOM * 2.));
        let most = drag_grip(&l, Grip::Zoom, Pt::new(0., -1000.), &measure);
        assert!(matches!(most.shape, Shape::Lens { zoom, .. } if zoom == LENS_ZOOM_RANGE.1));
    }

    #[test]
    fn arrange_moves_through_the_stack() {
        let mut marks: Vec<Mark> = (0..3).map(|i| text(Pt::new(i as f32, 0.), 10.)).collect();
        let first = marks[0].clone();
        assert_eq!(arrange(&mut marks, 0, Order::Forward), 1);
        assert_eq!(marks[1], first);
        assert_eq!(arrange(&mut marks, 1, Order::Front), 2);
        assert_eq!(marks[2], first);
        assert_eq!(arrange(&mut marks, 2, Order::Back), 0);
        assert_eq!(arrange(&mut marks, 0, Order::Backward), 0);
        assert_eq!(marks[0], first);
    }

    #[test]
    fn history_undoes_whole_gestures_and_joins_nudges() {
        let r = mark(Tool::Rect, &[(0., 0.), (10., 10.)]);
        let mut h = History::default();
        let before = h.marks.clone();
        h.marks.push(r.clone());
        h.commit(before, None);

        // A drag with many moves is one step.
        let before = h.marks.clone();
        for i in 1..=5 {
            h.marks[0] = translate(&r, Pt::new(i as f32, 0.));
        }
        h.commit(before, None);
        // Three nudges of the same mark are one step.
        for _ in 0..3 {
            let before = h.marks.clone();
            h.marks[0] = translate(&h.marks[0], Pt::new(0., 1.));
            h.commit(before, Some(0));
        }
        // An unchanged gesture records nothing.
        h.commit(h.marks.clone(), None);

        h.undo();
        assert_eq!(h.marks[0], translate(&r, Pt::new(5., 0.)));
        h.undo();
        assert_eq!(h.marks, vec![r.clone()]);
        h.redo();
        assert_eq!(h.marks[0], translate(&r, Pt::new(5., 0.)));
        h.undo();
        h.undo();
        assert!(h.marks.is_empty() && !h.can_undo());
        h.redo();
        let before = h.marks.clone();
        h.marks.clear();
        h.commit(before, None);
        assert!(!h.can_redo());
    }
}
