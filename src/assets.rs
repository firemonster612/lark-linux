//! Icons from the user's freedesktop icon theme. Line icons are monochrome
//! SVGs for `gpui::svg()`, which renders them on the GPUI thread, so a thread
//! reads them once while the window opens and they are served from memory.
//! Folder and file icons are full-color PNG or SVG files for `gpui::img()`,
//! which loads them on GPUI's background executor.

mod accent;
mod freedesktop;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use gpui::{AssetSource, Result, SharedString};

use crate::browse::kind::FileType;
use freedesktop::IconThemes;

/// Line icon keys and the theme icon names tried for each, in order.
#[rustfmt::skip]
const LINE_ICONS: &[(&str, &[&str])] = &[
    ("back", &["go-previous-symbolic", "go-previous"]),
    ("forward", &["go-next-symbolic", "go-next"]),
    ("up", &["go-up-symbolic", "go-up"]),
    ("down", &["go-down-symbolic", "go-down"]),
    ("list", &["view-list-symbolic", "view-list-details", "view-list"]),
    ("columns", &["view-file-columns-symbolic", "view-file-columns", "view-column-symbolic", "view-dual-symbolic"]),
    ("search", &["system-search-symbolic", "edit-find-symbolic", "edit-find"]),
    ("home", &["user-home-symbolic", "go-home-symbolic", "user-home", "go-home"]),
    ("desktop", &["user-desktop-symbolic", "user-desktop"]),
    ("documents", &["folder-documents-symbolic", "folder-documents"]),
    ("downloads", &["folder-download-symbolic", "folder-download"]),
    ("pictures", &["folder-pictures-symbolic", "folder-pictures"]),
    ("music", &["folder-music-symbolic", "folder-music"]),
    ("videos", &["folder-videos-symbolic", "folder-videos"]),
    ("code", &["folder-development-symbolic", "folder-development", "text-x-script-symbolic", "folder-symbolic"]),
    ("drive", &["drive-harddisk-symbolic", "drive-harddisk"]),
    ("removable", &["drive-removable-media-symbolic", "drive-removable-media"]),
    ("new-file", &["document-new-symbolic", "document-new"]),
    ("create-link", &["insert-link-symbolic", "emblem-symbolic-link", "insert-link"]),
    ("delete-permanently", &["edit-delete-symbolic", "edit-delete"]),
    ("redo", &["edit-redo-symbolic", "edit-redo"]),
    ("disk-usage", &["view-statistics-symbolic", "drive-harddisk-symbolic"]),
    ("calculate-size", &["measure-symbolic", "measure"]),
    ("trash", &["user-trash-symbolic", "user-trash"]),
    ("trash-full", &["user-trash-full-symbolic", "user-trash-full", "user-trash-symbolic"]),
    ("forget", &["edit-clear-history-symbolic", "edit-clear-history", "list-remove-symbolic"]),
    ("move-new-folder", &["folder-new-symbolic", "folder-new", "folder-symbolic"]),
    ("show-target", &["go-jump-symbolic", "go-jump", "insert-link-symbolic"]),
    ("rotate-left", &["object-rotate-left-symbolic", "object-rotate-left"]),
    ("rotate-right", &["object-rotate-right-symbolic", "object-rotate-right"]),
    ("mark-up", &["document-edit-symbolic", "document-edit", "draw-freehand"]),
    ("mount", &["media-optical-data-symbolic", "media-optical-data", "media-optical"]),
    ("administrator", &["security-high-symbolic", "security-high", "system-lock-screen-symbolic"]),
    ("remove", &["list-remove-symbolic", "list-remove"]),
    ("eject", &["media-eject-symbolic", "media-eject"]),
    ("chevron", &["pan-end-symbolic", "go-next-symbolic", "go-next"]),
    ("sort-up", &["pan-up-symbolic", "go-up-symbolic", "go-up"]),
    ("sort-down", &["pan-down-symbolic", "go-down-symbolic", "go-down"]),
    ("split", &["view-dual-symbolic", "view-split-left-right"]),
    ("close", &["window-close-symbolic", "window-close"]),
    ("play", &["media-playback-start-symbolic", "media-playback-start"]),
    ("folder", &["folder-symbolic", "folder"]),
    ("tag", &["tag-symbolic", "tag", "bookmark-new-symbolic"]),
    ("theme", &["weather-clear-night-symbolic", "preferences-desktop-theme"]),
    ("copy", &["edit-copy-symbolic", "edit-copy"]),
    ("cut", &["edit-cut-symbolic", "edit-cut"]),
    ("paste", &["edit-paste-symbolic", "edit-paste"]),
    ("new-folder", &["folder-new-symbolic", "folder-new"]),
    ("restore", &["document-revert-symbolic", "edit-undo-symbolic", "edit-undo"]),
    ("prefs", &["configure-symbolic", "settings-configure-symbolic", "configure", "settings-configure", "preferences-system-symbolic"]),
    ("check", &["object-select-symbolic", "checkmark"]),
    ("new-window", &["window-new-symbolic", "window-new", "tab-new"]),
    ("terminal", &["utilities-terminal-symbolic", "utilities-terminal", "system-run-symbolic"]),
    ("favorite", &["bookmark-new-symbolic", "bookmark-new", "starred-symbolic"]),
    ("duplicate", &["window-duplicate-symbolic", "window-duplicate", "edit-duplicate-symbolic", "edit-duplicate"]),
    ("new-tab", &["tab-new-symbolic", "tab-new"]),
    ("minimize", &["window-minimize-symbolic", "window-minimize"]),
    ("maximize", &["window-maximize-symbolic", "window-maximize"]),
    ("unmaximize", &["window-restore-symbolic", "window-restore"]),
    ("dropbox", &["dropbox-symbolic", "dropbox", "folder-dropbox", "folder-cloud-symbolic", "weather-overcast-symbolic"]),
    ("google-drive", &["google-drive-symbolic", "google-drive", "folder-gdrive", "folder-cloud-symbolic", "weather-overcast-symbolic"]),
    ("onedrive", &["onedrive-symbolic", "onedrive", "folder-onedrive", "folder-cloud-symbolic", "weather-overcast-symbolic"]),
    ("offline", &["folder-download-symbolic", "download-symbolic", "go-down-symbolic", "go-down"]),
    ("cloud-error", &["dialog-warning-symbolic", "emblem-important-symbolic", "messagebox_warning-symbolic", "dialog-error-symbolic"]),
    ("pause", &["media-playback-pause-symbolic", "media-playback-pause"]),
    ("replay", &["media-playlist-repeat-symbolic", "media-playlist-repeat", "view-refresh-symbolic", "view-refresh"]),
    ("volume-high", &["audio-volume-high-symbolic", "audio-volume-high"]),
    ("volume-low", &["audio-volume-low-symbolic", "audio-volume-low"]),
    ("volume-muted", &["audio-volume-muted-symbolic", "audio-volume-muted"]),
    ("cloud", &["folder-cloud-symbolic", "weather-overcast-symbolic", "folder-cloud"]),
    ("network", &["network-workgroup-symbolic", "folder-network-symbolic", "network-workgroup", "folder-remote"]),
    ("refresh", &["view-refresh-symbolic", "view-refresh"]),
    ("sort", &["view-sort-symbolic", "view-sort"]),
    ("saved-search", &["folder-saved-search", "edit-find"]),
    ("tray", &["mail-folder-inbox", "folder-stash"]),
    ("drive-root", &["drive-harddisk-root", "drive-harddisk"]),
    ("sd-card", &["media-flash-sd-mmc", "drive-removable-media"]),
    ("phone", &["phone-symbolic", "phone", "smartphone", "phone-apple-iphone"]),
    ("tablet", &["tablet-symbolic", "tablet", "input-tablet", "phone"]),
    ("laptop", &["computer-laptop-symbolic", "computer-laptop", "computer-symbolic", "computer"]),
    ("wallpaper", &["preferences-desktop-wallpaper-symbolic", "preferences-desktop-wallpaper", "viewimage", "image-x-generic-symbolic"]),
    ("lock-screen", &["system-lock-screen-symbolic", "system-lock-screen", "lock"]),
    ("kdeconnect", &["kdeconnect-symbolic", "kdeconnect", "document-send-symbolic", "document-send"]),
    ("server", &["network-server", "network-workgroup"]),
    ("details", &["documentinfo-symbolic", "info-outline-symbolic", "dialog-information-symbolic", "documentinfo", "dialog-information"]),
    ("view-icons", &["view-list-icons-symbolic", "view-app-grid-symbolic", "view-grid-symbolic", "view-list-icons"]),
    ("view-list", &["view-list-details-symbolic", "view-list-symbolic", "view-list-details"]),
    ("more", &["overflow-menu-symbolic", "view-more-symbolic", "view-more-horizontal-symbolic", "overflow-menu"]),
    ("add", &["list-add-symbolic", "list-add"]),
    ("document-open", &["document-open-symbolic", "document-open"]),
    ("open-with", &["system-run-symbolic", "system-run", "document-open-symbolic"]),
    ("open-folder", &["document-open-folder-symbolic", "document-open-folder", "folder-open-symbolic", "folder-open"]),
    ("preview", &["view-preview-symbolic", "view-preview", "view-reveal-symbolic"]),
    ("move", &["go-jump-symbolic", "go-jump", "edit-cut-symbolic"]),
    ("edit-rename", &["edit-rename-symbolic", "edit-rename", "document-edit-symbolic"]),
    ("compress", &["archive-insert-symbolic", "archive-insert", "package-x-generic-symbolic"]),
    ("browse-archive", &["view-list-tree-symbolic", "view-list-tree", "document-open-folder-symbolic"]),
    ("extract", &["archive-extract-symbolic", "archive-extract", "document-export-symbolic"]),
    ("copy-path", &["edit-copy-path-symbolic", "edit-copy-path", "edit-copy-symbolic", "edit-copy"]),
    ("edit-path", &["edit-entry-symbolic", "edit-entry", "document-edit-symbolic", "document-edit"]),
    ("unfavorite", &["bookmark-remove-symbolic", "bookmark-remove", "bookmark-new-symbolic"]),
    ("properties", &["document-properties-symbolic", "document-properties"]),
    ("hidden", &["view-hidden-symbolic", "view-hidden", "view-reveal-symbolic"]),
    ("select-all", &["edit-select-all-symbolic", "edit-select-all"]),
    ("undo", &["edit-undo-symbolic", "edit-undo"]),
    ("recent", &["document-open-recent-symbolic", "document-open-recent", "view-history-symbolic"]),
    ("zoom-in", &["zoom-in-symbolic", "zoom-in"]),
    ("zoom-out", &["zoom-out-symbolic", "zoom-out"]),
    ("pin", &["window-pin-symbolic", "pin-symbolic", "window-pin", "pin"]),
    ("keyboard", &["input-keyboard-symbolic", "input-keyboard", "preferences-desktop-keyboard-symbolic"]),
    ("mouse", &["input-mouse-symbolic", "input-mouse", "preferences-desktop-mouse"]),
];

