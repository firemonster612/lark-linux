//! Drag and drop. Dragging a selected entry carries the selection, and an
//! unselected entry goes alone. Dropping onto a folder or a pane's background
//! copies there. Shift moves, and Ctrl keeps it a copy even with Shift held.
//! Files dragged in from other apps (`ExternalPaths`) land the same way. Drops
//! share the paste transfer and leave the clipboard alone.
//!
//! Dropping folders on the "Drop to pin" slot at the end of Favorites pins
//! them last. Dropping on a line between favorites or after the last pins
//! them there. A pin never copies or moves, whatever the modifiers.
//!
//! A target refuses a drop into the folder the items already sit in, so a pane
//! or column never duplicates its own entries. A drop that would be wrong, such
//! as a folder into itself, still highlights its target and names the reason
//! beside the cursor.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, App, Context, Div, ExternalPaths, Hsla, Modifiers, Pixels, Point,
    Stateful, Window,
};

use crate::browse::listing::Entry;
use crate::browse::tagged;

use super::actions::{self, trash_spot, Clip, TrashSpot};
use super::browser::Browser;
use super::settings::{new_pins, pins_name};

/// Entries being dragged from a pane.
#[derive(Default)]
pub(super) struct DraggedFiles {
    tray: bool,
    /// Filled when the drag starts.
    paths: RefCell<Vec<PathBuf>>,
    /// What `paths` mean for a drop, which every target asks in every frame.
    load: RefCell<Load>,
    /// The folders among `paths`, which Favorites can pin.
    folders: RefCell<Vec<PathBuf>>,
    /// The target under the cursor, shared with the label.
    hover: Rc<RefCell<Option<Hover>>>,
}

impl DraggedFiles {
    fn external_payload(&self) -> Option<gpui::ExternalDragPayload> {
        // The tray must check held items for changes before copying them.
        if self.tray {
            return None;
        }
        let paths = self.paths.borrow();
        let folders = self.folders.borrow();
        // Both lists follow selection order. No filesystem reads during a drag.
        let mut dirs = folders.iter().peekable();
        let entries = paths.iter().map(|path| {
            let is_dir = dirs.next_if_eq(&path).is_some();
            (path.clone(), is_dir)
        });
        Some(gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(
            entries,
        )))
    }

    pub(super) fn send_paths(&self) -> Result<Vec<PathBuf>, &'static str> {
        self.can_send()?;
        Ok(self.paths.borrow().clone())
    }

    fn can_send(&self) -> Result<(), &'static str> {
        if self.tray || self.load.borrow().from_trash {
            return Err("Send files from their folder");
        }
        if !self.folders.borrow().is_empty() {
            return Err("Select files to send");
        }
        Ok(())
    }

    pub(super) fn over_device(&self, name: &str, window: &Window) {
        let verdict = self
            .can_send()
            .map_or_else(Verdict::Blocked, |_| Verdict::Send);
        self.hover.replace(Some(Hover {
            at: window.mouse_position(),
            verdict,
            dest: name.into(),
        }));
    }
}

/// The target a drop would land on, recorded while the target lays out.
struct Hover {
    /// The cursor position when recorded. The label ignores a record from
    /// another position, so leaving every target clears the label.
    at: Point<Pixels>,
    verdict: Verdict,
    /// The target's name, or for a pin, the folders it would pin.
    dest: String,
}

/// What dropping the dragged paths onto a folder would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Copy,
    Move,
    Hold,
    Send,
    Trash,
    /// Pins folders to Favorites.
    Pin,
    /// Highlights the target and names the reason, but drops nothing.
    Blocked(&'static str),
}

/// Follows the cursor during a drag and names the action a drop would take.
struct DragLabel {
    what: String,
    /// True when Shift can't turn the drop into a move.
    copy_only: bool,
    hover: Rc<RefCell<Option<Hover>>>,
    /// Where the cursor grabbed the row, so the label sits beside the cursor.
    grab: Point<Pixels>,
    colors: LabelColors,
}

#[derive(Clone, Copy)]
struct LabelColors {
    ink: Hsla,
    paper: Hsla,
    /// The fill and text of a refused drop.
    blocked: (Hsla, Hsla),
}

