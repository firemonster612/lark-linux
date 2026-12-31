//! The window's commands as the one field lists them. Add a command here
//! and the field offers it; `shown` hides it where it can't apply.

use gpui::{Context, Window};

use crate::browse::pane::Pick;
use crate::browse::view::{SortKey, View};
use crate::ui::browser::Browser;
use crate::ui::glyphs as g;
use crate::ui::panes::{NewTab, ReopenClosedTab};

pub(in crate::ui) struct Command {
    pub name: &'static str,
    pub keys: &'static str,
    pub glyph: &'static str,
    pub shown: fn(&Browser) -> bool,
    pub run: fn(&mut Browser, &mut Window, &mut Context<Browser>),
}

const fn command(
    name: &'static str,
    keys: &'static str,
    glyph: &'static str,
    shown: fn(&Browser) -> bool,
    run: fn(&mut Browser, &mut Window, &mut Context<Browser>),
) -> Command {
    Command {
        name,
        keys,
        glyph,
        shown,
        run,
    }
}

fn always(_: &Browser) -> bool {
    true
}

fn pinned(b: &Browser) -> bool {
    b.saved.settings.favorites().contains(&b.pane.dir)
}

/// The first four that apply show when no command matches the text.
pub(in crate::ui) const COMMANDS: &[Command] = &[
    command(
        "New folder",
        "Ctrl+Shift+N",
        g::NEW_FOLDER,
        Browser::writable,
        |b, _, cx| b.new_folder(cx),
    ),
    command("New desk", "Ctrl+T", g::NEW_DESK, always, |_, w, cx| {
        w.dispatch_action(Box::new(NewTab), cx)
    }),
    command(
        "Open beside",
        "Ctrl+Enter",
        g::OPEN_BESIDE,
        |b| !b.is_split(),
        |b, w, cx| {
            let dir = b.pane.dir.clone();
            b.open_beside(dir, w, cx)
        },
    ),
    command(
        "Show hidden files",
        "Ctrl+H",
        g::HIDDEN,
        |b| !b.display.listing.show_hidden,
        |b, _, cx| b.toggle_hidden_files(cx),
    ),
    command(
        "Hide hidden files",
        "Ctrl+H",
        g::HIDDEN,
        |b| b.display.listing.show_hidden,
        |b, _, cx| b.toggle_hidden_files(cx),
    ),
    command(
        "Reopen closed desk",
        "Ctrl+Shift+T",
        g::REOPEN_DESK,
        always,
        |_, w, cx| w.dispatch_action(Box::new(ReopenClosedTab), cx),
    ),
    command(
        "Open in new window",
        "",
        g::NEW_WINDOW,
        always,
        |b, _, cx| {
            let dir = b.pane.dir.clone();
            b.open_window(dir, cx)
        },
    ),
    command(
        "Paste",
        "Ctrl+V",
        g::PASTE,
        |b| b.can_paste() && b.writable(),
        |b, _, cx| b.paste(cx),
    ),
    command("Select all", "Ctrl+A", g::SELECT_ALL, always, |b, _, cx| {
        b.pane.select_all();
        b.selection_changed(cx);
    }),
    command("Undo", "Ctrl+Z", g::UNDO, always, |b, _, cx| b.undo(cx)),
    command("Redo", "Ctrl+Shift+Z", g::REDO, always, |b, _, cx| {
        b.redo(cx)
    }),
    command(
        "Delete permanently",
        "Shift+Delete",
        g::DELETE_PERMANENTLY,
        |b| !b.pane.selected.is_empty(),
        |b, w, cx| b.confirm_delete(false, w, cx),
    ),
    command("Empty Trash", "", g::EMPTY_TRASH, always, |b, w, cx| {
        b.confirm_delete(true, w, cx)
    }),
    command(
        "Calculate size",
        "",
        g::CALCULATE_SIZE,
        |b| b.selected_folder().is_some(),
        |b, _, cx| {
            if let Some(path) = b.selected_folder().map(std::path::Path::to_path_buf) {
                b.calculate_size(path, cx);
            }
        },
    ),
    command(
        "Disk usage",
        "",
        g::DISK_USAGE,
        |b| b.selected_folder().is_some(),
        |b, w, cx| b.disk_usage(w, cx),
    ),
    command(
        "New file",
        "",
        g::NEW_FILE,
        Browser::writable,
        |b, w, cx| b.open_new_file_menu(w, cx),
    ),
    command(
        "Empty file",
        "",
        g::NEW_FILE,
        Browser::writable,
        |b, _, cx| b.create_file(None, false, cx),
    ),
    command(
        "Text file",
        "",
        g::NEW_FILE,
        Browser::writable,
        |b, _, cx| b.create_file(None, true, cx),
    ),
    command(
        "Create link",
        "",
        g::LINK,
        Browser::link_allowed,
        |b, _, cx| b.create_link(false, cx),
    ),
    command(
        "Create link in…",
        "",
        g::LINK,
        Browser::link_allowed,
        |b, _, cx| b.create_link(true, cx),
    ),
    command(
        "Show details",
        "Ctrl+I",
        g::DETAILS,
        |b| !b.preview.inspector,
        |b, _, cx| b.toggle_inspector(cx),
    ),
    command(
        "Hide details",
        "Ctrl+I",
        g::DETAILS,
        |b| b.preview.inspector,
        |b, _, cx| b.toggle_inspector(cx),
    ),
    command(
        "Icon view",
        "Ctrl+1",
        g::view(View::Icons),
        |b| b.view() != View::Icons,
        |b, _, cx| b.set_view(View::Icons, cx),
    ),
    command(
        "List view",
        "Ctrl+2",
        g::view(View::List),
        |b| b.view() != View::List,
        |b, _, cx| b.set_view(View::List, cx),
    ),
    command(
        "Column view",
        "Ctrl+3",
        g::view(View::Columns),
        |b| b.view() != View::Columns,
        |b, _, cx| b.set_view(View::Columns, cx),
    ),
    command("Sort by name", "", g::SORT, always, |b, _, cx| {
        b.set_sort(SortKey::Name, cx)
    }),
    command("Sort by size", "", g::SORT, always, |b, _, cx| {
        b.set_sort(SortKey::Size, cx)
    }),
    command("Sort by date modified", "", g::SORT, always, |b, _, cx| {
        b.set_sort(SortKey::Modified, cx)
    }),
    command("Sort by kind", "", g::SORT, always, |b, _, cx| {
        b.set_sort(SortKey::Kind, cx)
    }),
    command("Edit path", "Ctrl+L", g::EDIT_PATH, always, |b, _, cx| {
        b.begin_location(cx)
    }),
    command("Reload", "F5", g::RELOAD, always, |b, _, cx| b.reload(cx)),
    command(
        "Add to favorites",
        "Ctrl+D",
        g::FAVORITE,
        |b| b.writable() && !pinned(b),
        |b, _, cx| {
            let dir = b.pane.dir.clone();
            b.toggle_favorite(dir, cx)
        },
    ),
    command(
        "Remove from favorites",
        "Ctrl+D",
        g::UNFAVORITE,
        pinned,
        |b, _, cx| {
            let dir = b.pane.dir.clone();
            b.toggle_favorite(dir, cx)
        },
    ),
    command(
        "Open terminal here",
        "",
        g::TERMINAL,
        Browser::writable,
        |b, _, cx| b.terminal_here(cx),
    ),
    command("Recent files", "", g::RECENT, always, |b, _, cx| {
        b.navigate(crate::browse::recent::location(), Pick::Nothing, cx)
    }),
    command("Connect to server", "", g::SERVER, always, |b, w, cx| {
        b.open_network_dialog(w, cx)
    }),
    command("Add cloud account", "", g::CLOUD, always, |b, w, cx| {
        b.add_cloud_account(w, cx)
    }),
    command(
        "Find files with more options",
        "Ctrl+Shift+F",
        g::FIND,
        always,
        |b, w, cx| b.open_search_dialog(w, cx),
    ),
    command(
        "Switch light and dark",
        "Ctrl+Shift+L",
        g::THEME,
        always,
        |b, _, cx| b.toggle_theme(cx),
    ),
    command("Settings", "Ctrl+,", g::SETTINGS, always, |b, w, cx| {
        b.open_preferences(w, cx)
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_names_are_unique() {
        let mut names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
    }

    /// The keymap turns a default label into the current binding, so a
    /// label that no default reads would go stale silently.
    #[test]
    fn key_labels_match_keymap_defaults() {
        use crate::ui::keymap::{commands, display, Area};
        let defaults: Vec<String> = commands()
            .iter()
            .filter(|c| c.area == Area::Window)
            .map(|c| display(c.defaults[0]))
            .collect();
        let stale: Vec<_> = COMMANDS
            .iter()
            .filter(|c| !c.keys.is_empty() && !defaults.iter().any(|d| d == c.keys))
            .map(|c| format!("{}: {}", c.name, c.keys))
            .collect();
        assert!(stale.is_empty(), "{stale:#?}");
    }

    #[test]
    fn glyphs_exist() {
        for c in COMMANDS {
            crate::assets::icon(c.glyph);
        }
    }
}
