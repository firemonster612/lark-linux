//! Every key binding in one table, read at startup and again whenever the
//! user changes a shortcut in Settings. Add a binding here, not with
//! `cx.bind_keys` elsewhere.
//!
//! A command is a shortcut id. One id may bind in several contexts, such as
//! Enter in the files and in the preview, and each row keeps its own default
//! keys. When the user picks keys for an id, every row of it takes them.
//! Settings saves only those changes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};

use gpui::{Action, App, KeyBinding, Keystroke, SharedString};

use super::actions::{
    CopySelection, CutSelection, DeletePermanently, DropTray, EditLocation, HoldSelection,
    MoveToTrash, NewFolder, Paste, Redo, Rename, Undo,
};
use super::menu::{
    CopyToOther, MenuChoose, MenuClose, MenuDown, MenuEnd, MenuHome, MenuLeft, MenuRight, MenuUp,
    MoveToOther, OpenMenu, OpenProperties,
};
use super::panes::{
    CloseTab, NewTab, NextTab, OpenBeside, PreviousTab, ReopenClosedTab, SelectDesk, ToggleSplit,
};
use super::preferences::{
    PrefsActivate, PrefsClose, PrefsDown, PrefsEnd, PrefsHome, PrefsLeft, PrefsNextArea,
    PrefsPreviousArea, PrefsRight, PrefsUp,
};
use super::preview::photo::{
    BringForward, DeleteMark, DuplicateMark, RedoMark, SaveCopy, SendBackward, UndoMark,
};
use super::regions::{NextControl, NextRegion, PreviousControl, PreviousRegion};
use super::settings::{
    OpenPreferences, TagIdeas, TagPersonal, TagPortfolio, TagPrint, TagUrgent, TagWork,
    ToggleFavorite, ToggleTheme,
};
use super::*;

/// Where a binding applies. Keys clash only within one area: the menus,
/// Settings and photo markup sit over the window and deliberately reuse its
/// keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Area {
    Window,
    Menu,
    Settings,
    Photo,
}

impl Area {
    pub const ALL: [Area; 4] = [Area::Window, Area::Menu, Area::Settings, Area::Photo];

    pub fn name(self) -> &'static str {
        match self {
            Area::Window => "Window and files",
            Area::Menu => "Menus",
            Area::Settings => "Settings",
            Area::Photo => "Photo markup",
        }
    }
}

pub(super) struct Row {
    pub id: &'static str,
    pub label: &'static str,
    pub keys: &'static [&'static str],
    context: &'static str,
    pub area: Area,
    action: fn() -> Box<dyn Action>,
}

const BROWSER: &str = "Browser && !TextInput";
/// A text field inside the files, such as rename, owns these keys.
const FILES: &str = "Files && !TextInput";
const FILES_NO_SORT: &str = "Files && !TextInput && !Sort";
const PREVIEW: &str = "Preview && !TextInput";
const MENU: &str = "Menu";
const PREFS: &str = "Preferences";
/// Keys the Shortcuts filter needs while typing.
const PREFS_KEYS: &str = "Preferences && !TextInput";
const PHOTO: &str = "Photo && !TextInput";

macro_rules! rows {
    ($($id:literal, $label:literal, [$($key:literal),*], $context:expr, $area:ident, $action:expr;)*) => {
        &[$(Row {
            id: $id,
            label: $label,
            keys: &[$($key),*],
            context: $context,
            area: Area::$area,
            action: || Box::new($action),
        }),*]
    };
}