impl DragLabel {
    fn caption(&self, hover: Option<&Hover>) -> String {
        let what = &self.what;
        match hover {
            None => what.clone(),
            Some(Hover { verdict, dest, .. }) => match verdict {
                Verdict::Copy if self.copy_only => format!("Copy {what} to {dest}"),
                Verdict::Copy => format!("Copy {what} to {dest}, Shift moves"),
                Verdict::Send => format!("Send {what} to {dest}"),
                Verdict::Hold => format!("Hold {what} in tray"),
                Verdict::Trash => format!("Move {what} to Trash"),
                Verdict::Move => format!("Move {what} to {dest}"),
                Verdict::Pin => format!("Pin {dest} to Favorites"),
                Verdict::Blocked(why) => (*why).to_string(),
            },
        }
    }
}

impl Render for DragLabel {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hover = self.hover.borrow();
        let hover = hover.as_ref().filter(|h| h.at == window.mouse_position());
        let c = self.colors;
        // Ink, as the selection is, or red where the drop is refused.
        let (bg, fg) = match hover.map(|h| h.verdict) {
            Some(Verdict::Blocked(_)) => c.blocked,
            _ => (c.ink, c.paper),
        };
        div()
            .pl(self.grab.x + px(14.))
            .pt(self.grab.y + px(14.))
            .child(
                div()
                    .max_w(px(320.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .bg(bg)
                    .text_color(fg)
                    .text_size(px(12.5))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(self.caption(hover)),
            )
    }
}

impl Browser {
    /// Lets `row`, showing `grabbed`, start a drag of the selection when it
    /// holds that entry, else of the entry alone.
    pub(super) fn drag_source(
        &self,
        row: Stateful<Div>,
        grabbed: Entry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.file_source(row, Some(grabbed), cx)
    }

    pub(super) fn file_source(
        &self,
        row: Stateful<Div>,
        grabbed: Option<Entry>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let browser = cx.entity();
        let colors = LabelColors {
            ink: self.theme.fg,
            paper: self.theme.window_bg,
            blocked: self.theme.danger(),
        };
        let files = DraggedFiles {
            tray: grabbed.is_none(),
            ..Default::default()
        };
        row.on_drag(files, move |dragged, grab, _, cx| {
            let this = browser.read(cx);
            let entries = match &grabbed {
                Some(entry) => this.pane.drag_entries(entry),
                None => this.tray.entries.clone(),
            };
            let (folders, paths): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .map(|e| (e.is_dir.then(|| e.path.clone()), e.path))
                .unzip();
            let what = actions::what(&paths);
            let load = Load::new(&paths);
            let copy_only = load.from_trash;
            dragged.load.replace(load);
            dragged.paths.replace(paths);
            *dragged.folders.borrow_mut() = folders.into_iter().flatten().collect();
            dragged.hover.replace(None);
            let hover = dragged.hover.clone();
            cx.new(|_| DragLabel {
                what,
                copy_only,
                hover,
                grab,
                colors,
            })
        })
        .external_drag_payload(|files: &DraggedFiles, _, _| files.external_payload())
    }