/// Folder emblem keys from `places` and their theme icon names.
const PLACE_FOLDERS: &[(&str, &[&str])] = &[
    ("home", &["user-home"]),
    ("desktop", &["user-desktop"]),
    ("documents", &["folder-documents"]),
    ("downloads", &["folder-download"]),
    ("pictures", &["folder-pictures"]),
    ("music", &["folder-music"]),
    ("videos", &["folder-videos"]),
    ("code", &["folder-development"]),
    ("drive", &["drive-harddisk"]),
    ("trash", &["user-trash"]),
    ("recent", &["folder-recent", "document-open-recent"]),
];

/// Pixel size line icons are looked up at.
const LINE_PX: u32 = 16;

// Desktop-wide accent from the most recent KDE scheme scan.
const NO_ACCENT: u32 = u32::MAX;
static FOLDER_ACCENT: AtomicU32 = AtomicU32::new(NO_ACCENT);

pub fn set_folder_accent(accent: Option<u32>) {
    FOLDER_ACCENT.store(accent.unwrap_or(NO_ACCENT), Ordering::Relaxed);
}

/// Line icons named by extensions, read by `named_icon`.
static NAMED: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

struct Icons {
    themes: IconThemes,
    /// Line icon key to SVG bytes, for the icons the theme has.
    line: HashMap<&'static str, Vec<u8>>,
}