/// The bindings, in the order Settings lists them. Rows of one id share its
/// label.
#[rustfmt::skip]
pub(super) const ROWS: &[Row] = rows![
    "open", "Open", ["enter"], PREVIEW, Window, Open;
    "open", "Open", ["enter"], FILES, Window, Open;
    "open-beside", "Open beside", ["ctrl-enter"], FILES, Window, OpenBeside;
    "go-back", "Back", ["alt-left"], BROWSER, Window, GoBack;
    "go-back", "Back", ["backspace"], FILES, Window, GoBack;
    "go-forward", "Forward", ["alt-right"], BROWSER, Window, GoForward;
    "go-up", "Parent folder", ["alt-up"], BROWSER, Window, GoUp;
    "edit-location", "Edit path", ["ctrl-l"], "Browser", Window, EditLocation;
    "reload", "Reload", ["f5", "ctrl-r"], BROWSER, Window, Reload;
    "find", "Find", ["ctrl-f"], BROWSER, Window, Find;
    "find-files", "Find files with more options", ["ctrl-shift-f"], BROWSER, Window, FindFiles;
    "new-folder", "New folder", ["ctrl-shift-n"], BROWSER, Window, NewFolder;
    "rename", "Rename", ["f2"], FILES_NO_SORT, Window, Rename;
    "copy", "Copy", ["ctrl-c"], FILES_NO_SORT, Window, CopySelection;
    "copy", "Copy", ["ctrl-c"], "BodyText", Window, CopySelection;
    "cut", "Cut", ["ctrl-x"], FILES_NO_SORT, Window, CutSelection;
    "paste", "Paste", ["ctrl-v"], FILES_NO_SORT, Window, Paste;
    "trash", "Move to Trash", ["delete"], PREVIEW, Window, MoveToTrash;
    "trash", "Move to Trash", ["delete"], FILES_NO_SORT, Window, MoveToTrash;
    "delete-permanently", "Delete permanently", ["shift-delete"], FILES_NO_SORT, Window, DeletePermanently;
    "undo", "Undo", ["ctrl-z"], PREVIEW, Window, Undo;
    "undo", "Undo", ["ctrl-z"], BROWSER, Window, Undo;
    "redo", "Redo", ["ctrl-shift-z", "ctrl-y"], PREVIEW, Window, Redo;
    "redo", "Redo", ["ctrl-shift-z", "ctrl-y"], BROWSER, Window, Redo;
    "copy-to-other", "Copy to other tile", ["ctrl-alt-c"], FILES_NO_SORT, Window, CopyToOther;
    "move-to-other", "Move to other tile", ["ctrl-shift-x"], FILES_NO_SORT, Window, MoveToOther;
    "hold", "Hold in tray", ["ctrl-shift-c"], BROWSER, Window, HoldSelection;
    "drop-tray", "Drop tray here", ["ctrl-shift-v"], BROWSER, Window, DropTray;
    "select-all", "Select all", ["ctrl-a"], FILES, Window, SelectAll;
    "select-all", "Select all", ["ctrl-a"], "BodyText", Window, SelectAll;
    "open-menu", "Open menu", ["shift-f10", "menu"], FILES_NO_SORT, Window, OpenMenu;
    "properties", "Properties", ["alt-enter"], FILES, Window, OpenProperties;
    "preview", "Preview", ["space"], PREVIEW, Window, TogglePreview;
    "preview", "Preview", ["space"], FILES, Window, TogglePreview;
    "details", "Details", ["ctrl-i"], BROWSER, Window, ToggleInspector;
    "dismiss", "Close or clear", ["escape"], PREVIEW, Window, Dismiss;
    "dismiss", "Close or clear", ["escape"], "Details", Window, Dismiss;
    "dismiss", "Close or clear", ["escape"], FILES, Window, Dismiss;
    "view-icons", "Icon view", ["ctrl-1"], BROWSER, Window, ViewIcons;
    "view-list", "List view", ["ctrl-2"], BROWSER, Window, ViewList;
    "view-columns", "Column view", ["ctrl-3"], BROWSER, Window, ViewColumns;
    "toggle-hidden", "Show hidden files", ["ctrl-h"], BROWSER, Window, ToggleHidden;
    "new-desk", "New desk", ["ctrl-t"], BROWSER, Window, NewTab;
    "close-desk", "Close desk", ["ctrl-w"], BROWSER, Window, CloseTab;
    "reopen-desk", "Reopen closed desk", ["ctrl-shift-t"], BROWSER, Window, ReopenClosedTab;
    "next-desk", "Next desk", ["ctrl-tab", "ctrl-pagedown"], BROWSER, Window, NextTab;
    "previous-desk", "Previous desk", ["ctrl-shift-tab", "ctrl-pageup"], BROWSER, Window, PreviousTab;
    "desk-1", "Go to desk 1", ["alt-1"], BROWSER, Window, SelectDesk(1);
    "desk-2", "Go to desk 2", ["alt-2"], BROWSER, Window, SelectDesk(2);
    "desk-3", "Go to desk 3", ["alt-3"], BROWSER, Window, SelectDesk(3);
    "desk-4", "Go to desk 4", ["alt-4"], BROWSER, Window, SelectDesk(4);
    "desk-5", "Go to desk 5", ["alt-5"], BROWSER, Window, SelectDesk(5);
    "desk-6", "Go to desk 6", ["alt-6"], BROWSER, Window, SelectDesk(6);
    "desk-7", "Go to desk 7", ["alt-7"], BROWSER, Window, SelectDesk(7);
    "desk-8", "Go to desk 8", ["alt-8"], BROWSER, Window, SelectDesk(8);
    "last-desk", "Go to last desk", ["alt-9"], BROWSER, Window, SelectDesk(9);
    "split", "Second folder tile", ["f3"], BROWSER, Window, ToggleSplit;
    "next-region", "Next region", ["f6"], "Preview", Window, NextRegion;
    "next-region", "Next region", ["f6"], "Browser", Window, NextRegion;
    "previous-region", "Previous region", ["shift-f6"], "Preview", Window, PreviousRegion;
    "previous-region", "Previous region", ["shift-f6"], "Browser", Window, PreviousRegion;
    "next-control", "Next control", ["tab"], "Preview", Window, NextControl;
    "next-control", "Next control", ["tab"], "Browser", Window, NextControl;
    "previous-control", "Previous control", ["shift-tab"], "Preview", Window, PreviousControl;
    "previous-control", "Previous control", ["shift-tab"], "Browser", Window, PreviousControl;
    "move-up", "Up", ["up"], PREVIEW, Window, MoveUp;
    "move-up", "Up", ["up"], FILES, Window, MoveUp;
    "move-down", "Down", ["down"], PREVIEW, Window, MoveDown;
    "move-down", "Down", ["down"], FILES, Window, MoveDown;
    "move-left", "Left", ["left"], PREVIEW, Window, MoveLeft;
    "move-left", "Left", ["left"], FILES, Window, MoveLeft;
    "move-right", "Right", ["right"], PREVIEW, Window, MoveRight;
    "move-right", "Right", ["right"], FILES, Window, MoveRight;
    "extend-up", "Extend selection up", ["shift-up"], FILES, Window, ExtendUp;
    "extend-up", "Extend selection up", ["shift-up"], PHOTO, Photo, ExtendUp;
    "extend-down", "Extend selection down", ["shift-down"], FILES, Window, ExtendDown;
    "extend-down", "Extend selection down", ["shift-down"], PHOTO, Photo, ExtendDown;
    "extend-left", "Extend selection left", ["shift-left"], FILES, Window, ExtendLeft;
    "extend-left", "Extend selection left", ["shift-left"], PHOTO, Photo, ExtendLeft;
    "extend-right", "Extend selection right", ["shift-right"], FILES, Window, ExtendRight;
    "extend-right", "Extend selection right", ["shift-right"], PHOTO, Photo, ExtendRight;
    "move-home", "First item", ["home"], FILES, Window, MoveHome;
    "move-end", "Last item", ["end"], FILES, Window, MoveEnd;
    "page-up", "Page up", ["pageup"], PREVIEW, Window, PageUp;
    "page-up", "Page up", ["pageup"], FILES, Window, PageUp;
    "page-down", "Page down", ["pagedown"], PREVIEW, Window, PageDown;
    "page-down", "Page down", ["pagedown"], FILES, Window, PageDown;
    "favorite", "Add to favorites", ["ctrl-d"], BROWSER, Window, ToggleFavorite;
    "tag-urgent", "Tag Urgent", ["ctrl-alt-1"], FILES_NO_SORT, Window, TagUrgent;
    "tag-print", "Tag Print", ["ctrl-alt-2"], FILES_NO_SORT, Window, TagPrint;
    "tag-ideas", "Tag Ideas", ["ctrl-alt-3"], FILES_NO_SORT, Window, TagIdeas;
    "tag-portfolio", "Tag Portfolio", ["ctrl-alt-4"], FILES_NO_SORT, Window, TagPortfolio;
    "tag-work", "Tag Work", ["ctrl-alt-5"], FILES_NO_SORT, Window, TagWork;
    "tag-personal", "Tag Personal", ["ctrl-alt-6"], FILES_NO_SORT, Window, TagPersonal;
    "theme", "Switch light and dark", ["ctrl-shift-l"], BROWSER, Window, ToggleTheme;
    "settings", "Settings", ["ctrl-,"], BROWSER, Window, OpenPreferences;
    "quit", "Quit", ["ctrl-q"], "Preview", Window, Quit;
    "quit", "Quit", ["ctrl-q"], "Browser", Window, Quit;
    "menu-up", "Previous item", ["up"], MENU, Menu, MenuUp;
    "menu-down", "Next item", ["down"], MENU, Menu, MenuDown;
    "menu-left", "Back to parent menu", ["left"], MENU, Menu, MenuLeft;
    "menu-right", "Open submenu", ["right"], MENU, Menu, MenuRight;
    "menu-home", "First item", ["home"], MENU, Menu, MenuHome;
    "menu-end", "Last item", ["end"], MENU, Menu, MenuEnd;
    "menu-choose", "Choose", ["enter", "space"], MENU, Menu, MenuChoose;
    "menu-close", "Close menu", ["escape", "tab", "shift-tab"], MENU, Menu, MenuClose;
    "prefs-up", "Previous setting", ["up"], PREFS, Settings, PrefsUp;
    "prefs-down", "Next setting", ["down"], PREFS, Settings, PrefsDown;
    "prefs-left", "Decrease or back to sections", ["left"], PREFS_KEYS, Settings, PrefsLeft;
    "prefs-right", "Increase or into a section", ["right"], PREFS_KEYS, Settings, PrefsRight;
    "prefs-home", "First setting", ["home"], PREFS_KEYS, Settings, PrefsHome;
    "prefs-end", "Last setting", ["end"], PREFS_KEYS, Settings, PrefsEnd;
    "prefs-switch", "Sections, settings or buttons", ["tab"], PREFS, Settings, PrefsNextArea;
    "prefs-switch-back", "Sections, settings or buttons, backward", ["shift-tab"], PREFS, Settings, PrefsPreviousArea;
    "prefs-activate", "Change setting", ["enter", "space"], PREFS_KEYS, Settings, PrefsActivate;
    "prefs-close", "Close Settings", ["escape", "ctrl-,"], PREFS, Settings, PrefsClose;
    "undo-mark", "Undo mark", ["ctrl-z"], PHOTO, Photo, UndoMark;
    "redo-mark", "Redo mark", ["ctrl-shift-z", "ctrl-y"], PHOTO, Photo, RedoMark;
    "delete-mark", "Delete mark", ["delete", "backspace"], PHOTO, Photo, DeleteMark;
    "duplicate-mark", "Duplicate mark", ["ctrl-d"], PHOTO, Photo, DuplicateMark;
    "bring-forward", "Bring forward", ["ctrl-]"], PHOTO, Photo, BringForward;
    "send-backward", "Send backward", ["ctrl-["], PHOTO, Photo, SendBackward;
    "save-copy", "Save copy", ["ctrl-s"], PHOTO, Photo, SaveCopy;
];

