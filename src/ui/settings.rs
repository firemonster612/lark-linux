//! Saved settings in the window: the views, the preferences, the color
//! scheme, pinned favorites and colored tags. Workers read and write the file. One write
//! runs at a time, and changes made during it are written right after, so the
//! newest settings land last.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui::{
    actions, div, prelude::*, px, rgb, Context, Div, Stateful, Subscription, Window,
    WindowAppearance,
};

use crate::browse::listing::{read_listing, Listing};
use crate::browse::pane::Display;
use crate::browse::places::{self, Place};
use crate::browse::settings::{config_file, Scheme, Settings, Synced, Tag};
use crate::browse::view::{SortKey, View};
use crate::browse::{recent, tagged, tags};

use super::actions::{trash_spot, what, TrashSpot};
use super::browser::Browser;
use super::scroll;
use super::theme::{self, kde};

actions!(
    lark,
    [
        ToggleTheme,
        ToggleFavorite,
        OpenPreferences,
        TagUrgent,
        TagPrint,
        TagIdeas,
        TagPortfolio,
        TagWork,
        TagPersonal,
    ]
);

type TagTarget = (PathBuf, Option<tags::Identity>);

/// What a window's first frame needs from disk, read while GPUI starts.
#[derive(Clone)]
pub(super) struct Loaded {
    pub settings: Settings,
    synced: Synced,
    /// Why the settings file couldn't be read.
    pub error: Option<String>,
    kde: kde::Installed,
}

impl Loaded {
    /// Blocking. Without saved settings, pins the default favorites.
    pub fn read() -> Self {
        let (settings, error) = match config_file().map(|file| Settings::load(&file)) {
            Some(Ok(settings)) => (settings, None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        let settings = settings.unwrap_or_else(|| {
            let mut settings = Settings::default();
            for place in places::favorites(&places::home()) {
                settings.toggle_favorite(&place.path);
            }
            settings
        });
        Loaded {
            synced: Synced::of(&settings),
            settings,
            error,
            kde: kde::scan(),
        }
    }
}

/// The settings file as far as saving goes.
enum Disk {
    /// The file couldn't be read, so it is never written.
    Unreadable,
    Idle,
    Writing,
}

/// Tag changes run one at a time, after tags from older settings moved onto
/// their files.
#[derive(PartialEq)]
enum Tagging {
    Idle,
    Running,
}

pub(super) struct Saved {
    pub settings: Settings,
    file: Option<PathBuf>,
    disk: Disk,
    tagging: Tagging,
    tag_queue: VecDeque<(Vec<TagTarget>, Tag)>,
    pub(super) tag_epoch: u64,
    tag_fallback_noticed: bool,
    /// Settings changed since the last write began, so another write
    /// follows it, and quitting writes them.
    dirty: bool,
    /// Held while writing, so the write on quit waits for one in progress.
    synced: Arc<Mutex<Synced>>,
    pub system_dark: bool,
    pub kde: kde::Installed,
    _subscriptions: [Subscription; 2],
}

impl Saved {
    pub fn new(loaded: Loaded, window: &mut Window, cx: &mut Context<Browser>) -> Self {
        Saved {
            settings: loaded.settings,
            file: config_file(),
            disk: match loaded.error {
                Some(_) => Disk::Unreadable,
                None => Disk::Idle,
            },
            tagging: Tagging::Idle,
            tag_queue: VecDeque::new(),
            tag_epoch: 0,
            tag_fallback_noticed: false,
            dirty: false,
            synced: Arc::new(Mutex::new(loaded.synced)),
            system_dark: system_is_dark(window.appearance()),
            kde: loaded.kde,
            _subscriptions: [
                cx.observe_window_appearance(window, |this, window, cx| {
                    this.saved.system_dark = system_is_dark(window.appearance());
                    this.apply_theme();
                    // KDE changes the appearance when it applies new colors.
                    this.scan_schemes(cx);
                    cx.notify();
                }),
                cx.on_app_quit(|this, cx| this.write_on_quit(cx)),
            ],
        }
    }

    /// The listing options and sort that panes start with.
    pub fn display(&self) -> Display {
        Display {
            listing: self.settings.listing,
            sort: self.settings.sort,
        }
    }
}

/// Tags and pins follow items into the Trash, which keeps them for Put back,
/// but tag locations and the sidebar leave those items out.
fn is_trashed(path: &Path) -> bool {
    trash_spot(path) != TrashSpot::Outside
}

/// The folders among `folders` that a drop on Favorites would pin, or why it
/// pins none. Trashed folders stay out, since the sidebar hides them.
pub(super) fn new_pins(
    folders: &[PathBuf],
    pinned: &[PathBuf],
) -> Result<Vec<PathBuf>, &'static str> {
    let new: Vec<PathBuf> = folders
        .iter()
        .filter(|f| !pinned.contains(f) && !is_trashed(f))
        .cloned()
        .collect();
    if !new.is_empty() {
        Ok(new)
    } else if folders.is_empty() {
        Err("Only folders can be pinned")
    } else if folders.iter().all(|f| is_trashed(f)) {
        Err("Can't pin items in Trash")
    } else {
        Err("Already in Favorites")
    }
}

/// A folder's name, or how many folders there are.
pub(super) fn pins_name(folders: &[PathBuf]) -> String {
    match folders {
        [one] => what(std::slice::from_ref(one)),
        _ => format!("{} folders", folders.len()),
    }
}

fn system_is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

impl Browser {
    // ----- Loading and saving -----

