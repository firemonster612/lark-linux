use std::io::{BufRead, Seek, SeekFrom, Write};

use anyhow::{ensure, Context, Result};
use image::{DynamicImage, RgbImage, RgbaImage};
use image_webp::{ColorType, LoopCount, WebPDecoder, WebPEncoder};

use super::{check_pixels, normalize_orientation, turn, MAX_FILE, MAX_SIDE};

pub(super) fn rotate(
    source: impl BufRead + Seek,
    mut dest: impl Write + Seek,
    right: bool,
) -> Result<()> {
    let mut decoder = WebPDecoder::new(source)?;
    let (width, height) = decoder.dimensions();
    ensure!(
        width <= MAX_SIDE && height <= MAX_SIDE,
        "The image exceeds 16,384 pixels per side"
    );
    check_pixels(width, height)?;
    decoder.set_memory_limit(MAX_FILE as usize);
    let background = decoder
        .background_color_hint()
        .context("Missing ANIM chunk")?;
    let loops = match decoder.loop_count() {
        LoopCount::Forever => 0,
        LoopCount::Times(count) => count.get(),
    };
    let mut metadata = Metadata {
        icc: decoder.icc_profile()?,
        exif: decoder.exif_metadata()?,
        xmp: decoder.xmp_metadata()?,
    };
    let orientation = normalize_orientation(metadata.exif.as_mut());
    let canvas = if matches!(orientation.to_exif(), 5..=8) {
        (width, height)
    } else {
        (height, width)
    };
    let alpha = decoder.has_alpha();
    write_header(&mut dest, canvas, background, loops, alpha, &metadata)?;
    let size = decoder
        .output_buffer_size()
        .context("The WebP canvas is too large")?;
    for _ in 0..decoder.num_frames() {
        // The decoder composites the frame with the previous canvas, including disposal.
        let mut pixels = vec![0; size];
        let duration = decoder.read_frame(&mut pixels)?;
        let frame = if alpha {
            DynamicImage::ImageRgba8(RgbaImage::from_raw(width, height, pixels).unwrap())
        } else {
            DynamicImage::ImageRgb8(RgbImage::from_raw(width, height, pixels).unwrap())
        };
        let rotated = turn(frame, orientation, right);
        // Replace the entire canvas at offset zero, with blending disabled.
        write_frame(&mut dest, &rotated, (0, 0), duration, 0b10)?;
        riff_size(&mut dest)?;
    }
    finish(&mut dest, &metadata)
}

#[derive(Default)]
struct Metadata {
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
}

fn write_header(
    dest: &mut impl Write,
    (width, height): (u32, u32),
    background: [u8; 4],
    loops: u16,
    alpha: bool,
    metadata: &Metadata,
) -> Result<()> {
    dest.write_all(b"RIFF\0\0\0\0WEBP")?;
    let mut flags = 0b10;
    flags |= u8::from(metadata.icc.is_some()) << 5;
    flags |= u8::from(alpha) << 4;
    flags |= u8::from(metadata.exif.is_some()) << 3;
    flags |= u8::from(metadata.xmp.is_some()) << 2;
    let mut vp8x = [0; 10];
    vp8x[0] = flags;
    put_u24(&mut vp8x[4..7], width - 1);
    put_u24(&mut vp8x[7..10], height - 1);
    chunk(dest, b"VP8X", &[&vp8x])?;
    if let Some(icc) = &metadata.icc {
        chunk(dest, b"ICCP", &[icc])?;
    }
    chunk(dest, b"ANIM", &[&background, &loops.to_le_bytes()])
}

fn write_frame(
    dest: &mut impl Write,
    frame: &DynamicImage,
    (x, y): (u32, u32),
    duration: u32,
    flags: u8,
) -> Result<()> {
    let color = if frame.color().has_alpha() {
        ColorType::Rgba8
    } else {
        ColorType::Rgb8
    };
    let mut encoded = Vec::new();
    WebPEncoder::new(&mut encoded).encode(
        frame.as_bytes(),
        frame.width(),
        frame.height(),
        color,
    )?;
    // With no metadata the encoder writes a RIFF header followed by one VP8L chunk.
    let mut header = [0; 16];
    put_u24(&mut header[0..3], x / 2);
    put_u24(&mut header[3..6], y / 2);
    put_u24(&mut header[6..9], frame.width() - 1);
    put_u24(&mut header[9..12], frame.height() - 1);
    put_u24(&mut header[12..15], duration);
    header[15] = flags;
    chunk(dest, b"ANMF", &[&header, &encoded[12..]])
}

fn put_u24(dest: &mut [u8], value: u32) {
    dest.copy_from_slice(&value.to_le_bytes()[..3]);
}

