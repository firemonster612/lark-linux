//! Unix helpers for Properties: reading an item without following links,
//! user and group names, a size count and a checked `chmod`. All of them
//! block, so they run on workers.

use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::fs;
#[cfg(test)]
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::model::{ModeChange, Usage, MODE_MASK};
#[cfg(test)]
use std::os::unix::fs::PermissionsExt;

/// The inode an item was when Properties read it. A path that names another
/// inode by the time of a change was replaced, and is left alone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Folder,
    Link,
    /// A pipe, socket or device, with its label.
    Other(&'static str),
}

/// One item as `lstat` saw it.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub id: FileId,
    pub kind: Kind,
    /// Permission bits only, without the file type.
    pub mode: u32,
    pub uid: u32,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub changed: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub link_target: Option<PathBuf>,
    /// For a link, whether it points at a folder.
    pub link_to_folder: bool,
    pub owner: String,
    pub group: String,
}

/// Names already looked up, since a selection mostly has one owner.
#[derive(Default)]
pub struct Names {
    users: HashMap<u32, String>,
    groups: HashMap<u32, String>,
}

/// Reads `path` itself, not what a link at `path` points to.
pub fn read_item(path: &Path, names: &mut Names) -> io::Result<Item> {
    let meta = fs::symlink_metadata(path)?;
    let file_type = meta.file_type();
    let kind = if file_type.is_symlink() {
        Kind::Link
    } else if file_type.is_dir() {
        Kind::Folder
    } else if file_type.is_file() {
        Kind::File
    } else if file_type.is_fifo() {
        Kind::Other("Named pipe")
    } else if file_type.is_socket() {
        Kind::Other("Socket")
    } else if file_type.is_block_device() {
        Kind::Other("Block device")
    } else {
        Kind::Other("Character device")
    };
    let link_target = (kind == Kind::Link)
        .then(|| fs::read_link(path).ok())
        .flatten();
    Ok(Item {
        path: path.to_path_buf(),
        id: FileId {
            dev: meta.dev(),
            ino: meta.ino(),
        },
        kind,
        mode: meta.mode() & MODE_MASK,
        uid: meta.uid(),
        size: meta.len(),
        modified: meta.modified().ok(),
        accessed: meta.accessed().ok(),
        changed: unix_time(meta.ctime(), meta.ctime_nsec()),
        created: meta.created().ok(),
        link_to_folder: kind == Kind::Link && fs::metadata(path).is_ok_and(|m| m.is_dir()),
        link_target,
        owner: names
            .users
            .entry(meta.uid())
            .or_insert_with_key(|uid| user_name(*uid))
            .clone(),
        group: names
            .groups
            .entry(meta.gid())
            .or_insert_with_key(|gid| group_name(*gid))
            .clone(),
    })
}

fn unix_time(secs: i64, nanos: i64) -> Option<SystemTime> {
    let secs = u64::try_from(secs).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(secs, nanos.clamp(0, 999_999_999) as u32))
}

/// Blocking: the login name of `uid`, or the number when it has none.
pub fn user_name(uid: u32) -> String {
    // SAFETY: an all-zero passwd is a valid value for getpwuid_r to fill.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer refers to a live, writable buffer of the size given.
    let status = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut found) };
    if status != 0 || found.is_null() || pw.pw_name.is_null() {
        return uid.to_string();
    }
    // SAFETY: getpwuid_r filled `pw_name` with a NUL-terminated string in `buf`.
    unsafe { CStr::from_ptr(pw.pw_name) }
        .to_string_lossy()
        .into_owned()
}

/// The group's name, or the number when it has none.
pub fn group_name(gid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut entry: libc::group = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    let rc = unsafe { libc::getgrgid_r(gid, &mut entry, buf.as_mut_ptr(), buf.len(), &mut found) };
    if rc == 0 && !found.is_null() {
        let name = unsafe { CStr::from_ptr(entry.gr_name) };
        return name.to_string_lossy().into_owned();
    }
    gid.to_string()
}

/// Whether this process may change the permissions of an item owned by `uid`.
pub fn may_chmod(uid: u32) -> bool {
    let euid = unsafe { libc::geteuid() };
    euid == 0 || euid == uid
}

/// Applies `change` to the item at `path` and returns its new permission
/// bits. Refuses a link, since Linux can't change a link's permissions and
/// following it would change another file, and refuses a path that now
/// names a different inode than `id`.
pub fn chmod_checked(
    path: &Path,
    id: FileId,
    change: ModeChange,
) -> io::Result<(u32, Option<lark::ops::Change>)> {
    lark::ops::change_mode(path, id.dev, id.ino, |old| change.apply(old))
}

