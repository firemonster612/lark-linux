//! Undo identities: where a transfer placed each item and a fingerprint of its
//! tree, so undo leaves alone anything that changed since.

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// An item a transfer placed at `to` from `from`, with a fingerprint of its
/// tree taken right after, so undo can leave it alone if anything in it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub from: PathBuf,
    pub to: PathBuf,
    pub(super) print: Option<Fingerprint>,
    pub(super) before_rename: Option<TreeStamp>,
}

impl Placed {
    /// Fingerprints `to`. Blocking: walks the whole tree.
    pub fn new(from: PathBuf, to: PathBuf) -> Self {
        let print = fs::symlink_metadata(&to)
            .ok()
            .and_then(|meta| fingerprint(&to, &meta));
        Self {
            from,
            to,
            print,
            before_rename: None,
        }
    }

    /// Updates a fingerprint captured before a same-filesystem rename.
    pub fn moved_to(&self, to: PathBuf) -> Self {
        let mut moved = Self::new(self.from.clone(), to);
        moved.before_rename = self.print.map(|p| p.root);
        moved.print = moved.print.filter(|after| {
            self.print.is_some_and(|before| {
                before
                    == Fingerprint {
                        root: TreeStamp {
                            ctime: before.root.ctime,
                            ..after.root
                        },
                        children: after.children,
                    }
            })
        });
        moved
    }

    pub(super) fn matches(&self, meta: &fs::Metadata) -> bool {
        self.print
            .is_some_and(|print| print.root == TreeStamp::of(meta))
    }

    /// True if nothing in the tree at `to` changed since it was placed.
    /// Blocking: walks the whole tree.
    pub fn unchanged(&self) -> bool {
        fs::symlink_metadata(&self.to)
            .is_ok_and(|meta| self.matches(&meta) && fingerprint(&self.to, &meta) == self.print)
    }
}

/// Proof of which renamed items undo returned to their original paths.
#[derive(Default)]
pub struct Restored(pub(super) BTreeMap<PathBuf, RenameProof>);

pub(super) struct RenameProof {
    pub(super) original: Fingerprint,
    pub(super) root: TreeStamp,
}

impl Restored {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Updates an older undo entry only if it matches the item before the move.
    pub fn update(&self, item: &mut Placed) {
        let Some(proof) = self.0.get(&item.to) else {
            return;
        };
        if let Some(print) = &mut item.print {
            if *print == proof.original
                || proof.original.children == 0 && print.root == proof.original.root
            {
                print.root = proof.root;
            }
        }
    }
}

/// Keep the root separate so a verified rename can update just its ctime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fingerprint {
    pub(super) root: TreeStamp,
    pub(super) children: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TreeStamp {
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) mode: u32,
    pub(super) uid: u32,
    pub(super) gid: u32,
    pub(super) links: u64,
    pub(super) len: u64,
    pub(super) mtime: (i64, i64),
    pub(super) ctime: (i64, i64),
}

impl TreeStamp {
    pub(super) fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            uid: meta.uid(),
            gid: meta.gid(),
            links: meta.nlink(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

pub(super) fn fingerprint(path: &Path, meta: &fs::Metadata) -> Option<Fingerprint> {
    fn hash_children(path: &Path, h: &mut DefaultHasher) -> io::Result<()> {
        let mut names = fs::read_dir(path)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort();
        names.len().hash(h);
        for name in names {
            let child = path.join(&name);
            let meta = fs::symlink_metadata(&child)?;
            name.hash(h);
            TreeStamp::of(&meta).hash(h);
            if meta.is_dir() {
                hash_children(&child, h)?;
            }
        }
        Ok(())
    }
    let root = TreeStamp::of(meta);
    let mut h = DefaultHasher::new();
    if meta.is_dir() {
        hash_children(path, &mut h).ok()?;
        if TreeStamp::of(&fs::symlink_metadata(path).ok()?) != root {
            return None;
        }
    }
    Some(Fingerprint {
        root,
        children: h.finish(),
    })
}
