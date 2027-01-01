//! The preview window and the details tile share a bounded metadata load.
//! Viewers survive a reload of the same file. Moving on drops their helpers.

mod collection;
mod details;
mod document;
mod inspector;
mod model;
pub(super) mod photo;
mod player;
mod retired;
mod viewer_bar;
mod window;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use gpui::{
    div, img, prelude::*, px, AnyElement, AnyView, App, Context, Entity, FocusHandle, FontWeight,
    ObjectFit, RetainAllImageCache, SharedString, Task, Window,
};

use crate::browse::format;
use crate::browse::listing::Entry;
use crate::browse::pane::Status;
use crate::browse::places;
use crate::browse::view::ListingOptions;

use super::browser::{Browser, PendingScroll};
use super::motion::{Presence, Rect, QUICK};
use super::panes::{positioned, PaneId};
use super::widgets::{body_text, icon_button::BUTTON};
use super::{
    chrome, surface, theme, Dismiss, MoveDown, MoveLeft, MoveRight, MoveUp, Open, PageDown, PageUp,
    TogglePreview,
};
use details::{load, mode_string, Body, Details};
use retired::after_last_frame;
use viewer_bar::{BAR_H, FRAME_R};

/// Wait this long before loading, so holding an arrow key doesn't start a
/// helper for every file passed.
pub(super) const SETTLE: Duration = Duration::from_millis(60);
/// Steps closer together than this come from a held key.
const HURRY: Duration = Duration::from_millis(200);
const MONO: &str = "Noto Sans Mono";

pub(super) struct Preview {
    /// Shows the markup toolbar when a menu opened it, until the photo takes focus.
    mark_up: Option<PathBuf>,
    pub open: bool,
    /// Whether its window is on screen. A dialog takes it away for a while.
    placed: bool,
    pub inspector: bool,
    current: Option<Current>,
    /// The pane and folder `shown` is from.
    folder: Option<(PaneId, PathBuf)>,
    shown: Option<Subject>,
    viewer: Option<Slot>,
    /// The pictures in details and in the window. A cache redraws only the view
    /// that asked first, so they can't share one.
    details_cache: Entity<RetainAllImageCache>,
    cache: Entity<RetainAllImageCache>,
    /// The window, whose keys go to the folder.
    window_focus: FocusHandle,
    /// The viewer in it, once clicked.
    focus: FocusHandle,
    /// The viewer taking the thumbnail's place.
    arrival: Presence,
    /// A file coming on screen.
    entrance: Presence,
    /// The side it comes from: -1 after Previous, 1 after Next, 0 otherwise.
    side: f32,
    /// `side` for a step that hasn't reached the screen.
    stepped: f32,
    /// When a file last came on screen.
    entered: Option<Instant>,
    /// The window's longer side in device pixels.
    screen_px: u32,
}

impl Preview {
    pub fn new(cx: &mut App) -> Self {
        Preview {
            mark_up: None,
            open: false,
            placed: false,
            inspector: false,
            current: None,
            folder: None,
            shown: None,
            viewer: None,
            details_cache: RetainAllImageCache::new(cx),
            cache: RetainAllImageCache::new(cx),
            window_focus: cx.focus_handle(),
            focus: cx.focus_handle(),
            arrival: Presence::hidden(),
            entrance: Presence::shown(),
            side: 0.,
            stepped: 0.,
            entered: None,
            screen_px: 0,
        }
    }

    /// Forgets what the closed window showed, which stops its helpers.
    fn close(&mut self) {
        self.open = false;
        self.mark_up = None;
        self.folder = None;
        self.shown = None;
        self.viewer = None;
        self.arrival = Presence::hidden();
    }

    /// Update the mounted viewer in place, preserving marks and playback. Only
    /// the preview window may call this: a window that reads a viewer redraws
    /// with every frame of its video.
    fn apply_theme(&self, theme: &theme::Theme, cx: &mut App) {
        macro_rules! update {
            ($ty:ty $(, $redraw:ident)?) => {
                if let Some(view) = self.view::<$ty>() {
                    if view.read(cx).theme != *theme {
                        view.update(cx, |viewer, cx| {
                            viewer.theme = theme.clone();
                            $(viewer.$redraw(cx);)?
                            cx.notify();
                        });
                    }
                }
            };
        }
        let Some(slot) = &self.viewer else { return };
        match slot.key.viewer {
            Viewer::Photo => update!(photo::Photo),
            Viewer::Model => update!(model::Model, request),
            Viewer::Player => update!(player::Player),
            Viewer::Document => update!(document::Document),
            Viewer::Collection(_) => update!(collection::Collection),
        }
    }