    /// Applies the settings the window was given. An `error` says why the
    /// file couldn't be read.
    pub(super) fn start_settings(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.apply_theme();
        scroll::set_plasma_lines(self.saved.kde.wheel_scroll_lines, cx);
        if let Some(e) = error {
            let text = format!("{e}. Changes to settings won't be saved.");
            self.show_notice(text, true, cx);
        }
        if self.saved.settings.has_unmigrated_tags() {
            self.migrate_tags(cx);
        }
    }

    /// Moves tags from older settings onto their files.
    fn migrate_tags(&mut self, cx: &mut Context<Self>) {
        self.saved.tagging = Tagging::Running;
        let mut settings = self.saved.settings.saved_part();
        self.run(
            move || {
                let migration = settings.migrate_tags();
                (settings, migration.unwrap_or_default())
            },
            |this, (settings, migration), cx| {
                this.saved.tagging = Tagging::Idle;
                this.saved.tag_epoch += 1;
                this.saved.settings.adopt_migrated_tags(settings);
                this.save_settings(cx);
                if migration.fallback {
                    this.show_tag_fallback(cx);
                }
                if let Some(error) = migration.error {
                    this.show_notice(error, true, cx);
                }
                this.start_tag_change(cx);
                for id in this.pane_ids() {
                    this.with_pane(id, |this| this.reload_folder(None, cx));
                }
            },
            cx,
        );
    }

