//! The menu commands and folder header tools Settings can hide or show. Each id
//! is saved in `Settings::shows`, so keep ids stable once released.

use crate::browse::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Choice {
    pub id: &'static str,
    pub label: &'static str,
    /// Shown until the user changes it.
    pub on: bool,
}

const fn choice(id: &'static str, label: &'static str, on: bool) -> Choice {
    Choice { id, label, on }
}

use crate::ui::glyphs as g;

/// A command's Settings entry and how it appears in the menu.
#[derive(Clone, Copy)]
pub(in crate::ui) struct MenuCommand {
    pub choice: Choice,
    pub label: &'static str,
    pub icon: &'static str,
    pub keys: &'static str,
}

const fn command(
    id: &'static str,
    setting: &'static str,
    title: &'static str,
    icon: &'static str,
    keys: &'static str,
) -> MenuCommand {
    let label = if title.is_empty() { setting } else { title };
    MenuCommand {
        choice: choice(id, setting, true),
        label,
        icon,
        keys,
    }
}

pub(in crate::ui) const MOVE_NEW_FOLDER: MenuCommand = command(
    "menu.move_new_folder",
    "Move to new folder",
    "",
    g::MOVE_NEW_FOLDER,
    "",
);
pub(in crate::ui) const SHOW_TARGET: MenuCommand = command(
    "menu.show_target",
    "Show link target",
    "",
    g::SHOW_TARGET,
    "",
);
pub(in crate::ui) const FORGET: MenuCommand =
    command("menu.forget", "Forget from Recent", "Forget", g::FORGET, "");
pub(in crate::ui) const COPY_PATH: MenuCommand = command(
    "menu.copy_location_path",
    "Copy as path",
    "Path",
    g::COPY_PATH,
    "",
);
pub(in crate::ui) const COPY_NAME: MenuCommand = command(
    "menu.copy_location_name",
    "Copy as name",
    "Name",
    g::RENAME,
    "",
);
pub(in crate::ui) const COPY_QUOTED: MenuCommand = command(
    "menu.copy_location_quoted",
    "Copy as quoted path",
    "Quoted path",
    g::TERMINAL,
    "",
);
pub(in crate::ui) const COPY_URI: MenuCommand = command(
    "menu.copy_location_uri",
    "Copy as file URI",
    "File URI",
    g::LINK,
    "",
);
pub(in crate::ui) const MARK_UP: MenuCommand =
    command("menu.mark_up", "Mark up", "", g::MARK_UP, "");
pub(in crate::ui) const ROTATE: MenuCommand =
    command("menu.rotate", "Rotate", "", g::ROTATE_RIGHT, "");
pub(in crate::ui) const ROTATE_LEFT: MenuCommand = command(
    "menu.rotate_left",
    "Rotate left",
    "Left",
    g::ROTATE_LEFT,
    "",
);
pub(in crate::ui) const ROTATE_RIGHT: MenuCommand = command(
    "menu.rotate_right",
    "Rotate right",
    "Right",
    g::ROTATE_RIGHT,
    "",
);
pub(in crate::ui) const MOUNT_ISO: MenuCommand =
    command("menu.mount_iso", "Mount ISO", "", g::MOUNT, "");
pub(in crate::ui) const OPEN_ADMIN: MenuCommand =
    command("menu.open_admin", "Open as administrator", "", g::ADMIN, "");
pub(in crate::ui) const ACTIONS: MenuCommand =
    command("menu.actions", "Actions", "", g::SETTINGS, "");
pub(in crate::ui) const UNDO: MenuCommand = command("menu.undo", "Undo", "", g::UNDO, "Ctrl+Z");
pub(in crate::ui) const OPEN_FOLDER_WITH: MenuCommand = command(
    "menu.open_folder_with",
    "Open folder with",
    "",
    g::OPEN_WITH,
    "",
);
pub(in crate::ui) const EJECT_DRIVE: MenuCommand = command(
    "menu.drive_eject",
    "Eject / Unmount drive",
    "Eject / Unmount",
    g::EJECT,
    "",
);
pub(in crate::ui) const DISCONNECT_SERVER: MenuCommand = command(
    "menu.server_disconnect",
    "Disconnect server",
    "Disconnect",
    g::EJECT,
    "",
);
pub(in crate::ui) const REMOVE_SERVER: MenuCommand = command(
    "menu.server_remove",
    "Remove server",
    "Remove",
    g::REMOVE,
    "",
);
pub(in crate::ui) const COPY_ADDRESS: MenuCommand = command(
    "menu.server_copy",
    "Copy server address",
    "Copy address",
    g::COPY_PATH,
    "",
);
pub(in crate::ui) const EDIT_SEARCH: MenuCommand = command(
    "menu.search_edit",
    "Edit saved search",
    "Edit",
    g::MARK_UP,
    "",
);
pub(in crate::ui) const RENAME_SEARCH: MenuCommand = command(
    "menu.search_rename",
    "Rename saved search",
    "Rename",
    g::RENAME,
    "",
);
pub(in crate::ui) const REMOVE_SEARCH: MenuCommand = command(
    "menu.search_remove",
    "Remove saved search",
    "Remove",
    g::REMOVE,
    "",
);
pub(in crate::ui) const DUPLICATE_DESK: MenuCommand = command(
    "menu.desk_duplicate",
    "Duplicate desk",
    "Duplicate",
    g::DUPLICATE,
    "",
);
pub(in crate::ui) const CLOSE_OTHERS: MenuCommand = command(
    "menu.desk_close_others",
    "Close other desks",
    "Close others",
    g::CLOSE_TILE,
    "",
);
pub(in crate::ui) const CLOSE_RIGHT: MenuCommand = command(
    "menu.desk_close_right",
    "Close desks to the right",
    "Close to the right",
    g::CLOSE_TILE,
    "",
);

