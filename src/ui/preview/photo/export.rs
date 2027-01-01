//! Blocking work for the photo editor: bounded decoding, magnifier pixels,
//! rasterizing marks at full resolution with tiny-skia, and writing the copy.
//! Callers run decoding, rendering and saving off the GPUI thread.

use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use image::codecs::png::PngEncoder;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, Rgba, RgbaImage};
use tiny_skia::{
    FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pattern, Pixmap, PixmapPaint,
    SpreadMode, Stroke, Transform,
};

use crate::browse::format;

use super::labels;
use super::marks::{self, Cmd, Label, Mark, Pt, Redaction, Shape};

const MAX_FILE_BYTES: u64 = 256 << 20;
const MAX_SIDE: u32 = 16_384;
/// 64 MP. The decoded image, the export canvas and the PNG buffer each take
/// four bytes per pixel.
const MAX_PIXELS: u64 = 64 << 20;

/// A hash of a photo's bytes. Its time and size can stay the same through an
/// edit, and a mark saved over other pixels could miss what it hides.
pub type Version = u64;

/// A photo's bytes, not decoded yet.
pub struct Source {
    bytes: Vec<u8>,
    pub version: Version,
}

/// Reads `path`, refusing one that is too large or, with `expected`, no longer
/// the photo that was read before.
pub fn read(path: &Path, expected: Option<Version>) -> Result<Source, String> {
    let file = lark::media::open_regular(path).map_err(|_| "Can't read this image")?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_FILE_BYTES {
        return Err(format!("The file is over {}", format::size(MAX_FILE_BYTES)));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes);
    let version = hasher.finish();
    if expected.is_some_and(|expected| expected != version) {
        return Err("The photo changed on disk".into());
    }
    Ok(Source { bytes, version })
}

/// Decodes a photo upright, refusing one past the bounds above.
pub fn decode(source: &Source) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::new(Cursor::new(&source.bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PIXELS * 4 + (64 << 20));
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!("{w} × {h} is over {} megapixels", MAX_PIXELS >> 20));
    }
    let orientation = decoder.orientation().map_err(unreadable)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn unreadable(e: image::ImageError) -> String {
    match e {
        image::ImageError::Limits(_) => "The image is too large to edit".into(),
        e => format!("Can't read this image: {e}"),
    }
}

/// Shown in a magnifier where it reaches past the image.
const OUTSIDE: Rgba<u8> = Rgba([0x2a, 0x2d, 0x33, 0xff]);

/// The redactions a magnifier can show, in drawing order.
pub fn redactions_in(
    redactions: &[Redaction],
    center: Pt,
    radius: f32,
    zoom: f32,
) -> Vec<Redaction> {
    let reach = radius / zoom;
    // Include the neighboring pixels used by bilinear sampling.
    let overlaps = |range: &std::ops::Range<i32>, at: f32| {
        range.start as f32 <= at + reach + 1. && range.end as f32 >= at - reach - 1.
    };
    redactions
        .iter()
        .filter(|r| overlaps(&r.x, center.x) && overlaps(&r.y, center.y))
        .cloned()
        .collect()
}

/// The magnifier's content as a `size`-pixel square: the source within
/// `radius / zoom` of `center`, sampled bilinearly after applying all
/// redactions. Past the image's edges it is a flat dark gray.
pub fn lens_pixels(
    src: &RgbaImage,
    redactions: &[Redaction],
    center: Pt,
    radius: f32,
    zoom: f32,
    size: u32,
) -> RgbaImage {
    let reach = radius / zoom;
    let step = 2. * reach / size as f32;
    let nearby = redactions_in(redactions, center, radius, zoom);
    let pixel = |x: u32, y: u32| {
        nearby
            .iter()
            .rev()
            .find(|r| r.x.contains(&(x as i32)) && r.y.contains(&(y as i32)))
            .map_or_else(
                || *src.get_pixel(x, y),
                |r| {
                    let marks::Rgb(r, g, b) = r.color;
                    Rgba([r, g, b, 255])
                },
            )
    };
    RgbaImage::from_fn(size, size, |x, y| {
        let sx = center.x - reach + (x as f32 + 0.5) * step;
        let sy = center.y - reach + (y as f32 + 0.5) * step;
        sample(src.dimensions(), sx, sy, pixel)
    })
}

