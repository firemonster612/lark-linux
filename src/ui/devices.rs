//! Device rows share the remote-root and delayed navigation rules of servers.
mod connect;
mod mtp;

use super::{browser::Browser, drag::DraggedFiles, preferences::controls::DEVICES, widgets::tip};
use crate::browse::{
    pane::Pick,
    places::{self, Place},
};
use gpui::{prelude::*, AnyElement, Context, ExternalPaths};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Link {
    Connect(String),
    Gvfs(String),
    Kio(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Device {
    link: Link,
    pub(super) name: String,
    pub(super) icon: &'static str,
    battery: Option<i32>,
    /// KDE Connect's share plugin is on, so the device accepts files.
    pub(super) share: bool,
}

#[derive(Default)]
pub(super) struct Devices {
    peers: Vec<Device>,
    phones: Vec<Device>,
    mounts: HashMap<Link, (PathBuf, Link)>,
    busy: HashSet<Link>,
}

impl Devices {
    /// KDE Connect devices that accept files.
    pub(super) fn share_targets(&self) -> impl Iterator<Item = &Device> {
        self.peers.iter().filter(|d| d.share)
    }

    fn all(&self) -> impl Iterator<Item = &Device> {
        self.peers.iter().chain(&self.phones)
    }

    pub(super) fn roots(&self) -> impl Iterator<Item = Place> + '_ {
        self.all().filter_map(|d| {
            Some(Place {
                label: d.name.clone(),
                path: self.mounts.get(&d.link)?.0.clone(),
                icon: d.icon,
            })
        })
    }
}

impl Browser {
    pub(super) fn watch_devices(&self, cx: &mut Context<Self>) {
        // Keep slow USB backends independent of the KDE Connect session.
        for (is_usb, list) in [
            (false, connect::list as fn() -> Vec<Device>),
            (true, mtp::list),
        ] {
            cx.spawn(async move |this, cx| loop {
                let Ok(shown) = this.update(cx, |this, _| {
                    this.saved.settings.shows(DEVICES.id, DEVICES.on)
                }) else {
                    break;
                };
                if shown {
                    let devices = cx.background_executor().spawn(async move { list() }).await;
                    this.update(cx, |this, cx| this.set_devices(is_usb, devices, cx))
                        .ok();
                }
                cx.background_executor().timer(Duration::from_secs(8)).await;
            })
            .detach();
        }
    }

    /// Asks KDE Connect again, so a menu offers a phone that just connected.
    pub(super) fn refresh_peers(&mut self, cx: &mut Context<Self>) {
        self.run(
            connect::list,
            |this, devices, cx| this.set_devices(false, devices, cx),
            cx,
        );
    }

    fn set_devices(&mut self, is_usb: bool, mut devices: Vec<Device>, cx: &mut Context<Self>) {
        devices.sort_by(|a, b| a.name.cmp(&b.name));
        let state = &mut self.devices;
        let previous = if is_usb {
            &mut state.phones
        } else {
            &mut state.peers
        };
        if *previous == devices {
            return;
        }
        for old in previous.iter() {
            if !devices.iter().any(|d| d.link == old.link) {
                state.mounts.remove(&old.link);
            }
        }
        *previous = devices;
        cx.notify();
    }

    fn open_device(&mut self, device: Device, cx: &mut Context<Self>) {
        let link = device.link;
        if !self.devices.busy.insert(link.clone()) {
            return;
        }
        let (pane, generation) = (self.pane_id, self.pane.generation());
        let target = link.clone();
        let name = device.name.clone();
        self.run(
            move || match &target {
                Link::Connect(id) => connect::mount(id).map(|path| (path, target)),
                _ => mtp::open(&name, target),
            },
            move |this, result, cx| {
                this.devices.busy.remove(&link);
                match result {
                    Ok((path, backend)) if this.devices.all().any(|d| d.link == link) => {
                        this.devices.mounts.insert(link, (path.clone(), backend));
                        this.navigate_unless_moved(pane, generation, path, cx);
                    }
                    Ok(_) => (),
                    Err(e) => {
                        this.show_notice(format!("Could not open {}. {e}", device.name), true, cx)
                    }
                }
                cx.notify();
            },
            cx,
        );
        cx.notify();
    }

    fn eject_phone(&mut self, link: Link, cx: &mut Context<Self>) {
        let Some((path, target)) = self.devices.mounts.get(&link).cloned() else {
            return;
        };
        if !self.devices.busy.insert(link.clone()) {
            return;
        }
        for pane in self.pane_ids() {
            self.with_pane(pane, |this| {
                if this.pane.dir.starts_with(&path) {
                    this.navigate(places::home(), Pick::Nothing, cx);
                }
            });
        }
        self.run(
            move || match target {
                Link::Gvfs(uri) => mtp::eject(&uri),
                // KIOFuse expires unused locations on its own.
                _ => Ok(()),
            },
            move |this, result, cx| {
                this.devices.busy.remove(&link);
                match result {
                    Ok(()) => {
                        this.devices.mounts.remove(&link);
                    }
                    Err(e) => this.show_notice(format!("Could not eject phone. {e}"), true, cx),
                }
                cx.notify();
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn send_to_device(
        &mut self,
        device: Device,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Link::Connect(id) = device.link else {
            return;
        };
        let name = device.name;
        let count = paths.len();
        if count == 0 {
            return;
        }
        let what = if count == 1 {
            "1 file".into()
        } else {
            format!("{count} files")
        };
        self.show_notice(format!("Sending {what} to {name}…"), false, cx);
        self.run(
            move || connect::send(&id, &paths),
            move |this, result, cx| match result {
                Ok(()) => {
                    this.show_notice(format!("KDE Connect accepted {what} for {name}"), false, cx)
                }
                Err(e) => this.show_notice(format!("Could not send to {name}. {e}"), true, cx),
            },
            cx,
        );
    }

    pub(super) fn render_devices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.devices
            .all()
            .enumerate()
            .map(|(i, device)| {
                let mount = self.devices.mounts.get(&device.link).map(|(path, _)| path);
                let active = mount.is_some_and(|p| self.pane.dir.starts_with(p));
                let busy = self.devices.busy.contains(&device.link);
                let detail = if busy {
                    Some("Connecting…".into())
                } else {
                    device.battery.map(|n| format!("{n}% battery"))
                };
                let mut row = self.place_with_detail(
                    ("device", i).into(),
                    device.icon,
                    device.name.clone().into(),
                    active,
                    detail,
                );
                if matches!(device.link, Link::Connect(_)) {
                    let (internal, external) = (device.clone(), device.clone());
                    let accent = self.theme.accent;
                    let name = device.name.clone();
                    row = row
                        .drag_over::<DraggedFiles>(move |s, files, window, _| {
                            files.over_device(&name, window);
                            s.border_color(accent)
                        })
                        .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(accent))
                        .on_drop(cx.listener(move |this, files: &DraggedFiles, _, cx| {
                            match files.send_paths() {
                                Ok(paths) => this.send_to_device(internal.clone(), paths, cx),
                                Err(reason) => this.show_notice(reason.into(), true, cx),
                            }
                        }))
                        .on_drop(cx.listener(move |this, files: &ExternalPaths, _, cx| {
                            this.send_to_device(external.clone(), files.paths().to_vec(), cx);
                        }));
                } else if let Some(path) = mount {
                    let link = device.link.clone();
                    let label = if matches!(link, Link::Kio(_)) {
                        "Disconnect"
                    } else {
                        "Eject"
                    };
                    row = self.sidebar_drop_target(row, path.clone(), cx).child(
                        self.row_button(("device-eject", i).into(), "eject", 14.)
                            .tooltip(tip(label, &self.theme))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.eject_phone(link.clone(), cx);
                            })),
                    );
                }
                let device = device.clone();
                row.on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.files_focus);
                    this.open_device(device.clone(), cx);
                }))
                .into_any_element()
            })
            .collect()
    }
}