/// A command as Settings lists it: one per id.
pub(super) struct Command {
    pub id: &'static str,
    pub label: &'static str,
    pub area: Area,
    /// Every row's default keys, each once.
    pub defaults: Vec<&'static str>,
}

/// One entry per id, in table order.
pub(super) fn commands() -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    for row in ROWS {
        match out.iter_mut().find(|c| c.id == row.id) {
            Some(c) => {
                for key in row.keys {
                    if !c.defaults.contains(key) {
                        c.defaults.push(key);
                    }
                }
            }
            None => out.push(Command {
                id: row.id,
                label: row.label,
                area: row.area,
                defaults: row.keys.to_vec(),
            }),
        }
    }
    out
}

/// The default keys of `id`, each once.
pub(super) fn defaults(id: &str) -> Vec<&'static str> {
    let mut keys = Vec::new();
    for key in ROWS.iter().filter(|r| r.id == id).flat_map(|r| r.keys) {
        if !keys.contains(key) {
            keys.push(*key);
        }
    }
    keys
}

/// The keys `id` is bound to with `changes`, the user's rebound shortcuts.
pub(super) fn keys_of(id: &str, changes: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    match changes.get(id) {
        Some(keys) => keys.clone(),
        None => defaults(id).into_iter().map(String::from).collect(),
    }
}

