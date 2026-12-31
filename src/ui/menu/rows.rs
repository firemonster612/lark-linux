//! Commands and availability for each popup. Keyboard and pointer share these rows.
//! Settings can hide each command of the item and folder menus. Rows follow
//! the order of the Canopy spec's menu tables; commands the spec doesn't
//! list sit with their kind.
use self::submenu::app_row;
use super::tiles::{tile, tiles};
use super::*;

mod background;
mod cloud;
mod crumb;
mod desk;
mod item;
mod places;
mod submenu;
mod view;
use crate::ui::browser::trash_files;
use crate::ui::glyphs as g;
use crate::ui::preferences::controls;

/// Adds `new` when Settings shows its command.
fn add(rows: &mut Vec<Row>, shown: bool, new: impl IntoIterator<Item = Row>) {
    if shown {
        rows.extend(new);
    }
}

/// Drops separators left at the ends or doubled by hidden commands.
fn tidy(rows: Vec<Row>) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::with_capacity(rows.len());
    for row in rows {
        let separator = matches!(row, Row::Separator);
        if separator && matches!(out.last(), None | Some(Row::Separator)) {
            continue;
        }
        out.push(row);
    }
    if matches!(out.last(), Some(Row::Separator)) {
        out.pop();
    }
    out
}

fn run(f: impl Fn(&mut Browser, &mut Window, &mut Context<Browser>) + 'static) -> Run {
    Rc::new(f)
}

/// A command row with the line icon `icon` from `glyphs`.
fn item(
    icon: &'static str,
    label: impl Into<SharedString>,
    keys: &'static str,
    enabled: bool,
    f: impl Fn(&mut Browser, &mut Window, &mut Context<Browser>) + 'static,
) -> Row {
    let icon = Some(assets::icon(icon));
    stop(icon, label, keys.into(), false, enabled, false, Rc::new(f))
}

fn stop(
    icon: Option<SharedString>,
    label: impl Into<SharedString>,
    keys: SharedString,
    current: bool,
    enabled: bool,
    keep_open: bool,
    run: Run,
) -> Row {
    Row::Stop(Stop {
        look: Look::Item {
            icon,
            branch: None,
            label: label.into(),
            keys: crate::ui::keymap::shown(&keys),
            current,
        },
        enabled,
        keep_open,
        run,
    })
}

fn command(
    name: controls::MenuCommand,
    enabled: bool,
    f: impl Fn(&mut Browser, &mut Window, &mut Context<Browser>) + 'static,
) -> Row {
    item(name.icon, name.label, name.keys, enabled, f)
}

fn flyout(name: controls::MenuCommand, submenu: Branch) -> Row {
    branch(name.icon, name.label, submenu)
}

fn branch(icon: &'static str, label: &'static str, branch: Branch) -> Row {
    Row::Stop(Stop {
        look: Look::Item {
            icon: Some(assets::icon(icon)),
            label: label.into(),
            keys: "".into(),
            branch: Some(branch),
            current: false,
        },
        enabled: true,
        keep_open: true,
        run: run(move |b, _, cx| b.set_submenu(Some(branch), true, cx)),
    })
}

impl Browser {
    /// The selection tally opens the same commands as a file right-click,
    /// right-aligned just below the tally.
    pub(in crate::ui) fn open_selection_menu(
        &mut self,
        anchor: Point<Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = anchor + point(px(0.), px(4.));
        self.open_menu(Kind::Items, at, Corner::TopRight, keyboard, window, cx);
    }

    // ----- Rows -----

    pub(super) fn menu_rows(&self, kind: &Kind) -> Vec<Row> {
        match kind {
            Kind::Text(menu) => text_rows(menu),
            Kind::Items => tidy(self.item_rows()),
            Kind::Cloud(name) => tidy(self.cloud_account_rows(name)),
            Kind::Place(dir) => self.place_rows(dir),
            Kind::Drive(drive) => tidy(self.drive_rows(drive)),
            Kind::Server(address) => tidy(self.server_rows(address)),
            Kind::SavedSearch(label) => tidy(self.saved_search_rows(label)),
            Kind::Background => tidy(self.background_rows()),
            Kind::Templates => self.template_rows(),
            Kind::ViewOptions { more } => self.view_option_rows(*more),
            Kind::Crumb(crumb) => self.crumb_rows(crumb),
            Kind::Desk(key) => self.desk_rows(*key),
            Kind::ListColumns => self.list_column_rows(),
        }
    }

    /// True in a real folder outside the Trash, where new files can go.
    pub(in crate::ui) fn writable(&self) -> bool {
        trash_spot(&self.pane.dir) == TrashSpot::Outside
            && !self.in_tag_location()
            && self.pane.home_search.is_none()
    }

    /// Whether Settings shows the menu command `id`.
    fn shown(&self, id: &str) -> bool {
        controls::shown(&self.saved.settings, id)
    }
}

fn favorite_row(dir: PathBuf) -> Row {
    item(
        g::FAVORITE,
        "Add to favorites",
        "Ctrl+D",
        true,
        move |b, _, cx| {
            if !b.saved.settings.favorites().contains(&dir) {
                b.toggle_favorite(dir.clone(), cx);
            }
        },
    )
}

fn text_rows(menu: &TextMenu) -> Vec<Row> {
    let text = menu.text.clone();
    let mut rows = vec![item(
        g::COPY,
        "Copy",
        "Ctrl+C",
        !text.is_empty(),
        move |_, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string()));
        },
    )];
    if let Some(link) = menu.link.clone() {
        let copy = link.clone();
        rows.push(item(
            g::COPY_PATH,
            "Copy link",
            "",
            true,
            move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
            },
        ));
        rows.push(item(g::OPEN, "Open link", "", true, move |_, _, cx| {
            cx.open_url(&link)
        }));
    }
    rows
}
