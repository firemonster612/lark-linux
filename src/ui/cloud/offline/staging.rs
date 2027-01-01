//! Snapshot editable files and publish rclone's changes with checked renames.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use lark::ops::{clone_or_copy, renameat2, Placed};

use crate::ui::cloud::control::has_writer;

pub(super) const CONFLICT: &str = "conflicted copy";
/// Name prefix of the private folders that hold displaced files.
pub(super) const HOLD: &str = ".tmp";

pub(super) struct Stage {
    root: PathBuf,
    pub files: PathBuf,
    pub state: PathBuf,
}

impl Stage {
    pub fn new(pin: &Path) -> io::Result<Self> {
        let root = pin.join(".lark-stage");
        match root.symlink_metadata() {
            Ok(meta) if meta.is_dir() && meta.mode() & 0o777 == 0o700 => fs::remove_dir_all(&root)?,
            Ok(_) => return Err(io::Error::other("The staging directory is not private.")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let stage = Self {
            files: root.join("files"),
            state: root.join("state"),
            root,
        };
        fs::create_dir(&stage.files)?;
        fs::create_dir(&stage.state)?;
        Ok(stage)
    }

    pub fn publish(&self, snapshot: Snapshot, before: &Tree, pin: &Path) -> io::Result<bool> {
        let parent = Directory::open(&pin.join("files"))?;
        if parent.id != snapshot.parent.id {
            return Err(io::Error::other("The offline folder moved during sync."));
        }
        let previous = snapshot
            .entry
            .map(|entry| (snapshot.name, entry))
            .into_iter()
            .collect();
        let Tree::Folder(_, staged_before) = before else {
            unreachable!("staging is a directory")
        };
        let hold = hold_in(pin)?;
        let result = publish_children(&previous, staged_before, &self.files, &parent, hold.path());
        preserve_displaced(hold, result)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(super) struct Snapshot {
    parent: Directory,
    name: OsString,
    entry: Option<Tree>,
}

impl Snapshot {
    pub fn read(local: &Path, copy: Option<&Path>) -> io::Result<Self> {
        let parent = Directory::open(local.parent().unwrap())?;
        let name = local.file_name().unwrap().to_owned();
        let source = parent.at(&name);
        let entry = match source.symlink_metadata() {
            Ok(_) => Some(Tree::read(&source, copy)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            parent,
            name,
            entry,
        })
    }

    pub fn is_missing(&self) -> bool {
        self.entry.is_none()
    }

    pub fn has_writer(&self) -> bool {
        let entry = self.entry.as_ref();
        entry.is_some_and(|entry| entry.has_writer(&self.parent.at(&self.name)))
    }

    pub fn remove(self, pin: &Path) -> io::Result<bool> {
        if Directory::open(&pin.join("files"))?.id != self.parent.id
            || names(&self.parent.anchor())? != BTreeSet::from([self.name.clone()])
        {
            return Ok(false);
        }
        let path = self.parent.at(&self.name);
        let hold = hold_in(pin)?;
        let result = apply(self.entry.as_ref(), None, &path, hold.path());
        Ok(preserve_displaced(hold, result)? && names(&self.parent.anchor())?.is_empty())
    }
}

struct Directory {
    file: File,
    id: (u64, u64),
}

impl Directory {
    fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let meta = file.metadata()?;
        Ok(Self {
            id: (meta.dev(), meta.ino()),
            file,
        })
    }

    fn anchor(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
    }

    fn at(&self, name: &OsStr) -> PathBuf {
        self.anchor().join(name)
    }
}

pub(super) enum Tree {
    File(Box<Placed>),
    Folder((u64, u64), BTreeMap<OsString, Tree>),
}

impl Tree {
    pub fn read(path: &Path, copy: Option<&Path>) -> io::Result<Self> {
        let meta = path.symlink_metadata()?;
        if meta.is_dir() {
            let dir = Directory::open(path)?;
            if let Some(to) = copy {
                fs::create_dir(to)?;
            }
            let children = names(&dir.anchor())?
                .into_iter()
                .map(|name| {
                    let child =
                        Self::read(&dir.at(&name), copy.map(|to| to.join(&name)).as_deref())?;
                    Ok((name, child))
                })
                .collect::<io::Result<_>>()?;
            Ok(Self::Folder(dir.id, children))
        } else if meta.is_file() {
            let proof = Placed::new(path.to_owned(), path.to_owned());
            let id = (meta.dev(), meta.ino());
            if let Some(to) = copy {
                let source = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)?;
                let opened = source.metadata()?;
                if !opened.is_file() || id != (opened.dev(), opened.ino()) {
                    return Err(io::Error::other(
                        "A local file moved while preparing the offline snapshot.",
                    ));
                }
                let dest = File::create_new(to)?;
                clone_or_copy(&source, &dest, opened.len())?;
                dest.set_permissions(opened.permissions())?;
                dest.set_modified(opened.modified()?)?;
                let after = source.metadata()?;
                if !proof.unchanged()
                    || (opened.ctime(), opened.ctime_nsec()) != (after.ctime(), after.ctime_nsec())
                {
                    return Err(io::Error::other(
                        "A local file changed while preparing the offline snapshot.",
                    ));
                }
            }
            Ok(Self::File(Box::new(proof)))
        } else {
            Err(io::Error::other(
                "Move links and special files out of the offline copy first.",
            ))
        }
    }

    /// Whether `path` still holds what was read.
    fn matches(&self, path: &Path) -> bool {
        match self {
            Self::File(proof) => proof.unchanged_at(path),
            Self::Folder(id, children) => Directory::open(path).is_ok_and(|dir| {
                dir.id == *id
                    && names(&dir.anchor()).is_ok_and(|actual| actual.len() == children.len())
                    && children
                        .iter()
                        .all(|(name, child)| child.matches(&dir.at(name)))
            }),
        }
    }

    /// `matches` after a rename, which moves a file's own change time.
    fn matches_moved(&self, path: &Path) -> bool {
        match self {
            Self::File(proof) => proof.moved_to(path.to_owned()).unchanged(),
            Self::Folder(..) => self.matches(path),
        }
    }

    fn has_writer(&self, path: &Path) -> bool {
        match self {
            Self::File(..) => has_writer(path),
            Self::Folder(_, children) => children
                .iter()
                .any(|(name, child)| child.has_writer(&path.join(name))),
        }
    }

    fn discard(&self, path: &Path, hold: &Path) -> io::Result<bool> {
        match self {
            Self::File(..) => {
                let checked = hold.join("checked");
                if !self.matches_moved(path) || !take(path, &checked)? {
                    return Ok(false);
                }
                if !self.matches_moved(&checked) {
                    restore(&checked, path)?;
                    return Ok(false);
                }
                fs::remove_file(checked)?;
            }
            Self::Folder(id, children) => {
                let Ok(dir) = Directory::open(path) else {
                    return Ok(false);
                };
                if dir.id != *id {
                    return Ok(false);
                }
                for (name, child) in children {
                    if !child.discard(&dir.at(name), hold)? {
                        return Ok(false);
                    }
                }
                match fs::remove_dir(path) {
                    Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => return Ok(false),
                    result => result?,
                }
            }
        }
        Ok(true)
    }
}

fn names(dir: &Path) -> io::Result<BTreeSet<OsString>> {
    fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect()
}

fn publish_children(
    original: &BTreeMap<OsString, Tree>,
    before: &BTreeMap<OsString, Tree>,
    stage: &Path,
    visible: &Directory,
    hold: &Path,
) -> io::Result<bool> {
    let after = names(stage)?;
    let changed = before.keys().chain(after.iter()).collect::<BTreeSet<_>>();
    let mut matched = true;
    for name in changed {
        let local = visible.at(name);
        let staged = stage.join(name);
        let incoming = after.contains(name);
        let previous = original.get(name);
        if let Some(Tree::Folder(id, original)) = previous {
            if let Some(Tree::Folder(_, before)) = before.get(name) {
                if incoming && staged.symlink_metadata()?.is_dir() {
                    if let Ok(dir) = Directory::open(&local) {
                        if dir.id == *id {
                            matched &= publish_children(original, before, &staged, &dir, hold)?;
                            continue;
                        }
                    }
                }
            }
        }
        if incoming && before.get(name).is_some_and(|tree| tree.matches(&staged)) {
            continue;
        }
        matched &= apply(previous, incoming.then_some(staged.as_path()), &local, hold)?;
    }
    Ok(matched)
}

// Move a verified local entry to private storage before discarding it. If the
// rename picked up a concurrent edit or an open file, restore it and publish
// the incoming copy under a new name. The quarantine stays on disk if recovery
// itself fails.
fn apply(
    old: Option<&Tree>,
    incoming: Option<&Path>,
    local: &Path,
    hold: &Path,
) -> io::Result<bool> {
    let displaced = hold.join("displaced");
    let Some(old) = old.filter(|old| old.matches(local)) else {
        return place(incoming, local, old.is_none());
    };
    if !take(local, &displaced)? {
        return place(incoming, local, false);
    }
    // A program that has the file open would go on writing to the discarded one.
    // With none, and no way to open it by name here, what matches stays so.
    if old.has_writer(&displaced) || !old.matches_moved(&displaced) {
        restore(&displaced, local)?;
        return place(incoming, local, false);
    }
    let placed = match place(incoming, local, true) {
        Ok(placed) => placed,
        Err(e) => {
            restore(&displaced, local)?;
            return Err(e);
        }
    };
    if !old.discard(&displaced, hold)? {
        restore(&displaced, local)?;
        return Ok(false);
    }
    Ok(placed)
}

fn place(incoming: Option<&Path>, local: &Path, matched: bool) -> io::Result<bool> {
    if let Some(path) = incoming {
        if matched {
            match renameat2(path, local, libc::RENAME_NOREPLACE) {
                Ok(()) => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        conflict(path, local)?;
        return Ok(false);
    }
    Ok(matched)
}

fn take(from: &Path, to: &Path) -> io::Result<bool> {
    match renameat2(from, to, libc::RENAME_NOREPLACE) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn restore(from: &Path, to: &Path) -> io::Result<()> {
    match renameat2(from, to, libc::RENAME_NOREPLACE) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => conflict(from, to),
        result => result,
    }
}

fn hold_in(pin: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new().prefix(HOLD).tempdir_in(pin)
}

/// Hold folders a failed publish or removal kept in `pin`.
pub(super) fn leftovers(pin: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(pin)? {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(HOLD.as_bytes())
            && entry.file_type()?.is_dir()
        {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn preserve_displaced(hold: tempfile::TempDir, result: io::Result<bool>) -> io::Result<bool> {
    match result {
        Err(e)
            if ["displaced", "checked"]
                .iter()
                .any(|name| hold.path().join(name).symlink_metadata().is_ok()) =>
        {
            let path = hold.keep();
            Err(io::Error::other(format!(
                "Check {} for the displaced file. {e}",
                path.display()
            )))
        }
        result => result,
    }
}

fn conflict(source: &Path, local: &Path) -> io::Result<()> {
    for number in 1.. {
        let mut name = local.file_stem().unwrap_or_default().to_owned();
        name.push(format!(".{CONFLICT}{number}"));
        if let Some(ext) = local.extension() {
            name.push(".");
            name.push(ext);
        }
        match renameat2(source, &local.with_file_name(name), libc::RENAME_NOREPLACE) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => return result,
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_error_falls_back_to_copy() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let dest = dir.path().join("dest");
        fs::write(&source, b"snapshot bytes").unwrap();

        // FICLONE refuses an append-only destination with EBADF.
        let dest_file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(&dest)
            .unwrap();
        clone_or_copy(&File::open(source).unwrap(), &dest_file, 14).unwrap();

        assert_eq!(fs::read(dest).unwrap(), b"snapshot bytes");
    }
}
