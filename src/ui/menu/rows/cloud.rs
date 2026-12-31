//! One provider branch per item. Native Dropbox supplies its own actions.
//! The account's place also works when its folder has no items.
use super::*;
use crate::ui::cloud::{self, Account, Action, Group, Provider, Target};

fn action(
    target: &Target,
    icon: &'static str,
    label: impl Into<SharedString>,
    command: Action,
) -> Row {
    let target = target.clone();
    item(icon, label, "", true, move |b, _, cx| {
        b.cloud_action(target.clone(), command.clone(), cx)
    })
}

fn trash(provider: Provider) -> Row {
    let url = match provider {
        Provider::Drive => "https://drive.google.com/drive/trash",
        Provider::OneDrive => "https://onedrive.live.com/?qt=recyclebin",
        Provider::Dropbox => "https://www.dropbox.com/deleted_files",
        Provider::WebDav => unreachable!(),
    };
    item(g::TRASH, "Open cloud trash", "", true, move |_, _, cx| {
        cx.open_url(url)
    })
}

impl Browser {
    pub(in crate::ui) fn open_cloud_menu(
        &mut self,
        name: String,
        at: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::Cloud(name), at, Corner::TopLeft, false, w, cx);
    }

    fn cloud_selection(&self) -> Option<Target> {
        let entry = self.single_lead()?;
        self.cloud.target(&entry.path, entry.is_dir)
    }

    pub(super) fn cloud_branch(&self) -> Option<Row> {
        let target = self.cloud_selection()?;
        Some(branch(
            target.account.icon(),
            target.account.provider()?.label(),
            Branch::Cloud,
        ))
    }

    pub(in crate::ui::menu) fn load_dropbox_verbs(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else {
            return;
        };
        let path = match &menu.kind {
            Kind::Items => self
                .cloud_selection()
                .filter(|t| t.account.native())
                .map(|t| t.path()),
            Kind::Cloud(name) => self
                .cloud
                .account(name)
                .filter(|a| a.native())
                .and_then(|a| a.mount.clone()),
            _ => None,
        };
        let Some(path) = path else {
            return;
        };
        let focus = menu.focus.clone();
        self.run(
            move || cloud::verbs(&path),
            move |b, verbs, cx| {
                if let Some(menu) = b.menu.as_mut().filter(|m| m.focus == focus) {
                    menu.dropbox = verbs;
                    cx.notify();
                }
            },
            cx,
        )
    }

    fn native_rows(&self, target: &Target) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut browse = false;
        let mut history = false;
        for verb in self.menu.iter().flat_map(|m| &m.dropbox) {
            let icon = match verb.name.as_str() {
                "browse" => {
                    browse = true;
                    g::OPEN
                }
                "revisions" => {
                    history = true;
                    g::RECENT
                }
                "copylink" | "copy_link" | "sharelink" => g::LINK,
                _ => "dropbox",
            };
            let name = verb.name.clone();
            let target = target.clone();
            rows.push(item(
                icon,
                verb.label.clone(),
                "",
                verb.enabled,
                move |b, _, cx| b.cloud_action(target.clone(), Action::Native(name.clone()), cx),
            ));
        }
        if !browse {
            rows.push(action(
                target,
                g::OPEN,
                "Open on website",
                Action::Web(false),
            ));
        }
        if !history && !target.folder {
            rows.push(action(
                target,
                g::RECENT,
                "Version history",
                Action::Web(true),
            ));
        }
        if self.cloud.selective && target.folder && !target.relative.is_empty() {
            rows.push(action(
                target,
                "cloud",
                "Online-only (exclude folder)",
                Action::Exclude(true),
            ));
        }
        rows
    }

    pub(super) fn cloud_item_rows(&self) -> Vec<Row> {
        let Some(target) = self.cloud_selection() else {
            return Vec::new();
        };
        let account = &target.account;
        let Some(provider) = account.provider() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if account.native() {
            rows.extend(self.native_rows(&target));
        } else {
            rows.push(action(
                &target,
                g::LINK,
                "Copy public link",
                Action::Link(false),
            ));
            if matches!(provider, Provider::Dropbox | Provider::OneDrive) {
                rows.push(action(
                    &target,
                    g::LINK,
                    "Request 7-day public link",
                    Action::Link(true),
                ));
            }
            rows.push(action(
                &target,
                g::OPEN,
                "Open on website",
                Action::Web(false),
            ));
            if !target.folder {
                let label = if provider == Provider::Dropbox {
                    "Version history"
                } else {
                    "Open web page for history"
                };
                rows.push(action(&target, g::RECENT, label, Action::Web(true)));
            }
            rows.push(Row::Separator);
            if let Some(pin) = self.cloud.pins.iter().find(|p| p.matches(&target)) {
                if pin.relative == target.relative {
                    rows.push(action(
                        &target,
                        "refresh",
                        "Sync offline copy",
                        Action::Sync(pin.clone()),
                    ));
                    rows.push(action(
                        &target,
                        "cloud",
                        "Online-only",
                        Action::Release(pin.clone()),
                    ));
                } else {
                    rows.push(item(
                        "offline",
                        "In an offline folder",
                        "",
                        false,
                        |_, _, _| {},
                    ));
                }
            } else if !target.relative.is_empty() {
                rows.push(action(
                    &target,
                    "offline",
                    "Make available offline",
                    Action::Pin,
                ));
            }
        }
        rows.push(Row::Separator);
        rows.extend(self.pause_row(account));
        rows.push(trash(provider));
        rows
    }

    fn pause_row(&self, account: &Account) -> Option<Row> {
        let paused = self.cloud.paused(&account.name)?;
        let name = account.name.clone();
        let (icon, label) = if paused {
            ("play", "Resume uploads")
        } else {
            ("pause", "Pause uploads")
        };
        Some(item(icon, label, "", true, move |b, _, cx| {
            b.pause_cloud(name.clone(), !paused, cx)
        }))
    }

    pub(super) fn cloud_account_rows(&self, name: &str) -> Vec<Row> {
        let Some(account) = self.cloud.account(name) else {
            return Vec::new();
        };
        let key = name.to_string();
        let mut rows = vec![item(
            g::OPEN,
            if account.mount.is_some() {
                "Open"
            } else {
                "Connect"
            },
            "",
            true,
            move |b, _, cx| b.cloud_open(key.clone(), cx),
        )];
        rows.extend(self.pause_row(account));
        if let Some(provider) = account.provider() {
            rows.push(trash(provider));
        }
        if account.native() {
            let dir = account.mount.as_ref().unwrap();
            rows.extend(self.native_rows(&account.target(dir, true).unwrap()));
            for path in &self.cloud.excluded {
                if let Some(target) = account.target(path, true) {
                    rows.push(action(
                        &target,
                        "offline",
                        format!("Include {}", target.relative),
                        Action::Exclude(false),
                    ));
                }
            }
        }
        if account.provider() == Some(Provider::Drive) && !account.is_view() {
            rows.push(Row::Separator);
            for group in [Group::Shared, Group::Starred, Group::Drives] {
                let key = name.to_string();
                let enabled = self.cloud.groups.contains(&(key.clone(), group));
                let label = format!(
                    "{} {}",
                    if enabled { "Hide" } else { "Show" },
                    group.label()
                );
                rows.push(item(
                    if enabled { g::CHECK } else { g::FOLDER },
                    label,
                    "",
                    true,
                    move |b, _, cx| b.change_google_place(key.clone(), group, cx),
                ));
            }
        }
        if account.owned {
            let key = name.to_string();
            rows.push(item(g::EJECT, "Disconnect", "", true, move |b, _, cx| {
                b.cloud_disconnect(key.clone(), cx)
            }));
        }
        let name = name.to_string();
        rows.push(item(
            g::SETTINGS,
            "Manage accounts…",
            "",
            true,
            move |b, w, cx| b.manage_cloud(name.clone(), w, cx),
        ));
        rows
    }
}