/// Bilinear sample at `(x, y)` with pixel centers at half-integers.
fn sample((w, h): (u32, u32), x: f32, y: f32, pixel: impl Fn(u32, u32) -> Rgba<u8>) -> Rgba<u8> {
    if x < 0. || y < 0. || x >= w as f32 || y >= h as f32 {
        return OUTSIDE;
    }
    let (fx, fy) = ((x - 0.5).max(0.), (y - 0.5).max(0.));
    let (x0, y0) = (fx as u32, fy as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let px = |x, y| pixel(x, y).0.map(f32::from);
    let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
    Rgba(std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * tx;
        let bottom = c[i] + (d[i] - c[i]) * tx;
        (top + (bottom - top) * ty).round() as u8
    }))
}

/// `src` with `marks` drawn over it, at full resolution.
pub fn render(src: &RgbaImage, marks: &[Mark]) -> Result<RgbaImage, String> {
    let (w, h) = src.dimensions();
    let mut canvas = premultiplied(src).ok_or("The image is too large to draw on")?;
    let redactions: Vec<_> = marks.iter().filter_map(Mark::redaction).collect();
    for mark in marks {
        if let Shape::Lens {
            center,
            radius,
            zoom,
        } = mark.shape
        {
            draw_lens(&mut canvas, src, &redactions, center, radius, zoom);
        }
        for outline in mark.outlines() {
            let Some(path) = path(&outline.cmds) else {
                continue;
            };
            let marks::Rgb(r, g, b) = outline.color;
            let mut paint = Paint::default();
            paint.set_color_rgba8(r, g, b, (outline.alpha * 255.).round() as u8);
            paint.anti_alias = !matches!(mark.shape, Shape::Redact(..));
            match outline.paint {
                marks::Paint::Fill => canvas.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                ),
                marks::Paint::Stroke(width) => {
                    let stroke = Stroke {
                        width,
                        line_cap: LineCap::Butt,
                        line_join: LineJoin::Miter,
                        ..Stroke::default()
                    };
                    canvas.stroke_path(&path, &paint, &stroke, Transform::identity(), None)
                }
            }
        }
        if let Some(label) = mark.label() {
            let bitmap = raster(&label);
            let at = mark.label_at((bitmap.width() as f32, bitmap.height() as f32));
            draw_bitmap(&mut canvas, &bitmap, at);
        }
    }
    let data = canvas
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    RgbaImage::from_raw(w, h, data).ok_or_else(|| "Drawing failed".into())
}

fn premultiplied(src: &RgbaImage) -> Option<Pixmap> {
    let mut canvas = Pixmap::new(src.width(), src.height())?;
    let (pixels, _) = canvas.data_mut().as_chunks_mut::<4>();
    for (dst, p) in pixels.iter_mut().zip(src.pixels()) {
        let [r, g, b, a] = p.0;
        let mul = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        dst.copy_from_slice(&[mul(r), mul(g), mul(b), a]);
    }
    Some(canvas)
}

/// The bitmap the view and the saved copy both draw for `label`.
pub fn raster(label: &Label) -> RgbaImage {
    let marks::Rgb(r, g, b) = label.color;
    labels::raster(&label.text, label.px, [r, g, b])
}

fn draw_bitmap(canvas: &mut Pixmap, bitmap: &RgbaImage, at: Pt) {
    let Some(pixmap) = premultiplied(bitmap) else {
        return;
    };
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    canvas.draw_pixmap(
        0,
        0,
        pixmap.as_ref(),
        &paint,
        Transform::from_translate(at.x, at.y),
        None,
    );
}

