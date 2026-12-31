use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, SystemTime};

use tempfile::{Builder, NamedTempFile};
use xattr::FileExt;

use super::placed::{fingerprint, Fingerprint, RenameProof, TreeStamp};
use super::{clone_or_copy, create_unique, rename_noreplace, renameat2, Placed, Restored};

const PREFIX: &str = "rewrite-";
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
static PUBLISH: Mutex<()> = Mutex::new(());
static DELETIONS: Mutex<Option<mpsc::Sender<NamedTempFile>>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    pub(super) static REPLACEMENT_UID: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Run the app with background backup deletion, then drain pending deletions.
pub fn with_rewrite_backups(run: impl FnOnce()) {
    if let Some(dir) = cache_dir() {
        prune(&dir, SystemTime::now());
    }
    let (send, receive) = mpsc::channel::<NamedTempFile>();
    let worker = std::thread::Builder::new()
        .name("rewrite-backups".into())
        .spawn(move || {
            for file in receive {
                drop(file);
            }
        });
    if let Ok(worker) = worker {
        *DELETIONS.lock().unwrap() = Some(send);
        run();
        DELETIONS.lock().unwrap().take();
        let _ = worker.join();
    } else {
        run();
    }
}

pub(super) fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|base| base.join("lark").join("undo"))
}

fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("The undo cache is not private"));
    }
    Ok(())
}

fn prune(dir: &Path, now: SystemTime) {
    if !dir.exists() || private_dir(dir).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(PREFIX.as_bytes())
            || !entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            continue;
        }
        let path = entry.path();
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
        else {
            continue;
        };
        // A second Lark process may still own an old backup.
        if file.metadata().is_ok_and(|meta| {
            meta.is_file()
                && meta
                    .modified()
                    .is_ok_and(|mtime| now.duration_since(mtime).is_ok_and(|age| age > STALE_AFTER))
        }) && file.try_lock_shared().is_ok()
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Debug)]
pub(super) struct Snapshot {
    file: Option<NamedTempFile>,
    metadata: Metadata,
    attributes: Vec<(OsString, Vec<u8>)>,
}

impl Snapshot {
    pub(super) fn capture(dir: &Path, source: &File, metadata: Metadata) -> io::Result<Self> {
        private_dir(dir)?;
        let file = Builder::new().prefix(PREFIX).tempfile_in(dir)?;
        file.as_file()
            .set_permissions(Permissions::from_mode(0o600))?;
        file.as_file().lock()?;
        copy_bytes(source, file.as_file(), metadata.len())?;
        let attributes = read_attributes(source)?;
        if TreeStamp::of(&source.metadata()?) != TreeStamp::of(&metadata) {
            return Err(io::Error::other("The image changed while backing it up"));
        }
        Ok(Self {
            file: Some(file),
            metadata,
            attributes,
        })
    }

    fn file(&self) -> &NamedTempFile {
        self.file.as_ref().expect("backup is held until drop")
    }

    pub(super) fn open(&self) -> io::Result<File> {
        self.file().reopen()
    }

    pub(super) fn apply_metadata(&self, dest: &File) -> io::Result<()> {
        let current = dest.metadata()?;
        let uid = (current.uid() != self.metadata.uid()).then_some(self.metadata.uid());
        let gid = (current.gid() != self.metadata.gid()).then_some(self.metadata.gid());
        for (uid, gid) in [(uid, None), (None, gid)] {
            if uid.is_none() && gid.is_none() {
                continue;
            }
            if let Err(error) = fchown(dest, uid, gid) {
                if error.kind() != io::ErrorKind::PermissionDenied {
                    return Err(io::Error::other(format!(
                        "Cannot preserve image ownership: {error}"
                    )));
                }
            }
        }
        let acl = "system.posix_acl_access";
        let mut access_acl = None;
        for (name, value) in &self.attributes {
            if name == acl {
                access_acl = Some(value);
            } else {
                dest.set_xattr(name, value)
                    .map_err(|error| attribute_error(name, error))?;
            }
        }
        dest.set_permissions(self.metadata.permissions())?;
        if let Some(value) = access_acl {
            dest.set_xattr(acl, value)
                .map_err(|error| attribute_error(acl, error))?;
        } else {
            match dest.remove_xattr(acl) {
                Ok(()) => {}
                Err(error)
                    if matches!(error.raw_os_error(), Some(libc::ENODATA | libc::ENOTSUP)) => {}
                Err(error) => return Err(attribute_error(acl, error)),
            }
        }
        let current = dest.metadata()?;
        let uid = current.uid();
        #[cfg(test)]
        let uid = REPLACEMENT_UID.get().unwrap_or(uid);
        if (uid, current.gid()) != (self.metadata.uid(), self.metadata.gid()) {
            return Err(io::Error::other("Can't keep this file's owner"));
        }
        Ok(())
    }

