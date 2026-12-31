//! Keep the destination of a Move to New Folder attached to queued attempts.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use lark::ops::{self, Batch, Control, Failure, MoveSources, Placed};

use super::{Clip, PaneId};

pub(super) struct PendingTransfer {
    pub clip: Clip,
    pub dest: PathBuf,
    pub clipboard: Option<u64>,
    pub expected: Option<MoveSources>,
    pub new_folder: Option<NewFolderMove>,
}

impl PendingTransfer {
    pub fn for_retry(&self, paths: Vec<PathBuf>, expected: Option<MoveSources>) -> Self {
        Self {
            clip: Clip {
                paths,
                cut: self.clip.cut,
            },
            dest: self.dest.clone(),
            clipboard: self.clipboard,
            expected,
            new_folder: self.new_folder.clone(),
        }
    }
}

#[derive(Clone)]
pub(super) struct NewFolderMove {
    pub pane: PaneId,
    pub parent: PathBuf,
    pub identity: (u64, u64),
    pub record_cleanup: bool,
}

pub(super) fn folder_identity_at(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    meta.is_dir().then(|| (meta.dev(), meta.ino()))
}

pub(super) fn transfer(
    sources: &[PathBuf],
    dest: &Path,
    cut: bool,
    expected: Option<&MoveSources>,
    folder: Option<&NewFolderMove>,
    control: &Control,
    report: impl FnMut(u64, u64),
) -> (Batch, Vec<Placed>, Option<Placed>) {
    if folder.is_some_and(|folder| folder_identity_at(dest) != Some(folder.identity)) {
        let failed = sources
            .iter()
            .map(|source| Failure {
                source: source.clone(),
                error: "The new folder changed before the move.".into(),
                copy: None,
                changed: true,
            })
            .collect();
        return (
            Batch {
                failed,
                ..Batch::default()
            },
            Vec::new(),
            None,
        );
    }
    let (batch, placed) = ops::transfer_tracked(sources, dest, cut, expected, control, report);
    let created = folder
        .filter(|folder| folder.record_cleanup && folder_identity_at(dest) == Some(folder.identity))
        .map(|_| Placed::new(dest.to_owned(), dest.to_owned()));
    (batch, placed, created)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_cannot_move_into_a_replacement_folder() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::write(&source, b"keep me").unwrap();
        let dest = ops::new_folder(dir.path(), "New Folder").unwrap();
        let paths = vec![source.clone()];
        let pending = PendingTransfer {
            clip: Clip {
                paths: paths.clone(),
                cut: true,
            },
            new_folder: Some(NewFolderMove {
                pane: 0,
                parent: dir.path().to_owned(),
                identity: folder_identity_at(&dest).unwrap(),
                record_cleanup: false,
            }),
            dest: dest.clone(),
            clipboard: None,
            expected: None,
        };
        let retry = pending.for_retry(paths.clone(), Some(MoveSources::capture(&paths)));
        fs::rename(&dest, dir.path().join("original folder")).unwrap();
        fs::create_dir(&dest).unwrap();
        let (batch, _, created) = transfer(
            &retry.clip.paths,
            &retry.dest,
            retry.clip.cut,
            retry.expected.as_ref(),
            retry.new_folder.as_ref(),
            &Control::default(),
            |_, _| {},
        );
        assert!(batch.failed[0].changed);
        assert!(created.is_none());
        assert_eq!(fs::read(source).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
    }
}
