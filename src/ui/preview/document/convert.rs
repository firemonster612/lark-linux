//! Blocking helpers behind the document preview. WordCraft or LibreOffice
//! converts a private copy to PDF. `pdfinfo` measures the pages and `pdftoppm`
//! paints them. Call these from a worker thread.
//!
//! Each helper runs in its own process group with no stdin, a timeout and a
//! cancel flag. When it ends, for any reason, the whole group is killed, so
//! LibreOffice's `soffice.bin` child can't outlive it.

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use lark::media::open_regular;

use super::MAX_PAGE_PX;

const CONVERT_TIMEOUT: Duration = Duration::from_secs(90);
const PDFINFO_TIMEOUT: Duration = Duration::from_secs(15);
const PAGE_TIMEOUT: Duration = Duration::from_secs(30);
/// Larger office files aren't copied for conversion.
const MAX_OFFICE_BYTES: u64 = 256 * 1024 * 1024;
/// Pages past this are left out of the preview.
pub const MAX_PAGES: usize = 2000;
pub(super) const NO_OFFICE: &str = "Install LibreOffice to preview this document";
const OFFICE_FAILED: &str = "LibreOffice couldn't convert this document";

type PageSizes = Vec<(f32, f32)>;

/// Fresh profiles start with macros disabled outright and only trusted
/// locations, of which there are none, allowed to run them.
const PROFILE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop></item>
</oor:items>
"#;

/// The first LibreOffice launcher on `PATH`.
pub(super) fn office() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    ["soffice", "libreoffice"].iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|p| p.is_absolute() && p.is_file())
    })
}

/// Try WordCraft for DOCX, then LibreOffice. Both read the same private copy.
pub(super) fn office_pages(
    src: &Path,
    ext: &str,
    work: &Path,
    cancel: &AtomicBool,
) -> Result<(PathBuf, PageSizes), &'static str> {
    let office = office();
    if ext != "docx" && office.is_none() {
        return Err(NO_OFFICE);
    }
    let (copy, out) = prepare_copy(src, ext, work)?;
    let pdf = out.join("document.pdf");
    if ext == "docx" {
        if let Some(sizes) = wordcraft_pages(&copy, &pdf, cancel) {
            return Ok((pdf, sizes));
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled");
    }
    libreoffice_to_pdf(&office.ok_or(NO_OFFICE)?, &copy, work, &out, cancel)?;
    let sizes = page_sizes(&pdf, cancel).ok_or(OFFICE_FAILED)?;
    Ok((pdf, sizes))
}

fn prepare_copy(src: &Path, ext: &str, work: &Path) -> Result<(PathBuf, PathBuf), &'static str> {
    let (input, out) = (work.join("in"), work.join("out"));
    for dir in [&input, &out] {
        fs::create_dir_all(dir).map_err(|_| "Can't prepare the preview")?;
    }
    let copy = input.join(format!("document.{ext}"));
    copy_bounded(src, &copy, MAX_OFFICE_BYTES)?;
    Ok((copy, out))
}

fn wordcraft_pages(copy: &Path, pdf: &Path, cancel: &AtomicBool) -> Option<PageSizes> {
    let candidate = pdf.with_file_name("wordcraft.pdf");
    run(
        Command::new(crate::RUNNING_EXE)
            .arg(crate::docx_preview::FLAG)
            .arg(copy)
            .arg(&candidate),
        CONVERT_TIMEOUT,
        cancel,
    )?;
    let mut header = [0; 5];
    open_regular(&candidate)
        .ok()?
        .read_exact(&mut header)
        .ok()?;
    if &header != b"%PDF-" {
        return None;
    }
    let sizes = page_sizes(&candidate, cancel)?;
    fs::rename(candidate, pdf).ok()?;
    Some(sizes)
}

