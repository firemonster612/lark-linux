//! Text labels for photo markup, drawn into a bitmap with the bundled Noto Sans
//! SemiBold (SIL OFL 1.1, see `labels/OFL.txt`). The font is compiled in, so
//! drawing never touches the disk or system font discovery, and the view and
//! the saved copy use the same bitmap.

use std::sync::OnceLock;

use ab_glyph::{point, Font, FontRef, Glyph, GlyphId, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

const FONT: &[u8] = include_bytes!("labels/NotoSans-SemiBold.ttf");
/// Longest label kept, in characters.
const MAX_CHARS: usize = 256;
/// Font size range in pixels. The bitmap is never taller than about 1.4 × size.
const MIN_SIZE: u32 = 4;
const MAX_SIZE: u32 = 512;
/// Glyphs whose ink would pass this width are dropped, bounding the bitmap.
const MAX_WIDTH: f32 = 8192.;

fn font() -> &'static FontRef<'static> {
    static FONT_REF: OnceLock<FontRef<'static>> = OnceLock::new();
    FONT_REF.get_or_init(|| FontRef::try_from_slice(FONT).expect("bundled font parses"))
}

/// Draws `text` on one line at `size` px per em in `color`, on a transparent
/// bitmap padded tightly around the ink. Coverage goes in the alpha channel
/// (straight alpha). Control characters are skipped and long text is cut off.
/// Text with no ink, such as "" or spaces, gives a 0 × 0 image.
pub(super) fn raster(text: &str, size: u32, color: [u8; 3]) -> RgbaImage {
    let font = font();
    let size = size.clamp(MIN_SIZE, MAX_SIZE) as f32;
    // PxScale measures ascent to descent; convert from pixels per em.
    let units_per_em = font.units_per_em().unwrap_or(1000.);
    let scale = PxScale::from(size * font.height_unscaled() / units_per_em);
    let scaled = font.as_scaled(scale);
    let pad = (size / 12.).ceil();

    let mut outlines = Vec::new();
    let mut caret = 0.;
    let mut prev: Option<GlyphId> = None;
    for c in text.chars().filter(|c| !c.is_control()).take(MAX_CHARS) {
        let id = font.glyph_id(c);
        if let Some(prev) = prev {
            caret += scaled.kern(prev, id);
        }
        prev = Some(id);
        let glyph = Glyph {
            id,
            scale,
            position: point(caret, scaled.ascent()),
        };
        caret += scaled.h_advance(id);
        if let Some(outline) = font.outline_glyph(glyph) {
            if outline.px_bounds().max.x > MAX_WIDTH {
                break;
            }
            outlines.push(outline);
        }
    }

    let Some(first) = outlines.first() else {
        return RgbaImage::new(0, 0);
    };
    let ink = outlines.iter().skip(1).fold(first.px_bounds(), |a, o| {
        let b = o.px_bounds();
        ab_glyph::Rect {
            min: point(a.min.x.min(b.min.x), a.min.y.min(b.min.y)),
            max: point(a.max.x.max(b.max.x), a.max.y.max(b.max.y)),
        }
    });
    let width = (ink.width() + 2. * pad) as u32;
    let height = (ink.height() + 2. * pad) as u32;
    let mut image = RgbaImage::new(width, height);
    let [r, g, b] = color;
    for outline in &outlines {
        let bounds = outline.px_bounds();
        let left = (bounds.min.x - ink.min.x + pad) as u32;
        let top = (bounds.min.y - ink.min.y + pad) as u32;
        outline.draw(|x, y, coverage| {
            let (x, y) = (left + x, top + y);
            if x < width && y < height {
                let alpha = (coverage.clamp(0., 1.) * 255.).round() as u8;
                let pixel = image.get_pixel_mut(x, y);
                // Overlapping glyphs keep the stronger coverage.
                if alpha > pixel[3] {
                    *pixel = Rgba([r, g, b, alpha]);
                }
            }
        });
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink_rows(image: &RgbaImage) -> Vec<u32> {
        (0..image.height())
            .filter(|&y| (0..image.width()).any(|x| image.get_pixel(x, y)[3] > 0))
            .collect()
    }

    fn ink_cols(image: &RgbaImage) -> Vec<u32> {
        (0..image.width())
            .filter(|&x| (0..image.height()).any(|y| image.get_pixel(x, y)[3] > 0))
            .collect()
    }

    #[test]
    fn digits_and_accents_have_glyphs() {
        for c in "0123456789 ÀÉÎÕÜàéîõüçñßøåœ€".chars() {
            assert_ne!(font().glyph_id(c), GlyphId(0), "missing glyph for {c:?}");
        }
    }

    #[test]
    fn draws_in_color_with_tight_padding() {
        let image = raster("Ünïcødé 2026", 32, [200, 30, 40]);
        let pad = 3;
        assert!(image.width() > image.height() * 4);
        assert!(image.height() < 32 * 2);
        let (rows, cols) = (ink_rows(&image), ink_cols(&image));
        assert!(rows[0] >= pad && rows[0] <= pad + 1, "top {}", rows[0]);
        assert!(*rows.last().unwrap() + pad + 2 >= image.height());
        assert!(cols[0] >= pad && cols[0] <= pad + 1, "left {}", cols[0]);
        assert!(*cols.last().unwrap() + pad + 2 >= image.width());
        assert!(image.pixels().any(|p| p.0 == [200, 30, 40, 255]));
        assert!(image
            .pixels()
            .all(|p| p[3] == 0 || p.0[..3] == [200, 30, 40]));
    }

    #[test]
    fn accents_add_height_above_capitals() {
        let plain = raster("E", 40, [0, 0, 0]);
        let accented = raster("É", 40, [0, 0, 0]);
        assert_eq!(plain.width(), accented.width());
        assert!(accented.height() > plain.height() + 5);
    }

    #[test]
    fn size_sets_pixels_per_em() {
        let small = raster("8", 20, [0, 0, 0]);
        let large = raster("8", 80, [0, 0, 0]);
        // Noto Sans digits stand about 0.71 em tall. Count half-covered rows
        // so antialiasing at the edges doesn't add a pixel.
        let digit = |image: &RgbaImage| {
            (0..image.height())
                .filter(|&y| (0..image.width()).any(|x| image.get_pixel(x, y)[3] >= 128))
                .count() as f32
        };
        assert!((digit(&small) - 14.3).abs() <= 1.5, "{}", digit(&small));
        assert!((digit(&large) - 57.).abs() <= 2., "{}", digit(&large));
    }

    #[test]
    fn empty_and_blank_text_gives_empty_image() {
        for text in ["", "   ", "\n\t"] {
            let image = raster(text, 24, [0, 0, 0]);
            assert_eq!((image.width(), image.height()), (0, 0));
        }
    }

    #[test]
    fn skips_control_characters() {
        assert_eq!(raster("A\nB", 24, [0; 3]), raster("AB", 24, [0; 3]));
    }

    #[test]
    fn bounds_size_and_length() {
        let huge = raster(&"W".repeat(100_000), u32::MAX, [0, 0, 0]);
        let pad = (MAX_SIZE as f32 / 12.).ceil() as u32;
        assert!(huge.width() <= MAX_WIDTH as u32 + 2 * pad);
        assert!(huge.height() <= MAX_SIZE * 3 / 2);
        let tiny = raster("1", 0, [0, 0, 0]);
        assert!(tiny.width() > 0 && tiny.height() > 0);
    }
}
