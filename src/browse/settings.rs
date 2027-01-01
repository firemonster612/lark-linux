//! Saved settings: the views, the Settings page's preferences, the color
//! scheme and recent KDE schemes, pinned favorites and colored tags. Paths are saved as text when they are UTF-8 and as bytes otherwise,
//! so every path survives a save.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::list_columns::ColumnLayout;
use super::search::{Criteria, SavedSearch};
use super::shared_file::{lock_at, replace_json};
use super::view::{ListingOptions, Sort, View};

pub use super::tags::Tag;
use super::tags::{self, Overrides, Stored, TagFallback, TagIndex};

mod merge;
mod tag_state;

/// The color scheme the window uses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    /// Daylight or Graphite, following the system's light or dark choice.
    #[default]
    System,
    Daylight,
    Graphite,
    /// The colors KDE applies now, from `kdeglobals`.
    KdeGlobals,
    /// An installed KDE `.colors` file, by file name without the extension.
    Kde(String),
}

/// `$XDG_CONFIG_HOME/lark/settings.json`, else `~/.config/lark/settings.json`.
pub fn config_file() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("lark").join("settings.json"))
}

/// Icon sizes the sliders offer, in pixels, and their step.
pub const ICON_SIZES: RangeInclusive<u16> = 40..=144;
pub const ICON_SIZE_STEP: u16 = 4;

/// Sidebar widths the Settings slider offers, in pixels, and its step.
pub const SIDEBAR_WIDTHS: RangeInclusive<u16> = 160..=360;
pub const SIDEBAR_WIDTH_STEP: u16 = 8;

/// Scroll distances offered in Settings.
pub const TRACKPAD_SPEEDS: RangeInclusive<u16> = 25..=300;
pub const WHEEL_LINES: RangeInclusive<u16> = 1..=10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scrolling {
    /// Percent of the KDE touchpad distance.
    pub trackpad_speed: u16,
    pub momentum: bool,
    /// None follows Plasma's wheel setting.
    pub wheel_lines: Option<u16>,
    pub smooth_wheel: bool,
}

impl Default for Scrolling {
    fn default() -> Self {
        Self {
            trackpad_speed: 100,
            momentum: true,
            wheel_lines: None,
            smooth_wheel: true,
        }
    }
}

impl Scrolling {
    pub fn lines_per_notch(self, plasma: Option<u16>) -> u16 {
        self.wheel_lines.or(plasma).unwrap_or(3)
    }

    fn normalized(self) -> Self {
        Self {
            trackpad_speed: self
                .trackpad_speed
                .clamp(*TRACKPAD_SPEEDS.start(), *TRACKPAD_SPEEDS.end()),
            wheel_lines: self.wheel_lines.filter(|lines| WHEEL_LINES.contains(lines)),
            ..self
        }
    }
}

/// The settings as a window last read or wrote them, by key. Saving writes only
/// what differs, so windows keep each other's changes.
#[derive(Clone, Default)]
pub struct Synced(serde_json::Map<String, serde_json::Value>);

impl Synced {
    pub fn of(settings: &Settings) -> Self {
        match serde_json::to_value(Disk::from(settings)) {
            Ok(serde_json::Value::Object(keys)) => Synced(keys),
            other => unreachable!("settings serialize as an object, not {other:?}"),
        }
    }
}

