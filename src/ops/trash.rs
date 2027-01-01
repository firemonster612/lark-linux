//! The freedesktop.org trash (Trash spec 1.0): trash, restore and the home trash folder.

use std::collections::BTreeMap;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use super::{
    create_unique, fail, invalid, parent_real, rename_noreplace, Batch, MoveSources, Placed,
    SourceIdentity,
};

/// Longest `files/` name for which `<name> (9999).trashinfo` still fits NAME_MAX (255 bytes).
const MAX_ITEM_NAME: usize = 255 - ".trashinfo".len() - " (9999)".len();

#[cfg(test)]
fn trash_with_home(home: &Path, paths: &[PathBuf]) -> Batch {
    let mounts = mount_points().unwrap();
    each(paths, "Cannot trash", |p| trash_one(home, p, &mounts))
}

pub(super) fn trash_checked_with_home(
    home: &Path,
    paths: &[PathBuf],
    sources: &MoveSources,
) -> Batch {
    let mut out = Batch::default();
    let mounts = mount_points().unwrap_or_default();
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(meta) if sources.matches(path, &meta) => match trash_one(home, path, &mounts) {
                Ok(to) => out.done.push((path.clone(), to)),
                Err(e) => out.fail(path, fail("Cannot trash", path, e)),
            },
            Ok(_) => out.reject(path),
            Err(e) => out.fail(path, fail("Cannot trash", path, e)),
        }
    }
    out
}

/// Trashes items and records the post-move identities for history.
pub fn trash_tracked(paths: &[PathBuf], sources: &MoveSources) -> (Batch, Vec<Placed>) {
    let before: BTreeMap<_, _> = paths
        .iter()
        .map(|path| (path, Placed::new(path.clone(), path.clone())))
        .collect();
    let batch = trash_checked_with_home(&trash_dir(), paths, sources);
    let placed = batch
        .done
        .iter()
        .map(|(from, to)| before[from].moved_to(to.clone()))
        .collect();
    (batch, placed)
}

/// Moves trashed items (paths in a trash `files` folder) back to where they
/// were. Keeps going after a failure, so the failed items can be retried.
pub fn restore(trashed: &[PathBuf]) -> Batch {
    each(trashed, "Cannot restore", |p| restore_item(p, true))
}

fn each(
    paths: &[PathBuf],
    context: &str,
    mut op: impl FnMut(&Path) -> io::Result<PathBuf>,
) -> Batch {
    let mut out = Batch::default();
    for p in paths {
        match op(p) {
            Ok(to) => out.done.push((p.clone(), to)),
            Err(e) => out.fail(p, fail(context, p, e)),
        }
    }
    out
}

/// The home trash, `$XDG_DATA_HOME/Trash`. Browse its `files` folder.
pub fn trash_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Trash")
}

/// `mounts` are the `mount_points`, read once for a batch.
pub(super) fn trash_one(home: &Path, path: &Path, mounts: &[PathBuf]) -> io::Result<PathBuf> {
    let abs = absolute(path)?;
    let is_dir = fs::symlink_metadata(&abs)?.is_dir();
    let dir = abs
        .parent()
        .ok_or_else(|| invalid("parent folder missing"))?;
    let (root, topdir) = trash_root(home, dir, mounts, prepare_trash)?;
    let files = root.join("files");
    let info = root.join("info");
    let original = topdir
        .as_deref()
        .and_then(|t| abs.strip_prefix(t).ok())
        .unwrap_or(&abs);
    let body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        crate::percent::encode(original),
        local_now()
    );

    let name = item_name(abs.file_name().ok_or_else(|| invalid("no file name"))?);
    // The info file reserves the name; files/<name> must also be free, else try the next one.
    let (target, ()) = create_unique(&files, &name, is_dir, |target| {
        let info_path = info_file(&info, target);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info_path)?;
        let result = f
            .write_all(body.as_bytes())
            .and_then(|()| rename_noreplace(&abs, target));
        if result.is_err() {
            let _ = fs::remove_file(&info_path);
        }
        result
    })?;
    Ok(target)
}

/// Absolute path with the parent resolved and the last component kept as is.
pub(super) fn absolute(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| invalid("no file name"))?;
    Ok(parent_real(path)
        .ok_or_else(|| invalid("parent folder missing"))?
        .join(name))
}

/// `name` cut to MAX_ITEM_NAME bytes, keeping a short extension and whole UTF-8 characters.
/// The full name stays in the trashinfo `Path`, so restore brings it back.
fn item_name(name: &OsStr) -> OsString {
    let bytes = name.as_bytes();
    if bytes.len() <= MAX_ITEM_NAME {
        return name.to_owned();
    }
    let ext = match bytes.iter().rposition(|&b| b == b'.') {
        Some(i) if i > 0 && bytes.len() - i <= 16 => &bytes[i..],
        _ => &[],
    };
    let mut keep = MAX_ITEM_NAME - ext.len();
    // Step back over UTF-8 continuation bytes so no character is split.
    while keep > 0 && bytes[keep] & 0xC0 == 0x80 {
        keep -= 1;
    }
    OsString::from_vec([&bytes[..keep], ext].concat())
}