    /// Writes the settings on a worker, after any write in progress and once
    /// no slider is held.
    pub(super) fn save_settings(&mut self, cx: &mut Context<Self>) {
        let held = self.holds_slider();
        let saved = &mut self.saved;
        saved.settings.scrolling = scroll::settings(cx);
        match saved.disk {
            Disk::Unreadable => return,
            _ if held => {
                saved.dirty = true;
                return;
            }
            Disk::Writing => {
                saved.dirty = true;
                return;
            }
            Disk::Idle => {}
        }
        let Some(file) = saved.file.clone() else {
            return;
        };
        saved.disk = Disk::Writing;
        let settings = saved.settings.saved_part();
        let synced = saved.synced.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut synced = synced.lock().unwrap_or_else(|e| e.into_inner());
                    settings.save(&file, &mut synced)
                })
                .await;
            this.update(cx, |this, cx| {
                this.saved.disk = Disk::Idle;
                if let Err(e) = result {
                    this.show_notice(e, true, cx);
                }
                if std::mem::take(&mut this.saved.dirty) {
                    this.save_settings(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Writes changes not yet saved before the app exits.
    fn write_on_quit(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> {
        let saved = &mut self.saved;
        let pending = match saved.disk {
            Disk::Unreadable => false,
            Disk::Idle => saved.dirty,
            Disk::Writing => true,
        };
        let task = saved.file.clone().filter(|_| pending).map(|file| {
            let mut settings = saved.settings.saved_part();
            settings.scrolling = scroll::settings(cx);
            let synced = saved.synced.clone();
            cx.background_executor().spawn(async move {
                let mut synced = synced.lock().unwrap_or_else(|e| e.into_inner());
                let _ = settings.save(&file, &mut synced);
            })
        });
        async move {
            if let Some(task) = task {
                task.await;
            }
        }
    }

    /// Call after in-app renames, moves, trashing or putting back succeed,
    /// with (from, to) pairs, so their tags, views and favorite pins follow them.
    pub(super) fn settings_moved(&mut self, moves: &[(PathBuf, PathBuf)], cx: &mut Context<Self>) {
        if moves.is_empty() {
            return;
        }
        self.saved.settings.moved(moves);
        self.save_settings(cx);
        if tagged::tag_at(&self.pane.dir).is_some() {
            self.reload(cx);
        }
        cx.notify();
    }

    pub(super) fn settings_deleted<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a Path>,
        cx: &mut Context<Self>,
    ) {
        self.saved
            .settings
            .deleted(&paths.into_iter().collect::<Vec<_>>());
        self.save_settings(cx);
    }

    /// Reads the pane's folder, the paths carrying a tag for a tag
    /// location, or recent files for Recent. Blocking, so call it on a
    /// worker.
    pub(super) fn listing_reader(&self) -> impl FnOnce() -> Result<Listing, String> + Send {
        let dir = self.pane.dir.clone();
        let tagged = tagged::tag_at(&dir).map(|tag| (tag, self.saved.settings.tag_candidates(tag)));
        move || match tagged {
            Some((tag, paths)) => {
                let paths: Vec<_> = tags::find(tag, paths)
                    .filter(|path| !is_trashed(path))
                    .collect();
                Ok(tagged::read_tagged(&paths))
            }
            None if dir == super::browser::trash_files() => {
                Ok(super::actions::dialogs::trash_listing())
            }
            None if dir == recent::location() => Ok(recent::read_recent()),
            None => read_listing(&dir),
        }
    }

    pub(super) fn on_settings_actions(
        &self,
        root: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &ToggleTheme, _, cx| this.toggle_theme(cx)))
            .on_action(cx.listener(|this, _: &OpenPreferences, window, cx| {
                this.open_preferences(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleFavorite, _, cx| {
                if let Some(dir) = this.favorite_target() {
                    this.toggle_favorite(dir, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &TagUrgent, _, cx| this.tag_selection(Tag::Urgent, cx)),
            )
            .on_action(cx.listener(|this, _: &TagPrint, _, cx| this.tag_selection(Tag::Print, cx)))
            .on_action(cx.listener(|this, _: &TagIdeas, _, cx| this.tag_selection(Tag::Ideas, cx)))
            .on_action(
                cx.listener(|this, _: &TagPortfolio, _, cx| this.tag_selection(Tag::Portfolio, cx)),
            )
            .on_action(cx.listener(|this, _: &TagWork, _, cx| this.tag_selection(Tag::Work, cx)))
            .on_action(
                cx.listener(|this, _: &TagPersonal, _, cx| this.tag_selection(Tag::Personal, cx)),
            )
    }

    // ----- View options -----

    fn apply_display(&mut self, want: Display, cx: &mut Context<Self>) {
        let rescan = self.display.listing.show_hidden != want.listing.show_hidden
            && self.pane.home_search.is_some();
        self.display = want;
        if rescan {
            self.reload(cx);
        } else {
            self.refresh_display(cx);
        }
    }

    /// Ctrl+H and the menus: shows or hides hidden files in every pane, and
    /// remembers the choice.
    pub(super) fn toggle_hidden_files(&mut self, cx: &mut Context<Self>) {
        let options = &mut self.saved.settings.listing;
        options.show_hidden = !options.show_hidden;
        self.apply_listing_options(cx);
    }

    pub(super) fn toggle_folders_first(&mut self, cx: &mut Context<Self>) {
        let options = &mut self.saved.settings.listing;
        options.folders_first = !options.folders_first;
        self.apply_listing_options(cx);
    }

    fn apply_listing_options(&mut self, cx: &mut Context<Self>) {
        let listing = self.saved.settings.listing;
        for id in self.pane_ids() {
            self.with_pane(id, |this| {
                this.apply_display(
                    Display {
                        listing,
                        ..this.display
                    },
                    cx,
                );
            });
        }
        self.save_settings(cx);
        cx.notify();
    }

    /// List headers and the menus: sorts the pane by `key`, or reverses it,
    /// and remembers the sort for new panes and the next start.
    pub(super) fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        let mut sort = self.pane.sort(self.display.sort);
        sort.ascending = if sort.key == key {
            !sort.ascending
        } else {
            matches!(key, SortKey::Name | SortKey::Kind)
        };
        sort.key = key;
        if self.pane.dir == recent::location() && self.pane.home_search.is_none() {
            self.pane.recent_sort = Some(sort);
        } else {
            self.display.sort = sort;
            self.saved.settings.sort = sort;
            self.save_settings(cx);
        }
        self.refresh_display(cx);
        cx.notify();
    }

    pub(super) fn set_default_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.saved.settings.default_view = view;
        self.save_settings(cx);
        self.every_view_changed(cx);
    }

    /// Switches between one view for every folder and a view per folder.
    pub(super) fn toggle_remember_views(&mut self, cx: &mut Context<Self>) {
        let settings = &mut self.saved.settings;
        settings.remember_views = !settings.remember_views;
        self.save_settings(cx);
        self.every_view_changed(cx);
    }

    /// Lays out every pane again, after a change to which view folders use.
    pub(super) fn every_view_changed(&mut self, cx: &mut Context<Self>) {
        for id in self.pane_ids() {
            self.with_pane(id, |this| this.view_changed(cx));
        }
    }

    /// Flips a preference that only needs a redraw, such as a sidebar section.
    pub(super) fn flip_setting(
        &mut self,
        field: fn(&mut Settings) -> &mut bool,
        cx: &mut Context<Self>,
    ) {
        let on = field(&mut self.saved.settings);
        *on = !*on;
        self.save_settings(cx);
        cx.notify();
    }

    /// Shows or hides a menu command, header button or extension action.
    pub(super) fn flip_shown(&mut self, id: &str, default: bool, cx: &mut Context<Self>) {
        let settings = &mut self.saved.settings;
        let on = settings.shows(id, default);
        settings.set_shown(id, default, !on);
        self.save_settings(cx);
        cx.notify();
    }

    /// Changes the sidebar width by `steps` slider steps.
    pub(super) fn step_sidebar_width(&mut self, steps: i32, cx: &mut Context<Self>) {
        if self.saved.settings.step_sidebar_width(steps) {
            self.save_settings(cx);
            cx.notify();
        }
    }

    /// Changes the Icons view's artwork size by `steps` slider steps.
    pub(super) fn step_icon_size(&mut self, steps: i32, cx: &mut Context<Self>) {
        if self.saved.settings.step_icon_size(steps) {
            self.save_settings(cx);
            cx.notify();
        }
    }

    // ----- Color scheme -----

    fn apply_theme(&mut self) {
        let s = &self.saved;
        self.theme = theme::resolve(&s.settings.scheme, &s.kde, s.system_dark);
    }

    /// Reads the KDE color schemes on a worker, then applies the chosen one.
    pub(super) fn scan_schemes(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let installed = cx.background_executor().spawn(async { kde::scan() }).await;
            this.update(cx, |this, cx| {
                scroll::set_plasma_lines(installed.wheel_scroll_lines, cx);
                this.saved.kde = installed;
                this.apply_theme();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn set_scheme(&mut self, scheme: Scheme, cx: &mut Context<Self>) {
        self.saved.settings.choose_scheme(scheme);
        self.apply_theme();
        self.save_settings(cx);
        cx.notify();
    }

    /// Switches between Daylight and Graphite. Landing on the system's
    /// choice goes back to following the system.
    pub(super) fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let dark = !self.theme.dark;
        let follow =
            dark == theme::resolve(&Scheme::System, &self.saved.kde, self.saved.system_dark).dark;
        self.saved.settings.scheme = match (follow, dark) {
            (true, _) => Scheme::System,
            (false, true) => Scheme::Graphite,
            (false, false) => Scheme::Daylight,
        };
        self.apply_theme();
        self.save_settings(cx);
        let text = match (follow, dark) {
            (true, _) => "Following the system theme",
            (false, true) => "Dark theme",
            (false, false) => "Light theme",
        };
        self.show_notice(text.into(), false, cx);
    }

    // ----- Favorites -----

    /// Sidebar favorites in pinned order, named like the known places.
    pub(super) fn pinned_places(&self) -> Vec<Place> {
        let roots = self.roots();
        self.saved
            .settings
            .favorites()
            .iter()
            .filter(|p| !is_trashed(p))
            .map(|path| {
                self.favorites
                    .iter()
                    .find(|p| p.path == *path)
                    .cloned()
                    .unwrap_or_else(|| Place {
                        label: places::folder_label(path, &roots),
                        path: path.clone(),
                        icon: "folder",
                    })
            })
            .collect()
    }

    /// The selected folder, else the open one. Tag locations can't be pinned.
    fn favorite_target(&self) -> Option<PathBuf> {
        let dir = match self.single_lead() {
            Some(e) if e.is_dir => e.path.clone(),
            _ => self.pane.dir.clone(),
        };
        (!tagged::is_virtual(&dir)).then_some(dir)
    }

    pub(super) fn toggle_favorite(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let pinned = self.saved.settings.toggle_favorite(&dir);
        self.save_settings(cx);
        let name = places::folder_label(&dir, &self.roots());
        let text = if pinned {
            format!("Added {name} to Favorites")
        } else {
            format!("Removed {name} from Favorites")
        };
        self.show_notice(text, false, cx);
    }

    /// Pins the new ones among `folders` before the favorite `before`, or
    /// last, and says what happened.
    pub(super) fn pin_folders(
        &mut self,
        folders: Vec<PathBuf>,
        before: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let text = match new_pins(&folders, self.saved.settings.favorites()) {
            Ok(new) => {
                self.saved.settings.pin_favorites(&new, before.as_deref());
                self.save_settings(cx);
                format!("Added {} to Favorites", pins_name(&new))
            }
            Err(why) => why.to_owned(),
        };
        self.show_notice(text, false, cx);
    }

    /// Pins the folders among `paths`, dropped from another app, once a
    /// worker has found which ones they are.
    pub(super) fn pin_dropped_paths(
        &mut self,
        paths: Vec<PathBuf>,
        before: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let folders = cx
                .background_executor()
                .spawn(async move { paths.into_iter().filter(|p| p.is_dir()).collect() })
                .await;
            this.update(cx, |this, cx| this.pin_folders(folders, before, cx))
                .ok();
        })
        .detach();
    }

    // ----- Tags -----

    fn tag_selection(&mut self, tag: Tag, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self
            .pane
            .selected_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect();
        self.toggle_tag(&paths, tag, cx);
    }

    /// Adds `tag` to all `paths`, or removes it when all carry it. Context
    /// menus call this too.
    pub(super) fn toggle_tag(&mut self, paths: &[PathBuf], tag: Tag, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let paths = paths
            .iter()
            .map(|path| (path.clone(), self.saved.settings.stored_tags(path).identity))
            .collect();
        self.saved.tag_queue.push_back((paths, tag));
        self.start_tag_change(cx);
    }

    fn start_tag_change(&mut self, cx: &mut Context<Self>) {
        if self.saved.tagging != Tagging::Idle {
            return;
        }
        let Some((paths, tag)) = self.saved.tag_queue.pop_front() else {
            return;
        };
        let selection = paths
            .into_iter()
            .map(|(path, identity)| {
                let mut stored = self.saved.settings.stored_tags(&path);
                stored.identity = identity;
                (path, stored)
            })
            .collect();
        self.saved.tagging = Tagging::Running;
        self.run(
            move || tags::toggle(selection, tag),
            |this, (changes, error), cx| {
                this.saved.tagging = Tagging::Idle;
                if !changes.is_empty() {
                    this.saved.tag_epoch += 1;
                    let mut fallback = false;
                    for change in changes {
                        fallback |= !change.fallback.is_empty();
                        this.saved
                            .settings
                            .store_tags(change.path, change.tags, change.fallback);
                    }
                    this.save_settings(cx);
                    for id in this.pane_ids() {
                        this.with_pane(id, |this| {
                            if tagged::tag_at(&this.pane.dir).is_some()
                                || this.pane.search.is_some()
                            {
                                this.reload(cx);
                            }
                        });
                    }
                    if fallback {
                        this.show_tag_fallback(cx);
                    }
                }
                if let Some(error) = error {
                    this.show_notice(error, true, cx);
                }
                this.start_tag_change(cx);
                cx.notify();
            },
            cx,
        );
    }

    fn show_tag_fallback(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.saved.tag_fallback_noticed, true) {
            self.show_notice(
                "Some files couldn't store shared tags. Lark keeps those tags in its settings."
                    .into(),
                false,
                cx,
            );
        }
    }

    pub(super) fn observe_tags(&mut self, epoch: u64, observations: tags::Observations) {
        if epoch == self.saved.tag_epoch {
            for (path, tags) in observations {
                self.saved.dirty |= self.saved.settings.observe_tags(path, tags);
            }
        }
    }

    /// Small colored dots for the tags on `path`.
    pub(super) fn tag_dots(&self, path: &Path) -> Option<Div> {
        let tags: Vec<Tag> = self.saved.settings.tags(path).collect();
        (!tags.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .gap(px(3.))
                .children(tags.into_iter().map(|tag| {
                    div()
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(tag.color()))
                        .border_1()
                        .border_color(gpui::hsla(0., 0., 0., 0.1))
                }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::browser::trash_files;

    #[test]
    fn pins_only_new_folders_outside_the_trash() {
        let (a, b) = (PathBuf::from("/h/a"), PathBuf::from("/h/b"));
        let trashed = trash_files().join("old");
        let pinned = [a.clone()];
        assert_eq!(
            new_pins(&[a.clone(), b.clone()], &pinned),
            Ok(vec![b.clone()])
        );
        assert_eq!(new_pins(&[], &pinned), Err("Only folders can be pinned"));
        assert_eq!(new_pins(&pinned, &pinned), Err("Already in Favorites"));
        assert_eq!(
            new_pins(&[trashed], &pinned),
            Err("Can't pin items in Trash")
        );
        assert_eq!(pins_name(&[b.clone(), a]), "2 folders");
        assert_eq!(pins_name(&[b]), "b");
    }

    /// Trash a.txt, make a new a.txt, then undo: the put-back item lands at
    /// "a (2).txt" and keeps the tag and pin. The new a.txt gets neither.
    #[test]
    fn tags_and_pins_follow_trash_and_put_back() {
        let original = PathBuf::from("/home/u/a.txt");
        let trashed = trash_files().join("a.txt");
        let restored = PathBuf::from("/home/u/a (2).txt");
        let mut settings = Settings::default();
        settings.store_tags(original.clone(), [Tag::Work].into(), Default::default());
        settings.toggle_favorite(&original);

        settings.moved(&[(original.clone(), trashed.clone())]);
        let visible = |s: &Settings| -> Vec<PathBuf> {
            s.tagged(Tag::Work)
                .chain(s.favorites().iter().map(PathBuf::as_path))
                .filter(|p| !is_trashed(p))
                .map(Path::to_path_buf)
                .collect()
        };
        assert!(visible(&settings).is_empty(), "hidden while trashed");

        settings.moved(&[(trashed, restored.clone())]);
        assert!(!settings.has_tag(&original, Tag::Work));
        assert!(settings.has_tag(&restored, Tag::Work));
        assert_eq!(visible(&settings), [restored.clone(), restored]);
    }
}