/// How many KDE schemes the picker remembers.
const RECENT_KDE: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub scheme: Scheme,
    /// KDE scheme ids chosen before, newest first.
    recent_kde: Vec<String>,
    favorites: Vec<PathBuf>,
    /// Views chosen per folder. Kept while `remember_views` is off, so
    /// turning it back on restores them.
    views: BTreeMap<PathBuf, View>,
    tags: TagIndex,
    tag_fallback: TagFallback,
    pending_tags: Option<BTreeSet<PathBuf>>,
    observed_tags: HashMap<PathBuf, tags::Seen>,
    /// The view of every folder, or with `remember_views` of folders that
    /// have none saved.
    pub default_view: View,
    /// Each folder keeps its own view. Off, switching views changes
    /// `default_view` for every folder.
    pub remember_views: bool,
    pub listing: ListingOptions,
    /// The sort new panes and the next start begin with.
    pub sort: Sort,
    /// Artwork size in the Icons view, within `ICON_SIZES`.
    pub icon_size: u16,
    /// Tab and Shift+Tab switch split panes instead of moving through controls.
    pub tab_panes: bool,
    pub translucent_window: bool,
    /// Within `SIDEBAR_WIDTHS`.
    pub sidebar_width: u16,
    pub show_tags: bool,
    pub show_drives: bool,
    pub show_storage: bool,
    pub show_app_actions: bool,
    pub scrolling: Scrolling,
    /// Menu commands, header buttons and extension actions switched away
    /// from their defaults, by id. Unknown ids are kept for other versions.
    controls: BTreeMap<String, bool>,
    /// Named searches in sidebar order.
    searches: Vec<SavedSearch>,
    /// Desks come back after a restart.
    pub reopen_desks: bool,
    /// The List view's columns for every folder, or with `remember_views`
    /// for folders that have none saved.
    list_columns: ColumnLayout,
    /// Columns chosen per folder, kept like `views`.
    folder_columns: BTreeMap<PathBuf, ColumnLayout>,
    /// Keys for commands the user rebound, by shortcut id. An empty list
    /// unbinds. Unknown ids are kept for other versions.
    shortcuts: BTreeMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scheme: Scheme::System,
            recent_kde: Vec::new(),
            favorites: Vec::new(),
            views: BTreeMap::new(),
            tags: BTreeMap::new(),
            tag_fallback: BTreeMap::new(),
            pending_tags: Some(BTreeSet::new()),
            observed_tags: HashMap::new(),
            default_view: View::Icons,
            remember_views: false,
            listing: ListingOptions::default(),
            sort: Sort::default(),
            icon_size: 72,
            tab_panes: false,
            translucent_window: true,
            sidebar_width: 208,
            show_tags: true,
            show_drives: true,
            show_storage: true,
            show_app_actions: true,
            scrolling: Scrolling::default(),
            controls: BTreeMap::new(),
            searches: Vec::new(),
            reopen_desks: true,
            list_columns: ColumnLayout::default(),
            folder_columns: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Reads `file`. `Ok(None)` means no settings were saved yet, so the
    /// caller starts from `Settings::default()` and pins default favorites.
    pub fn load(file: &Path) -> Result<Option<Self>, String> {
        let bytes = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Cannot read {}: {e}", file.display())),
        };
        let disk: Disk = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Cannot parse {}: {e}", file.display()))?;
        Ok(Some(disk.into()))
    }

    /// Writes what changed since `synced` into `file` as it stands, and brings
    /// `synced` up to date. Refuses while the current file cannot be read, so a
    /// damaged config waits for the user instead of being lost.
    pub fn save(&self, file: &Path, synced: &mut Synced) -> Result<(), String> {
        let failed = |e: io::Error| format!("Cannot save {}: {e}", file.display());
        let _lock = lock_at(&file.with_extension("lock")).map_err(failed)?;
        let on_disk = Self::load(file).map_err(|e| format!("{e}. Leaving it unchanged."))?;
        let mine = Synced::of(self);
        let merged = match on_disk {
            Some(on_disk) => merge::merge(&synced.0, &mine.0, &Synced::of(&on_disk).0),
            None => mine.0.clone(),
        };
        replace_json(file, &merged).map_err(failed)?;
        *synced = mine;
        Ok(())
    }

    /// A copy of what `save` writes, without the tags seen on each path listed
    /// this session.
    pub fn saved_part(&mut self) -> Self {
        let observed = std::mem::take(&mut self.observed_tags);
        let copy = self.clone();
        self.observed_tags = observed;
        copy
    }

    pub fn view(&self, folder: &Path) -> View {
        let saved = self.views.get(folder).filter(|_| self.remember_views);
        saved.copied().unwrap_or(self.default_view)
    }

    /// Whether `folder`'s view is settled: saved for it, or global because
    /// `remember_views` is off.
    pub fn has_view(&self, folder: &Path) -> bool {
        !self.remember_views || self.views.contains_key(folder)
    }

    /// Saves `view` for `folder`, or with `remember_views` off makes it the
    /// view of every folder.
    pub fn set_view(&mut self, folder: &Path, view: View) {
        if self.remember_views {
            self.views.insert(folder.to_path_buf(), view);
        } else {
            self.default_view = view;
        }
    }

    /// The List columns of `folder`.
    pub fn columns(&self, folder: &Path) -> &ColumnLayout {
        let saved = self
            .folder_columns
            .get(folder)
            .filter(|_| self.remember_views);
        saved.unwrap_or(&self.list_columns)
    }

    /// Saves `layout` for `folder`, or with `remember_views` off for every
    /// folder.
    pub fn set_columns(&mut self, folder: &Path, layout: ColumnLayout) {
        if self.remember_views {
            self.folder_columns.insert(folder.to_path_buf(), layout);
        } else {
            self.list_columns = layout;
        }
    }

    /// Every rebound shortcut, by id.
    pub fn shortcuts(&self) -> &BTreeMap<String, Vec<String>> {
        &self.shortcuts
    }

    /// Binds shortcut `id` to `keys`, forgetting the change when `keys` are
    /// its defaults.
    pub fn set_shortcut(&mut self, id: &str, keys: Vec<String>, defaults: &[&str]) {
        if keys.iter().map(String::as_str).eq(defaults.iter().copied()) {
            self.shortcuts.remove(id);
        } else {
            self.shortcuts.insert(id.to_owned(), keys);
        }
    }

    /// Forgets every rebound shortcut.
    pub fn reset_shortcuts(&mut self) {
        self.shortcuts.clear();
    }

    /// Steps the icon size by `steps` slider steps, staying in range.
    /// Returns whether it changed.
    pub fn step_icon_size(&mut self, steps: i32) -> bool {
        step_within(&mut self.icon_size, ICON_SIZES, ICON_SIZE_STEP, steps)
    }

    /// Steps the sidebar width like `step_icon_size`.
    pub fn step_sidebar_width(&mut self, steps: i32) -> bool {
        step_within(
            &mut self.sidebar_width,
            SIDEBAR_WIDTHS,
            SIDEBAR_WIDTH_STEP,
            steps,
        )
    }

    /// Whether the control `id` shows, given its default.
    pub fn shows(&self, id: &str, default: bool) -> bool {
        self.controls.get(id).copied().unwrap_or(default)
    }

    /// Shows or hides the control `id`, forgetting choices that match the default.
    pub fn set_shown(&mut self, id: &str, default: bool, on: bool) {
        if on == default {
            self.controls.remove(id);
        } else {
            self.controls.insert(id.to_owned(), on);
        }
    }

    /// Applies `scheme`, and remembers it first among recent KDE schemes.
    pub fn choose_scheme(&mut self, scheme: Scheme) {
        if let Scheme::Kde(id) = &scheme {
            self.recent_kde.retain(|r| r != id);
            self.recent_kde.insert(0, id.clone());
            self.recent_kde.truncate(RECENT_KDE);
        }
        self.scheme = scheme;
    }

    /// KDE scheme ids chosen before, newest first, the current one included.
    pub fn recent_kde(&self) -> &[String] {
        &self.recent_kde
    }

    pub fn favorites(&self) -> &[PathBuf] {
        &self.favorites
    }

    /// Pins `path` last, or unpins it. Returns whether it is now pinned.
    pub fn toggle_favorite(&mut self, path: &Path) -> bool {
        match self.favorites.iter().position(|p| p == path) {
            Some(i) => {
                self.favorites.remove(i);
                false
            }
            None => {
                self.favorites.push(path.to_path_buf());
                true
            }
        }
    }

    /// Pins each of `paths` not pinned yet, in order, before the favorite
    /// `before`, or last when `before` is `None` or not pinned. Returns how
    /// many it pinned.
    pub fn pin_favorites(&mut self, paths: &[PathBuf], before: Option<&Path>) -> usize {
        let mut at = before
            .and_then(|b| self.favorites.iter().position(|p| p == b))
            .unwrap_or(self.favorites.len());
        let start = self.favorites.len();
        for path in paths {
            if !self.favorites.contains(path) {
                self.favorites.insert(at, path.clone());
                at += 1;
            }
        }
        self.favorites.len() - start
    }

    pub fn tags(&self, path: &Path) -> impl Iterator<Item = Tag> + '_ {
        let present = self
            .observed_tags
            .get(path)
            .and_then(|seen| seen.colors.as_ref());
        let cached = self.tags.get(path);
        let fallback = self.tag_fallback.get(path);
        Tag::ALL
            .into_iter()
            .filter(move |&tag| tags::displayed_tag(tag, present, cached, fallback))
    }

    pub fn has_tag(&self, path: &Path, tag: Tag) -> bool {
        self.tags(path).any(|current| current == tag)
    }

    pub fn has_unmigrated_tags(&self) -> bool {
        self.pending_tags.as_ref().is_none_or(|p| !p.is_empty())
    }

    /// Takes the tags of `migrated`, a copy whose tags were migrated on a worker.
    pub fn adopt_migrated_tags(&mut self, migrated: Self) {
        for path in migrated.tags.keys() {
            if let Some(seen) = self.observed_tags.get_mut(path) {
                seen.colors = None;
            }
        }
        self.tags = migrated.tags;
        self.tag_fallback = migrated.tag_fallback;
        self.pending_tags = migrated.pending_tags;
    }

    pub fn tag_selection(&self, paths: impl IntoIterator<Item = PathBuf>) -> tags::Selection {
        paths
            .into_iter()
            .map(|path| {
                let state = self.stored_tags(&path);
                (path, state)
            })
            .collect()
    }

    pub fn tag_candidates(&self, tag: Tag) -> tags::Selection {
        self.tag_selection(
            self.tagged(tag)
                .map(Path::to_owned)
                .chain(self.tag_fallback.keys().cloned()),
        )
    }

    pub fn stored_tags(&self, path: &Path) -> Stored {
        Stored {
            cached: self.tags.get(path).cloned().unwrap_or_default(),
            fallback: self.tag_fallback.get(path).cloned().unwrap_or_default(),
            identity: self.observed_tags.get(path).and_then(|seen| seen.identity),
        }
    }

    /// Every path carrying `tag`, across folders, in path order.
    pub fn tagged(&self, tag: Tag) -> impl Iterator<Item = &Path> {
        self.tags
            .iter()
            .filter(move |(_, set)| set.contains(&tag))
            .map(|(path, _)| path.as_path())
    }

    /// Follows in-app moves or renames of each `from` to its `to`, carrying
    /// along everything saved for paths inside them. All pairs apply at once
    /// to the paths as they were, so a swap keeps both items' settings.
    pub fn moved(&mut self, moves: &[(PathBuf, PathBuf)]) {
        let moves: HashMap<&Path, &Path> = moves
            .iter()
            .map(|(from, to)| (from.as_path(), to.as_path()))
            .collect();
        let remap = |path: &Path| {
            // The nearest moved ancestor wins.
            let (from, to) = path.ancestors().find_map(|dir| moves.get_key_value(dir))?;
            let rest = path.strip_prefix(from).ok()?;
            Some(if rest.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                to.join(rest)
            })
        };
        remap_keys(&mut self.views, remap);
        remap_keys(&mut self.folder_columns, remap);
        remap_keys(&mut self.tags, remap);
        remap_keys(&mut self.tag_fallback, remap);
        if let Some(pending) = &mut self.pending_tags {
            *pending = std::mem::take(pending)
                .into_iter()
                .map(|path| remap(&path).unwrap_or(path))
                .collect();
        }
        remap_keys(&mut self.observed_tags, remap);
        for path in &mut self.favorites {
            if let Some(new) = remap(path) {
                *path = new;
            }
        }
        let mut seen = HashSet::new();
        self.favorites.retain(|p| seen.insert(p.clone()));
        for search in &mut self.searches {
            if let Some(new) = remap(&search.dir) {
                search.dir = new;
            }
        }
    }

    pub fn deleted(&mut self, paths: &[&Path]) {
        let gone: HashSet<&Path> = paths.iter().copied().collect();
        let keep = |path: &Path| !path.ancestors().any(|dir| gone.contains(dir));
        self.views.retain(|path, _| keep(path));
        self.folder_columns.retain(|path, _| keep(path));
        self.tags.retain(|path, _| keep(path));
        self.tag_fallback.retain(|path, _| keep(path));
        if let Some(pending) = &mut self.pending_tags {
            pending.retain(|path| keep(path));
        }
        self.observed_tags.retain(|path, _| keep(path));
        self.favorites.retain(|path| keep(path));
        self.searches.retain(|search| keep(&search.dir));
    }

    pub fn searches(&self) -> &[SavedSearch] {
        &self.searches
    }

    /// Puts `search` in the place of the saved search labeled `old`, or adds it
    /// when there is none.
    pub fn save_search(&mut self, old: &str, search: SavedSearch) {
        match self.searches.iter_mut().find(|s| s.label == old) {
            Some(saved) => *saved = search,
            None => self.searches.push(search),
        }
    }

    pub fn remove_search(&mut self, label: &str) -> bool {
        let before = self.searches.len();
        self.searches.retain(|s| s.label != label);
        self.searches.len() != before
    }
}