    pub(super) fn tray_target(&self, row: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let (ink, hover) = (self.theme.fg, self.theme.hover);
        row.drag_over::<DraggedFiles>(move |style, dragged, window, _| {
            if dragged.tray {
                return style;
            }
            let verdict = if dragged.load.borrow().from_trash {
                Verdict::Blocked("Put items back before holding them")
            } else {
                Verdict::Hold
            };
            dragged.hover.replace(Some(Hover {
                at: window.mouse_position(),
                verdict,
                dest: String::new(),
            }));
            style.border_color(ink).bg(hover)
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(ink).bg(hover))
        .on_drop(cx.listener(|this, dragged: &DraggedFiles, window, cx| {
            if !dragged.tray {
                this.hold_paths(dragged.paths.borrow().clone(), window, cx);
            }
        }))
        .on_drop(cx.listener(|this, dragged: &ExternalPaths, window, cx| {
            this.hold_paths(dragged.paths().to_vec(), window, cx);
        }))
    }

    /// Makes `target`, part of the pane's background, take drops into the
    /// pane's folder. A search's results come from many folders, so its
    /// background takes none. Its folder rows still do.
    pub(super) fn background_drop_target<E: InteractiveElement>(
        &self,
        target: E,
        highlight: Hsla,
        cx: &mut Context<Self>,
    ) -> E {
        if self.pane.home_search.is_some() {
            return target;
        }
        self.drop_target(target, self.pane.dir.clone(), highlight, cx)
    }

    /// Makes `target` take drops into the folder `dest`, tinted `highlight`
    /// while a drop there would do something, or with the error color while a
    /// drop there is refused.
    pub(super) fn drop_target<E: InteractiveElement>(
        &self,
        target: E,
        dest: PathBuf,
        highlight: Hsla,
        cx: &mut Context<Self>,
    ) -> E {
        let blocked = self.theme.error.opacity(0.14);
        let check = dest.clone();
        let internal = dest.clone();
        let external = dest.clone();
        let tint = move |verdict| match verdict {
            Some(Verdict::Blocked(_)) => blocked,
            _ => highlight,
        };
        target
            .can_drop(move |dragged, window, _| {
                let cut = wants_move(window.modifiers());
                let verdict = if let Some(d) = dragged.downcast_ref::<DraggedFiles>() {
                    verdict(&check, &*d.load.borrow(), cut)
                } else if let Some(d) = dragged.downcast_ref::<ExternalPaths>() {
                    verdict(&check, d.paths(), cut)
                } else {
                    None
                };
                verdict.is_some()
            })
            .drag_over::<DraggedFiles>(move |style, dragged, window, _| {
                let found = verdict(
                    &dest,
                    &*dragged.load.borrow(),
                    wants_move(window.modifiers()),
                );
                if let Some(verdict) = found {
                    dragged.hover.replace(Some(Hover {
                        at: window.mouse_position(),
                        verdict,
                        dest: actions::what(std::slice::from_ref(&dest)),
                    }));
                }
                style.bg(tint(found))
            })
            .drag_over::<ExternalPaths>({
                let dest = external.clone();
                move |style, dragged, window, _| {
                    style.bg(tint(verdict(
                        &dest,
                        dragged.paths(),
                        wants_move(window.modifiers()),
                    )))
                }
            })
            .on_drop(
                cx.listener(move |this, dragged: &DraggedFiles, window, cx| {
                    let paths = dragged.paths.borrow().clone();
                    if dragged.tray {
                        let cut = wants_move(window.modifiers());
                        if matches!(
                            verdict(&internal, &*dragged.load.borrow(), cut),
                            Some(Verdict::Copy | Verdict::Move | Verdict::Trash)
                        ) {
                            this.drop_tray(internal.clone(), cut, window, cx);
                        }
                    } else {
                        this.drop_paths(paths, internal.clone(), window, cx);
                    }
                }),
            )
            .on_drop(
                cx.listener(move |this, dragged: &ExternalPaths, window, cx| {
                    this.drop_paths(dragged.paths().to_vec(), external.clone(), window, cx);
                }),
            )
    }

    /// Makes `target` pin dropped folders to Favorites, before the favorite
    /// `before` or last. Folders from another app are told apart off the UI
    /// thread when they land, so any drag of theirs highlights it.
    pub(super) fn pin_target<E: InteractiveElement>(
        &self,
        target: E,
        before: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> E {
        let pinned = self.saved.settings.favorites().to_vec();
        let (highlight, blocked) = (
            self.theme.accent.opacity(0.17),
            self.theme.error.opacity(0.14),
        );
        let external = before.clone();
        target
            .drag_over::<DraggedFiles>(move |style, dragged, window, _| {
                let (verdict, dest) = match new_pins(&dragged.folders.borrow(), &pinned) {
                    Ok(new) => (Verdict::Pin, pins_name(&new)),
                    Err(why) => (Verdict::Blocked(why), String::new()),
                };
                dragged.hover.replace(Some(Hover {
                    at: window.mouse_position(),
                    verdict,
                    dest,
                }));
                style.bg(if verdict == Verdict::Pin {
                    highlight
                } else {
                    blocked
                })
            })
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(highlight))
            .on_drop(cx.listener(move |this, dragged: &DraggedFiles, _, cx| {
                let folders = dragged.folders.borrow().clone();
                this.pin_folders(folders, before.clone(), cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &ExternalPaths, _, cx| {
                this.pin_dropped_paths(dragged.paths().to_vec(), external.clone(), cx);
            }))
    }

    /// Copies `paths` into `dest`, or moves them when the modifiers ask for it.
    /// A blocked drop does nothing, since its label already named the reason.
    fn drop_paths(
        &mut self,
        paths: Vec<PathBuf>,
        dest: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cut = match verdict(&dest, paths.as_slice(), wants_move(window.modifiers())) {
            Some(Verdict::Copy) => false,
            Some(Verdict::Move) => true,
            Some(Verdict::Trash) => return self.trash_paths(paths, cx),
            Some(Verdict::Blocked(_) | Verdict::Pin | Verdict::Hold | Verdict::Send) | None => {
                return
            }
        };
        self.transfer(Clip { paths, cut }, dest, false, cx);
    }
}

/// True while files are dragged, from a pane or another app. GPUI hides the
/// drag's type, so the cursor tells: file drags have none, and every other
/// drag, such as a sidebar resize or a tab reorder, starts on an element with
/// a `.cursor(..)` style. Keep file rows free of one.
pub(super) fn dragging_files(cx: &App) -> bool {
    cx.has_active_drag() && cx.active_drag_cursor_style().is_none()
}

/// Shift moves. Ctrl (Cmd on macOS) forces a copy even with Shift held.
fn wants_move(m: Modifiers) -> bool {
    m.shift && !m.control && !m.platform
}

/// True when any path sits in a Trash, where only Put back may move it out.
fn from_trash(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| trash_spot(p) != TrashSpot::Outside)
}

/// What `verdict` asks about the dragged items.
trait Items {
    /// Whether every item already sits in `dir`. True for no items.
    fn all_in(&self, dir: &Path) -> bool;
    /// Whether `dest` is one of the items or inside one.
    fn hold(&self, dest: &Path) -> bool;
    fn trashed(&self) -> bool;
}

impl Items for [PathBuf] {
    fn all_in(&self, dir: &Path) -> bool {
        self.iter().all(|p| p.parent() == Some(dir))
    }

    fn hold(&self, dest: &Path) -> bool {
        self.iter().any(|p| dest.starts_with(p))
    }

    fn trashed(&self) -> bool {
        from_trash(self)
    }
}

/// The same answers, worked out when Lark's own drag starts, so they don't
/// take longer for a larger selection.
#[derive(Default)]
struct Load {
    paths: HashSet<PathBuf>,
    /// The folder every item sits in, if they share one.
    parent: Option<PathBuf>,
    from_trash: bool,
}

impl Load {
    fn new(paths: &[PathBuf]) -> Self {
        let parent = paths.first().and_then(|p| p.parent());
        Load {
            paths: paths.iter().cloned().collect(),
            parent: parent
                .filter(|dir| paths.all_in(dir))
                .map(Path::to_path_buf),
            from_trash: from_trash(paths),
        }
    }
}

impl Items for Load {
    fn all_in(&self, dir: &Path) -> bool {
        self.paths.is_empty() || self.parent.as_deref() == Some(dir)
    }

    fn hold(&self, dest: &Path) -> bool {
        dest.ancestors().any(|dir| self.paths.contains(dir))
    }

    fn trashed(&self) -> bool {
        self.from_trash
    }
}

/// What dropping `items` into `dest` would do, or `None` when `dest` is not a
/// target for them because they already sit there. Path math only, since it
/// runs while painting. `ops::transfer_tracked` still refuses a folder dropped into its
/// own descendant through a symlink.
fn verdict(dest: &Path, items: &(impl Items + ?Sized), cut: bool) -> Option<Verdict> {
    if items.all_in(dest) {
        return None;
    }
    let held = items.hold(dest);
    if dest == super::browser::trash_files() && !items.trashed() && !held {
        return Some(Verdict::Trash);
    }
    if held || trash_spot(dest) != TrashSpot::Outside || tagged::is_virtual(dest) {
        return Some(Verdict::Blocked("Can't drop here"));
    }
    if cut && items.trashed() {
        return Some(Verdict::Blocked("Use Put back in Trash"));
    }
    Some(if cut { Verdict::Move } else { Verdict::Copy })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_drag_keeps_file_order_and_folder_flags_and_excludes_the_tray() {
        let folder = PathBuf::from("/a/d");
        let file = PathBuf::from("/a/f #1");
        let mut files = DraggedFiles::default();
        files.paths.replace(vec![file.clone(), folder.clone()]);
        files.folders.replace(vec![folder.clone()]);
        let Some(gpui::ExternalDragPayload::Files(paths)) = files.external_payload() else {
            panic!("expected file paths");
        };
        assert_eq!(paths.entries(), &[(file, false), (folder, true)]);
        files.tray = true;
        assert!(files.external_payload().is_none());
    }

    const CANT: Option<Verdict> = Some(Verdict::Blocked("Can't drop here"));

    /// The verdict for `paths`, which Lark's own drags and those of other
    /// apps work out differently and have to agree on.
    fn verdict(dest: &Path, paths: &[PathBuf], cut: bool) -> Option<Verdict> {
        let plain = super::verdict(dest, paths, cut);
        let own = super::verdict(dest, &Load::new(paths), cut);
        assert_eq!(own, plain, "{paths:?} into {dest:?}, cut: {cut}");
        plain
    }

    #[test]
    fn own_drags_and_other_apps_get_the_same_verdicts() {
        let trash = super::super::browser::trash_files();
        let trashed = trash.join("old");
        let places = ["/", "/a", "/a/x", "/a/x/deep", "/a/xy", "/b/x", "/b"]
            .map(PathBuf::from)
            .into_iter()
            .chain([trash, trashed.clone(), trashed.join("deep")])
            .chain([tagged::location(crate::browse::settings::Tag::ALL[0])])
            .collect::<Vec<_>>();
        for dest in &places {
            for cut in [false, true] {
                verdict(dest, &[], cut);
                for one in &places {
                    verdict(dest, std::slice::from_ref(one), cut);
                    for other in &places {
                        verdict(dest, &[one.clone(), other.clone()], cut);
                    }
                }
            }
        }
    }

    #[test]
    fn copies_by_default_and_moves_with_shift_unless_ctrl_is_held() {
        let paths = [PathBuf::from("/a/x"), PathBuf::from("/a/y")];
        assert_eq!(verdict(Path::new("/b"), &paths, false), Some(Verdict::Copy));
        assert_eq!(verdict(Path::new("/b"), &paths, true), Some(Verdict::Move));
        let shift = Modifiers::shift();
        assert!(wants_move(shift));
        assert!(!wants_move(Modifiers {
            control: true,
            ..shift
        }));
        assert!(!wants_move(Modifiers::default()));
    }

    #[test]
    fn skips_the_folder_the_items_already_sit_in() {
        let paths = [PathBuf::from("/a/x"), PathBuf::from("/a/y")];
        assert_eq!(verdict(Path::new("/a"), &paths, false), None);
        assert_eq!(verdict(Path::new("/a"), &paths, true), None);
        assert_eq!(verdict(Path::new("/b"), &[], false), None);
    }

    #[test]
    fn blocks_recursive_drops_and_routes_only_the_trash_root_to_trash() {
        let paths = [PathBuf::from("/a/x"), PathBuf::from("/a/y")];
        assert_eq!(verdict(Path::new("/a/x"), &paths, false), CANT);
        assert_eq!(verdict(Path::new("/a/x/deep"), &paths, true), CANT);
        let trash = super::super::browser::trash_files();
        assert_eq!(verdict(&trash, &paths, false), Some(Verdict::Trash));
        assert_eq!(verdict(&trash.join("old"), &paths, false), CANT);
    }

    #[test]
    fn trashed_items_copy_out_but_never_move() {
        let trashed = [super::super::browser::trash_files().join("x")];
        let dest = Path::new("/b");
        assert_eq!(verdict(dest, &trashed, false), Some(Verdict::Copy));
        assert_eq!(
            verdict(dest, &trashed, true),
            Some(Verdict::Blocked("Use Put back in Trash"))
        );
    }
}