impl Icons {
    /// The desktop's icons. Blocks until they are read, which
    /// `Assets::system` starts.
    fn system() -> &'static Self {
        static ICONS: OnceLock<Icons> = OnceLock::new();
        ICONS.get_or_init(Self::read)
    }

    fn read() -> Self {
        let themes = IconThemes::system();
        let mut line = HashMap::new();
        for (key, names) in LINE_ICONS {
            let bytes = themes
                .find(names, LINE_PX, true)
                .and_then(|path| std::fs::read(path).ok());
            if let Some(bytes) = bytes {
                line.insert(*key, bytes);
            }
        }
        Self { themes, line }
    }
}

pub struct Assets;

impl Assets {
    /// Starts reading the icons. The first frame waits for the line icons if
    /// needed, and the themes they didn't need are listed after them.
    pub fn system() -> Self {
        std::thread::spawn(|| Icons::system().themes.list_all());
        Self
    }
}

/// Path of a line icon for `gpui::svg().path(..)`.
pub fn icon(name: &str) -> SharedString {
    debug_assert!(LINE_ICONS.iter().any(|(n, _)| *n == name), "{name}");
    format!("icons/{name}.svg").into()
}

/// Blocking: reads the theme's one-color icon for `name`, as a service menu's
/// `Icon=` gives it, and returns its path for `gpui::svg()`. Takes `name`'s
/// `-symbolic` form, or `name` itself only from an actions folder, since
/// other icons are in color.
pub fn named_icon(name: &str) -> Option<SharedString> {
    if name.is_empty() || name.contains(['/', ',']) {
        return None;
    }
    let themes = &Icons::system().themes;
    let symbolic = format!("{name}-symbolic");
    let file = themes.find(&[&symbolic], LINE_PX, true).or_else(|| {
        let file = themes.find(&[name], LINE_PX, true)?;
        file.components()
            .any(|c| c.as_os_str() == "actions")
            .then_some(file)
    })?;
    let bytes = std::fs::read(file).ok()?;
    let mut named = NAMED.lock().ok()?;
    named
        .get_or_insert_with(HashMap::new)
        .insert(name.to_owned(), bytes);
    Some(format!("icons/named/{name}.svg").into())
}

