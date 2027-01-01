//! Thumbnails, dimensions and text previews. Every function may block, so call
//! them from a worker thread. PDFs go through `pdftoppm`, videos through
//! `ffmpeg`/`ffprobe`; when a helper is missing the function returns `None`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use image::metadata::Orientation;
use image::{
    DynamicImage, GrayImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits, RgbImage,
};
use jpeg_decoder::{CodingProcess, PixelFormat};

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "3gp",
    "ogv",
];

/// Bump when thumbnail output changes so old cache entries are ignored.
const CACHE_VERSION: u64 = 2;
const CACHE_MAX_FILES: usize = 4000;
const PRUNE_EVERY: u64 = 64;
const HELPER_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_THUMB_PX: u32 = 2048;
const IMAGE_MAX_SIDE: u32 = 20_000;
const IMAGE_MAX_ALLOC: u64 = 256 * 1024 * 1024;
const TEXT_PREVIEW_BYTES: usize = 64 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Image,
    Pdf,
    Video,
}

fn kind(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if IMAGE_EXTS.contains(&ext.as_str()) {
        Some(Kind::Image)
    } else if ext == "pdf" {
        Some(Kind::Pdf)
    } else if VIDEO_EXTS.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else {
        None
    }
}

pub fn can_thumbnail(path: &Path) -> bool {
    kind(path).is_some()
}

pub fn is_video(path: &Path) -> bool {
    kind(path) == Some(Kind::Video)
}

/// Returns a cached PNG no larger than `max_px` on either side.
pub fn thumbnail(path: &Path, max_px: u32) -> Option<PathBuf> {
    thumbnail_in(&cache_dir()?, path, max_px)
}

fn thumbnail_in(cache: &Path, path: &Path, max_px: u32) -> Option<PathBuf> {
    let kind = kind(path)?;
    let path = path.canonicalize().ok()?;
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let max_px = max_px.clamp(1, MAX_THUMB_PX);
    let out = cache.join(format!("{:016x}.png", cache_key(&path, &meta, max_px)));
    if fs::metadata(&out).is_ok_and(|m| m.len() > 0) {
        return Some(out);
    }

    // Each attempt writes a unique temp file and renames it into place, so
    // concurrent workers never see a half-written thumbnail.
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let stem = cache.join(format!(
        "{}.{}.{n}.tmp",
        out.file_stem()?.to_str()?,
        std::process::id()
    ));
    let tmp = stem.with_extension("tmp.png");
    let ok = match kind {
        Kind::Image => render_image(&path, &tmp, max_px),
        Kind::Pdf => render_pdf(&path, &stem, max_px),
        Kind::Video => render_video(&path, &tmp, max_px),
    };
    let ok = ok && fs::metadata(&tmp).is_ok_and(|m| m.len() > 0) && fs::rename(&tmp, &out).is_ok();
    if !ok {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    if n.is_multiple_of(PRUNE_EVERY) {
        prune(cache, CACHE_MAX_FILES);
    }
    Some(out)
}

fn cache_dir() -> Option<PathBuf> {
    let dir = dirs::cache_dir()?.join("lark").join("thumbnails");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .ok()?;
    Some(dir)
}

/// FNV-1a over everything that should invalidate a thumbnail. Stable across
/// builds, unlike `DefaultHasher`.
fn cache_key(path: &Path, meta: &fs::Metadata, max_px: u32) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(path.as_os_str().as_bytes());
    feed(&[0]);
    for n in [
        meta.len(),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        max_px as u64,
        CACHE_VERSION,
    ] {
        feed(&n.to_le_bytes());
    }
    hash
}

/// Deletes the oldest cache files until at most `keep` remain.
fn prune(cache: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort();
    for (_, path) in &files[..files.len() - keep] {
        let _ = fs::remove_file(path);
    }
}

/// Opens `path` for reading only if it is a regular file. The open does not block, so a
/// FIFO named like an image is rejected instead of waiting forever for a writer; the type
/// check runs on the opened handle, so a file swapped in after a path check can't slip by.
pub fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// Opens an image, format guessed from content, then from the extension. Also returns the
/// turn that sets its stored pixels upright; unreadable metadata counts as upright.
pub fn image_decoder(path: &Path, limits: Limits) -> ImageResult<(impl ImageDecoder, Orientation)> {
    let mut reader = ImageReader::new(BufReader::new(open_regular(path)?));
    if let Ok(format) = ImageFormat::from_path(path) {
        reader.set_format(format);
    }
    reader.limits(limits);
    let mut decoder = reader.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok((decoder, orientation))
}