/// Adds up `roots` into `usage` without following links, counting a file
/// with several hard links once and staying on each root's filesystem.
/// Stops early once `usage.cancel` is set.
pub fn count_usage(roots: &[PathBuf], usage: &Usage) {
    let mut seen = HashSet::new();
    for root in roots {
        let Ok(meta) = fs::symlink_metadata(root) else {
            usage.add(&usage.skipped, 1);
            continue;
        };
        let dev = meta.dev();
        let mut stack = vec![(root.clone(), meta)];
        while let Some((path, meta)) = stack.pop() {
            if usage.cancelled() {
                return;
            }
            if meta.nlink() > 1 && !meta.is_dir() && !seen.insert((meta.dev(), meta.ino())) {
                continue;
            }
            if !meta.is_dir() {
                usage.add(&usage.files, 1);
                usage.add(&usage.bytes, meta.len());
                continue;
            }
            if path != *root {
                usage.add(&usage.folders, 1);
            }
            if meta.dev() != dev {
                continue;
            }
            let Ok(read) = fs::read_dir(&path) else {
                usage.add(&usage.skipped, 1);
                continue;
            };
            for child in read {
                match child.and_then(|c| Ok((c.path(), c.metadata()?))) {
                    Ok(child) => stack.push(child),
                    Err(_) => usage.add(&usage.skipped, 1),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn fixture(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lark-properties-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & MODE_MASK
    }

    #[test]
    fn chmod_changes_only_the_requested_bit_on_disk() {
        let dir = fixture("chmod");
        let file = dir.join("notes.txt");
        fs::write(&file, "x").unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o640)).unwrap();
        let item = read_item(&file, &mut Names::default()).unwrap();
        let change = ModeChange {
            set: 0o004,
            clear: 0o040,
        };
        assert_eq!(chmod_checked(&file, item.id, change).unwrap().0, 0o604);
        assert_eq!(mode(&file), 0o604);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chmod_works_on_a_file_the_owner_cannot_read() {
        let dir = fixture("unreadable");
        let file = dir.join("locked");
        fs::write(&file, "x").unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o000)).unwrap();
        let item = read_item(&file, &mut Names::default()).unwrap();
        let change = ModeChange {
            set: 0o600,
            clear: 0,
        };
        assert_eq!(chmod_checked(&file, item.id, change).unwrap().0, 0o600);
        assert_eq!(mode(&file), 0o600);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chmod_refuses_links_and_leaves_the_target_alone() {
        let dir = fixture("link");
        let target = dir.join("target");
        let link = dir.join("link");
        fs::write(&target, "x").unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o600)).unwrap();
        symlink(&target, &link).unwrap();
        let item = read_item(&link, &mut Names::default()).unwrap();
        assert_eq!(item.kind, Kind::Link);
        assert_eq!(item.link_target.as_deref(), Some(target.as_path()));
        let change = ModeChange {
            set: 0o077,
            clear: 0,
        };
        assert!(chmod_checked(&link, item.id, change).is_err());
        assert_eq!(mode(&target), 0o600);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chmod_refuses_a_replaced_path() {
        let dir = fixture("replaced");
        let file = dir.join("doc");
        let swap = dir.join("swap");
        fs::write(&file, "old").unwrap();
        let item = read_item(&file, &mut Names::default()).unwrap();
        fs::write(&swap, "new").unwrap();
        fs::set_permissions(&swap, Permissions::from_mode(0o600)).unwrap();
        fs::rename(&swap, &file).unwrap();
        let change = ModeChange {
            set: 0o077,
            clear: 0,
        };
        let err = chmod_checked(&file, item.id, change).unwrap_err();
        assert!(err.to_string().contains("changed"), "{err}");
        assert_eq!(mode(&file), 0o600);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn usage_counts_hard_links_once_and_skips_link_targets() {
        let dir = fixture("usage");
        let outside = fixture("usage-outside");
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("a"), [0u8; 10]).unwrap();
        fs::write(dir.join("sub/b"), [0u8; 5]).unwrap();
        fs::hard_link(dir.join("a"), dir.join("sub/a2")).unwrap();
        fs::write(outside.join("big"), [0u8; 1000]).unwrap();
        symlink(&outside, dir.join("out")).unwrap();
        let usage = Usage::default();
        count_usage(std::slice::from_ref(&dir), &usage);
        let link_len = fs::symlink_metadata(dir.join("out")).unwrap().len();
        assert_eq!(Usage::get(&usage.bytes), 15 + link_len);
        assert_eq!(Usage::get(&usage.files), 3, "a, b and the link");
        assert_eq!(Usage::get(&usage.folders), 1);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