pub(crate) fn step_within(
    value: &mut u16,
    range: RangeInclusive<u16>,
    step: u16,
    steps: i32,
) -> bool {
    let next = i32::from(*value) + steps * i32::from(step);
    let next = next.clamp(i32::from(*range.start()), i32::from(*range.end())) as u16;
    std::mem::replace(value, next) != next
}

/// Moves remapped keys, replacing stale entries already at their new paths.
fn remap_keys<M, V>(map: &mut M, remap: impl Fn(&Path) -> Option<PathBuf>)
where
    M: Default + IntoIterator<Item = (PathBuf, V)> + Extend<(PathBuf, V)>,
{
    let mut moved = Vec::new();
    let kept = std::mem::take(map)
        .into_iter()
        .filter_map(|(path, value)| match remap(&path) {
            Some(new) => {
                moved.push((new, value));
                None
            }
            None => Some((path, value)),
        });
    map.extend(kept);
    map.extend(moved);
}

/// The JSON shape: lists of pairs, since JSON object keys must be text.
/// Fields missing from older files take their defaults.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Disk {
    scheme: Scheme,
    /// Read from files saved before `scheme`: true for Graphite, false for Daylight.
    #[serde(skip_serializing)]
    dark: Option<bool>,
    recent_kde: Vec<String>,
    favorites: Vec<DiskPath>,
    views: Vec<(DiskPath, View)>,
    tags: Vec<(DiskPath, BTreeSet<Tag>)>,
    tag_fallback: Vec<(DiskPath, Overrides)>,
    #[serde(default)]
    tags_migrated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_tags: Option<Vec<DiskPath>>,
    default_view: View,
    remember_views: bool,
    show_hidden: bool,
    folders_first: bool,
    sort: Sort,
    icon_size: u16,
    tab_panes: bool,
    /// A new key: the older `translucent_sidebar` only tinted the sidebar,
    /// and the first builds with whole-window glass copied its value into
    /// `translucent_window`. Both load as the default, glass on.
    #[serde(rename = "window_glass")]
    translucent_window: bool,
    sidebar_width: u16,
    show_tags: bool,
    show_drives: bool,
    show_storage: bool,
    show_app_actions: bool,
    scrolling: Scrolling,
    controls: BTreeMap<String, bool>,
    searches: Vec<DiskSearch>,
    reopen_desks: bool,
    list_columns: ColumnLayout,
    folder_columns: Vec<(DiskPath, ColumnLayout)>,
    shortcuts: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize, Deserialize)]