fn decode(path: &Path) -> ImageResult<(DynamicImage, Orientation)> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(IMAGE_MAX_SIDE);
    limits.max_image_height = Some(IMAGE_MAX_SIDE);
    limits.max_alloc = Some(IMAGE_MAX_ALLOC);
    let (mut decoder, orientation) = image_decoder(path, limits.clone())?;
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    Ok((DynamicImage::from_decoder(decoder)?, orientation))
}

fn image_dimensions(path: &Path) -> ImageResult<(u32, u32)> {
    let (decoder, orientation) = image_decoder(path, Limits::default())?;
    let (width, height) = decoder.dimensions();
    Ok(match orientation.to_exif() {
        5..=8 => (height, width),
        _ => (width, height),
    })
}

/// A JPEG decoded at an eighth, a quarter or half its size, still at least twice
/// `max_px` a side, which skips most of the work for a large photo. None for
/// other formats and for the rare pixel layouts `decode` handles.
fn decode_reduced(path: &Path, max_px: u32) -> Option<(DynamicImage, Orientation)> {
    let file = BufReader::new(open_regular(path).ok()?);
    let reader = ImageReader::new(file).with_guessed_format().ok()?;
    if reader.format() != Some(ImageFormat::Jpeg) {
        return None;
    }
    let mut jpeg = jpeg_decoder::Decoder::new(reader.into_inner());
    jpeg.read_info().ok()?;
    let info = jpeg.info()?;
    let color = match info.pixel_format {
        PixelFormat::RGB24 => true,
        PixelFormat::L8 => false,
        _ => return None,
    };
    // A progressive file is held at full size whatever the scale.
    let full = u64::from(info.width) * u64::from(info.height);
    let full = full * info.pixel_format.pixel_bytes() as u64;
    if u32::from(info.width.max(info.height)) > IMAGE_MAX_SIDE
        || full > IMAGE_MAX_ALLOC
        || info.coding_process == CodingProcess::Lossless
    {
        return None;
    }
    let least = |side: u16| side.min(u16::try_from(max_px * 2).unwrap_or(u16::MAX));
    let (width, height) = jpeg.scale(least(info.width), least(info.height)).ok()?;
    let pixels = jpeg.decode().ok()?;
    let orientation = jpeg.exif_data().and_then(Orientation::from_exif_chunk);
    let (width, height) = (width.into(), height.into());
    let img = if color {
        RgbImage::from_raw(width, height, pixels)?.into()
    } else {
        GrayImage::from_raw(width, height, pixels)?.into()
    };
    Some((img, orientation.unwrap_or(Orientation::NoTransforms)))
}

fn render_image(path: &Path, out: &Path, max_px: u32) -> bool {
    let reduced = decode_reduced(path, max_px);
    let Some((img, orientation)) = reduced.or_else(|| decode(path).ok()) else {
        return false;
    };
    // Shrinks first, so there is less to turn.
    let mut img = if img.width() > max_px || img.height() > max_px {
        img.thumbnail(max_px, max_px)
    } else {
        img
    };
    img.apply_orientation(orientation);
    img.into_rgba8()
        .save_with_format(out, ImageFormat::Png)
        .is_ok()
}

/// Renders page one to `<stem>.png`.
fn render_pdf(path: &Path, stem: &Path, max_px: u32) -> bool {
    run(Command::new("pdftoppm")
        .args(["-f", "1", "-l", "1", "-singlefile", "-cropbox", "-png"])
        .arg("-scale-to")
        .arg(max_px.to_string())
        .arg(path)
        .arg(stem))
}

