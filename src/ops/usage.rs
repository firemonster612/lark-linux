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
}

#[derive(Debug)]
pub struct UsageRow {
    pub path: PathBuf,
    pub size: FolderSize,
}

/// Returns every scanned directory, for watching the result for changes.
pub fn measure_folder(
    path: &Path,
    cancel: &AtomicBool,
) -> io::Result<(FolderSize, HashSet<PathBuf>)> {
    let (path, dev, mut mounts) = start(path)?;
    mounts.remove(&path);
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
        let path = child?.path();
        let size = measure(path.clone(), dev, &mounts, cancel, |dir| {
            directories.insert(dir.to_owned());
        })?;
        total.bytes = total.bytes.saturating_add(size.bytes);
        total.files = total.files.saturating_add(size.files);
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
        let meta = fs::symlink_metadata(&path)?;
        if mounts.contains(&path) || (meta.is_dir() && meta.dev() != dev) {
            continue;
        }
        if meta.is_dir() {
            directory(&path);
            for child in fs::read_dir(path)? {
                pending.push(child?.path());
            }
        } else {
            size.files = size.files.saturating_add(1);
            size.bytes = size.bytes.saturating_add(meta.len());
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
                files: 3
            },
        );
    }
}