/// LibreOffice uses a private profile and drops network access where allowed.
fn libreoffice_to_pdf(
    office: &Path,
    copy: &Path,
    work: &Path,
    out: &Path,
    cancel: &AtomicBool,
) -> Result<(), &'static str> {
    let profile = work.join("profile");
    fs::create_dir_all(profile.join("user")).map_err(|_| "Can't prepare the preview")?;
    fs::write(profile.join("user/registrymodifications.xcu"), PROFILE)
        .map_err(|_| "Can't prepare the preview")?;
    let profile_url = url::Url::from_directory_path(&profile)
        .map_err(|_| "Can't prepare the preview")?
        .to_string();

    let mut cmd = if offline() {
        let mut cmd = Command::new("unshare");
        cmd.args(["--user", "--map-root-user", "--net", "--"])
            .arg(office);
        cmd
    } else {
        Command::new(office)
    };
    cmd.arg(format!("-env:UserInstallation={profile_url}"))
        .args([
            "--headless",
            "--invisible",
            "--norestore",
            "--nologo",
            "--nodefault",
            "--nolockcheck",
            "--convert-to",
            "pdf",
            "--outdir",
        ])
        .arg(out)
        .arg(copy)
        .env("HOME", work)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    if run(&mut cmd, CONVERT_TIMEOUT, cancel).is_none() {
        return Err(if cancel.load(Ordering::Relaxed) {
            "Cancelled"
        } else {
            OFFICE_FAILED
        });
    }
    Ok(())
}

/// Whether `unshare` can drop network access here. Checked once.
fn offline() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        let never = AtomicBool::new(false);
        run(
            Command::new("unshare").args(["--user", "--map-root-user", "--net", "true"]),
            Duration::from_secs(5),
            &never,
        )
        .is_some()
    })
}

/// Copies a regular file of at most `max` bytes.
fn copy_bounded(src: &Path, dst: &Path, max: u64) -> Result<(), &'static str> {
    let file = open_regular(src).map_err(|_| "Can't read this document")?;
    if file.metadata().map_or(true, |m| m.len() > max) {
        return Err("This document is too large to preview");
    }
    let mut out = File::create(dst).map_err(|_| "Can't prepare the preview")?;
    let copied =
        io::copy(&mut file.take(max + 1), &mut out).map_err(|_| "Can't read this document")?;
    if copied > max {
        return Err("This document is too large to preview");
    }
    Ok(())
}

/// Each page's size in points, as displayed (rotation applied).
pub(super) fn page_sizes(pdf: &Path, cancel: &AtomicBool) -> Option<PageSizes> {
    open_regular(pdf).ok()?;
    let out = run(
        Command::new("pdfinfo")
            .args(["-f", "1", "-l"])
            .arg(MAX_PAGES.to_string())
            .arg(pdf),
        PDFINFO_TIMEOUT,
        cancel,
    )?;
    let sizes = parse_page_sizes(&String::from_utf8_lossy(&out));
    (!sizes.is_empty()).then_some(sizes)
}