    /// Brings a new file on screen. Files that follow each other as fast as a
    /// held key sends them just change, so none is seen half faded.
    fn enter(&mut self) {
        self.arrival = Presence::hidden();
        self.side = std::mem::take(&mut self.stepped);
        let now = Instant::now();
        let last = self.entered.replace(now);
        self.entrance = if last.is_some_and(|last| now - last < HURRY) {
            Presence::shown()
        } else {
            let mut entrance = Presence::hidden_with(QUICK);
            entrance.show();
            entrance
        };
    }

    fn view<T: 'static>(&self) -> Option<Entity<T>> {
        self.viewer.as_ref()?.view.clone()?.downcast().ok()
    }
}

/// A viewer and what it shows. `view` stays `None` until the subject settles,
/// and for good if the path turns out not to be a regular file or folder.
pub(super) struct Slot {
    key: ViewerKey,
    view: Option<AnyView>,
    _load: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Viewer {
    Photo,
    Player,
    Model,
    Document,
    Collection(ListingOptions),
}

/// What a viewer was made for. Holds no generation, so reloads keep the
/// viewer.
#[derive(Clone, PartialEq)]
struct ViewerKey {
    path: PathBuf,
    viewer: Viewer,
    is_dir: bool,
    /// Modified time and size of the file. Folder viewers manage their own listing.
    source: Option<(Option<SystemTime>, u64)>,
}

impl ViewerKey {
    /// The viewer `entry` should have. Photos and documents can save, so
    /// `writable` off (the Trash) keeps the plain preview for them.
    fn for_entry(entry: &Entry, writable: bool, listing: ListingOptions) -> Option<Self> {
        let path = &entry.path;
        let viewer = if entry.is_dir {
            Viewer::Collection(listing)
        } else if writable && photo::Photo::supports(path) {
            Viewer::Photo
        } else if player::Player::supports(path) {
            Viewer::Player
        } else if model::Model::supports(path) {
            Viewer::Model
        } else if writable && document::Document::supports(path) {
            Viewer::Document
        } else if collection::Collection::supports(path) {
            Viewer::Collection(listing)
        } else {
            return None;
        };
        Some(Self {
            path: path.clone(),
            viewer,
            is_dir: entry.is_dir,
            source: (!entry.is_dir).then_some((entry.modified, entry.size)),
        })
    }
}

struct Current {
    target: Target,
    /// `None` until the worker answers.
    details: Option<Details>,
    _load: Task<()>,
}

/// Identifies one load. A reload bumps the generation, so details refresh.
#[derive(Clone, PartialEq)]
struct Target {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    is_dir: bool,
    pane: PaneId,
    generation: u64,
    /// Details or the window can show a picture of the file. A photo's viewer
    /// shows the photo itself.
    picture: bool,
    /// The window can show the file's text or bytes.
    text: bool,
}

/// What the preview or inspector describes: an entry, or the open folder.
#[derive(Clone)]
struct Subject {
    entry: Entry,
    items: Option<usize>,
}

impl Subject {
    fn amount(&self) -> String {
        if self.entry.is_dir {
            self.items.map(format::items).unwrap_or_default()
        } else {
            format::size(self.entry.size)
        }
    }
}

impl Browser {
    pub(super) fn mark_up(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|entry| entry.path.clone()) else {
            return;
        };
        if !self.preview.open {
            self.toggle_preview(cx);
        }
        if !self.preview.open {
            return;
        }
        self.preview.mark_up = Some(path);
        self.apply_markup(cx);
    }

