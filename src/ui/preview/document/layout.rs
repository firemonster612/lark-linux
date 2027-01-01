//! Where pages sit at a scale, the scale that fits the view, and the
//! resolution to paint a page at.

use super::{ACTUAL, GAP, MAX_PAGE_PX, MAX_ZOOM, MIN_ZOOM, PAD};

/// Page positions at one scale, in logical pixels.
pub(super) struct Layout {
    pub(super) tops: Vec<f32>,
    /// The widest page.
    widest: f32,
    pub(super) height: f32,
}

impl Layout {
    pub(super) fn new(sizes: &[(f32, f32)], scale: f32) -> Self {
        let mut tops = Vec::with_capacity(sizes.len());
        let (mut y, mut widest) = (PAD, 0f32);
        for &(w, h) in sizes {
            tops.push(y);
            y += (h * scale).round() + GAP;
            widest = widest.max((w * scale).round());
        }
        Layout {
            tops,
            widest,
            height: y - GAP + PAD,
        }
    }

    /// The page at content height `y`.
    pub(super) fn page_at(&self, y: f32) -> usize {
        self.tops.partition_point(|&top| top <= y).saturating_sub(1)
    }

    /// The content's width in a view `view_w` wide.
    pub(super) fn width(&self, view_w: f32) -> f32 {
        (self.widest + 2. * PAD).max(view_w)
    }
}

/// Fits the widest page's width in the view. When that page is landscape,
/// like a slide, it fits whole.
pub(super) fn fit_scale(sizes: &[(f32, f32)], (view_w, view_h): (f32, f32)) -> f32 {
    let Some(&(w, h)) = sizes.iter().max_by(|a, b| a.0.total_cmp(&b.0)) else {
        return ACTUAL;
    };
    let wide = (view_w - 2. * PAD).max(40.) / w;
    let scale = if w > h {
        wide.min((view_h - 2. * PAD).max(40.) / h)
    } else {
        wide
    };
    scale.clamp(MIN_ZOOM * ACTUAL, MAX_ZOOM * ACTUAL)
}

/// The resolution for a page drawn at `device` pixels per point, rounded up
/// so small zoom changes reuse a painting, and capped for huge pages.
pub(super) fn paint_dpi(device: f32, longest_pt: f32) -> u32 {
    let wanted = (device * 72. / 24.).ceil() * 24.;
    let cap = MAX_PAGE_PX * 72. / longest_pt.max(1.);
    wanted.min(cap).clamp(1., 600.) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: (f32, f32) = (612., 792.);

    #[test]
    fn fit_fills_width_and_fits_slides_whole() {
        let view = (900., 500.);
        let portrait = fit_scale(&[LETTER], view);
        assert!((portrait * 612. - (900. - 2. * PAD)).abs() < 0.01);
        let slide = fit_scale(&[(960., 540.)], view);
        assert!(slide * 540. <= 500. - 2. * PAD + 0.01);
        assert!(slide * 960. <= 900.);
    }
    #[test]
    fn layout_finds_pages_by_height() {
        let layout = Layout::new(&[LETTER; 3], 1.);
        assert_eq!(
            layout.tops,
            [PAD, PAD + 792. + GAP, PAD + 2. * (792. + GAP)]
        );
        assert_eq!(layout.page_at(0.), 0);
        assert_eq!(layout.page_at(PAD + 800.), 0);
        assert_eq!(layout.page_at(PAD + 792. + GAP), 1);
        assert_eq!(layout.page_at(1e6), 2);
        assert_eq!(layout.height, PAD + 3. * 792. + 2. * GAP + PAD);
        assert_eq!(layout.width(300.), 612. + 2. * PAD);
        assert_eq!(layout.width(2000.), 2000.);
    }
    #[test]
    fn paint_resolution_steps_and_caps() {
        assert_eq!(paint_dpi(ACTUAL * 2., 792.), 192);
        assert_eq!(paint_dpi(ACTUAL * 2.05, 792.), 216);
        // A 200-inch poster isn't painted at full resolution.
        assert_eq!(paint_dpi(ACTUAL * 2., 7200.), 40);
        assert_eq!(paint_dpi(ACTUAL, 50_000.), 5);
    }
}
