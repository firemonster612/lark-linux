use super::super::{file_commands, wallpaper};
use super::*;
use crate::ui::devices::Device;

pub(super) fn send_row(icon: &'static str, label: String, device: Device) -> Row {
    item(icon, label, "", true, move |b, _, cx| {
        b.send_to_device(device.clone(), b.selected_paths(), cx);
    })
}

fn move_to_folder_available(count: usize, writable: bool) -> bool {
    writable && count >= 2
}

fn removal_action(in_trash: bool, recent: bool, shift: bool) -> Removal {
    match (in_trash, recent, shift) {
        (_, true, _) => Removal::Forget,
        (_, _, true) => Removal::Delete,
        (true, _, _) => Removal::Restore,
        _ => Removal::Trash,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Removal {
    Forget,
    Delete,
    Restore,
    Trash,
}

impl Browser {
    pub(super) fn item_rows(&self) -> Vec<Row> {
        let spot = trash_spot(&self.pane.dir);
        let in_trash = spot != TrashSpot::Outside;
        let one = self.pane.selected.len() == 1;
        let on = |id| self.shown(id);
        // A single selected folder gets the folder commands.
        let folder = self
            .single_lead()
            .filter(|e| e.is_dir && !in_trash)
            .map(|e| e.path.clone());
        let recent = self.pane.dir == crate::browse::recent::location();
        let shift = self.menu.as_ref().is_some_and(|menu| menu.shift);
        let alt = self.menu.as_ref().is_some_and(|menu| menu.alt);
        let single = self.single_lead();
        let capabilities = self
            .menu
            .as_ref()
            .map(|m| m.capabilities)
            .unwrap_or_default();
        let image = !in_trash
            && single.is_some_and(|entry| {
                !entry.is_dir && crate::ui::preview::photo::Photo::supports(&entry.path)
            });
        let rotate = image
            && single.is_some_and(|entry| file_commands::can_rotate(&entry.path))
            && !capabilities.symlink;
        let mut rows = Vec::new();
        let mut edits = Vec::new();
        if on("menu.cut") {
            edits.push(tile(g::CUT, "Cut", "Ctrl+X", !in_trash, |b, _, cx| {
                b.copy_selection(true, cx)
            }));
        }
        if on("menu.copy") {
            edits.push(tile(g::COPY, "Copy", "Ctrl+C", true, |b, _, cx| {
                b.copy_selection(false, cx)
            }));
        }
        if on("menu.rename") {
            edits.push(tile(
                g::RENAME,
                "Rename",
                "F2",
                one && !in_trash,
                |b, _, cx| b.begin_rename(cx),
            ));
        }
        match removal_action(in_trash, recent, shift && on("menu.delete_permanently")) {
            Removal::Forget if on(controls::FORGET.choice.id) => edits.push(tile(
                controls::FORGET.icon,
                controls::FORGET.label,
                controls::FORGET.keys,
                true,
                |b, _, cx| b.forget_recent(cx),
            )),
            Removal::Delete => edits.push(tile(
                g::DELETE_PERMANENTLY,
                "Delete permanently",
                "Shift+Delete",
                true,
                |b, w, cx| b.confirm_delete(false, w, cx),
            )),
            Removal::Restore if on("menu.trash") => edits.push(tile(
                g::PUT_BACK,
                "Put back",
                "",
                spot == TrashSpot::Top,
                |b, _, cx| b.restore_selection(cx),
            )),
            Removal::Trash if on("menu.trash") => edits.push(tile(
                g::TRASH,
                "Move to Trash",
                "Delete",
                true,
                |b, _, cx| b.move_to_trash(cx),
            )),
            _ => {}
        }
        if !in_trash && !recent && on("menu.duplicate") {
            edits.push(tile(
                g::DUPLICATE,
                "Duplicate here",
                "",
                self.writable(),
                |b, _, cx| b.duplicate_selection(cx),
            ));
        }
        tiles(&mut rows, edits);
        if !in_trash {
            add(
                &mut rows,
                on("menu.open"),
                [item(g::OPEN, "Open", "Enter", true, |b, window, cx| {
                    b.open(window, cx)
                })],
            );
            if on("menu.open_with") {
                let internal = folder.is_some()
                    || self
                        .single_lead()
                        .is_some_and(|e| crate::ui::archive::supported(&e.path));
                if internal {
                    if let Some(app) = self
                        .menu
                        .as_ref()
                        .and_then(|m| m.apps.first())
                        .filter(|a| a.default)
                    {
                        rows.push(app_row(app, true, None));
                    }
                }
                rows.push(branch(g::OPEN_WITH, "Open with", Branch::Applications));
            }
            rows.extend(self.cloud_branch());
            if capabilities.symlink && on(controls::SHOW_TARGET.choice.id) {
                rows.push(command(controls::SHOW_TARGET, true, |b, _, cx| {
                    b.show_link_target(cx)
                }));
            }
            if capabilities.mount_iso && on(controls::MOUNT_ISO.choice.id) {
                rows.push(command(controls::MOUNT_ISO, true, |b, _, cx| {
                    b.mount_iso(cx)
                }));
            }
            if capabilities.admin && on(controls::OPEN_ADMIN.choice.id) {
                rows.push(command(controls::OPEN_ADMIN, true, |b, _, cx| {
                    b.open_admin(cx)
                }));
            }
            // Laid out as Dolphin's KDE Connect action: one device inline,
            // several in a submenu, both marked with KDE Connect's icon.
            // Like it, files only.
            if on("menu.send_device") && self.pane.selected_entries().iter().all(|e| !e.is_dir) {
                let mut targets = self.devices.share_targets();
                match (targets.next(), targets.next()) {
                    (Some(device), None) => rows.push(send_row(
                        "kdeconnect",
                        format!("Send to {}", device.name),
                        device.clone(),
                    )),
                    (Some(_), Some(_)) => rows.push(branch(
                        "kdeconnect",
                        "Send via KDE Connect",
                        Branch::Devices,
                    )),
                    _ => {}
                }
            }
            if on("menu.wallpaper")
                && !in_trash
                && self
                    .single_lead()
                    .is_some_and(|e| !e.is_dir && wallpaper::offered(&e.path))
            {
                rows.push(branch("wallpaper", "Set as wallpaper", Branch::Wallpaper));
            }
            if image && on(controls::MARK_UP.choice.id) {
                rows.push(command(controls::MARK_UP, true, |b, _, cx| b.mark_up(cx)));
            }
            if rotate
                && on(controls::ROTATE.choice.id)
                && (on(controls::ROTATE_LEFT.choice.id) || on(controls::ROTATE_RIGHT.choice.id))
            {
                rows.push(flyout(controls::ROTATE, Branch::Rotate));
            }
        }
        if let Some(dir) = &folder {
            let (beside_dir, tab_dir, window_dir) = (dir.clone(), dir.clone(), dir.clone());
            add(
                &mut rows,
                on("menu.open_split"),
                [item(
                    g::OPEN_BESIDE,
                    "Open beside",
                    "Ctrl+Enter",
                    true,
                    move |b, window, cx| b.open_in_other_pane(beside_dir.clone(), window, cx),
                )],
            );
            add(
                &mut rows,
                on("menu.open_tab"),
                [item(
                    g::NEW_DESK,
                    "Open in new desk",
                    "",
                    true,
                    move |b, window, cx| b.open_tab(tab_dir.clone(), window, cx),
                )],
            );
            add(
                &mut rows,
                on("menu.open_window"),
                [item(
                    g::NEW_WINDOW,
                    "Open in new window",
                    "",
                    true,
                    move |b, _, cx| b.open_window(window_dir.clone(), cx),
                )],
            );
            add(
                &mut rows,
                on("menu.terminal"),
                [item(
                    g::TERMINAL,
                    "Open terminal here",
                    "",
                    true,
                    |b, _, cx| b.terminal_here(cx),
                )],
            );
        }
        add(
            &mut rows,
            on("menu.preview"),
            [item(g::PREVIEW, "Preview", "Space", one, |b, _, cx| {
                b.toggle_preview(cx)
            })],
        );
        if recent || self.in_tag_location() || self.pane.home_search.is_some() {
            add(
                &mut rows,
                on("menu.reveal"),
                [item(
                    g::REVEAL,
                    "Open containing folder",
                    "",
                    one,
                    |b, _, cx| b.reveal_lead(cx),
                )],
            );
        }
        rows.push(Row::Separator);
        if !in_trash {
            rows.push(item(
                g::HOLD,
                "Hold in tray",
                "Ctrl+Shift+C",
                true,
                |b, window, cx| b.hold_selection(window, cx),
            ));
        }
        if let Some(dir) = &folder {
            let dir = dir.clone();
            add(
                &mut rows,
                on("menu.paste_into"),
                [item(
                    g::PASTE,
                    "Paste into folder",
                    "",
                    self.can_paste(),
                    move |b, _, cx| b.paste_into(dir.clone(), cx),
                )],
            );
        }
        if self.is_split() && on("menu.other_pane") {
            let cut = shift && !in_trash;
            let (icon, label, keys) = if cut {
                (g::MOVE, "Move to other tile", "Ctrl+Shift+X")
            } else {
                (g::COPY, "Copy to other tile", "Ctrl+Alt+C")
            };
            rows.push(item(
                icon,
                label,
                keys,
                self.other_pane_dir().is_some(),
                move |b, _, cx| b.send_to_other_pane(cut, cx),
            ));
        }
        if !one && !in_trash && on("menu.rename") {
            rows.push(item(g::RENAME, "Batch rename", "", true, |b, w, cx| {
                b.begin_batch(w, cx)
            }));
        }
        if !in_trash {
            let paths = Rc::new(self.selected_paths());
            let tags = Tag::ALL.into_iter().map(|tag| {
                let paths = paths.clone();
                Stop {
                    look: Look::Tag {
                        tag,
                        on: paths.iter().all(|p| self.saved.settings.has_tag(p, tag)),
                    },
                    enabled: true,
                    keep_open: false,
                    run: run(move |b, _, cx| b.toggle_tag(&paths, tag, cx)),
                }
            });
            add(
                &mut rows,
                on("menu.tags"),
                [Row::Group(None, tags.collect())],
            );
            add(
                &mut rows,
                on("menu.compress"),
                [item(
                    g::COMPRESS,
                    "Compress",
                    "",
                    self.writable(),
                    |b, window, cx| b.compress_selection(window, cx),
                )],
            );
            if move_to_folder_available(paths.len(), self.writable())
                && on(controls::MOVE_NEW_FOLDER.choice.id)
            {
                rows.push(command(controls::MOVE_NEW_FOLDER, true, |b, _, cx| {
                    b.move_to_new_folder(cx)
                }));
            }
            if on("menu.archive") {
                if single.is_some_and(|entry| {
                    !entry.is_dir && crate::ui::archive::supported(&entry.path)
                }) {
                    rows.push(item(
                        g::BROWSE_ARCHIVE,
                        "Browse archive",
                        "",
                        true,
                        |b, w, cx| b.browse_archive(w, cx),
                    ));
                }
                if capabilities.extractable {
                    rows.push(item(g::EXTRACT, "Extract archive", "", true, |b, w, cx| {
                        b.extract_archive(w, cx)
                    }));
                }
            }
        }
        if on("menu.copy_location")
            && [
                controls::COPY_PATH,
                controls::COPY_NAME,
                controls::COPY_QUOTED,
                controls::COPY_URI,
            ]
            .iter()
            .any(|command| on(command.choice.id))
        {
            rows.push(branch(g::COPY_PATH, "Copy as", Branch::CopyAs));
        }
        if let Some(dir) = folder {
            let (icon, label) = if self.saved.settings.favorites().contains(&dir) {
                (g::UNFAVORITE, "Remove from favorites")
            } else {
                (g::FAVORITE, "Add to favorites")
            };
            add(
                &mut rows,
                on("menu.favorite"),
                [item(icon, label, "Ctrl+D", true, move |b, _, cx| {
                    b.toggle_favorite(dir.clone(), cx)
                })],
            );
        }
        if self.selected_folder().is_some() && on("menu.disk_usage") {
            rows.push(item(g::DISK_USAGE, "Disk usage", "", true, |b, w, cx| {
                b.disk_usage(w, cx)
            }));
        }
        let pick_link = alt && on("menu.create_link_in");
        if self.link_allowed() && (on("menu.create_link") || pick_link) {
            rows.push(item(
                g::LINK,
                if pick_link {
                    "Create link in…"
                } else {
                    "Create link"
                },
                "",
                true,
                move |b, _, cx| b.create_link(pick_link, cx),
            ));
        }
        rows.push(Row::Separator);
        add(
            &mut rows,
            on("menu.properties"),
            [item(
                g::PROPERTIES,
                "Properties",
                "",
                true,
                |b, window, cx| b.show_properties(window, cx),
            )],
        );
        if !self.app_actions().is_empty() && on(controls::ACTIONS.choice.id) {
            rows.push(flyout(controls::ACTIONS, Branch::Actions));
        }
        rows
    }

    fn other_pane_dir(&self) -> Option<std::path::PathBuf> {
        let (tab, pane) = self.current_slot();
        let other = self.tabs[tab].panes.get(1 - pane)?;
        let dir = &other.pane.dir;
        // A search's folder is only where it looks, not where its items live.
        let real = other.pane.home_search.is_none()
            && trash_spot(dir) == TrashSpot::Outside
            && !crate::browse::tagged::is_virtual(dir);
        (real && *dir != self.pane.dir).then(|| dir.clone())
    }

    pub(in crate::ui) fn send_to_other_pane(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.pane.selected.is_empty() || (cut && self.in_trash()) {
            return;
        }
        let Some(dest) = self.other_pane_dir() else {
            return;
        };
        let clip = Clip {
            paths: self.selected_paths(),
            cut,
        };
        self.transfer(clip, dest, false, cx);
    }

    fn duplicate_selection(&mut self, cx: &mut Context<Self>) {
        let clip = Clip {
            paths: self.selected_paths(),
            cut: false,
        };
        if !clip.paths.is_empty() && self.writable() {
            let dir = self.pane.dir.clone();
            self.transfer(clip, dir, false, cx);
        }
    }

    fn reveal_lead(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        if let Some(dir) = path.parent() {
            self.navigate(dir.to_path_buf(), Pick::Path(path.clone()), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_location_choose_the_matching_commands() {
        assert!(!move_to_folder_available(1, true));
        assert!(move_to_folder_available(2, true));
        assert!(!move_to_folder_available(2, false));
        assert_eq!(removal_action(false, false, false), Removal::Trash);
        assert_eq!(removal_action(false, false, true), Removal::Delete);
        assert_eq!(removal_action(true, false, false), Removal::Restore);
        assert_eq!(removal_action(false, true, true), Removal::Forget);
    }
}
