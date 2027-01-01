//! Copies one source tree under a free name, staged beside the destination
//! unless it is on FUSE, and removes the originals of a move that stayed unchanged.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::linux::clone_file;
use super::transfer::Step;
use super::{create_named, create_unique, fail, rename_noreplace, Conflict, Control};

pub(super) struct Progress<'a> {
    pub(super) done: u64,
    pub(super) total: u64,
    pub(super) control: &'a Control,
    pub(super) report: &'a mut dyn FnMut(u64, u64),
}

impl Progress<'_> {
    pub(super) fn report(&mut self) {
        (self.report)(self.done, self.total);
    }

    /// Counts `bytes`, holds while paused and fails once the batch is cancelled.
    fn advance(&mut self, bytes: u64) -> io::Result<()> {
        self.done += bytes;
        self.report();
        if self.control.stopped() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(())
    }
}

/// One item a copy made, recorded once it was complete.
pub(super) struct Copied {
    src: PathBuf,
    to: PathBuf,
    /// The source as it was read.
    src_stamp: Stamp,
    /// The copy as it was finished.
    pub(super) to_stamp: Stamp,
}

/// What must stay the same for an item to count as unchanged. A folder keeps
/// only its identity: its times change with its entries, and it is only ever
/// removed when empty.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

pub(super) fn stamp(m: &fs::Metadata) -> Stamp {
    let (dev, ino) = (m.dev(), m.ino());
    if m.is_dir() {
        return Stamp {
            dev,
            ino,
            len: 0,
            mtime: (0, 0),
            ctime: (0, 0),
        };
    }
    Stamp {
        dev,
        ino,
        len: m.len(),
        mtime: (m.mtime(), m.mtime_nsec()),
        ctime: (m.ctime(), m.ctime_nsec()),
    }
}

/// Copies one source under a free name in `step.dest`. Returns the copy and
/// every item copied, children before their folder.
///
/// The copy is built in a private folder in `dest`, so nothing else can
/// replace it while it is filled, then renamed into place without replacing.
/// A direct step instead creates the copy exclusively under its final name
/// and fills it there; a failed copy removes only the items it made.
pub(super) fn copy_top(
    src: &Path,
    step: &Step,
    progress: &mut Progress,
) -> io::Result<(PathBuf, Vec<Copied>)> {
    let (dest, name, conflict) = (step.dest.as_path(), step.name.as_os_str(), step.conflict);
    let meta = fs::symlink_metadata(src)?;
    let mut copied = Vec::new();
    if step.direct {
        let create = |to: &Path| create_node(src, &meta, to);
        let (to, file) = create_named(conflict, dest, name, meta.is_dir(), create)?;
        copy_node(src, &to, &meta, file, progress, &mut copied)?;
        return Ok((to, copied));
    }
    let (stage, ()) = create_unique(dest, OsStr::new(".lark-partial"), true, |p| {
        fs::DirBuilder::new().mode(0o700).create(p)
    })?;
    let staged = stage.join(name);
    let result = create_node(src, &meta, &staged)
        .and_then(|file| copy_node(src, &staged, &meta, file, progress, &mut copied))
        .and_then(|()| {
            publish(&staged, dest, name, conflict, &meta).inspect_err(|_| discard_copied(&copied))
        });
    let _ = fs::remove_dir(&stage);
    let to = result?;
    for c in &mut copied {
        let rel = c.to.strip_prefix(&staged).expect("copied under staged");
        c.to = if rel.as_os_str().is_empty() {
            to.clone()
        } else {
            to.join(rel)
        };
    }
    // Renaming changed the copy's ctime. Take it again only if the copy is
    // otherwise the one that was finished.
    let top = copied.last_mut().expect("copy_node records the top");
    if let Ok(now) = fs::symlink_metadata(&to).map(|m| stamp(&m)) {
        let ctime = top.to_stamp.ctime;
        if top.to_stamp == (Stamp { ctime, ..now }) {
            top.to_stamp = now;
        }
    }
    Ok((to, copied))
}

/// Renames the finished copy `staged` to a free name in `dest`, or to `name`
/// only when taken names are skipped.
fn publish(
    staged: &Path,
    dest: &Path,
    name: &OsStr,
    conflict: Conflict,
    meta: &fs::Metadata,
) -> io::Result<PathBuf> {
    let rename = |to: &Path| rename_noreplace(staged, to);
    if !meta.is_dir() {
        return create_named(conflict, dest, name, false, rename).map(|(to, ())| to);
    }
    // Moving a folder to another parent needs write permission on it. The
    // handle sets its mode afterwards without touching a replacement at `to`.
    let dir = File::open(staged)?;
    dir.set_permissions(fs::Permissions::from_mode(0o700))?;
    let (to, ()) = create_named(conflict, dest, name, true, rename)?;
    dir.set_permissions(meta.permissions())?;
    Ok(to)
}

/// Fills `to`, just made by `create_node`, and records it in `copied`. On
/// failure removes what it made, one item at a time, so nothing else is deleted.
fn copy_node(
    src: &Path,
    to: &Path,
    meta: &fs::Metadata,
    file: Option<File>,
    progress: &mut Progress,
    copied: &mut Vec<Copied>,
) -> io::Result<()> {
    let mark = copied.len();
    let made = fs::symlink_metadata(to).map(|m| (m.dev(), m.ino()));
    let result = fill(src, to, meta, file, progress, copied).and_then(|src_stamp| {
        let to_stamp = stamp(&fs::symlink_metadata(to)?);
        copied.push(Copied {
            src: src.to_owned(),
            to: to.to_owned(),
            src_stamp,
            to_stamp,
        });
        Ok(())
    });
    if result.is_err() {
        discard_copied(&copied[mark..]);
        copied.truncate(mark);
        // Only the item made here, never one that replaced it.
        let same = |m: fs::Metadata| made.as_ref().is_ok_and(|id| *id == (m.dev(), m.ino()));
        if fs::symlink_metadata(to).is_ok_and(same) {
            let _ = remove_node(to);
        }
    }
    result
}

