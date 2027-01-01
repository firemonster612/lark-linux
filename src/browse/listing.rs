//! Reading a folder from disk. Every function here blocks; call from workers.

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
    /// A link whose target is gone.
    pub broken: bool,
}

impl Entry {
    pub fn kind(&self) -> &'static str {
        if self.is_dir {
            "Folder"
        } else if self.broken {
            "Broken link"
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
    let target = (meta.file_type().is_symlink()).then(|| fs::metadata(&path));
    let broken = target.as_ref().is_some_and(is_gone);
    let target = target.and_then(Result::ok);
    let meta = target.as_ref().unwrap_or(meta);
    Entry {
        name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        path,
        is_dir: meta.is_dir(),
        size: meta.len(),
        modified: meta.modified().ok(),
        broken,
    }
}

fn is_gone(target: &std::io::Result<fs::Metadata>) -> bool {
    matches!(target, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Where the link at `path` points, when nothing is there.
pub fn missing_target(path: &Path) -> Option<PathBuf> {
    let target = fs::read_link(path).ok()?;
    is_gone(&fs::metadata(path)).then_some(target)
}

/// Fills in the missing `counts`: the number of entries inside each folder in
/// `entries`, hidden ones excluded. `None` stays for files and unreadable folders.
pub fn count_children(entries: &[Entry], counts: &mut [Option<u32>]) {
    for (e, count) in entries.iter().zip(counts) {
        if e.is_dir && count.is_none() {
            *count = fs::read_dir(&e.path).ok().map(|r| {
                r.flatten()
                    .filter(|c| !c.file_name().as_bytes().starts_with(b"."))
                    .count() as u32
            });
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_real_folder() {
        let dir = std::env::temp_dir().join(format!("lark-listing-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();
        fs::write(dir.join("sub/.hidden"), "").unwrap();
        fs::write(dir.join("sub/shown"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("sub"), dir.join("link")).unwrap();

        std::os::unix::fs::symlink("moved/away.png", dir.join("old.png")).unwrap();

        let mut listing = read_listing(&dir).unwrap();
        listing.entries.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "link", "old.png", "sub"]);
        let kinds: Vec<_> = listing.entries.iter().map(Entry::kind).collect();
        assert_eq!(kinds, ["Plain text", "Folder", "Broken link", "Folder"]);
        let target = |name| missing_target(&dir.join(name));
        assert_eq!(target("old.png"), Some("moved/away.png".into()));
        assert_eq!((target("link"), target("a.txt")), (None, None));
        assert_eq!(listing.entries[0].size, 5);
        assert!(listing.entries[1].is_dir);
        let mut counts = [None, None, None, Some(7)];
        count_children(&listing.entries, &mut counts);
        assert_eq!(counts, [None, Some(1), None, Some(7)], "known counts stay");
        assert!(read_listing(&dir.join("missing")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
