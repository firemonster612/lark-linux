//! Reading a folder from disk. Every function here blocks; call from workers.

use std::cmp::Ordering;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// True for folders and links to folders.
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Entry {
    pub fn kind(&self) -> &'static str {
        if self.is_dir {
            "Folder"
        } else {
            super::kind::file_type(&self.name).kind
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

#[derive(Debug)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Bytes available to unprivileged users on the folder's filesystem.
    pub free_bytes: Option<u64>,
}

pub fn read_listing(dir: &Path) -> Result<Listing, String> {
    let read = fs::read_dir(dir).map_err(|e| describe(&e))?;
    let mut entries = Vec::new();
    for item in read.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        entries.push(entry(item.path(), &meta));
    }
    Ok(Listing {
        entries,
        free_bytes: free_bytes(dir),
    })
}

/// The entry for one path, or `None` when it no longer exists.
pub fn read_entry(path: &Path) -> Option<Entry> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some(entry(path.to_path_buf(), &meta))
}

/// Builds an entry from a path's own metadata, following a symlink to learn
/// whether it leads to a folder.
fn entry(path: PathBuf, meta: &fs::Metadata) -> Entry {
    let target = if meta.file_type().is_symlink() {
        fs::metadata(&path).ok()
    } else {
        None
    };
    let meta = target.as_ref().unwrap_or(meta);
    Entry {
        name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        path,
        is_dir: meta.is_dir(),
        size: meta.len(),
        modified: meta.modified().ok(),
    }
}

/// Number of entries inside each folder in `entries`, hidden ones excluded.
/// `None` for files and unreadable folders.
pub fn child_counts(entries: &[Entry]) -> Vec<Option<u32>> {
    entries
        .iter()
        .map(|e| {
            e.is_dir
                .then(|| fs::read_dir(&e.path).ok())
                .flatten()
                .map(|r| {
                    r.flatten()
                        .filter(|c| !c.file_name().as_bytes().starts_with(b"."))
                        .count() as u32
                })
        })
        .collect()
}

fn free_bytes(dir: &Path) -> Option<u64> {
    let c = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` is writable.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

fn describe(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "You don't have permission to open it.".into(),
        std::io::ErrorKind::NotFound => "It no longer exists.".into(),
        _ => {
            let s = e.to_string();
            // Drop the " (os error N)" suffix.
            s.split(" (os error").next().unwrap_or(&s).to_string()
        }
    }
}

/// Case-insensitive comparison that orders digit runs by value, so "file 9"
/// sorts before "file 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        match (a.chars().next(), b.chars().next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let ((na, rest_a), (nb, rest_b)) = (split_number(a), split_number(b));
                let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if ord != Ordering::Equal {
                    return ord;
                }
                (a, b) = (rest_a, rest_b);
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
            }
        }
    }
}

/// The digits `s` starts with, without leading zeros, and the rest of it.
fn split_number(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (number, rest) = s.split_at(end);
    (number.trim_start_matches('0'), rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_compares_numbers_by_value() {
        let mut names = vec!["file 10", "File 9", "file 1", "alpha", "file 09b"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["alpha", "file 1", "File 9", "file 09b", "file 10"]);
    }

    #[test]
    fn reads_a_real_folder() {
        let dir = std::env::temp_dir().join(format!("lark-listing-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();
        fs::write(dir.join("sub/.hidden"), "").unwrap();
        fs::write(dir.join("sub/shown"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("sub"), dir.join("link")).unwrap();

        let mut listing = read_listing(&dir).unwrap();
        listing.entries.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "link", "sub"]);
        assert_eq!(listing.entries[0].size, 5);
        assert!(listing.entries[1].is_dir);
        assert_eq!(child_counts(&listing.entries), [None, Some(1), Some(1)]);
        assert!(read_listing(&dir.join("missing")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