fn draw_lens(
    canvas: &mut Pixmap,
    src: &RgbaImage,
    redactions: &[Redaction],
    center: Pt,
    radius: f32,
    zoom: f32,
) {
    let size = (2. * radius).ceil().max(1.) as u32;
    let Some(lens) = premultiplied(&lens_pixels(src, redactions, center, radius, zoom, size))
    else {
        return;
    };
    let Some(circle) = path(&marks::ellipse(center, radius, radius)) else {
        return;
    };
    let scale = 2. * radius / size as f32;
    let place = Transform::from_row(scale, 0., 0., scale, center.x - radius, center.y - radius);
    let paint = Paint {
        shader: Pattern::new(
            lens.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Bilinear,
            1.,
            place,
        ),
        anti_alias: true,
        ..Paint::default()
    };
    canvas.fill_path(
        &circle,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn path(cmds: &[Cmd]) -> Option<tiny_skia::Path> {
    let mut b = PathBuilder::new();
    for cmd in cmds {
        match *cmd {
            Cmd::Move(p) => b.move_to(p.x, p.y),
            Cmd::Line(p) => b.line_to(p.x, p.y),
            Cmd::Quad { ctrl, to } => b.quad_to(ctrl.x, ctrl.y, to.x, to.y),
            Cmd::Cubic { c1, c2, to } => b.cubic_to(c1.x, c1.y, c2.x, c2.y, to.x, to.y),
            Cmd::Close => b.close(),
        }
    }
    b.finish()
}

/// Writes `image` as a PNG next to `source`, named "<stem> annotated.png" or
/// "<stem> annotated 2.png" and so on. The PNG is written to a private (0600)
/// temporary file in the same folder, then moved to the first free name
/// without replacing anything. A failed write leaves only the temporary file,
/// which is removed when dropped.
pub fn save_copy(source: &Path, image: &RgbaImage) -> io::Result<PathBuf> {
    let dir = source.parent().unwrap_or(Path::new("."));
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".into());
    let mut file = tempfile::Builder::new()
        .prefix(".lark-annotated-")
        .suffix(".png")
        .tempfile_in(dir)?;
    write_png(file.as_file_mut(), image)?;
    for n in 1..1000 {
        let name = match n {
            1 => format!("{stem} annotated.png"),
            n => format!("{stem} annotated {n}.png"),
        };
        let target = dir.join(name);
        match file.persist_noclobber(&target) {
            Ok(_) => return Ok(target),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => file = e.file,
            Err(e) => return Err(e.error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "999 annotated copies already exist",
    ))
}

fn write_png(file: &mut fs::File, image: &RgbaImage) -> io::Result<()> {
    let mut out = BufWriter::new(&mut *file);
    PngEncoder::new(&mut out)
        .write_image(
            image,
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    out.flush()?;
    drop(out);
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::super::marks::{build, Rgb, Tool};
    use super::*;

    const RED: Rgb = Rgb(255, 0, 0);

    /// Left half black, right half white, 200x100.
    fn halves() -> RgbaImage {
        RgbaImage::from_fn(200, 100, |x, _| {
            if x < 100 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255; 4])
            }
        })
    }

    #[test]
    fn marks_land_on_their_source_pixels() {
        let src = RgbaImage::from_pixel(120, 80, Rgba([255; 4]));
        let pts = |a: (f32, f32), b: (f32, f32)| [Pt::new(a.0, a.1), Pt::new(b.0, b.1)];
        let marks = [
            build(Tool::Rect, &pts((10., 10.), (60., 50.)), RED, 4., 1.).unwrap(),
            build(
                Tool::Highlighter,
                &pts((70., 70.), (110., 70.)),
                Rgb(0, 0, 255),
                4.,
                1.,
            )
            .unwrap(),
        ];
        let out = render(&src, &marks).unwrap();
        assert_eq!(out.dimensions(), (120, 80));
        assert_eq!(out.get_pixel(35, 10).0, [255, 0, 0, 255], "top edge");
        assert_eq!(out.get_pixel(35, 30).0, [255; 4], "inside untouched");
        let [r, g, b, a] = out.get_pixel(90, 70).0;
        assert!(
            b == 255 && r < 200 && r > 100 && r == g && a == 255,
            "translucent blue {r} {g} {b}"
        );
    }

    #[test]
    fn lens_enlarges_the_pixels_around_its_center() {
        let src = halves();
        // Centered on the edge: the left half of the lens is black, the right white.
        let lens = lens_pixels(&src, &[], Pt::new(100., 50.), 25., 2.5, 50);
        assert_eq!(lens.get_pixel(5, 25).0, [0, 0, 0, 255]);
        assert_eq!(lens.get_pixel(44, 25).0, [255; 4]);
        // 25 px of source radius at 2.5x shows only 10 px of source: x 90..110.
        let mark = Mark {
            shape: Shape::Lens {
                center: Pt::new(100., 50.),
                radius: 25.,
                zoom: 2.5,
            },
            color: RED,
            width: 2.,
        };
        let out = render(&src, &[mark]).unwrap();
        assert_eq!(out.get_pixel(85, 50).0, [0, 0, 0, 255], "magnified black");
        assert_eq!(out.get_pixel(115, 50).0, [255; 4], "magnified white");
        assert_eq!(
            out.get_pixel(110, 20).0,
            [255; 4],
            "outside the lens untouched"
        );
    }

    #[test]
    fn redacted_source_pixels_cannot_reappear_through_a_lens() {
        let plain = RgbaImage::from_pixel(120, 80, Rgba([255; 4]));
        let mut secret = plain.clone();
        for y in 35..45 {
            for x in 55..65 {
                secret.put_pixel(x, y, Rgba([0, 255, 0, 255]));
            }
        }
        let redact = Mark {
            shape: Shape::Redact(Pt::new(55.2, 35.2), Pt::new(64.8, 44.8)),
            color: Rgb(0, 0, 0),
            width: 2.,
        };
        let lens = Mark {
            shape: Shape::Lens {
                center: Pt::new(60., 40.),
                radius: 25.,
                zoom: 2.5,
            },
            color: RED,
            width: 2.,
        };
        for stack in [[redact.clone(), lens.clone()], [lens, redact]] {
            let actual = render(&secret, &stack).unwrap();
            let expected = render(&plain, &stack).unwrap();
            let leaked = actual
                .pixels()
                .zip(expected.pixels())
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(
                leaked, 0,
                "source changes under a redaction must be invisible"
            );
        }
    }

    #[test]
    fn a_lens_near_a_redaction_never_leaves_it_out() {
        let src = RgbaImage::from_fn(80, 80, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        let all: Vec<_> = [(20., 24.), (50., 30.)]
            .map(|(a, b)| Mark {
                shape: Shape::Redact(Pt::new(a, a), Pt::new(b, b + 9.)),
                color: RED,
                width: 2.,
            })
            .iter()
            .filter_map(Mark::redaction)
            .collect();
        let mut left_out = 0;
        for at in (0..320).map(|i| i as f32 / 4.) {
            let center = Pt::new(at, 31.);
            let seen = redactions_in(&all, center, 12., 2.);
            left_out += all.len() - seen.len();
            let lens = |r: &[Redaction]| lens_pixels(&src, r, center, 12., 2., 24);
            let truth = RgbaImage::from_fn(80, 80, |x, y| {
                let hides = |r: &&Redaction| r.x.contains(&(x as i32)) && r.y.contains(&(y as i32));
                match all.iter().rev().find(hides) {
                    Some(_) => Rgba([255, 0, 0, 255]),
                    None => *src.get_pixel(x, y),
                }
            });
            assert!(
                lens(&seen) == lens_pixels(&truth, &[], center, 12., 2., 24),
                "{at}"
            );
        }
        assert!(left_out > 0, "far redactions stay out of the key");
    }

    #[test]
    fn lens_zoom_sets_its_reach_and_past_the_edge_is_flat_gray() {
        let src = halves();
        // At 2x a 20 px radius reaches 10 px: x 185..205, past the right edge.
        let lens = lens_pixels(&src, &[], Pt::new(195., 50.), 20., 2., 40);
        assert_eq!(lens.get_pixel(1, 20).0, [255; 4]);
        assert_eq!(*lens.get_pixel(39, 20), OUTSIDE);
        // At 8x the same lens on the middle sees only 2.5 px each side.
        let lens = lens_pixels(&src, &[], Pt::new(100., 50.), 20., 8., 40);
        assert_eq!(lens.get_pixel(2, 20).0, [0, 0, 0, 255]);
        assert_eq!(lens.get_pixel(37, 20).0, [255; 4]);
    }

    #[test]
    fn labels_and_redactions_draw_where_the_view_draws_them() {
        let src = RgbaImage::from_pixel(160, 80, Rgba([255; 4]));
        let text = Mark {
            shape: Shape::Text {
                at: Pt::new(10., 10.),
                text: "Hi 2".into(),
                size: 24.,
            },
            color: RED,
            width: 4.,
        };
        let redact = build(
            Tool::Redact,
            &[Pt::new(100., 40.), Pt::new(150., 70.)],
            Rgb(0, 0, 0),
            4.,
            1.,
        )
        .unwrap();
        let out = render(&src, &[text.clone(), redact]).unwrap();
        let bitmap = raster(&text.label().unwrap());
        assert!(bitmap.width() > 0);
        let mut inked = 0;
        for (x, y, p) in bitmap.enumerate_pixels() {
            if p[3] == 255 {
                inked += 1;
                assert_eq!(out.get_pixel(10 + x, 10 + y).0, [255, 0, 0, 255]);
            }
        }
        assert!(inked > 20, "{inked} solid text pixels");
        assert_eq!(out.get_pixel(5, 5).0, [255; 4], "outside the text");
        assert_eq!(out.get_pixel(125, 55).0, [0, 0, 0, 255], "redacted");
    }

    #[test]
    fn saves_full_size_copies_without_replacing_anything() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("shot.png");
        halves().save(&source).unwrap();
        let before = fs::read(&source).unwrap();
        let taken = dir.path().join("shot annotated 2.png");
        fs::write(&taken, b"keep").unwrap();

        let mark = build(
            Tool::Arrow,
            &[Pt::new(20., 20.), Pt::new(180., 80.)],
            RED,
            4.,
            1.,
        )
        .unwrap();
        let drawn = render(&load(&source).unwrap().into_rgba8(), &[mark]).unwrap();
        let first = save_copy(&source, &drawn).unwrap();
        let second = save_copy(&source, &drawn).unwrap();

        assert_eq!(first, dir.path().join("shot annotated.png"));
        assert_eq!(second, dir.path().join("shot annotated 3.png"));
        assert_eq!(fs::read(&source).unwrap(), before);
        assert_eq!(fs::read(&taken).unwrap(), b"keep");
        use std::os::unix::fs::PermissionsExt;
        for copy in [&first, &second] {
            assert_eq!(
                fs::metadata(copy).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 4, "no temporary files left: {names:?}");
        let reread = image::open(&first).unwrap().into_rgba8();
        assert_eq!(reread.dimensions(), (200, 100));
        assert_eq!(reread, drawn);
        assert_ne!(reread, halves());
    }

    fn load(path: &Path) -> Result<DynamicImage, String> {
        decode(&read(path, None)?)
    }

    /// `exiftool -P` edits a photo in place and puts its time back.
    #[test]
    fn a_changed_photo_is_refused_even_with_its_length_and_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        fs::write(&path, "first!").unwrap();
        let shown = read(&path, None).unwrap().version;
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let set_time = || {
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
        };

        fs::write(&path, "second").unwrap();
        set_time();
        assert_eq!(
            read(&path, Some(shown)).err().unwrap(),
            "The photo changed on disk"
        );
        fs::write(&path, "first!").unwrap();
        assert!(read(&path, Some(shown)).is_ok());
    }

    #[test]
    fn load_reports_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.png");
        fs::write(&path, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        assert!(load(&path).err().unwrap().starts_with("Can't read"));
    }

    #[test]
    fn load_refuses_a_fifo_without_waiting_for_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pipe.png");
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(load(&path).is_err()));
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(true));
    }
}