/// A desktop entry's full-color icon, loaded on the image worker.
pub fn application_art(name: &str) -> SharedString {
    if name.starts_with('/') {
        return name.to_owned().into();
    }
    // Search inherited themes for the app before using a generic icon.
    let known = !name.is_empty()
        && !name.contains(['/', ','])
        && Icons::system().themes.find(&[name], 32, false).is_some();
    let icon = if known {
        name
    } else {
        "application-x-executable"
    };
    theme_path(32, &[icon], None)
}

/// The theme's folder icon, or its icon for a known place.
pub fn folder_art(emblem: Option<&str>, px: u32) -> SharedString {
    let place = emblem.and_then(|e| PLACE_FOLDERS.iter().find(|(k, _)| *k == e));
    let mut names: Vec<&str> = place.map_or(&[][..], |(_, n)| *n).to_vec();
    names.push("folder");
    let accent = FOLDER_ACCENT.load(Ordering::Relaxed);
    theme_path(px, &names, (accent != NO_ACCENT).then_some(accent))
}

/// The theme's mimetype icon for a file type, falling back to generic ones.
pub fn file_art(ty: &FileType, px: u32) -> SharedString {
    let media = ty.icon.split('-').next().unwrap_or_default();
    let generic = format!("{media}-x-generic");
    theme_path(px, &[ty.icon, &generic, "text-x-generic", "unknown"], None)
}

/// How many lengths a ring's arc has. Each one drawn stays in GPUI's atlas.
const RING_STEPS: f32 = 180.;

/// A 28 px ring for `gpui::svg()`, drawn clockwise from the top for `share`,
/// from 0 to 1, of its circle.
pub fn ring(share: f32) -> SharedString {
    let steps = (share.clamp(0., 1.) * RING_STEPS).round().max(1.);
    format!("ring/{steps}").into()
}