/// `info/<name>.trashinfo` for the trashed item `files/<name>`.
fn info_file(info: &Path, item: &Path) -> PathBuf {
    let mut name = item.file_name().unwrap_or_default().to_owned();
    name.push(".trashinfo");
    info.join(name)
}

/// The trash for items in `dir`, a resolved folder, plus its top directory when not
/// the home trash. Routes by the folder's device, not the item's: overlayfs reports
/// a regular file's st_dev from its lower layer, so it can differ from its folder's.
fn trash_root(
    home: &Path,
    dir: &Path,
    mounts: &[PathBuf],
    prepare: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<(PathBuf, Option<PathBuf>)> {
    let dev = fs::metadata(dir)?.dev();
    let mounted_at = |p: &Path| {
        mounts
            .iter()
            .filter(|mount| p.starts_with(mount))
            .max_by_key(|m| m.components().count())
    };
    let mount = mounted_at(dir);
    let home_base = home.ancestors().find_map(|path| path.canonicalize().ok());
    if home_base.is_some_and(|path| {
        fs::metadata(&path).is_ok_and(|meta| meta.dev() == dev) && mount == mounted_at(&path)
    }) {
        prepare(home)?;
        return Ok((home.to_owned(), None));
    }
    let top = mount
        .filter(|p| p.as_path() != Path::new("/"))
        .cloned()
        .or_else(|| {
            dir.ancestors()
                .take_while(|p| fs::symlink_metadata(p).is_ok_and(|m| m.dev() == dev))
                .last()
                .map(Path::to_path_buf)
        })
        .ok_or_else(|| invalid("no mount point"))?;
    let uid = uid();
    let shared = top.join(".Trash");
    if shared_trash(&shared) {
        let root = shared.join(uid.to_string());
        if prepare(&root).is_ok() {
            return Ok((root, Some(top)));
        }
    }
    let root = top.join(format!(".Trash-{uid}"));
    prepare(&root)?;
    Ok((root, Some(top)))
}

/// Verifies where a redo would send an item without creating Trash folders.
pub(super) fn check_trash(home: &Path, item: &Path, mounts: &[PathBuf]) -> io::Result<()> {
    let path = absolute(item)?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("parent folder missing"))?;
    writable_folder(parent)?;
    trash_root(home, parent, mounts, |root| {
        for path in [root.to_owned(), root.join("files"), root.join("info")] {
            match check_private(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                result => result?,
            }
            if path != root {
                writable_folder(&path)?;
            }
        }
        Ok(())
    })?;
    Ok(())
}

/// Checks the access needed to write in a directory or create it at restore.
pub(super) fn writable_folder(path: &Path) -> io::Result<()> {
    for parent in path.ancestors() {
        let metadata = match fs::metadata(parent) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if !metadata.is_dir() {
            return Err(invalid("a file blocks the destination folder"));
        }
        let name = CString::new(parent.as_os_str().as_bytes())?;
        // SAFETY: name is NUL-terminated and the flags only request an access check.
        if unsafe {
            libc::faccessat(
                libc::AT_FDCWD,
                name.as_ptr(),
                libc::W_OK | libc::X_OK,
                libc::AT_EACCESS,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        return Ok(());
    }
    Err(invalid("parent folder missing"))
}

pub(super) fn restore_item(item: &Path, keep_both: bool) -> io::Result<PathBuf> {
    let (original, info_path) = restore_target(item)?;
    let parent = original
        .parent()
        .ok_or_else(|| invalid("bad original path"))?;
    let original_name = original
        .file_name()
        .ok_or_else(|| invalid("bad original path"))?;
    fs::create_dir_all(parent)?;
    let is_dir = fs::symlink_metadata(item)?.is_dir();
    let to = if keep_both {
        create_unique(parent, original_name, is_dir, |to| {
            rename_noreplace(item, to)
        })?
        .0
    } else {
        rename_noreplace(item, &original)?;
        original
    };
    let _ = fs::remove_file(&info_path);
    Ok(to)
}

pub(super) fn restore_target(item: &Path) -> io::Result<(PathBuf, PathBuf)> {
    if item.parent().and_then(Path::file_name) != Some(OsStr::new("files")) {
        return Err(invalid("not at the top of a trash"));
    }
    let root = item
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| invalid("not in a trash"))?;
    if let Some(shared) = root
        .parent()
        .filter(|p| p.file_name() == Some(OsStr::new(".Trash")))
    {
        if !shared_trash(shared) || root.file_name() != Some(OsStr::new(&uid().to_string())) {
            return Err(invalid("the shared Trash is unsafe"));
        }
    }
    check_private(root)?;
    check_private(&root.join("files"))?;
    check_private(&root.join("info"))?;
    let info_path = info_file(&root.join("info"), item);
    let text = fs::read_to_string(&info_path)?;
    let raw = text
        .lines()
        .find_map(|l| l.strip_prefix("Path="))
        .ok_or_else(|| invalid("bad trashinfo"))?;
    let raw = crate::percent::decode(raw).ok_or_else(|| invalid("bad trashinfo"))?;
    let mut original = PathBuf::from(OsString::from_vec(raw));
    if original.is_relative() {
        if original
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(invalid("bad original path"));
        }
        // .Trash-$uid sits in the top directory; .Trash/$uid one level deeper.
        let base = root.parent().ok_or_else(|| invalid("bad trash"))?;
        let top = if base.file_name() == Some(OsStr::new(".Trash")) {
            base.parent()
        } else {
            Some(base)
        };
        original = top.ok_or_else(|| invalid("bad trash"))?.join(original);
    }
    Ok((original, info_path))
}

