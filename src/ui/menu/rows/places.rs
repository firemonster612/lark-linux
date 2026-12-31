use super::*;

impl Browser {
    pub(super) fn place_rows(&self, dir: &Path) -> Vec<Row> {
        if dir == trash_files() {
            let mut rows = vec![item(g::OPEN, "Open", "", true, |b, _, cx| {
                b.navigate(trash_files(), Pick::Nothing, cx)
            })];
            add(
                &mut rows,
                self.shown("menu.empty_trash"),
                [item(g::EMPTY_TRASH, "Empty Trash", "", true, |b, w, cx| {
                    b.confirm_delete(true, w, cx)
                })],
            );
            return rows;
        }
        let (open, tab, beside, pin) = (
            dir.to_path_buf(),
            dir.to_path_buf(),
            dir.to_path_buf(),
            dir.to_path_buf(),
        );
        vec![
            item(g::OPEN, "Open", "", true, move |b, _, cx| {
                b.navigate(open.clone(), Pick::Nothing, cx)
            }),
            item(
                g::NEW_DESK,
                "Open in new desk",
                "",
                true,
                move |b, w, cx| b.open_tab(tab.clone(), w, cx),
            ),
            item(g::OPEN_BESIDE, "Open beside", "", true, move |b, w, cx| {
                b.open_in_other_pane(beside.clone(), w, cx)
            }),
            Row::Separator,
            item(
                g::UNFAVORITE,
                "Remove from favorites",
                "",
                true,
                move |b, _, cx| b.toggle_favorite(pin.clone(), cx),
            ),
        ]
    }

    pub(super) fn drive_rows(&self, drive: &lark::ops::Drive) -> Vec<Row> {
        let mut rows = Vec::new();
        for (beside, id, label, icon) in [
            (false, "menu.open_tab", "Open in new desk", g::NEW_DESK),
            (true, "menu.open_split", "Open beside", g::OPEN_BESIDE),
        ] {
            let drive = drive.clone();
            add(
                &mut rows,
                self.shown(id),
                [item(icon, label, "", true, move |b, w, cx| {
                    b.open_drive_at(drive.clone(), beside, w, cx)
                })],
            );
        }
        if drive.can_eject && self.shown(controls::EJECT_DRIVE.choice.id) {
            let drive = drive.clone();
            rows.push(command(controls::EJECT_DRIVE, true, move |b, _, cx| {
                b.eject(drive.clone(), cx)
            }));
        }
        let path = drive.mount.as_ref().unwrap_or(&drive.device).clone();
        add(
            &mut rows,
            self.shown("menu.properties"),
            [item(
                g::PROPERTIES,
                "Properties",
                "",
                true,
                move |b, w, cx| b.properties_for(vec![path.clone()], w, cx),
            )],
        );
        rows
    }

    pub(super) fn server_rows(&self, address: &crate::ui::network::Address) -> Vec<Row> {
        let (connected, saved) = self.server_menu_status(address);
        let disconnect = address.as_str().to_owned();
        let copy = disconnect.clone();
        let remove = address.clone();
        let mut rows = Vec::new();
        if self.shown(controls::DISCONNECT_SERVER.choice.id) {
            rows.push(command(
                controls::DISCONNECT_SERVER,
                connected,
                move |b, _, cx| b.disconnect(&disconnect, cx),
            ));
        }
        if self.shown(controls::REMOVE_SERVER.choice.id) {
            rows.push(command(controls::REMOVE_SERVER, saved, move |b, _, cx| {
                b.forget_location(&remove, cx)
            }));
        }
        add(
            &mut rows,
            self.shown(controls::COPY_ADDRESS.choice.id),
            [command(controls::COPY_ADDRESS, true, move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
            })],
        );
        rows
    }

    pub(super) fn saved_search_rows(&self, name: &str) -> Vec<Row> {
        let mut rows = Vec::new();
        for (rename, name_command) in [
            (false, controls::EDIT_SEARCH),
            (true, controls::RENAME_SEARCH),
        ] {
            let name = name.to_owned();
            add(
                &mut rows,
                self.shown(name_command.choice.id),
                [command(name_command, true, move |b, w, cx| {
                    b.edit_saved_search(&name, rename, w, cx)
                })],
            );
        }
        let name = name.to_owned();
        add(
            &mut rows,
            self.shown(controls::REMOVE_SEARCH.choice.id),
            [command(controls::REMOVE_SEARCH, true, move |b, _, cx| {
                b.remove_saved_search(&name, cx)
            })],
        );
        rows
    }
}