/// Normalizes a keystroke the way GPUI writes it, or `None` when it isn't
/// one, so "Ctrl-Shift-N" and "ctrl-shift-n" compare equal.
pub(super) fn parse(keys: &str) -> Option<String> {
    let stroke = Keystroke::parse(keys).ok()?;
    let plain_modifier = matches!(
        stroke.key.as_str(),
        "shift" | "control" | "alt" | "platform" | "function"
    );
    let usable = !plain_modifier && !stroke.key.is_empty() && !keys.contains(' ');
    usable.then(|| stroke.unparse())
}

/// The command other than `id` that already uses `keys` where `id` applies.
pub(super) fn clash(
    id: &str,
    keys: &str,
    changes: &BTreeMap<String, Vec<String>>,
) -> Option<&'static Row> {
    let areas: Vec<Area> = ROWS.iter().filter(|r| r.id == id).map(|r| r.area).collect();
    ROWS.iter().find(|row| {
        row.id != id
            && areas.contains(&row.area)
            && keys_of(row.id, changes).iter().any(|k| k == keys)
    })
}

/// Every binding with `changes` applied, ready for `cx.bind_keys`.
fn bindings(changes: &BTreeMap<String, Vec<String>>) -> Vec<KeyBinding> {
    let mut out = Vec::new();
    for row in ROWS {
        let keys: Vec<String> = match changes.get(row.id) {
            Some(keys) => keys.clone(),
            None => row.keys.iter().map(|k| k.to_string()).collect(),
        };
        let context = gpui::KeyBindingContextPredicate::parse(row.context)
            .ok()
            .map(std::rc::Rc::new);
        for key in keys {
            let loaded = KeyBinding::load(
                &key,
                (row.action)(),
                context.clone(),
                false,
                None,
                &gpui::DummyKeyboardMapper,
            );
            if let Ok(binding) = loaded {
                out.push(binding);
            }
        }
    }
    out
}

