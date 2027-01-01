use super::*;

impl Browser {
    pub(super) fn background_rows(&self) -> Vec<Row> {
        let writable = self.writable();
        let on = |id| self.shown(id);
        let paste = match self.ops.clip() {
            Some(clip) if clip.paths.len() > 1 => format!("Paste {} items", clip.paths.len()),
            _ => "Paste".into(),
        };
        let hidden = if self.display.listing.show_hidden {
            "Hide hidden files"
        } else {
            "Show hidden files"
        };
        let mut rows = Vec::new();
        if self.in_trash() {
            if on("menu.empty_trash") {
                rows.push(item(g::EMPTY_TRASH, "Empty Trash", "", true, |b, w, cx| {
                    b.confirm_delete(true, w, cx)
                }));
            }
        } else {
            let mut edits = Vec::new();
            if let Some(label) = self.undo_label().filter(|_| on(controls::UNDO.choice.id)) {
                edits.push(tile(
                    controls::UNDO.icon,
                    "Undo",
                    label,
                    "Ctrl+Z",
                    true,
                    |b, _, cx| b.undo(cx),
                ));
            }
            if writable && on("menu.paste") {
                edits.push(tile(
                    g::PASTE,
                    "Paste",
                    paste,
                    "Ctrl+V",
                    self.can_paste(),
                    |b, _, cx| b.paste(cx),
                ));
            }
            if writable && on("menu.new_folder") {
                edits.push(tile(
                    g::NEW_FOLDER,
                    "New folder",
                    "New folder",
                    "Ctrl+Shift+N",
                    true,
                    |b, _, cx| b.new_folder(cx),
                ));
            }
            if writable && on("menu.terminal") {
                edits.push(tile(
                    g::TERMINAL,
                    "Terminal",
                    "Open terminal here",
                    "",
                    true,
                    |b, _, cx| b.terminal_here(cx),
                ));
            }
            tiles(&mut rows, edits);
            if writable && on("menu.new_file") && !self.template_rows().is_empty() {
                rows.push(branch(g::NEW_FILE, "New file", Branch::Templates));
            }
            if writable && !self.tray.is_empty() {
                rows.extend([
                    item(
                        g::HOLD,
                        "Drop tray here",
                        "Ctrl+Shift+V",
                        true,
                        |b, w, cx| b.drop_here(false, w, cx),
                    ),
                    item(g::MOVE, "Move tray here", "", true, |b, w, cx| {
                        b.drop_here(true, w, cx)
                    }),
                ]);
            }
            if writable && on(controls::OPEN_FOLDER_WITH.choice.id) {
                rows.push(flyout(controls::OPEN_FOLDER_WITH, Branch::Applications));
            }
            if writable
                && on("menu.favorite")
                && !self.saved.settings.favorites().contains(&self.pane.dir)
            {
                rows.push(favorite_row(self.pane.dir.clone()));
            }
        }
        rows.push(Row::Separator);
        add(&mut rows, on("menu.sort"), [self.sort_choices(false)]);
        add(&mut rows, on("menu.views"), [self.view_choices(false)]);
        add(
            &mut rows,
            !self.in_trash() && on("menu.hidden"),
            [item(g::HIDDEN, hidden, "Ctrl+H", true, |b, _, cx| {
                b.toggle_hidden_files(cx)
            })],
        );
        rows.push(Row::Separator);
        add(
            &mut rows,
            on("menu.properties"),
            [item(
                g::PROPERTIES,
                "Properties",
                "Alt+Enter",
                true,
                |b, window, cx| b.show_properties(window, cx),
            )],
        );
        rows
    }

    pub(super) fn template_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        add(
            &mut rows,
            self.shown("menu.new_empty"),
            [item(g::NEW_FILE, "Empty file", "", true, |b, _, cx| {
                b.create_file(None, false, cx)
            })],
        );
        add(
            &mut rows,
            self.shown("menu.new_text"),
            [item(g::NEW_FILE, "Text file", "", true, |b, _, cx| {
                b.create_file(None, true, cx)
            })],
        );
        if self.shown("menu.file_templates") && !self.template_files().is_empty() {
            if !rows.is_empty() {
                rows.push(Row::Separator);
            }
            rows.extend(self.template_files().iter().cloned().map(|path| {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                item(g::NEW_FILE, name, "", true, move |b, _, cx| {
                    b.create_file(Some(path.clone()), false, cx)
                })
            }));
        }
        rows
    }

    pub(in crate::ui) fn open_new_file_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_menu(
            Kind::Templates,
            w.mouse_position(),
            Corner::TopLeft,
            true,
            w,
            cx,
        );
    }
}
