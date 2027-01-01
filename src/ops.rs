//! Blocking file operations: non-overwriting copy and move, rename, new folder,
//! freedesktop trash, and drives through lsblk and udisksctl. Call from workers.

mod collisions;
mod control;
mod copy;
mod creation;
mod drives;
mod history;
mod image_edit;
mod linux;
mod placed;
mod rewrite;
mod transfer;
mod trash;
mod usage;

pub use control::{Conflict, ConflictOptions, Control};
pub use creation::{create_file, create_link, new_folder, templates};
pub use drives::{drives, eject, mount, Drive};
pub use history::{change_mode, replay, replay_tracked, Change, Replay};
pub use image_edit::{rotate_image, rotation_format};
pub use linux::{clone_or_copy, renameat2};
pub use placed::{Placed, Restored};
pub use rewrite::{with_rewrite_backups, Rewrite};
pub use transfer::transfer_tracked;
pub use trash::{
    delete_permanently, restore, trash_dir, trash_items, trash_tracked, unescape_mount_field,
    DeleteSnapshot,
};
pub use usage::{measure_folder, usage_report, FolderSize, UsageRow};

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) use linux::rename_noreplace;

/// What a batch operation did. Some sources can fail while others succeeded.
#[derive(Debug, Default, PartialEq)]
pub struct Batch {
    /// (source, where it is now) for each source that succeeded.
    pub done: Vec<(PathBuf, PathBuf)>,
    /// Each source that failed.
    pub failed: Vec<Failure>,
    /// Sources left untouched because the batch was cancelled first.
    pub skipped: Vec<PathBuf>,
    /// Sources already in place or left untouched because their name was taken.
    pub existing: Vec<PathBuf>,
    /// Previous destination items sent to Trash when a replacement was chosen.
    pub displaced: Vec<Placed>,
    /// Emptied source folders sent to Trash after a move merged their children.
    pub merged: Vec<Placed>,
}

#[derive(Debug, PartialEq)]
pub struct Failure {
    pub source: PathBuf,
    pub error: String,
    /// A finished copy a move published while keeping some of the source.
    pub copy: Option<PathBuf>,
    /// The original item could no longer be verified.
    pub changed: bool,
    /// The folder would have gone into itself, as it would on every retry.
    pub into_itself: bool,
}

impl Failure {
    pub fn new(source: &Path, error: String) -> Self {
        Self {
            source: source.to_owned(),
            error,
            copy: None,
            changed: false,
            into_itself: false,
        }
    }
}

impl Batch {
    fn fail(&mut self, source: &Path, error: String) {
        self.failed.push(Failure::new(source, error));
    }

    fn reject(&mut self, source: &Path) {
        let error = format!("{} changed or is gone, so it stays", source.display());
        self.failed.push(Failure {
            changed: true,
            ..Failure::new(source, error)
        });
    }
}

/// Original identities for moves and Trash retries. Capture and check on a worker.
#[derive(Clone, Default)]
pub struct MoveSources(BTreeMap<PathBuf, SourceIdentity>);

impl MoveSources {
    pub fn capture(paths: &[PathBuf]) -> Self {
        Self::read(paths, false)
    }

    /// Tray items also have to match the size and time they had when held.
    pub fn capture_held(paths: &[PathBuf]) -> Self {
        Self::read(paths, true)
    }

    fn read(paths: &[PathBuf], check_contents: bool) -> Self {
        Self(
            paths
                .iter()
                .filter_map(|path| {
                    let metadata = fs::symlink_metadata(path).ok()?;
                    Some((path.clone(), SourceIdentity::of(&metadata, check_contents)))
                })
                .collect(),
        )
    }

    pub fn knows(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    pub fn retain(&mut self, paths: &[PathBuf]) {
        self.0 = paths
            .iter()
            .filter_map(|path| self.0.remove_entry(path))
            .collect();
    }

    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    pub fn matches(&self, path: &Path, metadata: &fs::Metadata) -> bool {
        self.0.get(path).is_some_and(|identity| {
            *identity == SourceIdentity::of(metadata, identity.contents.is_some())
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SourceIdentity {
    dev: u64,
    ino: u64,
    born: Option<SystemTime>,
    // Filesystems without a birth time require the more conservative check.
    changed: Option<(i64, i64)>,
    contents: Option<(u64, i64, i64)>,
}

impl SourceIdentity {
    fn of(meta: &fs::Metadata, check_contents: bool) -> Self {
        let born = meta.created().ok();
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            born,
            changed: born.is_none().then(|| (meta.ctime(), meta.ctime_nsec())),
            contents: check_contents.then(|| (meta.len(), meta.mtime(), meta.mtime_nsec())),
        }
    }
}

/// Renames in place. Fails if `name` is taken.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    check_name(name)?;
    let to = path.with_file_name(name);
    if to == path {
        return Ok(to);
    }
    match rename_noreplace(path, &to) {
        Ok(()) => Ok(to),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(format!("{name} already exists")),
        Err(e) => Err(fail("Cannot rename", path, e)),
    }
}

// Naming

/// Calls `create` with "name", "name (1)", ... until one is not taken.
pub(crate) fn create_unique<T>(
    dir: &Path,
    name: &OsStr,
    is_dir: bool,
    mut create: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    for n in 0..10_000 {
        let path = dir.join(numbered(name, n, is_dir));
        match create(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => return result.map(|value| (path, value)),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free name"))
}

/// Like `create_unique`, but tries only `name` itself when skipping taken names.
fn create_named<T>(
    conflict: Conflict,
    dir: &Path,
    name: &OsStr,
    is_dir: bool,
    mut create: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    match conflict {
        Conflict::KeepBoth => create_unique(dir, name, is_dir, create),
        Conflict::Skip | Conflict::Replace | Conflict::Merge => {
            let path = dir.join(name);
            create(&path).map(|value| (path, value))
        }
    }
}

/// "a.txt" with n = 2 becomes "a (2).txt". Folders and dotfiles keep the whole name as stem.
fn numbered(name: &OsStr, n: u32, is_dir: bool) -> OsString {
    if n == 0 {
        return name.to_owned();
    }
    let bytes = name.as_bytes();
    let split = match bytes.iter().rposition(|&b| b == b'.') {
        Some(i) if i > 0 && !is_dir => i,
        _ => bytes.len(),
    };
    let mut out = bytes[..split].to_vec();
    out.extend_from_slice(format!(" ({n})").as_bytes());
    out.extend_from_slice(&bytes[split..]);
    OsString::from_vec(out)
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        Err(format!("Invalid name: {name:?}"))
    } else {
        Ok(())
    }
}

/// True if `path` itself, not what a link points to, is on a FUSE mount, such
/// as an rclone cloud drive or sshfs.
fn on_fuse(path: &Path) -> bool {
    const FUSE_SUPER_MAGIC: u32 = 0x6573_5546;
    #[cfg(test)]
    if tests::FUSE_ROOT.with_borrow(|root| root.as_ref().is_some_and(|r| path.starts_with(r))) {
        return true;
    }
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)
    else {
        return false;
    };
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor is open and `fs` is large enough for the result.
    if unsafe { libc::fstatfs(file.as_raw_fd(), fs.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: fstatfs succeeded, so it filled `fs`.
    unsafe { fs.assume_init() }.f_type as u32 == FUSE_SUPER_MAGIC
}

fn parent_real(path: &Path) -> Option<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::canonicalize(parent).ok()
}

// Helpers

fn fail(context: &str, path: &Path, e: io::Error) -> String {
    format!("{context} {}: {e}", path.display())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

#[cfg(test)]
mod tests;