    fn apply_markup(&mut self, cx: &mut Context<Self>) {
        let Some(slot) = &self.preview.viewer else {
            return;
        };
        if self.preview.mark_up.as_ref() != Some(&slot.key.path) {
            return;
        }
        if let Some(photo) = self.preview.view::<photo::Photo>() {
            photo.update(cx, |photo, cx| photo.start_markup(cx));
        }
    }

    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if self.preview.open {
            self.preview.open = false;
        } else {
            if self.pane.visible.is_empty() {
                return;
            }
            if self.pane.lead.is_none() {
                self.pane.move_to(0, false);
            }
            self.preview.open = true;
        }
        self.selection_changed(cx);
    }

    /// Opens the preview's window once it is wanted, and again after a dialog.
    pub(super) fn place_preview(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.preview.open || self.preview.placed || self.modal_open() {
            return;
        }
        // The platform attaches the preview to the window with the keyboard.
        if !window.is_window_active() {
            return;
        }
        if self.keeps_preview() {
            self.preview.placed = true;
            window::open(window, cx);
        } else {
            self.preview.close();
        }
    }

    /// Whether the preview window has something to show and no dialog waits
    /// underneath it.
    fn keeps_preview(&self) -> bool {
        let shown = self.preview.shown.as_ref().map(|s| &s.entry.path);
        let kept = shown.is_some() && self.previews_this_folder();
        let empty = match self.pane.status {
            Status::Loading => false,
            Status::Ready => {
                // A filter can hide the file, but not once it is gone.
                let hidden = !self.pane.filter.is_empty()
                    && self.pane.entries().iter().any(|e| Some(&e.path) == shown);
                self.pane.visible.is_empty() && !(kept && hidden)
            }
            Status::Failed(_) => !kept,
        };
        self.preview.open && !empty && !self.modal_open()
    }

    fn previews_this_folder(&self) -> bool {
        let folder = self.preview.folder.as_ref();
        folder.is_some_and(|(pane, dir)| *pane == self.pane_id && *dir == self.pane.dir)
    }

    /// Stops the viewer. A photo with unsaved marks waits on the current desk
    /// until its preview shows that photo again or moves to another file.
    pub(super) fn set_viewer_aside(&mut self, cx: &App) {
        let photo = self.preview.view::<photo::Photo>();
        let viewer = self.preview.viewer.take();
        if photo.is_some_and(|photo| photo.read(cx).has_marks()) {
            self.tabs[self.tab].marked = viewer;
        }
    }

    /// Settles what the closed window showed. Behind a dialog the preview
    /// stays open and returns when the dialog closes.
    fn preview_closed(&mut self, cx: &mut Context<Self>) {
        let returns = self.preview.open && self.modal_open();
        if returns {
            self.set_viewer_aside(cx);
        }
        self.preview.close();
        self.preview.open = returns;
        self.preview.placed = false;
        cx.notify();
    }

    /// Moves the file on screen to the Trash, whatever else is selected, and
    /// shows the next one. Does nothing while the folder is being read or a
    /// filter hides the file.
    fn trash_previewed(&mut self, cx: &mut Context<Self>) {
        let shown = self.preview.shown.as_ref().map(|s| &s.entry.path);
        let Some(path) = self
            .lead_subject()
            .map(|s| s.entry.path)
            .filter(|path| Some(path) == shown)
        else {
            return;
        };
        if self.pane.lead.is_none() {
            self.pane.move_to(0, false);
        }
        if !self.in_trash() {
            self.move_preview(1, false, cx);
        }
        self.move_items_to_trash(vec![path], cx);
    }

    pub(super) fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.preview.inspector = !self.preview.inspector;
        cx.notify();
    }

    fn lead_subject(&self) -> Option<Subject> {
        let ix = self
            .pane
            .lead
            .or_else(|| self.pane.visible.first().copied())?;
        Some(Subject {
            entry: self.pane.entry(ix).clone(),
            items: self
                .pane
                .counts
                .get(ix)
                .copied()
                .flatten()
                .map(|n| n as usize),
        })
    }

    fn folder_subject(&self) -> Subject {
        let dir = &self.pane.dir;
        Subject {
            entry: Entry {
                name: places::folder_label(dir, &self.roots()),
                path: dir.clone(),
                is_dir: true,
                size: 0,
                modified: None,
                broken: false,
            },
            items: (self.pane.status == Status::Ready).then_some(self.pane.visible.len()),
        }
    }

    /// The inspector's subject; `None` when several entries are selected.
    fn inspector_subject(&self) -> Option<Subject> {
        match self.pane.selected.len() {
            0 => Some(self.folder_subject()),
            1 => self.lead_subject(),
            _ => None,
        }
    }

    fn target(&self, s: &Subject) -> Target {
        let viewer = self.preview.viewer.as_ref().map(|slot| slot.key.viewer);
        Target {
            path: s.entry.path.clone(),
            modified: s.entry.modified,
            size: s.entry.size,
            is_dir: s.entry.is_dir,
            pane: self.pane_id,
            generation: self.pane.generation(),
            picture: self.preview.inspector || viewer != Some(Viewer::Photo),
            text: self.preview.placed && viewer.is_none(),
        }
    }

    fn details(&self, s: &Subject) -> Option<&Details> {
        let current = self.preview.current.as_ref()?;
        (current.target == self.target(s))
            .then_some(current.details.as_ref())
            .flatten()
    }

    /// Keeps a viewer while its folder reloads or can't be read, or a filter
    /// matches nothing, never across navigation.
    pub(super) fn sync_preview(&mut self, cx: &mut Context<Self>) {
        if !self.previews_this_folder() {
            self.preview.shown = None;
        }
        if self.preview.placed && self.pane.status == Status::Ready {
            if let Some(next) = self.lead_subject() {
                let path = Some(&next.entry.path);
                if self.preview.mark_up.as_ref() != path {
                    self.preview.mark_up = None;
                }
                if path != self.preview.shown.as_ref().map(|s| &s.entry.path) {
                    self.pending_scroll = Some(PendingScroll::Lead);
                    self.preview.enter();
                }
                self.preview.shown = Some(next);
                self.preview.folder = Some((self.pane_id, self.pane.dir.clone()));
            }
        }
        self.sync_viewer(cx);
        let subject = if self.preview.placed {
            self.preview.shown.clone()
        } else if self.preview.inspector {
            self.inspector_subject()
        } else {
            None
        };
        let target = subject.map(|s| self.target(&s));
        if self.preview.current.as_ref().map(|c| &c.target) == target.as_ref() {
            return;
        }
        let preview = &mut self.preview;
        for cache in [&mut preview.details_cache, &mut preview.cache] {
            let old = std::mem::replace(cache, RetainAllImageCache::new(cx));
            after_last_frame(cx, |_| drop(old));
        }
        let Some(target) = target else {
            self.preview.current = None;
            return;
        };
        let job = target.clone();
        let load = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let details = cx
                .background_executor()
                .spawn(async move { load(&job) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(current) = &mut this.preview.current {
                    current.details = Some(details);
                }
                cx.notify();
            })
            .ok();
        });
        // Only what to show of the same file changed, so its details still hold.
        let details = self.preview.current.take().and_then(|current| {
            let old = Target {
                picture: target.picture,
                text: target.text,
                ..current.target
            };
            current.details.filter(|_| old == target)
        });
        self.preview.current = Some(Current {
            target,
            details,
            _load: load,
        });
    }

    fn viewer_key(&self) -> Option<ViewerKey> {
        let entry = &self.preview.shown.as_ref()?.entry;
        ViewerKey::for_entry(entry, !self.in_trash(), self.display.listing)
    }

    /// Drops a viewer whose subject went away and, after `SETTLE`, makes the
    /// one the subject needs once its path proves to be a regular file or a
    /// folder.
    fn sync_viewer(&mut self, cx: &mut Context<Self>) {
        let key = self.viewer_key();
        if self.preview.viewer.as_ref().map(|s| &s.key) == key.as_ref() {
            return;
        }
        self.preview.viewer = None;
        let Some(key) = key else {
            return;
        };
        let marked = self.tabs[self.tab].marked.take();
        if let Some(slot) = marked.filter(|slot| slot.key == key) {
            self.preview.viewer = Some(slot);
            return self.apply_markup(cx);
        }
        let job = key.clone();
        let load = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let key = job;
            let probe = key.clone();
            let fits = cx
                .background_executor()
                .spawn(async move {
                    fs::metadata(&probe.path).is_ok_and(|m| {
                        if probe.is_dir {
                            m.is_dir()
                        } else {
                            m.is_file()
                        }
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                if !fits {
                    return;
                }
                let theme = this.theme.clone();
                let Some(slot) = &mut this.preview.viewer else {
                    return;
                };
                let path = key.path;
                slot.view = Some(match key.viewer {
                    Viewer::Photo => {
                        let focus = this.preview.focus.clone();
                        let px = this.preview.screen_px;
                        cx.new(|cx| photo::Photo::new(path, theme, focus, px, cx))
                            .into()
                    }
                    Viewer::Player => cx.new(|cx| player::Player::new(path, theme, cx)).into(),
                    Viewer::Model => cx.new(|cx| model::Model::new(path, theme, cx)).into(),
                    Viewer::Document => {
                        cx.new(|cx| document::Document::new(path, theme, cx)).into()
                    }
                    Viewer::Collection(listing) => cx
                        .new(|cx| collection::Collection::new(path, key.is_dir, listing, theme, cx))
                        .into(),
                });
                this.apply_markup(cx);
                cx.notify();
            })
            .ok();
        });
        self.preview.viewer = Some(Slot {
            key,
            view: None,
            _load: load,
        });
    }

    /// Ordinal within the selection, or the whole folder for one file.
    fn preview_place(&self) -> (usize, usize) {
        let pane = &self.pane;
        if pane.selected.len() <= 1 {
            return (pane.lead_position().unwrap_or(0) + 1, pane.visible.len());
        }
        let (mut place, mut count) = (0, 0);
        for &ix in &pane.visible {
            if pane.selected.contains(&ix) {
                count += 1;
                if pane.lead == Some(ix) {
                    place = count;
                }
            }
        }
        (place, count)
    }

    /// Previous or next entry, keeping selection in step. Several selected
    /// entries stay selected and the lead wraps around them.
    pub(super) fn move_preview(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        if self.pane.visible.is_empty() {
            return;
        }
        self.preview.stepped = delta.signum() as f32;
        if !extend && self.pane.selected.len() > 1 {
            let pane = &self.pane;
            let set: Vec<usize> = pane
                .visible
                .iter()
                .copied()
                .filter(|ix| pane.selected.contains(ix))
                .collect();
            if let Some(next) = step_index(&set, pane.lead, delta) {
                self.pane.lead = Some(set[next]);
            }
        } else if let Some(next) = step_index(&self.pane.visible, self.pane.lead, delta) {
            self.pane.move_to(next, extend);
        }
        self.selection_changed(cx);
    }
}

