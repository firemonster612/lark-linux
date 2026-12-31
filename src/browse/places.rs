//! Named places: sidebar favorites and the roots that breadcrumbs start from.

use std::path::{Path, PathBuf};

/// A folder with a name and a line icon from `assets.rs`.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
    pub icon: &'static str,
}

impl Place {
    fn new(label: impl Into<String>, path: impl Into<PathBuf>, icon: &'static str) -> Self {
        Place {
            label: label.into(),
            path: path.into(),
            icon,
        }
    }
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Home, then the XDG user folders and ~/Projects that exist.
pub fn favorites(home: &Path) -> Vec<Place> {
    let mut out = vec![Place::new("Home", home, "home")];
    let candidates = [
        (dirs::desktop_dir(), "desktop"),
        (dirs::document_dir(), "documents"),
        (dirs::download_dir(), "downloads"),
        (dirs::picture_dir(), "pictures"),
        (dirs::audio_dir(), "music"),
        (dirs::video_dir(), "videos"),
        (Some(home.join("Projects")), "code"),
    ];
    for (dir, icon) in candidates {
        let Some(dir) = dir.filter(|d| d != home && d.is_dir()) else {
            continue;
        };
        if out.iter().any(|p| p.path == dir) {
            continue;
        }
        let label = dir.file_name().map_or_else(
            || dir.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        out.push(Place::new(label, dir, icon));
    }
    out
}

/// The emblem a folder's big icon carries, when it is a known place.
pub fn emblem<'a>(path: &Path, favorites: &'a [Place]) -> Option<&'a str> {
    favorites
        .iter()
        .skip(1)
        .find(|p| p.path == path)
        .map(|p| p.icon)
}

/// Breadcrumbs from the nearest root among `roots` (checked in order, the
/// deepest match wins) down to `dir`. Falls back to "Computer" at `/`.
pub fn crumbs(dir: &Path, roots: &[Place]) -> Vec<Place> {
    let root = roots
        .iter()
        .filter(|r| dir.starts_with(&r.path))
        .max_by_key(|r| r.path.components().count())
        .cloned()
        .unwrap_or_else(|| Place::new("Computer", "/", "drive"));
    let mut out = vec![root.clone()];
    let mut path = root.path.clone();
    if let Ok(rest) = dir.strip_prefix(&root.path) {
        for part in rest.components() {
            path.push(part);
            out.push(Place::new(
                part.as_os_str().to_string_lossy(),
                path.clone(),
                "",
            ));
        }
    }
    out
}

/// Name for a folder in titles and empty states.
pub fn folder_label(dir: &Path, roots: &[Place]) -> String {
    crumbs(dir, roots)
        .pop()
        .map(|c| c.label)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crumbs_start_at_the_deepest_root() {
        let roots = [
            Place::new("Home", "/home/maya", "home"),
            Place::new("T7", "/run/media/maya/T7", "drive"),
            Place::new("Trash", "/home/maya/.local/share/Trash/files", "trash"),
        ];
        let labels = |p: &str| -> Vec<String> {
            crumbs(Path::new(p), &roots)
                .into_iter()
                .map(|c| c.label)
                .collect()
        };
        assert_eq!(
            labels("/home/maya/Pictures/Norway"),
            ["Home", "Pictures", "Norway"]
        );
        assert_eq!(labels("/run/media/maya/T7/Backup"), ["T7", "Backup"]);
        assert_eq!(labels("/home/maya/.local/share/Trash/files"), ["Trash"]);
        assert_eq!(labels("/usr/share"), ["Computer", "usr", "share"]);
        assert_eq!(labels("/"), ["Computer"]);
        let last = crumbs(Path::new("/home/maya/Pictures"), &roots)
            .pop()
            .unwrap();
        assert_eq!(last.path, PathBuf::from("/home/maya/Pictures"));
    }
}