/// Rolls back completed nodes in the private stage. Restore directory access
/// parents first, then unlink the recorded nodes children first.
fn discard_copied(copied: &[Copied]) {
    for c in copied.iter().rev() {
        let Ok(dir) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&c.to)
        else {
            continue;
        };
        if dir.metadata().is_ok_and(|m| stamp(&m) == c.to_stamp) {
            let _ = dir.set_permissions(fs::Permissions::from_mode(0o700));
        }
    }
    for c in copied {
        if fs::symlink_metadata(&c.to).is_ok_and(|m| stamp(&m) == c.to_stamp) {
            let _ = remove_node(&c.to);
        }
    }
}

/// Creates `to` without overwriting. Symlinks are copied as links, never followed.
fn create_node(src: &Path, meta: &fs::Metadata, to: &Path) -> io::Result<Option<File>> {
    let kind = meta.file_type();
    if kind.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, to).map(|()| None)
    } else if kind.is_dir() {
        // Owner-writable until filled; real permissions are set afterwards.
        fs::DirBuilder::new().mode(0o700).create(to).map(|()| None)
    } else if kind.is_file() {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .map(Some)
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "special files cannot be copied",
        ))
    }
}

/// Fills a node made by `create_node` with content, children and permissions.
/// Returns the stamp of the source as read, taken before reading.
fn fill(
    src: &Path,
    to: &Path,
    meta: &fs::Metadata,
    file: Option<File>,
    progress: &mut Progress,
    copied: &mut Vec<Copied>,
) -> io::Result<Stamp> {
    progress.control.copying(src);
    progress.advance(0)?;
    let mut src_stamp = stamp(meta);
    if let Some(mut out) = file {
        let mut input = File::open(src)?;
        src_stamp = stamp(&input.metadata()?);
        if clone_file(&input, &out) {
            progress.advance(src_stamp.len)?;
        } else {
            copy_bytes(&mut input, &mut out, progress)?;
        }
        out.set_modified(meta.modified()?)?;
    } else if meta.is_dir() {
        // Listed up front, so entries added during the copy are never copied.
        let entries = fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()?;
        for entry in entries {
            let (child, child_to) = (entry.path(), to.join(entry.file_name()));
            let child_meta = fs::symlink_metadata(&child)?;
            let file = create_node(&child, &child_meta, &child_to)?;
            copy_node(&child, &child_to, &child_meta, file, progress, copied)?;
        }
    }
    if !meta.file_type().is_symlink() {
        if let Ok(Some(value)) = xattr::get(src, crate::TAG_ATTRIBUTE) {
            let _ = xattr::set(to, crate::TAG_ATTRIBUTE, &value);
        }
        fs::set_permissions(to, meta.permissions())?;
    }
    Ok(src_stamp)
}

fn copy_bytes(input: &mut File, out: &mut File, progress: &mut Progress) -> io::Result<()> {
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        out.write_all(&buf[..n])?;
        progress.advance(n as u64)?;
    }
}

pub(super) fn tree_size(path: &Path, control: &Control) -> Option<u64> {
    if control.is_cancelled() {
        return None;
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => match fs::read_dir(path) {
            Ok(entries) => entries.flatten().try_fold(0, |sum, entry| {
                Some(sum + tree_size(&entry.path(), control)?)
            }),
            Err(_) => Some(0),
        },
        Ok(m) if m.is_file() => Some(m.len()),
        _ => Some(0),
    }
}

/// Removes a file, link or empty folder. Never recurses.
fn remove_node(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// Removes the sources of `copied`, children first. Keeps any source that
/// changed since it was copied, whose copy changed, or that is a folder that is
/// not empty. Returns a message naming the kept sources, if any.
pub(super) fn remove_sources(copied: &[Copied], top: &Path) -> Result<Option<String>, String> {
    let cannot = |path: &Path, e: io::Error| {
        fail(
            &format!("Copied to {} but cannot remove", top.display()),
            path,
            e,
        )
    };
    let mut kept = Vec::new();
    for c in copied {
        let meta = match fs::symlink_metadata(&c.src) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(cannot(&c.src, e)),
        };
        let unchanged = stamp(&meta) == c.src_stamp
            && fs::symlink_metadata(&c.to).is_ok_and(|m| stamp(&m) == c.to_stamp);
        let removed = match unchanged.then(|| remove_node(&c.src)) {
            None => false,
            Some(Ok(())) => true,
            Some(Err(e)) if matches!(e.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST)) => {
                false
            }
            Some(Err(e)) => return Err(cannot(&c.src, e)),
        };
        if !removed {
            kept.push(c.src.display().to_string());
        }
    }
    if kept.is_empty() {
        return Ok(None);
    }
    let more = match kept.len().saturating_sub(5) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    kept.truncate(5);
    Ok(Some(format!(
        "Copied to {}, but left items that changed during the move in place: {}{more}",
        top.display(),
        kept.join(", ")
    )))
}