/// A drive's Trash path is kept in history even while its mount is absent.
pub(super) fn drive_disconnected(item: &Path) -> bool {
    let Some((root, base)) = item
        .parent()
        .and_then(Path::parent)
        .and_then(|root| root.parent().map(|base| (root, base)))
    else {
        return false;
    };
    let mount = if root.file_name() == Some(OsStr::new(&format!(".Trash-{}", uid()))) {
        Some(base)
    } else if root.file_name() == Some(OsStr::new(&uid().to_string()))
        && base.file_name() == Some(OsStr::new(".Trash"))
    {
        base.parent()
    } else {
        None
    };
    mount.is_some_and(|p| mount_points().is_ok_and(|mounts| !mounts.iter().any(|m| m == p)))
}

pub(super) fn uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

/// Mount points visible in this process's namespace, including bind mounts.
pub(super) fn mount_points() -> io::Result<Vec<PathBuf>> {
    let table = fs::read("/proc/self/mountinfo")?;
    Ok(table
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let mount = line.split(|&b| b == b' ').nth(4)?;
            Some(PathBuf::from(unescape_mount_field(mount)))
        })
        .collect())
}

/// A field of `/proc/self/mounts` or `mountinfo`, where the kernel writes
/// spaces and other separators as octal escapes such as `\040`.
pub fn unescape_mount_field(field: &[u8]) -> OsString {
    let mut out = Vec::new();
    let mut rest = field;
    while let [first, tail @ ..] = rest {
        if let [b'\\', a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', remaining @ ..] = rest {
            out.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
            rest = remaining;
        } else {
            out.push(*first);
            rest = tail;
        }
    }
    OsString::from_vec(out)
}

/// The real paths of the items shown at the top of Trash.
pub fn trash_items() -> Vec<PathBuf> {
    items_at(&trash_dir(), &mount_points().unwrap_or_default())
}

fn items_at(home: &Path, mounts: &[PathBuf]) -> Vec<PathBuf> {
    let user = uid();
    let mut roots = vec![home.to_owned()];
    for mount in mounts {
        let shared = mount.join(".Trash");
        if shared_trash(&shared) {
            roots.push(shared.join(user.to_string()));
        }
        roots.push(mount.join(format!(".Trash-{user}")));
    }
    let mut paths = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for root in roots {
        let files = root.join("files");
        let owned_dir =
            |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.uid() == user);
        if !owned_dir(&root) || !owned_dir(&files) {
            continue;
        }
        // Two mounts can lead to one Trash.
        if files.canonicalize().is_ok_and(|real| seen.insert(real)) {
            let entries = fs::read_dir(files).into_iter().flatten().flatten();
            paths.extend(entries.map(|entry| entry.path()));
        }
    }
    paths
}

/// Items and identities captured before the user can approve permanent deletion.
pub struct DeleteSnapshot(Vec<(PathBuf, io::Result<DeleteNode>)>);

struct DeleteNode {
    path: PathBuf,
    identity: SourceIdentity,
    children: Option<Vec<DeleteNode>>,
}

impl DeleteSnapshot {
    pub fn capture(paths: &[PathBuf]) -> Self {
        let mounts = mount_points();
        Self(
            paths
                .iter()
                .map(|path| {
                    let node = absolute(path).and_then(|resolved| {
                        let mounts = mounts
                            .as_ref()
                            .map_err(|e| io::Error::other(e.to_string()))?;
                        DeleteNode::capture(resolved, mounts)
                    });
                    (path.clone(), node)
                })
                .collect(),
        )
    }
}