/// Reads `Page    N size: W x H pts` and `Page    N rot:  R` lines.
fn parse_page_sizes(info: &str) -> Vec<(f32, f32)> {
    let mut sizes: Vec<(f32, f32)> = Vec::new();
    for line in info.lines() {
        let Some(rest) = line.strip_prefix("Page") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let (Some(n), Some(field)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(n) = n.parse::<usize>() else {
            continue;
        };
        match field {
            "size:" => {
                let w = words.next().and_then(|w| w.parse().ok());
                let h = words.nth(1).and_then(|h| h.parse().ok());
                if let (Some(w), Some(h)) = (w, h) {
                    if n == sizes.len() + 1 && w > 0. && h > 0. {
                        sizes.push((w, h));
                    }
                }
            }
            "rot:" if n == sizes.len() => {
                let rot: i32 = words.next().and_then(|r| r.parse().ok()).unwrap_or(0);
                if rot.rem_euclid(180) == 90 {
                    let last = sizes.last_mut().expect("n == len >= 1");
                    *last = (last.1, last.0);
                }
            }
            _ => {}
        }
    }
    sizes
}

/// Paints page `page` (1-based) of `pdf` at `dpi`.
pub fn render_page(
    pdf: &Path,
    page: usize,
    dpi: u32,
    cancel: &AtomicBool,
) -> Option<Arc<RenderImage>> {
    let n = page.to_string();
    // With no output name, pdftoppm writes a PPM to stdout.
    let ppm = run(
        Command::new("pdftoppm")
            .args(["-f", &n, "-l", &n, "-singlefile", "-cropbox", "-r"])
            .arg(dpi.to_string())
            .arg(pdf),
        PAGE_TIMEOUT,
        cancel,
    )?;
    Some(Arc::new(RenderImage::new([Frame::new(bgra(&ppm)?)])))
}

/// The pixels of an 8-bit binary PPM in BGRA, as GPUI keeps them.
fn bgra(ppm: &[u8]) -> Option<RgbaImage> {
    let mut rest = ppm;
    let mut word = || {
        let end = rest.iter().position(u8::is_ascii_whitespace)?;
        let word = std::str::from_utf8(&rest[..end]).ok()?;
        rest = &rest[end + 1..];
        Some(word)
    };
    let (magic, width, height, max) = (word()?, word()?, word()?, word()?);
    let (width, height): (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
    if (magic, max) != ("P6", "255") || width.max(height) > MAX_SIDE {
        return None;
    }
    let (pixels, _) = rest.as_chunks::<3>();
    let mut out = vec![255; pixels.len() * 4];
    for (out, [r, g, b]) in out.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
        out[..3].copy_from_slice(&[*b, *g, *r]);
    }
    RgbaImage::from_raw(width, height, out)
}

/// The longest side `paint_dpi` asks for, rounded up.
const MAX_SIDE: u32 = MAX_PAGE_PX as u32 + 8;
/// A page that large on both sides, as a PPM.
const MAX_OUTPUT: u64 = (MAX_SIDE as u64).pow(2) * 3;

/// Runs a helper and returns its stdout once it exits successfully. Gives up,
/// killing its process group, at `timeout` or when `cancel` is set. Paths
/// passed to it are absolute, so a file name can't be read as an option.
fn run(cmd: &mut Command, timeout: Duration, cancel: &AtomicBool) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let group = child.id() as i32;
    let kill_group = || unsafe {
        libc::kill(-group, libc::SIGKILL);
    };
    let reader = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            stdout
                .take(MAX_OUTPUT + 1)
                .read_to_end(&mut out)
                .map(|_| out)
        })
    });
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(1);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline && !cancel.load(Ordering::Relaxed) => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(20));
            }
            _ => {
                kill_group();
                let _ = child.wait();
                break false;
            }
        }
    };
    // Anything the helper left running would hold stdout open.
    kill_group();
    let out = reader.and_then(|r| r.join().ok()?.ok()).unwrap_or_default();
    (success && out.len() as u64 <= MAX_OUTPUT).then_some(out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn reads_page_sizes_with_rotation() {
        let info = "Pages:           3\n\
            Page    1 size: 612 x 792 pts (letter)\n\
            Page    1 rot:  0\n\
            Page    2 size: 612 x 792 pts (letter)\n\
            Page    2 rot:  90\n\
            Page    3 size: 595.28 x 841.89 pts (A4)\n\
            Page    3 rot:  0\n";
        assert_eq!(
            parse_page_sizes(info),
            [(612., 792.), (792., 612.), (595.28, 841.89)]
        );
    }

    #[test]
    fn timed_out_helpers_leave_no_children() {
        let never = AtomicBool::new(false);
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 37.25 & sleep 37.25; wait"]);
        let start = Instant::now();
        assert!(run(&mut cmd, Duration::from_millis(200), &never).is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
        // The backgrounded sleep shared the group, so it is gone too.
        let left = Command::new("pgrep")
            .args(["-f", "^sleep 37.25$"])
            .output()
            .unwrap();
        assert!(
            left.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&left.stdout)
        );
    }

    #[test]
    fn cancel_stops_a_helper() {
        let cancel = AtomicBool::new(true);
        let start = Instant::now();
        assert!(run(
            Command::new("sleep").arg("30"),
            Duration::from_secs(60),
            &cancel
        )
        .is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// A blank letter page, then an A4 page turned on its side.
    pub fn two_page_pdf() -> Vec<u8> {
        blank_pdf([
            "/MediaBox [0 0 612 792]",
            "/MediaBox [0 0 595 842] /Rotate 90",
        ])
    }

    fn blank_pdf([first, second]: [&str; 2]) -> Vec<u8> {
        let page = |boxes| format!("<< /Type /Page /Parent 2 0 R {boxes} /Contents 5 0 R >>");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            &page(first),
            &page(second),
            "<< /Length 0 >>\nstream\n\nendstream",
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    /// A cropped page paints as it measures, not with the margins cut off it.
    #[test]
    fn a_cropped_page_paints_at_its_cropped_size() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("cropped.pdf");
        let cropped = "/MediaBox [0 0 1400 1400] /CropBox [0 0 612 792]";
        fs::write(&pdf, blank_pdf([cropped, cropped])).unwrap();
        let never = AtomicBool::new(false);
        assert_eq!(page_sizes(&pdf, &never).unwrap()[0], (612., 792.));

        let size = render_page(&pdf, 1, 72, &never).unwrap().size(0);
        assert_eq!((size.width.0, size.height.0), (612, 792));
    }

    #[test]
    fn a_helper_that_says_too_much_fails() {
        let never = AtomicBool::new(false);
        let mut cmd = Command::new("head");
        cmd.args(["-c", &(MAX_OUTPUT + 1).to_string(), "/dev/zero"]);
        assert!(run(&mut cmd, Duration::from_secs(30), &never).is_none());
    }

    #[test]
    fn measures_and_paints_pdf_pages() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("two.pdf");
        fs::write(&pdf, two_page_pdf()).unwrap();
        let never = AtomicBool::new(false);
        assert_eq!(
            page_sizes(&pdf, &never).unwrap(),
            [(612., 792.), (842., 595.)]
        );

        let page = render_page(&pdf, 2, 36, &never).unwrap();
        let size = page.size(0);
        assert_eq!((size.width.0, size.height.0), (421, 298));
        assert!(page.as_bytes(0).unwrap().iter().all(|&b| b == 255));
        assert!(render_page(&pdf, 9, 36, &never).is_none());
    }

    #[test]
    fn ppm_pixels_become_bgra() {
        let page = bgra(b"P6\n2 1\n255\n\x01\x02\x03\x0a\x20\x0c").unwrap();
        assert_eq!(page.dimensions(), (2, 1));
        assert_eq!(page.as_raw(), &[3, 2, 1, 255, 12, 32, 10, 255]);
        assert!(bgra(b"P6\n2 2\n255\n\x01\x02\x03").is_none());
        assert!(bgra(b"P5\n1 1\n255\n\x01\x02\x03").is_none());
        // The GPU's atlas panics on a side past its limit.
        let strip = [b"P6\n100000 1\n255\n".as_slice(), &[0; 300_000]].concat();
        assert!(bgra(&strip).is_none());
    }

    #[test]
    fn converts_a_private_copy_with_a_private_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, work) = (dir.path().join("docs"), dir.path().join("work"));
        fs::create_dir_all(&docs).unwrap();
        let src = docs.join("-report --help.DOCX");
        fs::write(&src, b"original").unwrap();
        // Stands in for soffice: records its arguments and "converts" by copying.
        let office = dir.path().join("soffice");
        fs::write(
            &office,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$HOME/args\"\n\
             for a; do last=$a; done\n\
             while [ \"$1\" != --outdir ]; do shift; done\n\
             cp \"$last\" \"$2/document.pdf\"\n",
        )
        .unwrap();
        fs::set_permissions(&office, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

        let never = AtomicBool::new(false);
        let (copy, out) = prepare_copy(&src, "docx", &work).unwrap();
        libreoffice_to_pdf(&office, &copy, &work, &out, &never).unwrap();
        let pdf = out.join("document.pdf");
        assert_eq!(fs::read(&pdf).unwrap(), b"original");
        let args = fs::read_to_string(work.join("args")).unwrap();
        let profile = url::Url::from_directory_path(work.join("profile")).unwrap();
        assert!(
            args.starts_with(&format!("-env:UserInstallation={profile}\n--headless\n")),
            "{args}"
        );
        assert!(
            args.ends_with(&format!("{}\n", work.join("in/document.docx").display())),
            "{args}"
        );
        assert!(
            fs::read_to_string(work.join("profile/user/registrymodifications.xcu"))
                .unwrap()
                .contains("DisableMacrosExecution")
        );
        // Nothing appeared beside the original.
        assert_eq!(fs::read_dir(&docs).unwrap().count(), 1);
        assert_eq!(fs::read(&src).unwrap(), b"original");
    }
}
