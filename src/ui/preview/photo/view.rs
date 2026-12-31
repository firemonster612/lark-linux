//! Pan and zoom: where the picture sits on the stage at what scale.

use super::marks::Pt;

const MAX_ZOOM: f32 = 32.;

/// Screen pixels per source pixel, and where the picture's top-left corner
/// sits relative to the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    pub(super) zoom: f32,
    pub(super) x: f32,
    pub(super) y: f32,
}

impl View {
    pub(super) fn fit(img: (f32, f32), stage: (f32, f32)) -> View {
        let zoom = (stage.0.max(1.) / img.0).min(stage.1.max(1.) / img.1);
        View { zoom, x: 0., y: 0. }.clamped(img, stage)
    }

    /// Centers the picture on an axis where it fits, and otherwise keeps the
    /// stage covered.
    pub(super) fn clamped(self, img: (f32, f32), stage: (f32, f32)) -> View {
        let axis = |pos: f32, len: f32, room: f32| {
            if len <= room {
                (room - len) / 2.
            } else {
                pos.clamp(room - len, 0.)
            }
        };
        View {
            x: axis(self.x, img.0 * self.zoom, stage.0),
            y: axis(self.y, img.1 * self.zoom, stage.1),
            ..self
        }
    }

    /// Zooms by `factor`, keeping the source pixel under `anchor` in place.
    pub(super) fn zoomed(
        self,
        factor: f32,
        anchor: (f32, f32),
        img: (f32, f32),
        stage: (f32, f32),
    ) -> View {
        let least = View::fit(img, stage).zoom.min(1.) / 2.;
        let zoom = (self.zoom * factor).clamp(least, MAX_ZOOM);
        let k = zoom / self.zoom;
        View {
            zoom,
            x: anchor.0 - (anchor.0 - self.x) * k,
            y: anchor.1 - (anchor.1 - self.y) * k,
        }
        .clamped(img, stage)
    }

    pub(super) fn to_source(self, local: (f32, f32)) -> Pt {
        Pt::new(
            (local.0 - self.x) / self.zoom,
            (local.1 - self.y) / self.zoom,
        )
    }

    pub(super) fn to_local(self, p: Pt) -> (f32, f32) {
        (self.x + p.x * self.zoom, self.y + p.y * self.zoom)
    }
}

pub(super) fn resolve(view: Option<View>, img: (f32, f32), stage: (f32, f32)) -> View {
    match view {
        Some(v) => v.clamped(img, stage),
        None => View::fit(img, stage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMG: (f32, f32) = (4000., 2000.);
    const STAGE: (f32, f32) = (900., 520.);

    #[test]
    fn fit_fills_the_print_at_its_aspect_ratio() {
        let v = View::fit(IMG, STAGE);
        assert!((v.zoom - 900. / 4000.).abs() < 1e-6);
        assert!(v.x.abs() < 1e-3 && (v.y - (520. - 2000. * v.zoom) / 2.).abs() < 1e-3);
        assert_eq!(View::fit((100., 50.), STAGE).zoom, 9.);
    }

    #[test]
    fn zoom_keeps_the_pixel_under_the_pointer() {
        let v = View::fit(IMG, STAGE).zoomed(1., (0., 0.), IMG, STAGE);
        let anchor = (300., 200.);
        let before = v.to_source(anchor);
        let after = v.zoomed(4., anchor, IMG, STAGE);
        assert!(after.to_source(anchor).dist(before) < 1e-2);
        let back = after.to_local(before);
        assert!((back.0 - anchor.0).abs() < 1e-2 && (back.1 - anchor.1).abs() < 1e-2);
        assert_eq!(v.zoomed(1000., anchor, IMG, STAGE).zoom, MAX_ZOOM);
    }

    #[test]
    fn panning_never_uncovers_the_stage_when_zoomed_in() {
        let v = View {
            zoom: 1.,
            x: 500.,
            y: -5000.,
        }
        .clamped(IMG, STAGE);
        assert_eq!((v.x, v.y), (0., 520. - 2000.));
    }
}