fn ring_svg(steps: f32) -> String {
    const R: f32 = 12.5;
    let share = steps / RING_STEPS;
    let shape = if share >= 1. {
        format!(r#"<circle cx="14" cy="14" r="{R}""#)
    } else {
        let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
        let (x, y) = (14. + R * sin, 14. - R * cos);
        let large = u8::from(share > 0.5);
        format!(r#"<path d="M14 1.5A{R} {R} 0 {large} 1 {x:.2} {y:.2}""#)
    };
    let stroke = r##"fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"/>"##;
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 28">{shape} {stroke}</svg>"#)
}

fn theme_path(px: u32, names: &[&str], accent: Option<u32>) -> SharedString {
    let names = names.join(",");
    match accent {
        Some(accent) => format!("theme/{px}/{accent:06x}/{names}").into(),
        None => format!("theme/{px}/{names}").into(),
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(key) = path
            .strip_prefix("icons/")
            .and_then(|p| p.strip_suffix(".svg"))
        {
            if let Some(name) = key.strip_prefix("named/") {
                let named = NAMED.lock().ok();
                let bytes = named.as_ref().and_then(|n| n.as_ref()?.get(name).cloned());
                return Ok(bytes.map(Cow::Owned));
            }
            let bytes = Icons::system().line.get(key);
            return Ok(bytes.map(|b| Cow::Borrowed(b.as_slice())));
        }
        if let Some(steps) = path.strip_prefix("ring/") {
            return Ok(Some(Cow::Owned(ring_svg(steps.parse()?).into_bytes())));
        }
        let Some((px, names)) = path.strip_prefix("theme/").and_then(|p| p.split_once('/')) else {
            return Ok(None);
        };
        // Background-executor call from `img()`, so blocking here is fine.
        let (accent, names) = names
            .split_once('/')
            .map_or((None, names), |(accent, names)| (Some(accent), names));
        let names: Vec<&str> = names.split(',').collect();
        let Some(file) = Icons::system().themes.find(&names, px.parse()?, false) else {
            return Ok(None);
        };
        let Ok(mut bytes) = std::fs::read(&file) else {
            return Ok(None);
        };
        if let Some(accent) = accent.filter(|accent| {
            accent.len() == 6 && accent.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            if file.extension().is_some_and(|ext| ext == "svg") {
                accent::rewrite(&mut bytes, accent);
            }
        }
        Ok(Some(Cow::Owned(bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(LINE_ICONS
            .iter()
            .map(|(name, _)| *name)
            .map(|name| format!("icons/{name}.svg"))
            .filter(|p| p.starts_with(path))
            .map(Into::into)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::kind::file_type;

    #[test]
    fn asset_paths_carry_theme_names() {
        assert_eq!(folder_art(None, 96), "theme/96/folder");
        assert_eq!(
            folder_art(Some("pictures"), 24),
            "theme/24/folder-pictures,folder"
        );
        assert_eq!(
            file_art(&file_type("a.png"), 96),
            "theme/96/image-png,image-x-generic,text-x-generic,unknown"
        );
    }

    #[test]
    fn folder_image_keys_include_the_accent() {
        let path = |accent| theme_path(96, &["folder"], accent);
        assert_eq!(path(Some(0x9b6bd6)), "theme/96/9b6bd6/folder");
        assert_eq!(path(Some(0x3daee9)), "theme/96/3daee9/folder");
        assert_eq!(path(None), "theme/96/folder");
    }

    #[test]
    fn a_ring_runs_clockwise_from_the_top_for_its_share() {
        let drawn = |share| {
            let svg = Assets.load(&ring(share)).unwrap().unwrap();
            String::from_utf8(svg.into_owned()).unwrap()
        };
        assert!(drawn(0.25).contains("M14 1.5A12.5 12.5 0 0 1 26.50 14.00"));
        assert!(drawn(0.5).contains("M14 1.5A12.5 12.5 0 0 1 14.00 26.50"));
        assert!(drawn(0.75).contains("M14 1.5A12.5 12.5 0 1 1 1.50 14.00"));
        // An arc that ends where it starts draws nothing, so a full one is a circle.
        assert!(drawn(1.).contains("<circle"));
        assert!(drawn(0.999).contains("<circle"));
        assert_eq!(drawn(0.001), drawn(1. / 180.));
    }

    /// Needs an installed icon theme; checks the window controls resolve.
    #[test]
    #[ignore]
    fn system_theme_has_window_controls() {
        let assets = Assets::system();
        for key in [
            "minimize",
            "maximize",
            "unmaximize",
            "close",
            "back",
            "folder",
        ] {
            assert!(assets.load(&icon(key)).unwrap().is_some(), "{key}");
        }
        let folder = assets.load(&folder_art(None, 96)).unwrap();
        assert!(folder.is_some_and(|b| !b.is_empty()));
    }
}