fn render_video(path: &Path, out: &Path, max_px: u32) -> bool {
    // Never upscale: cap each side at the source size.
    let scale =
        format!("scale='min({max_px},iw)':'min({max_px},ih)':force_original_aspect_ratio=decrease");
    // Seek one second in to skip black intro frames; short clips have no frame
    // there, so fall back to the first frame.
    ["1", "0"].iter().any(|seek| {
        run(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-ss", seek, "-i"])
            .arg(path)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &scale,
                "-f",
                "image2",
                "-c:v",
                "png",
            ])
            .arg(out))
            && fs::metadata(out).is_ok_and(|m| m.len() > 0)
    })
}

/// Runs a helper with no stdio and a timeout. Paths passed to it are absolute,
/// so a file name can't be read as an option.
fn run(cmd: &mut Command) -> bool {
    output(cmd.stdout(Stdio::null())).is_some()
}

/// Like `run`, returning stdout. Stdout is read after exit, so only use this
/// for helpers with short output.
fn output(cmd: &mut Command) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + HELPER_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(Some(_)) => return None,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout.read_to_end(&mut out).ok()?;
    }
    Some(out)
}

pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    match kind(path)? {
        Kind::Image => image_dimensions(path).ok(),
        Kind::Video => video_dimensions(&path.canonicalize().ok()?),
        Kind::Pdf => None,
    }
}