struct DiskSearch {
    label: String,
    dir: DiskPath,
    criteria: Criteria,
}

impl Default for Disk {
    fn default() -> Self {
        Disk::from(&Settings::default())
    }
}

/// A path as text, or as raw bytes when it is not UTF-8.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum DiskPath {
    Text(String),
    Bytes(Vec<u8>),
}

impl From<&PathBuf> for DiskPath {
    fn from(path: &PathBuf) -> Self {
        match path.to_str() {
            Some(text) => DiskPath::Text(text.to_owned()),
            None => DiskPath::Bytes(path.as_os_str().as_bytes().to_vec()),
        }
    }
}

impl From<DiskPath> for PathBuf {
    fn from(path: DiskPath) -> Self {
        match path {
            DiskPath::Text(text) => text.into(),
            DiskPath::Bytes(bytes) => OsString::from_vec(bytes).into(),
        }
    }
}

impl From<&Settings> for Disk {
    fn from(s: &Settings) -> Self {
        Disk {
            scheme: s.scheme.clone(),
            dark: None,
            recent_kde: s.recent_kde.clone(),
            favorites: s.favorites.iter().map(DiskPath::from).collect(),
            views: s.views.iter().map(|(p, v)| (p.into(), *v)).collect(),
            tags: s.tags.iter().map(|(p, t)| (p.into(), t.clone())).collect(),
            tag_fallback: s
                .tag_fallback
                .iter()
                .map(|(p, t)| (p.into(), t.clone()))
                .collect(),
            tags_migrated: s.pending_tags.as_ref().is_some_and(BTreeSet::is_empty),
            pending_tags: s
                .pending_tags
                .as_ref()
                .filter(|paths| !paths.is_empty())
                .map(|paths| paths.iter().map(DiskPath::from).collect()),
            default_view: s.default_view,
            remember_views: s.remember_views,
            show_hidden: s.listing.show_hidden,
            folders_first: s.listing.folders_first,
            sort: s.sort,
            icon_size: s.icon_size,
            tab_panes: s.tab_panes,
            translucent_window: s.translucent_window,
            sidebar_width: s.sidebar_width,
            show_tags: s.show_tags,
            show_drives: s.show_drives,
            show_storage: s.show_storage,
            show_app_actions: s.show_app_actions,
            scrolling: s.scrolling,
            controls: s.controls.clone(),
            searches: s
                .searches
                .iter()
                .map(|search| DiskSearch {
                    label: search.label.clone(),
                    dir: (&search.dir).into(),
                    criteria: search.criteria.clone(),
                })
                .collect(),
            reopen_desks: s.reopen_desks,
            list_columns: s.list_columns.clone(),
            folder_columns: s
                .folder_columns
                .iter()
                .map(|(p, c)| (p.into(), c.clone()))
                .collect(),
            shortcuts: s.shortcuts.clone(),
        }
    }
}

