use super::super::file_commands::CopyAs;
use super::super::wallpaper::{self, Target};
use super::item::send_row;
use super::*;

/// Starts of one application that need no confirmation.
const ASK_ABOVE: usize = 5;

pub(super) fn app_row(
    app: &Rc<desktop::Application>,
    direct: bool,
    folder: Option<PathBuf>,
) -> Row {
    let label = if direct {
        format!("Open with {}", app.name)
    } else {
        app.name.clone()
    };
    let app = app.clone();
    stop(
        Some(assets::application_art(&app.icon)),
        label,
        "".into(),
        false,
        true,
        false,
        run(move |b, window, cx| {
            let paths = folder
                .clone()
                .map_or_else(|| b.selected_paths(), |p| vec![p]);
            let app = (*app).clone();
            let (name, count) = (app.name.clone(), paths.len());
            let ask = app.takes_one_file() && count > ASK_ABOVE;
            let launch = move |b: &mut Browser, cx: &mut Context<Browser>| {
                b.run(
                    move || app.launch(&paths),
                    |b, result, cx| {
                        if let Err(e) = result {
                            b.show_notice(format!("Could not open application. {e}"), true, cx);
                        }
                    },
                    cx,
                );
            };
            if ask {
                b.confirm_launch(name, count, Box::new(launch), window, cx);
            } else {
                launch(b, cx);
            }
        }),
    )
}

impl Browser {
    pub(in crate::ui::menu) fn submenu_rows(&self, branch: Branch) -> Vec<Row> {
        match branch {
            Branch::Cloud => self.cloud_item_rows(),
            Branch::Applications => {
                let folder = self.menu.as_ref().and_then(|menu| {
                    matches!(menu.kind, Kind::Background).then(|| self.pane.dir.clone())
                });
                let mut rows = Vec::new();
                if let Some(menu) = &self.menu {
                    rows.extend(
                        menu.apps
                            .iter()
                            .map(|app| app_row(app, false, folder.clone())),
                    );
                }
                if !rows.is_empty() {
                    rows.push(Row::Separator);
                }
                rows.push(item(
                    g::OPEN_WITH,
                    "Other application…",
                    "",
                    true,
                    move |b, _, cx| {
                        let paths = folder
                            .clone()
                            .map_or_else(|| b.selected_paths(), |p| vec![p]);
                        b.open_with(paths, cx)
                    },
                ));
                rows
            }
            Branch::OpenIn => self.open_in_rows(),
            Branch::CopyAs => [
                (controls::COPY_PATH, CopyAs::Path),
                (controls::COPY_NAME, CopyAs::Name),
                (controls::COPY_QUOTED, CopyAs::Quoted),
                (controls::COPY_URI, CopyAs::Uri),
            ]
            .into_iter()
            .filter(|(name, _)| self.shown(name.choice.id))
            .map(|(name, format)| command(name, true, move |b, _, cx| b.copy_as(format, cx)))
            .collect(),
            Branch::Rotate => [
                (controls::ROTATE_LEFT, false),
                (controls::ROTATE_RIGHT, true),
            ]
            .into_iter()
            .filter(|(name, _)| self.shown(name.choice.id))
            .map(|(name, right)| command(name, true, move |b, _, cx| b.rotate_image(right, cx)))
            .collect(),
            Branch::Actions => self
                .app_actions()
                .into_iter()
                .map(|(icon, label, run)| stop(icon, label, "".into(), false, true, false, run))
                .collect(),
            Branch::Templates => self.template_rows(),
            Branch::Wallpaper => [
                ("desktop", "Desktop", Target::Desktop),
                ("lock-screen", "Lock screen", Target::LockScreen),
                ("wallpaper", "Both", Target::Both),
            ]
            .map(|(icon, label, target)| {
                item(icon, label, "", true, move |b, _, cx| {
                    b.set_wallpaper(target, cx)
                })
            })
            .into(),
            Branch::Devices => self
                .devices
                .share_targets()
                .map(|device| send_row(device.icon, device.name.clone(), device.clone()))
                .collect(),
        }
    }

    /// The other places a selected folder can open.
    pub(super) fn open_in_rows(&self) -> Vec<Row> {
        let Some(dir) = self.single_lead().filter(|e| e.is_dir).map(|e| &e.path) else {
            return Vec::new();
        };
        let (tab, window) = (dir.clone(), dir.clone());
        let mut rows = Vec::new();
        add(
            &mut rows,
            self.shown("menu.open_tab"),
            [item(g::NEW_DESK, "New desk", "", true, move |b, w, cx| {
                b.open_tab(tab.clone(), w, cx)
            })],
        );
        add(
            &mut rows,
            self.shown("menu.open_window"),
            [item(
                g::NEW_WINDOW,
                "New window",
                "",
                true,
                move |b, _, cx| b.open_window(window.clone(), cx),
            )],
        );
        add(
            &mut rows,
            self.shown("menu.terminal"),
            [item(g::TERMINAL, "Terminal", "", true, |b, _, cx| {
                b.terminal_here(cx)
            })],
        );
        rows
    }

    fn set_wallpaper(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        self.run(
            move || wallpaper::set(&path, target),
            |this, result, cx| match result {
                Ok(()) => this.show_notice("Wallpaper set".into(), false, cx),
                Err(e) => this.show_notice(format!("{e:#}"), true, cx),
            },
            cx,
        );
    }
}
