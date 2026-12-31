//! Tag locations. A sidebar tag opens every path carrying it, across folders,
//! in a pane as if it were a folder. Its location is `/` followed by a NUL
//! byte and the tag name. No real path contains NUL, so the location never
//! matches a folder, and any file operation aimed at it fails instead of
//! writing somewhere.

use std::path::{Path, PathBuf};

use super::listing::{read_entry, Listing};
use super::places::Place;
use super::settings::Tag;

pub fn location(tag: Tag) -> PathBuf {
    PathBuf::from(format!("/\0{}", tag.name()))
}

/// The tag whose location `dir` is.
pub fn tag_at(dir: &Path) -> Option<Tag> {
    Tag::ALL.into_iter().find(|&tag| location(tag) == dir)
}

/// Whether `dir` is a tag location or Recent: a list of paths from many
/// folders rather than a folder, which nothing can be created in.
pub fn is_virtual(dir: &Path) -> bool {
    tag_at(dir).is_some() || dir == super::recent::location()
}

/// Breadcrumb roots, one per tag.
pub fn roots() -> impl Iterator<Item = Place> {
    Tag::ALL.into_iter().map(|tag| Place {
        label: tag.name().into(),
        path: location(tag),
        icon: "tag",
    })
}

/// Blocking: the listing of a tag location, skipping paths that are gone.
pub fn read_tagged(paths: &[PathBuf]) -> Listing {
    Listing {
        entries: paths.iter().filter_map(|p| read_entry(p)).collect(),
        free_bytes: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn locations_are_unique_and_never_real() {
        for tag in Tag::ALL {
            assert_eq!(tag_at(&location(tag)), Some(tag));
            assert!(fs::metadata(location(tag)).is_err());
        }
        assert_eq!(tag_at(Path::new("/home")), None);
    }

    #[test]
    fn reads_existing_paths_only() {
        let dir = std::env::temp_dir().join(format!("lark-tagged-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "hi").unwrap();
        let listing = read_tagged(&[dir.join("a.txt"), dir.join("gone"), dir.join("sub")]);
        let names: Vec<_> = listing
            .entries
            .iter()
            .map(|e| (&*e.name, e.is_dir))
            .collect();
        assert_eq!(names, [("a.txt", false), ("sub", true)]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