fn step_index(order: &[usize], lead: Option<usize>, delta: isize) -> Option<usize> {
    if order.is_empty() {
        return None;
    }
    let Some(at) = order.iter().position(|&ix| lead == Some(ix)) else {
        return Some(if delta < 0 { order.len() - 1 } else { 0 });
    };
    Some((at as isize + delta).rem_euclid(order.len() as isize) as usize)
}

/// The frame of the details sample.
fn print(width: f32, height: f32, theme: &theme::Theme) -> gpui::Div {
    div()
        .w(px(width))
        .h(px(height))
        .rounded(px(2.))
        .shadow(surface::print(theme))
}

/// The whole bounded text or hex, scrollable, filling the `w`x`h` stage.
fn text_block(text: SharedString, t: &theme::Theme, w: f32, h: f32) -> impl IntoElement {
    div()
        .w(px(w))
        .h(px(h))
        .px(px(20.))
        .py(px(16.))
        .rounded(px(FRAME_R))
        .bg(t.window_bg)
        .font_family(MONO)
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(t.fg)
        .child(body_text("preview-body", text, t).scroll_lines(px(18.), t.fg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_wraps_in_display_order_even_after_a_filter_change() {
        let selection = [8, 2, 4];
        assert_eq!(step_index(&selection, Some(4), 1), Some(0));
        assert_eq!(step_index(&selection, Some(8), -1), Some(2));
        assert_eq!(step_index(&selection, Some(2), -4), Some(0));
        assert_eq!(step_index(&selection, None, -1), Some(2));
        assert_eq!(step_index(&selection, None, 1), Some(0));
        assert_eq!(step_index(&[], None, -1), None);
    }

    #[test]
    fn trash_uses_plain_photos_and_documents() {
        for name in ["photo.png", "pages.pdf", "notes.docx"] {
            let entry = Entry {
                name: name.into(),
                path: PathBuf::from(name),
                is_dir: false,
                size: 1,
                modified: None,
                broken: false,
            };
            assert!(ViewerKey::for_entry(&entry, true, ListingOptions::default()).is_some());
            assert!(ViewerKey::for_entry(&entry, false, ListingOptions::default()).is_none());
        }
    }

    #[test]
    fn file_viewers_track_source_changes() {
        let entry = |name: &str, is_dir: bool, size: u64, secs: u64| Entry {
            name: name.into(),
            path: PathBuf::from("/tmp").join(name),
            is_dir,
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
            broken: false,
        };
        let key = |name: &str, is_dir: bool, size: u64, secs: u64| {
            ViewerKey::for_entry(
                &entry(name, is_dir, size, secs),
                true,
                ListingOptions::default(),
            )
        };
        for name in [
            "table.csv",
            "cube.obj",
            "bundle.zip",
            "shot.png",
            "pages.pdf",
        ] {
            assert!(key(name, false, 1, 1).is_some());
            assert!(key(name, false, 1, 1) != key(name, false, 1, 2), "{name}");
            assert!(key(name, false, 1, 1) != key(name, false, 2, 1), "{name}");
        }
        // A folder viewer manages its own navigation.
        assert!(key("photos", true, 1, 1) == key("photos", true, 2, 2));
    }
}