impl From<Disk> for Settings {
    fn from(d: Disk) -> Self {
        let scheme = match (d.scheme, d.dark) {
            (Scheme::System, Some(true)) => Scheme::Graphite,
            (Scheme::System, Some(false)) => Scheme::Daylight,
            (scheme, _) => scheme,
        };
        Settings {
            scheme,
            recent_kde: d.recent_kde.into_iter().take(RECENT_KDE).collect(),
            favorites: d.favorites.into_iter().map(PathBuf::from).collect(),
            views: d.views.into_iter().map(|(p, v)| (p.into(), v)).collect(),
            tags: d
                .tags
                .into_iter()
                .filter(|(_, set)| !set.is_empty())
                .map(|(p, t)| (p.into(), t))
                .collect(),
            tag_fallback: d
                .tag_fallback
                .into_iter()
                .map(|(p, t)| (p.into(), t))
                .collect(),
            pending_tags: if d.tags_migrated {
                Some(BTreeSet::new())
            } else {
                d.pending_tags
                    .map(|paths| paths.into_iter().map(PathBuf::from).collect())
            },
            observed_tags: HashMap::new(),
            default_view: d.default_view,
            remember_views: d.remember_views,
            listing: ListingOptions {
                show_hidden: d.show_hidden,
                folders_first: d.folders_first,
            },
            sort: d.sort,
            icon_size: d.icon_size.clamp(*ICON_SIZES.start(), *ICON_SIZES.end()),
            tab_panes: d.tab_panes,
            translucent_window: d.translucent_window,
            sidebar_width: d
                .sidebar_width
                .clamp(*SIDEBAR_WIDTHS.start(), *SIDEBAR_WIDTHS.end()),
            show_tags: d.show_tags,
            show_drives: d.show_drives,
            show_storage: d.show_storage,
            show_app_actions: d.show_app_actions,
            scrolling: d.scrolling.normalized(),
            controls: d.controls,
            searches: d
                .searches
                .into_iter()
                .map(|search| SavedSearch {
                    label: search.label,
                    dir: search.dir.into(),
                    criteria: search.criteria,
                })
                .collect(),
            reopen_desks: d.reopen_desks,
            list_columns: d.list_columns.normalized(),
            folder_columns: d
                .folder_columns
                .into_iter()
                .map(|(p, c)| (p.into(), c.normalized()))
                .collect(),
            shortcuts: d.shortcuts,
        }
    }
}

#[cfg(test)]
mod tests;
