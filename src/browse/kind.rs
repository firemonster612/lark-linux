//! Kind labels and freedesktop MIME icons, selected by file extension.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileType {
    pub kind: &'static str,
    pub icon: &'static str,
}

type TypeRow = (&'static [&'static str], &'static str, &'static str);

#[rustfmt::skip]
const TYPES: &[TypeRow] = &[
    (&["jpg", "jpeg"], "JPEG image", "image-jpeg"),
    (&["png"], "PNG image", "image-png"),
    (&["webp"], "WebP image", "image-webp"),
    (&["gif"], "GIF image", "image-gif"),
    (&["svg"], "SVG image", "image-svg+xml"),
    (&["heic", "avif", "tif", "tiff", "bmp"], "Image", "image-x-generic"),
    (&["mp4", "m4v"], "MPEG-4 video", "video-mp4"),
    (&["mov"], "QuickTime video", "video-quicktime"),
    (&["mkv"], "Matroska video", "video-x-matroska"),
    (&["webm", "avi", "wmv", "flv", "mpg", "mpeg", "ogv", "3gp", "ts", "m2ts"], "Video", "video-x-generic"),
    (&["flac"], "FLAC audio", "audio-flac"),
    (&["mp3"], "MP3 audio", "audio-mpeg"),
    (&["wav"], "WAV audio", "audio-x-wav"),
    (&["ogg", "opus", "m4a", "aac"], "Audio", "audio-x-generic"),
    (&["pdf"], "PDF document", "application-pdf"),
    (&["odt", "doc", "docx", "rtf"], "Text document", "x-office-document"),
    (&["ods", "xls", "xlsx", "csv"], "Spreadsheet", "x-office-spreadsheet"),
    (&["odp", "ppt", "pptx"], "Presentation", "x-office-presentation"),
    (&["md"], "Markdown", "text-markdown"),
    (&["txt", "log"], "Plain text", "text-plain"),
    (&["rs"], "Rust source", "text-rust"),
    (&["toml"], "TOML", "application-toml"),
    (&["lock"], "Lockfile", "text-plain"),
    (&["json"], "JSON", "application-json"),
    (&["yaml", "yml"], "YAML", "application-x-yaml"),
    (&["sh", "bash", "zsh"], "Shell script", "application-x-shellscript"),
    (&["py"], "Python source", "text-x-python"),
    (&["js", "mjs", "ts", "tsx", "jsx"], "Script", "application-javascript"),
    (&["c", "h", "cpp", "hpp", "cc", "go", "java", "kt", "swift", "zig", "bend"], "Source code", "text-x-script"),
    (&["html", "htm", "css", "xml"], "Web document", "text-html"),
    (&["zip"], "ZIP archive", "application-zip"),
    (&["gz", "tgz", "xz", "zst", "bz2", "tar", "7z", "rar"], "Archive", "package-x-generic"),
    (&["appimage"], "AppImage", "application-vnd.appimage"),
    (&["deb", "rpm", "flatpak"], "Package", "package-x-generic"),
    (&["iso", "img"], "Disk image", "application-x-cd-image"),
];

/// Lowercase extension of a file name; `None` for dotfiles without one.
pub fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

pub fn file_type(name: &str) -> FileType {
    if let Some(ext) = extension(name) {
        if let Some(&(_, kind, icon)) = TYPES.iter().find(|(exts, ..)| exts.contains(&ext.as_str()))
        {
            return FileType { kind, icon };
        }
    }
    FileType {
        kind: "Document",
        icon: "text-x-generic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_extensions() {
        assert_eq!(file_type("Lofoten.JPG").kind, "JPEG image");
        assert_eq!(file_type("Lofoten.JPG").icon, "image-jpeg");
        assert_eq!(file_type("a.tar.gz").kind, "Archive");
        assert_eq!(file_type(".bashrc").icon, "text-x-generic");
        assert_eq!(file_type("notes.weird-ext!").icon, "text-x-generic");
    }
}