fn video_dimensions(path: &Path) -> Option<(u32, u32)> {
    // ffprobe would block on a FIFO until the helper timeout.
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let out = output(
        Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0"])
            .args(["-show_entries", "stream=width,height", "-of", "csv=p=0:s=x"])
            .arg(path)
            .stdout(Stdio::piped()),
    )?;
    let text = String::from_utf8(out).ok()?;
    let (w, h) = text.lines().next()?.trim().split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// First 64 KiB of a UTF-8 text file. `None` for binary files, directories
/// and special files.
pub fn text_preview(path: &Path) -> Option<String> {
    let mut buf = Vec::with_capacity(TEXT_PREVIEW_BYTES);
    open_regular(path)
        .ok()?
        .take(TEXT_PREVIEW_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.contains(&0) {
        return None;
    }
    match String::from_utf8(buf) {
        Ok(text) => Some(text),
        // A multi-byte character cut off by the size limit is fine.
        Err(e) if e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("lark-media-{}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn has(tool: &str) -> bool {
        Command::new(tool)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        image::RgbImage::from_pixel(w, h, image::Rgb([30, 120, 220]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn classifies_by_extension() {
        assert!(can_thumbnail(Path::new("a/Photo.JPG")));
        assert!(can_thumbnail(Path::new("doc.pdf")));
        assert!(can_thumbnail(Path::new("clip.mkv")));
        assert!(!can_thumbnail(Path::new("notes.txt")));
        assert!(!can_thumbnail(Path::new("Makefile")));
        assert!(is_video(Path::new("clip.WebM")));
        assert!(!is_video(Path::new("photo.png")));
    }

    #[test]
    fn image_thumbnail_is_bounded_and_cached() {
        let dir = TempDir::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        let src = dir.0.join("big.png");
        write_png(&src, 300, 150);

        let thumb = thumbnail_in(&cache, &src, 64).unwrap();
        assert_eq!(image::image_dimensions(&thumb).unwrap(), (64, 32));
        assert_eq!(thumbnail_in(&cache, &src, 64), Some(thumb.clone()));
        assert_ne!(thumbnail_in(&cache, &src, 32), Some(thumb.clone()));

        // A changed file gets a new cache entry.
        write_png(&src, 100, 400);
        let changed = thumbnail_in(&cache, &src, 64).unwrap();
        assert_ne!(changed, thumb);
        assert_eq!(image::image_dimensions(&changed).unwrap(), (16, 64));

        let leftovers = fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .filter(|e| e.path().to_string_lossy().contains(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    /// A JPEG of `side` px with the frame marker `coding` and hardly any data.
    fn hollow_jpeg(coding: u8, side: u16) -> Vec<u8> {
        let segment = |marker: u8, body: &[u8]| {
            let len = (body.len() as u16 + 2).to_be_bytes();
            [&[0xff, marker], &len[..], body].concat()
        };
        let side = side.to_be_bytes();
        let frame = [
            &[8],
            &side[..],
            &side,
            &[3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0],
        ]
        .concat();
        let mut codes = [0; 18];
        codes[1] = 1;
        [
            vec![0xff, 0xd8],
            segment(0xdb, &[&[0][..], &[1; 64]].concat()),
            segment(coding, &frame),
            segment(0xc4, &codes),
            segment(0xda, &[3, 1, 0, 2, 0, 3, 0, 0, 0, 0]),
            vec![0; 64],
            vec![0xff, 0xd9],
        ]
        .concat()
    }

    /// The first would take 2.4 GB to decode. The reduced decoder returns a
    /// lossless file's pixels at full size, whatever scale it reports.
    #[test]
    fn huge_progressive_and_lossless_jpegs_have_no_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        for (coding, side) in [(0xc2, 20_000), (0xc3, 2048)] {
            let path = dir.path().join("hollow.jpg");
            std::fs::write(&path, hollow_jpeg(coding, side)).unwrap();
            let done = render_image(&path, &dir.path().join("out.png"), 192);
            assert!(!done, "{coding:x}");
        }
    }

    /// Photos take the reduced path, so it must agree with the full decoder.
    #[test]
    fn a_reduced_jpeg_matches_the_full_decode() {
        let dir = TempDir::new();
        let src = dir.0.join("photo.jpg");
        let shade = |x: u32, y: u32| [(x / 8) as u8, (y / 6) as u8, 90];
        image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb(shade(x, y)))
            .save(&src)
            .unwrap();
        let (reduced, _) = decode_reduced(&src, 128).unwrap();
        assert!(
            (256..1600).contains(&reduced.width()),
            "{}",
            reduced.width()
        );

        let small = reduced.thumbnail(128, 128).into_rgb8();
        let full = decode(&src).unwrap().0.thumbnail(128, 128).into_rgb8();
        assert_eq!(small.dimensions(), (128, 96));
        for (a, b) in small.pixels().zip(full.pixels()) {
            assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 6), "{a:?} {b:?}");
        }

        let png = dir.0.join("plain.png");
        write_png(&png, 300, 150);
        assert!(decode_reduced(&png, 64).is_none());
    }

    #[test]
    fn thumbnails_and_dimensions_follow_exif_orientation() {
        use image::ImageEncoder;
        let dir = TempDir::new();
        let src = dir.0.join("phone.jpg");
        // Stored as 40 x 20, red on the left. Orientation 6 turns it a quarter right.
        let pixels = image::RgbImage::from_fn(40, 20, |x, _| {
            image::Rgb(if x < 20 { [220, 0, 0] } else { [0, 0, 220] })
        });
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(File::create(&src).unwrap());
        encoder
            .set_exif_metadata(
                b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
            )
            .unwrap();
        encoder.encode_image(&pixels).unwrap();

        assert_eq!(dimensions(&src), Some((20, 40)));
        let thumb = image::open(thumbnail_in(&dir.0, &src, 256).unwrap()).unwrap();
        let thumb = thumb.to_rgb8();
        assert_eq!(thumb.dimensions(), (20, 40));
        assert!(thumb.get_pixel(10, 5)[0] > 150, "the red half is on top");
        assert!(thumb.get_pixel(10, 35)[2] > 150, "the blue half is below");
    }

    #[test]
    fn small_image_is_not_upscaled() {
        let dir = TempDir::new();
        let src = dir.0.join("small.png");
        write_png(&src, 20, 10);
        let thumb = thumbnail_in(&dir.0, &src, 256).unwrap();
        assert_eq!(image::image_dimensions(thumb).unwrap(), (20, 10));
    }

    #[test]
    fn broken_or_unsupported_files_have_no_thumbnail() {
        let dir = TempDir::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        let bad = dir.0.join("bad.jpg");
        fs::write(&bad, b"not an image").unwrap();
        assert_eq!(thumbnail_in(&cache, &bad, 64), None);
        assert_eq!(thumbnail_in(&cache, &dir.0.join("missing.png"), 64), None);
        let txt = dir.0.join("a.txt");
        fs::write(&txt, "hi").unwrap();
        assert_eq!(thumbnail_in(&cache, &txt, 64), None);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    }

    #[test]
    fn image_dimensions_read_header() {
        let dir = TempDir::new();
        let src = dir.0.join("pic.png");
        write_png(&src, 37, 21);
        assert_eq!(dimensions(&src), Some((37, 21)));
        assert_eq!(dimensions(&dir.0.join("none.png")), None);
    }

    /// Runs `f` on a worker and fails the test if it is still blocked after a few seconds.
    fn within_deadline<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(f()));
        rx.recv_timeout(Duration::from_secs(5))
            .expect("call blocked on a special file")
    }

    #[test]
    fn special_files_are_rejected_without_blocking() {
        let dir = TempDir::new();
        let names = ["waiting.png", "waiting.mkv", "waiting.txt"];
        for name in names {
            let fifo = std::ffi::CString::new(dir.0.join(name).as_os_str().as_bytes()).unwrap();
            // SAFETY: `fifo` is a valid NUL-terminated path for the call's duration.
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        }
        let [png, mkv, txt] = names.map(|n| dir.0.join(n));
        assert_eq!(within_deadline(move || dimensions(&png)), None);
        assert_eq!(within_deadline(move || dimensions(&mkv)), None);
        assert_eq!(within_deadline(move || text_preview(&txt)), None);
    }

    #[test]
    fn text_preview_is_bounded_and_rejects_binary() {
        let dir = TempDir::new();
        let text = dir.0.join("a.txt");
        fs::write(&text, "hello\nwörld\n").unwrap();
        assert_eq!(text_preview(&text).as_deref(), Some("hello\nwörld\n"));

        let bin = dir.0.join("b.bin");
        fs::write(&bin, [0x7f, b'E', b'L', b'F', 0, 1, 2]).unwrap();
        assert_eq!(text_preview(&bin), None);

        let latin1 = dir.0.join("c.txt");
        fs::write(&latin1, [b'c', b'a', b'f', 0xe9, b'!']).unwrap();
        assert_eq!(text_preview(&latin1), None);

        // A two-byte character straddling the limit is dropped, not rejected.
        let big = dir.0.join("big.txt");
        let mut body = "a".repeat(TEXT_PREVIEW_BYTES - 1);
        body.push_str("é and more");
        fs::write(&big, &body).unwrap();
        let preview = text_preview(&big).unwrap();
        assert_eq!(preview.len(), TEXT_PREVIEW_BYTES - 1);

        assert_eq!(text_preview(&dir.0), None);
    }

    #[test]
    fn prune_keeps_newest() {
        let dir = TempDir::new();
        for i in 0..5 {
            let p = dir.0.join(format!("{i}.png"));
            fs::write(&p, b"x").unwrap();
            let t = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1000 + i);
            File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        prune(&dir.0, 2);
        let mut left: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["3.png", "4.png"]);
    }

    #[test]
    fn pdf_thumbnail_renders_page_one() {
        if !has("pdftoppm") {
            eprintln!("skipping: pdftoppm missing");
            return;
        }
        let dir = TempDir::new();
        let pdf = dir.0.join("doc.pdf");
        // Minimal one-page US Letter PDF; poppler rebuilds the missing xref.
        fs::write(
            &pdf,
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
             2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
             3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]>>endobj\n\
             trailer<</Root 1 0 R>>\n%%EOF\n",
        )
        .unwrap();
        let thumb = thumbnail_in(&dir.0, &pdf, 100).unwrap();
        let (w, h) = image::image_dimensions(thumb).unwrap();
        assert_eq!(h, 100);
        assert!((76..=78).contains(&w), "width {w}");
    }

    #[test]
    fn video_thumbnail_and_dimensions() {
        if !has("ffmpeg") || !has("ffprobe") {
            eprintln!("skipping: ffmpeg missing");
            return;
        }
        let dir = TempDir::new();
        // Shorter than the one-second seek, to cover the fallback.
        let clip = dir.0.join("clip.mkv");
        let made = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-f", "lavfi"])
            .args(["-i", "testsrc=size=320x240:rate=10:duration=0.5"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());

        assert_eq!(dimensions(&clip), Some((320, 240)));
        let thumb = thumbnail_in(&dir.0, &clip, 64).unwrap();
        assert_eq!(image::image_dimensions(&thumb).unwrap(), (64, 48));
        let big = thumbnail_in(&dir.0, &clip, 1000).unwrap();
        assert_eq!(image::image_dimensions(big).unwrap(), (320, 240));
    }
}