fn chunk(dest: &mut impl Write, name: &[u8; 4], parts: &[&[u8]]) -> Result<()> {
    let size = u32::try_from(parts.iter().map(|bytes| bytes.len()).sum::<usize>())?;
    dest.write_all(name)?;
    dest.write_all(&size.to_le_bytes())?;
    for bytes in parts {
        dest.write_all(bytes)?;
    }
    if size % 2 != 0 {
        dest.write_all(&[0])?;
    }
    Ok(())
}

fn riff_size(dest: &mut impl Seek) -> Result<u32> {
    u32::try_from(dest.stream_position()? - 8)
        .context("The rotated WebP exceeds the RIFF size limit")
}

fn finish(dest: &mut (impl Write + Seek), metadata: &Metadata) -> Result<()> {
    if let Some(exif) = &metadata.exif {
        chunk(dest, b"EXIF", &[exif])?;
    }
    if let Some(xmp) = &metadata.xmp {
        chunk(dest, b"XMP ", &[xmp])?;
    }
    let size = riff_size(dest)?;
    dest.seek(SeekFrom::Start(4))?;
    dest.write_all(&size.to_le_bytes())?;
    dest.seek(SeekFrom::End(0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;
    use std::num::NonZeroU16;

    use image::Rgba;

    use super::*;

    #[test]
    fn rotates_all_webp_canvases_and_preserves_animation_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let webp = dir.path().join("turn.webp");
        let cache = dir.path().join("undo");
        let metadata = Metadata {
            icc: Some(b"odd profile".to_vec()),
            exif: Some(
                b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x02\0\0\0\0\0\0\0".to_vec(),
            ),
            xmp: Some(b"<xmp/>".to_vec()),
        };
        let background = [32, 54, 76, 255];
        let mut fixture = Cursor::new(Vec::new());
        write_header(&mut fixture, (5, 3), background, 4, true, &metadata).unwrap();
        let red = Rgba([255, 0, 0, 255]);
        let blue = Rgba([0, 0, 255, 255]);
        let mut first = RgbaImage::from_pixel(5, 3, red);
        first.put_pixel(1, 0, blue);
        let second = RgbaImage::from_pixel(2, 2, Rgba([0, 255, 0, 127]));
        let third = RgbaImage::from_pixel(2, 1, blue);
        for (frame, offset, duration, flags) in [
            (first, (0, 0), 30, 0b10),
            (second, (2, 0), 70, 0b01),
            (third, (0, 2), 125, 0b10),
        ] {
            write_frame(
                &mut fixture,
                &DynamicImage::ImageRgba8(frame),
                offset,
                duration,
                flags,
            )
            .unwrap();
        }
        finish(&mut fixture, &metadata).unwrap();
        fs::write(&webp, fixture.get_ref()).unwrap();

        super::super::rotate_at(&webp, true, &cache).unwrap();

        let mut source = WebPDecoder::new(Cursor::new(fixture.into_inner())).unwrap();
        let mut rotated = WebPDecoder::new(Cursor::new(fs::read(&webp).unwrap())).unwrap();
        assert_eq!(rotated.num_frames(), 3);
        assert_eq!(rotated.dimensions(), (3, 5));
        assert_eq!(
            rotated.loop_count(),
            LoopCount::Times(NonZeroU16::new(4).unwrap())
        );
        assert_eq!(rotated.background_color_hint(), Some(background));
        assert_eq!(rotated.icc_profile().unwrap(), metadata.icc);
        let exif = rotated.exif_metadata().unwrap().unwrap();
        assert_eq!(exif[18], 1);
        assert_eq!(&exif[..18], &metadata.exif.as_ref().unwrap()[..18]);
        assert_eq!(&exif[19..], &metadata.exif.unwrap()[19..]);
        assert_eq!(rotated.xmp_metadata().unwrap(), metadata.xmp);
        for (index, delay) in [30, 70, 125].into_iter().enumerate() {
            let mut original = vec![0; 5 * 3 * 4];
            let mut output = vec![0; 5 * 3 * 4];
            assert_eq!(source.read_frame(&mut original).unwrap(), delay);
            assert_eq!(rotated.read_frame(&mut output).unwrap(), delay);
            let original = RgbaImage::from_raw(5, 3, original).unwrap();
            let expected = RgbaImage::from_fn(3, 5, |x, y| *original.get_pixel(4 - y, 2 - x));
            let output = RgbaImage::from_raw(3, 5, output).unwrap();
            assert_eq!(output, expected);
            if index == 0 {
                assert_eq!(*output.get_pixel(2, 3), blue);
            }
        }
    }
}