pub(in crate::ui) const DEVICES: Choice = choice("places.devices", "Devices", true);

/// Commands in the menu for selected files and folders.
pub(in crate::ui) const ITEM_MENU: &[Choice] = &[
    choice("menu.open", "Open", true),
    choice("menu.open_with", "Open with", true),
    choice("menu.send_device", "Send via KDE Connect", true),
    choice("menu.wallpaper", "Set as wallpaper", true),
    choice("menu.open_tab", "Open in new desk", true),
    choice("menu.open_window", "Open in new window", true),
    choice("menu.open_split", "Open beside", true),
    choice("menu.preview", "Preview", true),
    choice("menu.reveal", "Open containing folder", true),
    choice("menu.copy", "Copy", true),
    choice("menu.cut", "Cut", true),
    choice("menu.copy_location", "Copy as", true),
    choice("menu.paste_into", "Paste into folder", true),
    choice("menu.duplicate", "Duplicate here", true),
    choice("menu.other_pane", "Copy or move to other tile", true),
    choice("menu.rename", "Rename", true),
    choice("menu.tags", "Tags", true),
    choice("menu.archive", "Browse archive", true),
    MOVE_NEW_FOLDER.choice,
    SHOW_TARGET.choice,
    FORGET.choice,
    COPY_PATH.choice,
    COPY_NAME.choice,
    COPY_QUOTED.choice,
    COPY_URI.choice,
    MARK_UP.choice,
    ROTATE.choice,
    ROTATE_LEFT.choice,
    ROTATE_RIGHT.choice,
    MOUNT_ISO.choice,
    OPEN_ADMIN.choice,
    ACTIONS.choice,
    choice("menu.compress", "Compress", true),
    choice("menu.terminal", "Open terminal here", true),
    choice("menu.favorite", "Add to favorites", true),
    choice("menu.properties", "Properties", true),
    choice("menu.trash", "Move to Trash or put back", true),
    choice("menu.delete_permanently", "Delete permanently", true),
    choice("menu.empty_trash", "Empty Trash", true),
    choice("menu.calculate_size", "Calculate size", true),
    choice("menu.disk_usage", "Disk usage", true),
    choice("menu.create_link", "Create link", true),
    choice(
        "menu.create_link_in",
        "Choose link destination with Alt",
        true,
    ),
];

/// Commands in the menu for the folder background.
pub(in crate::ui) const FOLDER_MENU: &[Choice] = &[
    UNDO.choice,
    OPEN_FOLDER_WITH.choice,
    EJECT_DRIVE.choice,
    DISCONNECT_SERVER.choice,
    REMOVE_SERVER.choice,
    COPY_ADDRESS.choice,
    EDIT_SEARCH.choice,
    RENAME_SEARCH.choice,
    REMOVE_SEARCH.choice,
    DUPLICATE_DESK.choice,
    CLOSE_OTHERS.choice,
    CLOSE_RIGHT.choice,
    choice("menu.new_tab", "New desk", true),
    choice("menu.new_folder", "New folder", true),
    choice("menu.new_file", "New file", true),
    choice("menu.new_empty", "New empty file", true),
    choice("menu.new_text", "New text file", true),
    choice("menu.file_templates", "File templates", true),
    choice("menu.paste", "Paste", true),
    choice("menu.views", "View choices", true),
    choice("menu.sort", "Sort by", true),
    choice("menu.hidden", "Show hidden files", true),
];

/// Optional folder header tools. Sort always shows.
pub(in crate::ui) const TOOLBAR: &[Choice] = &[
    choice("header.back", "Back", true),
    choice("header.view", "Switch view", true),
    choice("header.beside", "Open beside", true),
    choice("header.details", "Details", true),
];

/// The catalog entry for `id`.
pub(in crate::ui) fn find(id: &str) -> Option<&'static Choice> {
    [ITEM_MENU, FOLDER_MENU, TOOLBAR]
        .into_iter()
        .flatten()
        .find(|c| c.id == id)
}

/// Whether the control `id` shows under `settings`.
pub(in crate::ui) fn shown(settings: &Settings, id: &str) -> bool {
    let choice = find(id);
    debug_assert!(choice.is_some(), "unknown control {id}");
    settings.shows(id, choice.is_none_or(|c| c.on))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_defaults_apply() {
        let all: Vec<_> = [ITEM_MENU, FOLDER_MENU, TOOLBAR]
            .into_iter()
            .flatten()
            .collect();
        let ids: HashSet<_> = all.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), all.len());
        let mut s = Settings::default();
        assert!(shown(&s, "menu.rename") && shown(&s, "header.view"));
        s.set_shown("header.view", true, false);
        assert!(!shown(&s, "header.view"));
    }
}
