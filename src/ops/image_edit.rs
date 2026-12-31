mod jpeg_metadata;
mod webp_anim;

use std::fs::{File, OpenOptions};
use std::io::{BufReader, Cursor, Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use super::rewrite::{cache_dir, Rewrite, Snapshot};
use super::Change;
use anyhow::{ensure, Context, Result};
use image::codecs::{gif, jpeg, png, webp};
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageEncoder, ImageFormat, ImageReader,
    Limits,
};

const MAX_FILE: u64 = 256 << 20;
const MAX_PIXELS: u64 = 64 << 20;
const MAX_SIDE: u32 = 16_384;

pub fn rotation_format(path: &Path) -> Option<ImageFormat> {
    let format = ImageFormat::from_path(path).ok()?;
    matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP
    )
    .then_some(format)
}

/// Rotate a supported file atomically and return the change that undoes it.
pub fn rotate_image(path: &Path, right: bool) -> Result<Change> {
    let cache = cache_dir().context("No undo cache directory is available")?;
    rotate_at(path, right, &cache)
}

fn rotate_at(path: &Path, right: bool, cache: &Path) -> Result<Change> {
    let format = rotation_format(path).context("Unsupported image format")?;
    let source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let original = source.metadata()?;
    ensure!(original.is_file(), "Choose a regular image");
    ensure!(original.len() <= MAX_FILE, "The image file is over 256 MiB");
    let before = Snapshot::capture(cache, &source, original).context("Cannot back up the image")?;
    let source = BufReader::new(before.open()?);
    let mut image = ImageReader::new(source).with_guessed_format()?;
    ensure!(
        image.format() == Some(format),
        "The file doesn't match its extension"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_FILE + (64 << 20));
    image.limits(limits.clone());
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    match format {
        ImageFormat::Jpeg => {
            let mut bytes = Vec::new();
            image
                .into_inner()
                .take(MAX_FILE + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_FILE,
                "The image file is over 256 MiB"
            );
            match jpeg_metadata::rotate(&mut bytes, right)? {
                jpeg_metadata::Rotation::Lossless => temp.write_all(&bytes)?,
                jpeg_metadata::Rotation::Reencode { has_icc } => {
                    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
                    reader.limits(limits);
                    encode_rotated(
                        reader.into_decoder()?,
                        jpeg::JpegEncoder::new_with_quality(&mut temp, 95),
                        right,
                        has_icc,
                    )?;
                }
            }
        }
        ImageFormat::Gif => rotate_gif(image.into_inner(), &mut temp, limits, right)?,
        ImageFormat::WebP => {
            let mut source = image.into_inner();
            let mut decoder = webp::WebPDecoder::new(&mut source)?;
            if decoder.has_animation() {
                source.rewind()?;
                webp_anim::rotate(source, temp.as_file_mut(), right)?;
            } else {
                decoder.set_limits(limits)?;
                encode_rotated(
                    decoder,
                    webp::WebPEncoder::new_lossless(&mut temp),
                    right,
                    false,
                )?;
            }
        }
        _ => encode_rotated(
            image.into_decoder()?,
            png::PngEncoder::new(&mut temp),
            right,
            false,
        )?,
    }
    before.apply_metadata(temp.as_file())?;
    let after = Snapshot::capture(cache, temp.as_file(), temp.as_file().metadata()?)
        .context("Cannot save the rotated image for redo")?;
    let rewrite = Rewrite::publish(path, temp, before, after)?;
    Ok(Change::Rewrite(Box::new(rewrite)))
}

fn check_pixels(width: u32, height: u32) -> Result<()> {
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "The image exceeds 64 megapixels"
    );
    Ok(())
}

fn normalize_orientation(exif: Option<&mut Vec<u8>>) -> Orientation {
    exif.and_then(|bytes| {
        let start = usize::from(bytes.starts_with(b"Exif\0\0")) * 6;
        Orientation::remove_from_exif_chunk(&mut bytes[start..])
    })
    .unwrap_or(Orientation::NoTransforms)
}

