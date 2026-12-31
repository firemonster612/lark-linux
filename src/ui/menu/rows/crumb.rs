use super::*;
use crate::ui::editing::location_text;

impl Browser {
    pub(super) fn crumb_rows(&self, crumb: &Crumb) -> Vec<Row> {
        let dir = crumb.dir.clone();
        let (open, beside, copy, edit) = (dir.clone(), dir.clone(), dir.clone(), dir);
        let mut rows = vec![
            item(g::OPEN, "Open", "", !crumb.current, move |b, _, cx| {
                b.open_ancestor(open.clone(), cx)
            }),
            item(g::OPEN_BESIDE, "Open beside", "", true, move |b, w, cx| {
                b.open_in_other_pane(beside.clone(), w, cx)
            }),
        ];
        if !crate::browse::tagged::is_virtual(&crumb.dir)
            && trash_spot(&crumb.dir) == TrashSpot::Outside
        {
            if self.shown("menu.open_tab") {
                let dir = crumb.dir.clone();
                rows.push(item(
                    g::NEW_DESK,
                    "Open in new desk",
                    "",
                    true,
                    move |b, w, cx| b.open_tab(dir.clone(), w, cx),
                ));
            }
            if self.shown("menu.favorite") && !self.saved.settings.favorites().contains(&crumb.dir)
            {
                rows.push(favorite_row(crumb.dir.clone()));
            }
        }
        rows.extend([
            item(g::COPY_PATH, "Copy path", "", true, move |b, _, cx| {
                let text = location_text(&copy, &trash_files());
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                b.show_notice(format!("Copied {text}"), false, cx);
            }),
            Row::Separator,
            item(
                g::EDIT_PATH,
                "Edit path",
                if crumb.current { "Ctrl+L" } else { "" },
                true,
                move |b, _, cx| b.begin_location_at(&edit, cx),
            ),
        ]);
        if !crumb.folded.is_empty() {
            rows.extend([Row::Separator, Row::Heading("Hidden folders")]);
            rows.extend(crumb.folded.iter().map(|(label, path)| {
                let path = path.clone();
                item(g::FOLDER, label.clone(), "", true, move |b, _, cx| {
                    b.open_ancestor(path.clone(), cx)
                })
            }));
        }
        rows
    }
}