    fn stage(&self, path: &Path) -> io::Result<NamedTempFile> {
        let temp = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        copy_bytes(self.file().as_file(), temp.as_file(), self.metadata.len())?;
        self.apply_metadata(temp.as_file())?;
        temp.as_file().set_modified(self.metadata.modified()?)?;
        Ok(temp)
    }
}

fn attribute_error(name: impl AsRef<std::ffi::OsStr>, error: io::Error) -> io::Error {
    io::Error::other(format!(
        "Cannot preserve image attribute {:?}: {error}",
        name.as_ref()
    ))
}

fn read_attributes(source: &File) -> io::Result<Vec<(OsString, Vec<u8>)>> {
    let names = match source.list_xattr() {
        Ok(names) => names,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => return Ok(Vec::new()),
        Err(error) => {
            return Err(io::Error::other(format!(
                "Cannot list image attributes: {error}"
            )))
        }
    };
    let mut attributes = Vec::new();
    for name in names {
        match source.get_xattr(&name) {
            Ok(Some(value)) => attributes.push((name, value)),
            Ok(None) => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
            Err(error) => return Err(attribute_error(name, error)),
        }
    }
    attributes.sort_unstable();
    Ok(attributes)
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let queue = DELETIONS.lock().unwrap();
            if let Some(queue) = queue.as_ref() {
                let _ = queue.send(file);
            }
        }
    }
}

fn copy_bytes(source: &File, dest: &File, len: u64) -> io::Result<()> {
    clone_or_copy(source, dest, len)?;
    if dest.metadata()?.len() != len {
        return Err(io::Error::other("The file changed while copying it"));
    }
    Ok(())
}

/// Two versions of a file and the identity expected at its current path.
#[derive(Debug)]
pub struct Rewrite {
    pub(super) item: Placed,
    restore: Snapshot,
    installed: Snapshot,
    restore_print: Fingerprint,
}

impl Rewrite {
    pub(super) fn publish(
        path: &Path,
        temp: NamedTempFile,
        before: Snapshot,
        after: Snapshot,
    ) -> io::Result<Self> {
        let restore_print = fingerprint(path, &before.metadata).expect("regular image");
        let item = replace(path, temp, restore_print, &before.attributes)?
            .ok_or_else(|| io::Error::other("The image changed while rotating"))?;
        Ok(Self {
            item,
            restore: before,
            installed: after,
            restore_print,
        })
    }

    pub(super) fn replay(&mut self, restored: &mut Restored) -> io::Result<bool> {
        let Some(expected) = self.item.print else {
            return Ok(false);
        };
        if !self.item.unchanged() {
            return Ok(false);
        }
        let temp = self.restore.stage(&self.item.to)?;
        let Some(item) = replace(&self.item.to, temp, expected, &self.installed.attributes)? else {
            return Ok(false);
        };
        if let Some(print) = item.print {
            restored.0.insert(
                item.to.clone(),
                RenameProof {
                    original: self.restore_print,
                    root: print.root,
                },
            );
        }
        self.item = item;
        self.restore_print = expected;
        std::mem::swap(&mut self.restore, &mut self.installed);
        Ok(true)
    }
}