impl DeleteNode {
    fn capture(path: PathBuf, mounts: &[PathBuf]) -> io::Result<Self> {
        let meta = fs::symlink_metadata(&path)?;
        let children = if meta.is_dir() {
            if mounts.iter().any(|mount| mount.starts_with(&path)) {
                return Err(invalid("the folder contains a mount point"));
            }
            Some(
                fs::read_dir(&path)?
                    .map(|entry| Self::capture(entry?.path(), mounts))
                    .collect::<io::Result<_>>()?,
            )
        } else {
            None
        };
        Ok(Self {
            path,
            identity: SourceIdentity::of(&meta, true),
            children,
        })
    }

    fn remove(&self, at: &Path, out: &mut Batch) -> bool {
        let result = self.remove_matching(at, out);
        match result {
            Ok(true) => {
                out.done.push((self.path.clone(), self.path.clone()));
                true
            }
            Ok(false) => {
                out.reject(&self.path);
                false
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                out.reject(&self.path);
                false
            }
            Err(e) => {
                out.fail(&self.path, fail("Cannot delete", &self.path, e));
                false
            }
        }
    }

    fn remove_matching(&self, at: &Path, out: &mut Batch) -> io::Result<bool> {
        let meta = fs::symlink_metadata(at)?;
        let now = SourceIdentity::of(&meta, true);
        let matches = self.identity == now;
        if let Some(children) = &self.children {
            if !meta.is_dir() || !self.is_same_folder(&meta) {
                return Ok(false);
            }
            // Anchor child lookups to this directory even if its pathname changes.
            let folder = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(at)?;
            if !self.is_same_folder(&folder.metadata()?) {
                return Ok(false);
            }
            let anchored = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()));
            let known: std::collections::HashSet<_> = children.iter().map(|n| n.name()).collect();
            let mut can_remove = matches;
            for entry in fs::read_dir(&anchored)? {
                let name = entry?.file_name();
                if !known.contains(name.as_os_str()) {
                    out.skipped.push(self.path.join(name));
                    can_remove = false;
                }
            }
            for child in children {
                can_remove &= child.remove(&anchored.join(child.name()), out);
            }
            if can_remove && self.is_same_folder(&fs::symlink_metadata(at)?) {
                // A concurrent arrival prevents removing this folder.
                fs::remove_dir(at)?;
                return Ok(true);
            }
            Ok(false)
        } else if matches {
            fs::remove_file(at)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn name(&self) -> &OsStr {
        self.path.file_name().expect("a captured entry has a name")
    }

    fn is_same_folder(&self, meta: &fs::Metadata) -> bool {
        let saved = self.identity;
        (saved.dev, saved.ino, saved.born) == (meta.dev(), meta.ino(), meta.created().ok())
    }
}

/// Removes verified snapshot entries, taking directories only when empty.
pub fn delete_permanently(snapshot: DeleteSnapshot) -> Batch {
    let mut out = Batch::default();
    let mounts = mount_points();
    for (path, node) in snapshot.0 {
        let result = node.and_then(|node| {
            let mounts = mounts
                .as_ref()
                .map_err(|e| io::Error::other(e.to_string()))?;
            if absolute(&path)? != node.path {
                out.reject(&path);
                return Ok(());
            }
            if node.children.is_some() && mounts.iter().any(|mount| mount.starts_with(&node.path)) {
                return Err(invalid("the folder contains a mount point"));
            }
            if node.remove(&node.path, &mut out) {
                if let Some(files) = node
                    .path
                    .parent()
                    .filter(|p| p.file_name() == Some(OsStr::new("files")))
                {
                    if let Some(root) = files.parent().filter(|p| is_trash_root(p, mounts)) {
                        let _ = fs::remove_file(info_file(&root.join("info"), &node.path));
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            out.fail(&path, fail("Cannot delete", &path, e));
        }
    }
    out
}

fn is_trash_root(path: &Path, mounts: &[PathBuf]) -> bool {
    let user = uid();
    trash_dir().canonicalize().is_ok_and(|home| home == path)
        || mounts.iter().any(|m| {
            path == m.join(format!(".Trash-{user}"))
                || (shared_trash(&m.join(".Trash"))
                    && path == m.join(".Trash").join(user.to_string()))
        })
}

fn shared_trash(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0)
}

pub(super) fn prepare_trash(root: &Path) -> io::Result<()> {
    for path in [root.to_owned(), root.join("files"), root.join("info")] {
        mkdir_private(&path)?;
    }
    Ok(())
}

fn check_private(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o022 == 0 {
        Ok(())
    } else {
        Err(invalid(&format!(
            "{} must be a real folder owned by you and writable only by you",
            path.display()
        )))
    }
}

fn mkdir_private(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    check_private(path)
}

fn local_now() -> String {
    // SAFETY: time accepts null; localtime_r writes only into `tm`.
    let tm = unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

#[cfg(test)]
mod tests;
