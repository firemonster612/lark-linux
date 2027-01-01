use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{invalid, trash::mount_points};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderSize {
    pub bytes: u64,
    pub files: u64,
    /// Entries that couldn't be read, so `bytes` and `files` miss them.
    pub skipped: u64,
}

#[derive(Debug)]
pub struct UsageRow {
    pub path: PathBuf,
    pub size: FolderSize,
}

impl FolderSize {
    fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files = self.files.saturating_add(other.files);
        self.skipped += other.skipped;
    }
}

/// Returns every scanned directory, for watching the result for changes.
pub fn measure_folder(
    path: &Path,
    cancel: &AtomicBool,
) -> io::Result<(FolderSize, HashSet<PathBuf>)> {
    let (path, dev, mut mounts) = start(path)?;
    mounts.remove(&path);
    // An entry that can't be read is skipped, but the folder itself must open.
    fs::read_dir(&path)?;
    let mut directories = HashSet::new();
    let size = measure(path, dev, &mounts, cancel, |path| {
        directories.insert(path.to_owned());
    })?;
    Ok((size, directories))
}

pub struct UsageReport {
    pub rows: Vec<UsageRow>,
    pub total: FolderSize,
    pub directories: HashSet<PathBuf>,
}

pub fn usage_report(path: &Path, cancel: &AtomicBool) -> io::Result<UsageReport> {
    let (path, dev, mounts) = start(path)?;
    let mut directories = HashSet::from([path.clone()]);
    let mut rows = Vec::new();
    let mut total = FolderSize::default();
    for child in fs::read_dir(path)? {
        let Ok(child) = child else {
            total.skipped += 1;
            continue;
        };
        let path = child.path();
        let size = measure(path.clone(), dev, &mounts, cancel, |dir| {
            directories.insert(dir.to_owned());
        })?;
        total.add(size);
        rows.push(UsageRow { path, size });
    }
    rows.sort_unstable_by(|a, b| b.size.bytes.cmp(&a.size.bytes).then(a.path.cmp(&b.path)));
    Ok(UsageReport {
        rows,
        total,
        directories,
    })
}

fn start(path: &Path) -> io::Result<(PathBuf, u64, HashSet<PathBuf>)> {
    let path = super::trash::absolute(path).or_else(|e| {
        if path == Path::new("/") {
            Ok(path.to_owned())
        } else {
            Err(e)
        }
    })?;
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_dir() {
        return Err(invalid("Choose a folder to measure"));
    }
    Ok((path, meta.dev(), mount_points()?.into_iter().collect()))
}

fn measure(
    path: PathBuf,
    dev: u64,
    mounts: &HashSet<PathBuf>,
    cancel: &AtomicBool,
    mut directory: impl FnMut(&Path),
) -> io::Result<FolderSize> {
    let mut size = FolderSize::default();
    let mut pending = vec![path];
    while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Size calculation cancelled",
            ));
        }
        if mounts.contains(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            size.skipped += 1;
            continue;
        };
        if !meta.is_dir() {
            size.add(FolderSize {
                bytes: meta.len(),
                files: 1,
                skipped: 0,
            });
            continue;
        }
        if meta.dev() != dev {
            continue;
        }
        directory(&path);
        let Ok(children) = fs::read_dir(path) else {
            size.skipped += 1;
            continue;
        };
        for child in children {
            match child {
                Ok(child) => pending.push(child.path()),
                Err(_) => size.skipped += 1,
            }
        }
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn folder_size_counts_links_without_following_them() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("file"), b"abc").unwrap();
        fs::write(root.path().join("outside"), [0; 1024]).unwrap();
        symlink("../outside", folder.join("link")).unwrap();
        symlink(".", folder.join("loop")).unwrap();
        assert_eq!(
            measure_folder(&folder, &AtomicBool::new(false)).unwrap().0,
            FolderSize {
                bytes: 14,
                files: 3,
                skipped: 0,
            },
        );
    }

    #[test]
    fn an_unreadable_folder_is_skipped_and_counted() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let locked = root.path().join("sub/locked");
        fs::create_dir_all(&locked).unwrap();
        fs::write(root.path().join("sub/file"), b"abc").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read_dir(&locked).is_ok() {
            return; // Root reads everything.
        }
        let cancel = AtomicBool::new(false);
        let measured = measure_folder(root.path(), &cancel).map(|(size, _)| size);
        let report = usage_report(root.path(), &cancel).map(|report| report.total);
        let alone = measure_folder(&locked, &cancel).is_err();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();

        let expected = FolderSize {
            bytes: 3,
            files: 1,
            skipped: 1,
        };
        assert_eq!(measured.unwrap(), expected);
        assert_eq!(report.unwrap(), expected);
        assert!(alone, "nothing was measured");
    }
}