fn turn(mut image: DynamicImage, orientation: Orientation, right: bool) -> DynamicImage {
    image.apply_orientation(orientation);
    if right {
        image.rotate90()
    } else {
        image.rotate270()
    }
}

fn encode_rotated(
    mut decoder: impl ImageDecoder,
    mut encoder: impl ImageEncoder,
    right: bool,
    require_icc: bool,
) -> Result<()> {
    let (width, height) = decoder.dimensions();
    check_pixels(width, height)?;
    let mut exif = decoder.exif_metadata()?;
    let orientation = normalize_orientation(exif.as_mut());
    let profile = decoder.icc_profile()?;
    ensure!(
        !require_icc || profile.is_some(),
        jpeg_metadata::COLOR_CHANGE
    );
    if let Some(profile) = profile {
        encoder.set_icc_profile(profile)?;
    }
    if let Some(exif) = exif {
        encoder.set_exif_metadata(exif)?;
    }
    turn(DynamicImage::from_decoder(decoder)?, orientation, right).write_with_encoder(encoder)?;
    Ok(())
}

fn rotate_gif(
    mut source: BufReader<File>,
    dest: &mut impl Write,
    limits: Limits,
    right: bool,
) -> Result<()> {
    // The image decoder maps an absent loop extension to Infinite.
    let repeat = ::gif::Decoder::new(&mut source)?.repeat();
    source.rewind()?;
    let mut decoder = gif::GifDecoder::new(source)?;
    decoder.set_limits(limits)?;
    let (width, height) = decoder.dimensions();
    check_pixels(width, height)?;
    let mut encoder = gif::GifEncoder::new(dest);
    match repeat {
        ::gif::Repeat::Infinite => encoder.set_repeat(gif::Repeat::Infinite)?,
        ::gif::Repeat::Finite(0) => {}
        ::gif::Repeat::Finite(n) => encoder.set_repeat(gif::Repeat::Finite(n))?,
    }
    for frame in decoder.into_frames() {
        let frame = frame?;
        let delay = frame.delay();
        let pixels = frame.into_buffer();
        let pixels = if right {
            image::imageops::rotate90(&pixels)
        } else {
            image::imageops::rotate270(&pixels)
        };
        encoder.encode_frame(Frame::from_parts(pixels, 0, 0, delay))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{history::replay_at, Placed};
    use image::{Delay, GenericImageView, Rgb, RgbImage, Rgba, RgbaImage};
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::{Duration, SystemTime};

    #[test]
    fn rotation_refuses_to_replace_an_image_when_ownership_would_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        RgbImage::new(2, 3).save(&path).unwrap();
        let original = fs::read(&path).unwrap();

        let metadata = fs::metadata(&path).unwrap();
        super::super::rewrite::REPLACEMENT_UID.set(Some(metadata.uid() ^ 1));
        let result = rotate_at(&path, true, &dir.path().join("undo"));
        super::super::rewrite::REPLACEMENT_UID.set(None);

        assert_eq!(
            result.unwrap_err().to_string(),
            "Can't keep this file's owner"
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::metadata(&path).unwrap().ino(), metadata.ino());
    }

    #[test]
    fn png_rotation_undo_and_redo_preserve_bytes_and_refuse_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("undo");
        let trash = dir.path().join("Trash");
        let pixels = RgbImage::from_fn(11, 23, |x, y| Rgb([x as u8 * 19, y as u8 * 9, 0]));
        let png = dir.path().join("turn.png");
        pixels.save(&png).unwrap();
        let original = fs::read(&png).unwrap();
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::open(&png).unwrap().set_modified(mtime).unwrap();
        fs::set_permissions(&png, fs::Permissions::from_mode(0o640)).unwrap();
        let mut earlier = Placed::new(png.clone(), png.clone());

        let change = rotate_at(&png, true, &cache).unwrap();
        let rotated = fs::read(&png).unwrap();
        let rotated_mtime = fs::metadata(&png).unwrap().modified().unwrap();
        assert_eq!(
            image::open(&png).unwrap().to_rgb8(),
            image::imageops::rotate90(&pixels)
        );
        let backups: Vec<_> = fs::read_dir(&cache).unwrap().map(|e| e.unwrap()).collect();
        assert_eq!(backups.len(), 2);
        assert!(backups
            .iter()
            .all(|e| e.metadata().unwrap().permissions().mode() & 0o777 == 0o600));
        assert!(backups
            .iter()
            .any(|e| fs::read(e.path()).unwrap() == original));

        let undo = replay_at(vec![change], &trash, false);
        assert_eq!(undo.batch.done.len(), 1);
        assert!(!earlier.unchanged());
        undo.restored.update(&mut earlier);
        assert!(earlier.unchanged());
        assert_eq!(fs::read(&png).unwrap(), original);
        let meta = fs::metadata(&png).unwrap();
        assert_eq!(meta.modified().unwrap(), mtime);
        assert_eq!(meta.permissions().mode() & 0o777, 0o640);

        let redo = replay_at(undo.inverse, &trash, true);
        assert_eq!(redo.batch.done.len(), 1);
        assert_eq!(fs::read(&png).unwrap(), rotated);
        assert_eq!(
            fs::metadata(&png).unwrap().modified().unwrap(),
            rotated_mtime
        );

        pixels.save(&png).unwrap();
        let edited = fs::read(&png).unwrap();
        let stale = replay_at(redo.inverse, &trash, false);
        assert!(stale.batch.done.is_empty());
        assert!(stale.batch.failed[0].changed);
        assert_eq!(fs::read(&png).unwrap(), edited);
        assert!(backups.iter().all(|e| e.path().exists()));
        assert_eq!(stale.pending.len(), 1);
        drop(stale);
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[test]
    fn rotation_and_history_preserve_mode_and_user_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        RgbImage::new(2, 3).save(&path).unwrap();
        let tags = crate::TAG_ATTRIBUTE;
        if let Err(error) = xattr::set(&path, tags, b"Work") {
            if error.kind() == std::io::ErrorKind::Unsupported {
                eprintln!("Skipping rotation metadata test. User xattrs are unavailable: {error}");
                return;
            }
            panic!("Couldn't set image tags: {error}");
        }
        xattr::set(&path, "user.caption", b"Trip").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o440)).unwrap();
        let check = || {
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o440
            );
            assert_eq!(xattr::get(&path, tags).unwrap().unwrap(), b"Work");
            assert_eq!(xattr::get(&path, "user.caption").unwrap().unwrap(), b"Trip");
        };
        let change = rotate_at(&path, true, &dir.path().join("undo")).unwrap();
        check();
        let trash = dir.path().join("Trash");
        let undo = replay_at(vec![change], &trash, false);
        assert!(undo.batch.failed.is_empty());
        check();
        let redo = replay_at(undo.inverse, &trash, true);
        assert!(redo.batch.failed.is_empty());
        check();
    }

    #[test]
    fn rotates_jpeg_orientation_without_recompressing_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("undo");
        let pixels = RgbImage::from_fn(11, 23, |x, y| Rgb([x as u8 * 19, y as u8 * 9, 0]));
        let jpg = dir.path().join("turn.jpg");
        pixels.save(&jpg).unwrap();
        let raw = image::open(&jpg).unwrap();
        rotate_at(&jpg, true, &cache).unwrap();
        let mut decoder = ImageReader::open(&jpg).unwrap().into_decoder().unwrap();
        let orientation = decoder.orientation().unwrap();
        assert_eq!(orientation.to_exif(), 6);
        let mut rotated = DynamicImage::from_decoder(decoder).unwrap();
        assert_eq!(rotated.to_rgb8(), raw.to_rgb8());
        rotated.apply_orientation(orientation);
        assert_eq!(rotated.dimensions(), (23, 11));
        rotate_at(&jpg, false, &cache).unwrap();
        let mut decoder = ImageReader::open(&jpg).unwrap().into_decoder().unwrap();
        assert_eq!(decoder.orientation().unwrap().to_exif(), 1);
    }

    #[test]
    fn jpeg_reencode_preserves_the_icc_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let profile = b"ICC profile for this image";
        let mut encoder = jpeg::JpegEncoder::new(File::create(&path).unwrap());
        encoder.set_icc_profile(profile.to_vec()).unwrap();
        encoder
            .set_exif_metadata(b"invalid TIFF header".to_vec())
            .unwrap();
        DynamicImage::ImageRgb8(RgbImage::new(2, 3))
            .write_with_encoder(encoder)
            .unwrap();

        rotate_at(&path, true, &dir.path().join("undo")).unwrap();

        let mut decoder = ImageReader::open(&path).unwrap().into_decoder().unwrap();
        assert_eq!(decoder.dimensions(), (3, 2));
        assert_eq!(
            decoder.icc_profile().unwrap().as_deref(),
            Some(profile.as_slice())
        );
    }

    #[test]
    fn static_png_and_webp_apply_mirrored_exif_and_reset_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("undo");
        let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x02\0\0\0\0\0\0\0";
        let profile = b"ICC profile for this image";
        let red = Rgb([255, 0, 0]);
        let mut pixels = RgbImage::new(4, 3);
        pixels.put_pixel(1, 0, red);
        let pixels = DynamicImage::ImageRgb8(pixels);
        for extension in ["png", "webp"] {
            let path = dir.path().join(format!("photo.{extension}"));
            let file = File::create(&path).unwrap();
            if extension == "png" {
                let mut encoder = png::PngEncoder::new(file);
                encoder.set_exif_metadata(exif.to_vec()).unwrap();
                encoder.set_icc_profile(profile.to_vec()).unwrap();
                pixels.write_with_encoder(encoder).unwrap();
            } else {
                let mut encoder = webp::WebPEncoder::new_lossless(file);
                encoder.set_exif_metadata(exif.to_vec()).unwrap();
                encoder.set_icc_profile(profile.to_vec()).unwrap();
                pixels.write_with_encoder(encoder).unwrap();
            }
            rotate_at(&path, true, &cache).unwrap();
            let mut decoder = ImageReader::open(&path).unwrap().into_decoder().unwrap();
            assert_eq!(
                decoder.icc_profile().unwrap().as_deref(),
                Some(profile.as_slice())
            );
            let exif = decoder.exif_metadata().unwrap().unwrap();
            assert_eq!(
                Orientation::from_exif_chunk(&exif),
                Some(Orientation::NoTransforms)
            );
            let rotated = DynamicImage::from_decoder(decoder).unwrap().to_rgb8();
            assert_eq!(rotated.dimensions(), (3, 4));
            assert_eq!(*rotated.get_pixel(2, 2), red);
            assert_eq!(*rotated.get_pixel(2, 1), Rgb([0, 0, 0]));
        }
    }

    #[test]
    fn rotates_gif_frames_with_their_delays_and_loop_count() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("turn.gif");
        let cache = dir.path().join("undo");
        let mut encoder = gif::GifEncoder::new(File::create(&path).unwrap());
        encoder.set_repeat(gif::Repeat::Finite(1)).unwrap();
        let red = Rgba([255, 0, 0, 255]);
        let colors = [Rgba([0, 0, 255, 255]), Rgba([0, 255, 0, 255]), red];
        let delays = [20, 110, 340];
        for (color, delay) in colors.into_iter().zip(delays) {
            let mut frame = RgbaImage::from_pixel(5, 3, color);
            frame.put_pixel(1, 0, red);
            encoder
                .encode_frame(Frame::from_parts(
                    frame,
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay, 1),
                ))
                .unwrap();
        }
        drop(encoder);

        rotate_at(&path, true, &cache).unwrap();

        let gif = File::open(&path).unwrap();
        let raw = ::gif::Decoder::new(&gif).unwrap();
        assert_eq!(raw.repeat(), ::gif::Repeat::Finite(1));
        let decoder = gif::GifDecoder::new(BufReader::new(File::open(&path).unwrap())).unwrap();
        assert_eq!(decoder.dimensions(), (3, 5));
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for ((frame, color), delay) in frames.iter().zip(colors).zip(delays) {
            assert_eq!(frame.delay().numer_denom_ms(), (delay, 1));
            assert_eq!(*frame.buffer().get_pixel(2, 1), red);
            assert_eq!(*frame.buffer().get_pixel(0, 0), color);
        }
    }
}