/// Replaces every key binding with the table and the user's `changes`.
pub(super) fn apply(changes: &BTreeMap<String, Vec<String>>, cx: &mut App) {
    cx.clear_key_bindings();
    cx.bind_keys(
        bindings(changes)
            .into_iter()
            .chain(preview::photo::guards()),
    );
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let shown = shown.get_or_insert_with(HashMap::new);
    shown.clear();
    for command in commands().into_iter().filter(|c| c.area == Area::Window) {
        let default = display(command.defaults[0]);
        let now = keys_of(command.id, changes);
        shown.insert(default, now.first().map(|k| display(k)).unwrap_or_default());
    }
}

/// Menu rows and the field's commands name keys by their defaults, as
/// "Ctrl+Shift+N". Maps each default to the keys now bound.
static SHOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// The keys now bound to the window command whose default keys read
/// `default`, such as "Ctrl+Shift+N"; `default` itself for keys the table
/// doesn't know.
pub(super) fn shown(default: &str) -> SharedString {
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let now = shown.as_ref().and_then(|map| map.get(default));
    SharedString::from(now.map_or(default, String::as_str).to_owned())
}

/// Keys as people read them: "ctrl-shift-n" is "Ctrl+Shift+N".
pub(super) fn display(keys: &str) -> String {
    let Ok(stroke) = Keystroke::parse(keys) else {
        return keys.to_owned();
    };
    let m = stroke.modifiers;
    let mut parts: Vec<String> = [
        (m.control, "Ctrl"),
        (m.alt, "Alt"),
        (m.shift, "Shift"),
        (m.platform, "Super"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| name.to_string())
    .collect();
    let key = match stroke.key.as_str() {
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        "escape" => "Esc".into(),
        key if key.chars().count() == 1 => key.to_uppercase(),
        key => {
            let mut chars = key.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    };
    parts.push(key);
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(pairs: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(id, keys)| (id.to_string(), keys.iter().map(|k| k.to_string()).collect()))
            .collect()
    }

    #[test]
    fn every_default_parses_and_rows_of_an_id_agree() {
        for row in ROWS {
            for key in row.keys {
                assert_eq!(
                    parse(key).as_deref(),
                    Some(*key),
                    "{key} is written as GPUI writes it"
                );
            }
            assert!(
                gpui::KeyBindingContextPredicate::parse(row.context).is_ok(),
                "{}",
                row.context
            );
            let first = ROWS.iter().find(|r| r.id == row.id).unwrap();
            assert_eq!(first.label, row.label, "{}", row.id);
        }
        let count: usize = ROWS.iter().map(|r| r.keys.len()).sum();
        assert_eq!(bindings(&BTreeMap::new()).len(), count);
    }

    #[test]
    fn defaults_never_clash() {
        let none = BTreeMap::new();
        for command in commands() {
            for key in &command.defaults {
                let other = clash(command.id, key, &none).map(|r| r.id);
                assert_eq!(other, None, "{} {key}", command.id);
            }
        }
    }

    #[test]
    fn parsing_normalizes_and_rejects() {
        assert_eq!(parse("Ctrl-Shift-N").as_deref(), Some("ctrl-shift-n"));
        assert_eq!(parse("alt-ctrl-n").as_deref(), Some("ctrl-alt-n"));
        assert_eq!(parse("shift"), None, "a modifier alone");
        assert_eq!(parse("ctrl-k ctrl-c"), None, "no chords");
        assert_eq!(parse("ctrl-"), None);
        assert_eq!(display("ctrl-shift-n"), "Ctrl+Shift+N");
        assert_eq!(display("ctrl-,"), "Ctrl+,");
        assert_eq!(display("pagedown"), "Page Down");
        assert_eq!(display("f5"), "F5");
    }

    #[test]
    fn clashes_name_the_command_and_respect_areas() {
        let none = BTreeMap::new();
        assert_eq!(
            clash("new-folder", "ctrl-t", &none).map(|r| r.label),
            Some("New desk")
        );
        assert!(clash("new-folder", "ctrl-alt-n", &none).is_none());
        assert!(clash("undo-mark", "ctrl-d", &none).map(|r| r.id) == Some("duplicate-mark"));
        assert!(
            clash("new-folder", "ctrl-s", &none).is_none(),
            "photo keys sit apart"
        );
        // A key the user took away from New desk no longer clashes.
        let moved = changes(&[("new-desk", &["ctrl-alt-t"])]);
        assert!(clash("new-folder", "ctrl-t", &moved).is_none());
        assert_eq!(
            clash("new-folder", "ctrl-alt-t", &moved).map(|r| r.id),
            Some("new-desk")
        );
    }

    #[test]
    fn changes_replace_every_row_of_an_id_and_reset_restores_defaults() {
        let changed = changes(&[("go-back", &["ctrl-b"]), ("reload", &[])]);
        assert_eq!(keys_of("go-back", &changed), ["ctrl-b"]);
        assert_eq!(keys_of("go-forward", &changed), ["alt-right"]);
        assert_eq!(defaults("go-back"), ["alt-left", "backspace"]);
        let all = bindings(&changed);
        let defaults_count: usize = ROWS.iter().map(|r| r.keys.len()).sum();
        // Back binds Ctrl+B in both its rows, and Reload loses both keys.
        assert_eq!(all.len(), defaults_count - 2);

        let mut settings = crate::browse::settings::Settings::default();
        settings.set_shortcut("go-back", vec!["ctrl-b".into()], &defaults("go-back"));
        settings.set_shortcut("reload", vec![], &defaults("reload"));
        assert_eq!(settings.shortcuts(), &changed);
        settings.set_shortcut(
            "go-back",
            defaults("go-back").iter().map(|k| k.to_string()).collect(),
            &defaults("go-back"),
        );
        assert_eq!(settings.shortcuts().len(), 1, "a row reset to its defaults");
        settings.reset_shortcuts();
        assert!(settings.shortcuts().is_empty());
    }
}
