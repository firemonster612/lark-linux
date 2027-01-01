//! The line icon each command shows, shared by the menus and the field so a
//! command has one icon everywhere. Each value is a key of `LINE_ICONS` in
//! `src/assets.rs`, which names the theme icons tried for it.

pub const OPEN: &str = "document-open";
pub const OPEN_WITH: &str = "open-with";
pub const OPEN_BESIDE: &str = "split";
pub const NEW_DESK: &str = "new-tab";
pub const REOPEN_DESK: &str = "restore";
pub const NEW_WINDOW: &str = "new-window";
pub const PREVIEW: &str = "preview";
pub const REVEAL: &str = "open-folder";
pub const HOLD: &str = "tray";
pub const COPY: &str = "copy";
pub const CUT: &str = "cut";
pub const PASTE: &str = "paste";
pub const DUPLICATE: &str = "duplicate";
pub const MOVE: &str = "move";
pub const RENAME: &str = "edit-rename";
pub const COMPRESS: &str = "compress";
pub const BROWSE_ARCHIVE: &str = "browse-archive";
pub const EXTRACT: &str = "extract";
pub const COPY_PATH: &str = "copy-path";
pub const EDIT_PATH: &str = "edit-path";
pub const FAVORITE: &str = "favorite";
pub const UNFAVORITE: &str = "unfavorite";
pub const TRASH: &str = "trash";
pub const PUT_BACK: &str = "restore";
pub const PROPERTIES: &str = "properties";
pub const NEW_FOLDER: &str = "new-folder";
pub const TERMINAL: &str = "terminal";
pub const SORT: &str = "sort";
pub const HIDDEN: &str = "hidden";
pub const DETAILS: &str = "details";
pub const SETTINGS: &str = "prefs";
pub const CLOSE_TILE: &str = "close";
pub const FOLDER: &str = "folder";
pub const SELECT_ALL: &str = "select-all";
pub const NEW_FILE: &str = "new-file";
pub const LINK: &str = "create-link";
pub const DELETE_PERMANENTLY: &str = "delete-permanently";
pub const EMPTY_TRASH: &str = "trash-full";
pub const REDO: &str = "redo";
pub const DISK_USAGE: &str = "disk-usage";
pub const CALCULATE_SIZE: &str = "calculate-size";
pub const UNDO: &str = "undo";
pub const RELOAD: &str = "refresh";
pub const FIND: &str = "search";
pub const THEME: &str = "theme";
pub const SERVER: &str = "network";
pub const CLOUD: &str = "cloud";
pub const PIN: &str = "pin";
pub const TAG: &str = "tag";
pub const RECENT: &str = "recent";
pub const CHECK: &str = "check";

pub const FORGET: &str = "forget";
pub const MOVE_NEW_FOLDER: &str = "move-new-folder";
pub const SHOW_TARGET: &str = "show-target";
pub const ROTATE_LEFT: &str = "rotate-left";
pub const ROTATE_RIGHT: &str = "rotate-right";
pub const MARK_UP: &str = "mark-up";
pub const MOUNT: &str = "mount";
pub const ADMIN: &str = "administrator";
pub const REMOVE: &str = "remove";
pub const EJECT: &str = "eject";

/// The icon for each view, as its menu row and command show it.
pub const fn view(view: crate::browse::view::View) -> &'static str {
    use crate::browse::view::View;
    match view {
        View::Icons => "view-icons",
        View::List => "view-list",
        View::Columns => "columns",
    }
}
