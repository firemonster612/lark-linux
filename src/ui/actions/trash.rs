//! Trash and putting items back, and where a folder sits relative to a trash.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use gpui::Context;
use lark::ops::{self, Change, MoveSources};

use crate::ui::browser::{trash_files, Browser};

use super::{failure_text, forget_restored, selection_roots, touched, what, Again};

/// Where a folder is relative to a trash's `files` folder.
#[derive(PartialEq)]
pub(in crate::ui) enum TrashSpot {
    Outside,
    /// The `files` folder itself, where trashed items can be put back.
    Top,
    /// A folder inside a trashed item.
    Inside,
}

pub(in crate::ui) fn trash_spot(dir: &Path) -> TrashSpot {
    match dir.ancestors().position(is_trash_files) {
        None => TrashSpot::Outside,
        Some(0) => TrashSpot::Top,
        Some(_) => TrashSpot::Inside,
    }
}

/// True for the home trash's `files` folder and for those of other drives
/// (`.Trash-$uid/files` and `.Trash/$uid/files`).
fn is_trash_files(p: &Path) -> bool {
    p.file_name() == Some(OsStr::new("files"))
        && p.parent().is_some_and(|root| {
            root == ops::trash_dir()
                || root
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".Trash-"))
                || root.parent().and_then(Path::file_name) == Some(OsStr::new(".Trash"))
        })
}

impl Browser {
    pub(in crate::ui) fn move_to_trash(&mut self, cx: &mut Context<Self>) {
        self.move_items_to_trash(self.selected_paths(), cx);
    }

    pub(in crate::ui) fn move_items_to_trash(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if self.in_trash() {
            let text = "These items are already in the Trash. Use Put back to restore them.";
            return self.show_notice(text.into(), false, cx);
        }
        let trash = trash_files();
        if paths.iter().any(|p| trash.starts_with(p)) {
            let text = "The folder holding the Trash can't be moved to the Trash.";
            return self.show_notice(text.into(), true, cx);
        }
        self.trash_paths(paths, cx);
    }

    pub(in crate::ui) fn trash_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.trash_paths_checked(selection_roots(paths), None, cx);
    }

    pub(super) fn trash_paths_checked(
        &mut self,
        paths: Vec<PathBuf>,
        expected: Option<MoveSources>,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty()
            || paths.iter().any(|path| {
                trash_files().starts_with(path) || trash_spot(path) != TrashSpot::Outside
            })
        {
            return self.show_notice("These items cannot be moved to Trash.".into(), true, cx);
        }
        let order = self.ops.next_id();
        self.run(
            move || {
                let expected = expected.unwrap_or_else(|| MoveSources::capture(&paths));
                (ops::trash_tracked(&paths, &expected), expected)
            },
            move |this, ((batch, trashed), mut expected), cx| {
                this.ops.push_undo(
                    order,
                    "Trash",
                    trashed.into_iter().rev().map(Change::Restore).collect(),
                );
                match failure_text(&batch, "move", " to the Trash") {
                    Some(text) => {
                        let again: Vec<_> = batch
                            .failed
                            .iter()
                            .filter(|f| !f.changed && expected.knows(&f.source))
                            .map(|f| f.source.clone())
                            .collect();
                        if again.is_empty() {
                            this.show_notice(text, true, cx);
                        } else {
                            expected.retain(&again);
                            this.add_failed(text, "Retry", Again::Trash(again, expected), cx);
                        }
                    }
                    None => {
                        let sources: Vec<PathBuf> =
                            batch.done.iter().map(|(s, _)| s.clone()).collect();
                        let text = format!("Moved {} to the Trash", what(&sources));
                        this.post_notice(text, false, Some(order), cx);
                    }
                }
                // Tags and pins follow items into the Trash, so a new item made
                // at the old path doesn't inherit them.
                this.settings_moved(&batch.done, cx);
                this.refresh_after(&touched(&batch, &trash_files()), Vec::new(), cx);
            },
            cx,
        );
    }

    /// Puts back the selected items, in the top folder of a trash.
    pub(in crate::ui) fn restore_selection(&mut self, cx: &mut Context<Self>) {
        let items = self.selected_paths();
        if items.is_empty() {
            return;
        }
        if trash_spot(&self.pane.dir) != TrashSpot::Top {
            let text = "Only items at the top of the Trash can be put back.";
            return self.show_notice(text.into(), false, cx);
        }
        self.run(
            move || ops::restore(&items),
            move |this, batch, cx| {
                forget_restored(&mut this.ops.undo, &batch);
                match failure_text(&batch, "put back", "") {
                    Some(text) => this.show_notice(text, true, cx),
                    None => {
                        let restored: Vec<PathBuf> =
                            batch.done.iter().map(|(_, to)| to.clone()).collect();
                        this.show_notice(format!("Put back {}", what(&restored)), false, cx);
                    }
                }
                this.settings_moved(&batch.done, cx);
                let pick = batch.done.iter().map(|(_, to)| to.clone()).collect();
                this.refresh_after(&touched(&batch, &trash_files()), pick, cx);
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_trash_folders() {
        let home = trash_files();
        assert!(trash_spot(&home) == TrashSpot::Top);
        assert!(trash_spot(&home.join("old/deeper")) == TrashSpot::Inside);
        assert!(trash_spot(Path::new("/media/usb/.Trash-1000/files")) == TrashSpot::Top);
        assert!(trash_spot(Path::new("/media/usb/.Trash/1000/files/a")) == TrashSpot::Inside);
        assert!(trash_spot(Path::new("/home/u/project/files")) == TrashSpot::Outside);
    }
}