fn replace(
    path: &Path,
    temp: NamedTempFile,
    expected: Fingerprint,
    attributes: &[(OsString, Vec<u8>)],
) -> io::Result<Option<Placed>> {
    temp.as_file().sync_all()?;
    let _publish = PUBLISH.lock().unwrap();
    match fs::symlink_metadata(path) {
        Ok(meta) if TreeStamp::of(&meta) == expected.root => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    exchange_checked(path, temp, expected, attributes)
}

fn exchange(left: &Path, right: &Path) -> io::Result<()> {
    renameat2(left, right, libc::RENAME_EXCHANGE)
}

fn exchange_checked(
    path: &Path,
    temp: NamedTempFile,
    expected: Fingerprint,
    attributes: &[(OsString, Vec<u8>)],
) -> io::Result<Option<Placed>> {
    let before = TreeStamp::of(&temp.as_file().metadata()?);
    match exchange(temp.path(), path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(io::Error::other(format!(
                "Cannot exchange the image safely: {error}"
            )))
        }
    }
    let (installed, mut displaced) = temp.into_parts();
    if !displaced_matches(&displaced, expected.root, attributes).unwrap_or(false) {
        if fs::symlink_metadata(path).is_ok_and(|meta| same_after_rename(before, &meta))
            && exchange(&displaced, path).is_ok()
            && fs::symlink_metadata(&displaced).is_ok_and(|meta| same_after_rename(before, &meta))
        {
            return Ok(None);
        }
        displaced.disable_cleanup(true);
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(" (conflicted copy)");
        let message = match create_unique(path.parent().unwrap_or(Path::new(".")), &name, true, |to| {
            rename_noreplace(&displaced, to)
        }) {
            Ok((saved, ())) => format!("The image changed during replacement. The displaced file was saved at {}", saved.display()),
            Err(error) => format!("The image changed during replacement. Check {} for the displaced file. Couldn't rename it: {error}", displaced.display()),
        };
        return Err(io::Error::other(message));
    }
    let print = installed.metadata().ok().and_then(|meta| {
        same_after_rename(before, &meta)
            .then(|| fingerprint(path, &meta))
            .flatten()
    });
    Ok(Some(Placed {
        from: path.to_owned(),
        to: path.to_owned(),
        print,
        before_rename: None,
    }))
}

fn displaced_matches(
    path: &Path,
    expected: TreeStamp,
    attributes: &[(OsString, Vec<u8>)],
) -> io::Result<bool> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    // Exchange can overwrite ctime. Check the xattrs against the snapshot and
    // include the new ctime when checking for changes during that read.
    Ok(same_after_rename(expected, &metadata)
        && read_attributes(&file)? == attributes
        && TreeStamp::of(&metadata) == TreeStamp::of(&fs::symlink_metadata(path)?))
}

fn same_after_rename(before: TreeStamp, meta: &Metadata) -> bool {
    before
        == TreeStamp {
            ctime: before.ctime,
            ..TreeStamp::of(meta)
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_puts_back_a_file_replaced_after_the_initial_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo");
        fs::write(&path, b"original").unwrap();
        let expected = fingerprint(&path, &fs::metadata(&path).unwrap()).unwrap();
        let incoming = dir.path().join("incoming");
        fs::write(&incoming, b"other app's changes").unwrap();
        fs::rename(incoming, &path).unwrap();
        let temp = NamedTempFile::new_in(dir.path()).unwrap();
        fs::write(temp.path(), b"rotated").unwrap();
        assert!(exchange_checked(&path, temp, expected, &[])
            .unwrap()
            .is_none());
        assert_eq!(fs::read(path).unwrap(), b"other app's changes");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn exchange_puts_back_an_image_tagged_after_the_initial_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo");
        fs::write(&path, b"original").unwrap();
        xattr::set(&path, crate::TAG_ATTRIBUTE, b"Work").unwrap();
        let source = File::open(&path).unwrap();
        let expected = fingerprint(&path, &source.metadata().unwrap()).unwrap();
        let attributes = read_attributes(&source).unwrap();
        xattr::set(&path, crate::TAG_ATTRIBUTE, b"Travel").unwrap();
        let temp = NamedTempFile::new_in(dir.path()).unwrap();
        fs::write(temp.path(), b"rotated").unwrap();

        assert!(exchange_checked(&path, temp, expected, &attributes)
            .unwrap()
            .is_none());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(
            xattr::get(&path, crate::TAG_ATTRIBUTE).unwrap().unwrap(),
            b"Travel"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn startup_prunes_old_abandoned_backups_but_keeps_live_and_recent_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo");
        private_dir(&path).unwrap();
        let now = SystemTime::now();
        let old = now - STALE_AFTER - Duration::from_secs(60);
        let stale = path.join("rewrite-stale");
        File::create(&stale).unwrap().set_modified(old).unwrap();
        let unrelated = path.join("unrelated");
        File::create(&unrelated).unwrap().set_modified(old).unwrap();
        let recent = path.join("rewrite-recent");
        File::create(&recent).unwrap();
        let src = File::create(dir.path().join("original")).unwrap();
        let live = Snapshot::capture(&path, &src, src.metadata().unwrap()).unwrap();
        live.file().as_file().set_modified(old).unwrap();

        prune(&path, now);
        assert!(!stale.exists());
        assert!(unrelated.exists());
        assert!(recent.exists());
        let live_path = live.file().path().to_owned();
        assert!(live_path.exists());
        drop(live);
        assert!(!live_path.exists());
    }
}
