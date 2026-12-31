use super::*;

fn direction(key: SortKey, ascending: bool) -> &'static str {
    let [up, down] = match key {
        SortKey::Modified | SortKey::Recent => ["Oldest first", "Newest first"],
        SortKey::Size => ["Smallest first", "Largest first"],
        SortKey::Name | SortKey::Kind => ["A to Z", "Z to A"],
    };
    if ascending {
        up
    } else {
        down
    }
}

impl Browser {
    pub(super) fn view_option_rows(&self, more: bool) -> Vec<Row> {
        let sort = self.pane.sort(self.display.sort);
        let mut rows: Vec<Row> = SORT_KEYS
            .into_iter()
            .map(|(key, label)| {
                let on = sort.key == key;
                let keys = if on {
                    direction(key, sort.ascending)
                } else {
                    ""
                };
                stop(
                    None,
                    label,
                    keys.into(),
                    on,
                    true,
                    true,
                    run(move |b, _, cx| b.set_sort(key, cx)),
                )
            })
            .collect();
        let (details, hidden) = (self.preview.inspector, self.display.listing.show_hidden);
        rows.extend([
            Row::Separator,
            self.view_choices(true),
            Row::Separator,
            stop(
                Some(assets::icon(g::DETAILS)),
                if details {
                    "Hide details"
                } else {
                    "Show details"
                },
                "Ctrl+I".into(),
                false,
                true,
                true,
                run(|b, _, cx| b.toggle_inspector(cx)),
            ),
            stop(
                Some(assets::icon(g::HIDDEN)),
                if hidden {
                    "Hide hidden files"
                } else {
                    "Show hidden files"
                },
                "Ctrl+H".into(),
                false,
                true,
                true,
                run(|b, _, cx| b.toggle_hidden_files(cx)),
            ),
            Row::Separator,
            item(g::SETTINGS, "Settings", "Ctrl+,", true, |b, window, cx| {
                b.open_preferences(window, cx)
            }),
        ]);
        if more {
            if self.shown("header.beside") {
                rows.push(item(
                    g::OPEN_BESIDE,
                    "Open beside",
                    "Ctrl+Enter",
                    !self.is_split(),
                    |b, w, cx| b.beside_from_header(w, cx),
                ));
            }
            if self.is_split() {
                rows.push(item(g::CLOSE_TILE, "Close tile", "", true, |b, w, cx| {
                    b.close_folder(b.tabs[b.tab].active, w, cx)
                }));
            }
        }
        rows
    }

    pub(super) fn view_choices(&self, keep_open: bool) -> Row {
        let view = self.view();
        let views = [
            (View::Icons, "Icons"),
            (View::List, "List"),
            (View::Columns, "Columns"),
        ];
        let stops = views.map(|(v, label)| Stop {
            look: Look::Choice {
                label,
                on: v == view,
            },
            enabled: true,
            keep_open,
            run: run(move |b, _, cx| b.set_view(v, cx)),
        });
        Row::Group(Some((g::view(view), "View")), stops.into())
    }

    pub(super) fn sort_choices(&self, keep_open: bool) -> Row {
        let sort = self.pane.sort(self.display.sort);
        let stops = SORT_KEYS.map(|(key, label)| Stop {
            look: Look::Choice {
                label,
                on: sort.key == key,
            },
            enabled: true,
            keep_open,
            run: run(move |b, _, cx| b.set_sort(key, cx)),
        });
        Row::Group(Some((g::SORT, "Sort by")), stops.into())
    }

    pub(super) fn list_column_rows(&self) -> Vec<Row> {
        use crate::browse::list_columns::Column;
        let many = self.many_folders();
        let mut rows = vec![Row::Heading("Columns")];
        rows.extend(
            self.list_columns()
                .columns()
                .filter(|&(column, _)| column != Column::Path || many)
                .map(|(column, on)| {
                    stop(
                        on.then(|| assets::icon(g::CHECK)),
                        column.label(),
                        "".into(),
                        false,
                        column != Column::Name,
                        true,
                        run(move |b, _, cx| b.toggle_list_column(column, cx)),
                    )
                }),
        );
        rows.extend([
            Row::Separator,
            item(g::RELOAD, "Reset columns", "", true, |b, _, cx| {
                b.reset_list_columns(cx)
            }),
        ]);
        rows
    }
}

const SORT_KEYS: [(SortKey, &str); 4] = [
    (SortKey::Name, "Name"),
    (SortKey::Size, "Size"),
    (SortKey::Modified, "Modified"),
    (SortKey::Kind, "Kind"),
];
