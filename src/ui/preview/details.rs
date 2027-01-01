//! The bounded metadata and fallback preview the preview window and details
//! share: a thumbnail, the start of a text file, or hex for anything else.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::SharedString;

use crate::browse::format;

use super::Target;

/// Pixel bound for the preview cache.
const PREVIEW_PX: u32 = 1200;
/// Lines longer than this are cut so one huge line can't stall text layout.
const LINE_CHARS: usize = 400;
/// Bytes of an unknown binary file shown as hex.
const HEX_BYTES: u64 = 16 * 1024;

pub(super) struct Details {
    pub(super) created: Option<SystemTime>,
    pub(super) modified: Option<SystemTime>,
    pub(super) mode: Option<u32>,
    pub(super) dimensions: Option<(u32, u32)>,
    pub(super) body: Body,
}

pub(super) enum Body {
    /// Folders and files with nothing to show beyond their icon.
    Icon,
    Picture {
        png: PathBuf,
        width: u32,
        height: u32,
    },
    Text(SharedString),
    /// Hex and ASCII lines from the start of a binary file.
    Hex(SharedString),
    /// The file should have had a preview, or can't be read.
    Failed(&'static str),
}

/// "rwxr-xr-x" for the permission bits of `mode`.
pub(super) fn mode_string(mode: u32) -> String {
    (0..9)
        .map(|i| {
            if mode & (1 << (8 - i)) != 0 {
                ['r', 'w', 'x'][i % 3]
            } else {
                '-'
            }
        })
        .collect()
}

/// Blocking: reads metadata and the preview for `target`.
pub(super) fn load(target: &Target) -> Details {
    let path = &target.path;
    let Ok(meta) = fs::metadata(path) else {
        let link = fs::symlink_metadata(path).ok();
        let note = match &link {
            Some(m) if m.file_type().is_symlink() => "Link target is missing",
            _ => "Can't read this item",
        };
        return Details {
            created: link.as_ref().and_then(|m| m.created().ok()),
            modified: link.as_ref().and_then(|m| m.modified().ok()),
            mode: link.as_ref().map(|m| m.permissions().mode()),
            dimensions: None,
            body: Body::Failed(note),
        };
    };
    let media = !target.is_dir && lark::media::can_thumbnail(path);
    let shown = if media { target.picture } else { target.text };
    let body = if target.is_dir || !shown {
        Body::Icon
    } else if media {
        lark::media::thumbnail(path, PREVIEW_PX)
            .and_then(|png| {
                let (width, height) = image::image_dimensions(&png).ok()?;
                Some(Body::Picture { png, width, height })
            })
            .unwrap_or(Body::Failed("No preview available"))
    } else {
        match lark::media::text_preview(path) {
            Some(text) if !text.is_empty() => Body::Text(text_lines(&text)),
            None if meta.is_file() && meta.len() > 0 => peek(path, meta.len()),
            _ => Body::Icon,
        }
    };
    Details {
        created: meta.created().ok(),
        modified: meta.modified().ok(),
        mode: Some(meta.permissions().mode()),
        dimensions: media.then(|| lark::media::dimensions(path)).flatten(),
        body,
    }
}

/// Blocking: the first `HEX_BYTES` of a regular file as hex lines, with a
/// note when there is more.
fn peek(path: &Path, len: u64) -> Body {
    let mut bytes = Vec::new();
    let read = lark::media::open_regular(path)
        .ok()
        .and_then(|f| f.take(HEX_BYTES).read_to_end(&mut bytes).ok());
    if read.is_none() {
        return Body::Failed("Can't read this item");
    }
    let mut lines = hex_lines(&bytes);
    if len > bytes.len() as u64 {
        let rest = format::size(len - bytes.len() as u64);
        lines.push(format!("… {rest} more").into());
    }
    Body::Hex(lines.join("\n").into())
}

/// "00000010  7f 45 4c 46 02 01 01 00  00 00 00 00 00 00 00 00  .ELF............"
fn hex_lines(bytes: &[u8]) -> Vec<SharedString> {
    bytes
        .chunks(16)
        .enumerate()
        .map(|(row, chunk)| {
            let mut line = format!("{:08x} ", row * 16);
            for i in 0..16 {
                if i == 8 {
                    line.push(' ');
                }
                match chunk.get(i) {
                    Some(b) => line += &format!(" {b:02x}"),
                    None => line += "   ",
                }
            }
            line.push_str("  ");
            line.extend(chunk.iter().map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            }));
            line.into()
        })
        .collect()
}

fn text_lines(text: &str) -> SharedString {
    text.lines()
        .map(|line| {
            let line = line.replace('\t', "    ");
            match line.char_indices().nth(LINE_CHARS) {
                Some((cut, _)) => format!("{}…", &line[..cut]),
                None => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_read_like_ls() {
        assert_eq!(mode_string(0o100755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
    }

    #[test]
    fn loads_text_and_survives_broken_links() {
        let dir = std::env::temp_dir().join(format!("lark-preview-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let text = dir.join("notes.txt");
        fs::write(&text, "héllo\n\tworld\n").unwrap();
        let link = dir.join("gone");
        std::os::unix::fs::symlink(dir.join("missing"), &link).unwrap();
        let target = |path: &Path| Target {
            path: path.to_path_buf(),
            modified: None,
            size: 0,
            is_dir: false,
            pane: 0,
            generation: 0,
            picture: true,
            text: true,
        };

        let Body::Text(lines) = load(&target(&text)).body else {
            panic!("expected text");
        };
        assert_eq!(lines.as_ref(), "héllo\n    world");
        assert!(matches!(
            load(&target(&link)).body,
            Body::Failed("Link target is missing")
        ));
        // A viewer shows the contents, so nothing reads them here.
        let hosted = Target {
            text: false,
            ..target(&text)
        };
        assert!(matches!(load(&hosted).body, Body::Icon));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hex_rows_pad_the_last_line() {
        let mut bytes = b"\x7fELF".to_vec();
        bytes.extend(0..14);
        let lines = hex_lines(&bytes);
        assert_eq!(
            lines[0].as_ref(),
            "00000000  7f 45 4c 46 00 01 02 03  04 05 06 07 08 09 0a 0b  .ELF............"
        );
        assert_eq!(
            lines[1].as_ref(),
            "00000010  0c 0d                                             .."
        );
    }
}
