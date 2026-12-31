//! The Network section of the sidebar and the Connect to server dialog.
//!
//! A server opens as a local folder that KIOFuse or GVFS mounts (see
//! `desktop`), so panes browse it like any other folder. The desktop asks for
//! passwords; Lark never sees or saves them. Saved locations live in their
//! own file (see `saved`).

mod address;
mod desktop;
mod saved;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Div, KeyDownEvent, MouseButton,
    MouseDownEvent, SharedString, Window,
};

use crate::browse::pane::Pick;
use crate::browse::places::{self, Place};

use super::browser::Browser;
use super::text_field::{FieldKey, TextField};
use super::widgets::controls::{self as ui, Check};
use super::widgets::dialog::{self, Modal};
use super::widgets::{body_text, line_icon, tip};
pub(super) use address::Address;
use address::Protocol;
use desktop::{Backend, Found, Mount};
use saved::{Change, Location};

#[derive(Default)]
pub(crate) struct Network {
    locations: Vec<Location>,
    /// The saved file, once read. Changes queue until then, so an early
    /// save cannot replace locations not yet loaded.
    file: Option<PathBuf>,
    /// Changes not yet written, numbered by `save_count`.
    queue: Arc<saved::Queue>,
    /// Mounted servers by address.
    mounts: HashMap<String, (Address, Mount)>,
    connecting: HashSet<String>,
    dialog: Option<Dialog>,
    /// Bumped by each change and each discovery, so late results lose.
    save_count: u64,
    discovery: u64,
}

struct Dialog {
    modal: Modal,
    protocol: Protocol,
    field: TextField,
    keep: bool,
    error: Option<String>,
    found: Discovery,
}

enum Discovery {
    Looking,
    Done(Vec<Found>),
    Failed(String),
}

impl Network {
    pub(super) fn dialog_open(&self) -> bool {
        self.dialog.as_ref().is_some_and(|d| d.modal.is_open())
    }

    /// Mounted servers as breadcrumb roots, under their saved names.
    pub(super) fn roots(&self) -> Vec<Place> {
        self.mounts
            .values()
            .map(|(address, mount)| Place {
                label: self.name_of(address),
                path: mount.path.clone(),
                icon: "network",
            })
            .collect()
    }

    fn name_of(&self, address: &Address) -> String {
        self.locations
            .iter()
            .find(|l| l.address == *address)
            .map_or_else(|| address.label(), |l| l.name.clone())
    }

    /// Saved locations, then servers connected without saving.
    fn rows(&self) -> Vec<(String, Address)> {
        let saved = self
            .locations
            .iter()
            .map(|l| (l.name.clone(), l.address.clone()));
        let mut extra: Vec<_> = self
            .mounts
            .values()
            .filter(|(a, _)| !self.locations.iter().any(|l| l.address == *a))
            .map(|(a, _)| (a.label(), a.clone()))
            .collect();
        extra.sort_by(|a, b| a.0.cmp(&b.0));
        saved.chain(extra).collect()
    }

    /// Adds `address` unless it is saved already. Returns the new location.
    fn keep(&mut self, address: &Address) -> Option<Location> {
        if self.locations.iter().any(|l| l.address == *address) {
            return None;
        }
        let location = Location {
            name: address.label(),
            address: address.clone(),
        };
        self.locations.push(location.clone());
        Some(location)
    }
}

impl Browser {
    // ----- Saved locations -----

    pub(super) fn load_network(&mut self, cx: &mut Context<Self>) {
        let Some(file) = saved::file() else { return };
        cx.spawn(async move |this, cx| {
            let read = file.clone();
            let result = cx
                .background_executor()
                .spawn(async move { saved::load(&read) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(list) => {
                    let net = &mut this.network;
                    // Show anything saved before the file was read; its
                    // changes are queued.
                    let early = std::mem::replace(&mut net.locations, list);
                    for l in &early {
                        net.keep(&l.address);
                    }
                    net.file = Some(file);
                    if !early.is_empty() {
                        this.write_network(cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    this.show_notice(format!("{e}. Network locations won't be saved."), true, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    fn save_network(&mut self, change: Change, cx: &mut Context<Self>) {
        let net = &mut self.network;
        net.save_count += 1;
        net.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((net.save_count, change));
        self.write_network(cx);
    }

    /// Writes the queued changes in the background. Once every change is
    /// written, shows the list as saved, which includes other windows' changes.
    fn write_network(&mut self, cx: &mut Context<Self>) {
        let net = &self.network;
        let Some(file) = net.file.clone() else { return };
        let queue = net.queue.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { saved::write_queued(&file, &queue) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(Some((last, list))) if last == this.network.save_count => {
                    this.network.locations = list;
                    cx.notify();
                }
                Ok(_) => {}
                Err(e) => this.show_notice(e, true, cx),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn forget_location(&mut self, address: &Address, cx: &mut Context<Self>) {
        self.network.locations.retain(|l| l.address != *address);
        self.save_network(Change::Remove(address.clone()), cx);
        cx.notify();
    }

    // ----- Connecting -----

    /// Connects to a server address typed in the location bar.
    pub(super) fn connect_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        match Address::parse(url, Protocol::Smb) {
            Ok(address) => self.connect(address, cx),
            Err(e) => self.show_notice(e, true, cx),
        }
        window.focus(&self.files_focus);
    }

    /// Mounts `address` through the desktop, then opens it in this pane.
    fn connect(&mut self, address: Address, cx: &mut Context<Self>) {
        if address.dropped_password {
            let text = "Lark left the password out. The desktop will ask for it.";
            self.show_notice(text.into(), false, cx);
        }
        let key = address.as_str().to_string();
        if !self.network.connecting.insert(key.clone()) {
            return;
        }
        let (id, generation) = (self.pane_id, self.pane.generation());
        cx.spawn(async move |this, cx| {
            let target = address.clone();
            let result = cx
                .background_executor()
                .spawn(async move { desktop::mount(&target, &desktop::run) })
                .await;
            this.update(cx, |this, cx| {
                this.network.connecting.remove(&key);
                match result {
                    Ok(mount) => {
                        let dir = mount.path.clone();
                        this.network.mounts.insert(key, (address, mount));
                        this.navigate_unless_moved(id, generation, dir, cx);
                    }
                    Err(e) => {
                        let name = this.network.name_of(&address);
                        this.show_notice(format!("Cannot connect to {name}: {e}"), true, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Closes panes in the server and unmounts GVFS connections.
    pub(super) fn disconnect(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((address, mount)) = self.network.mounts.get(key).cloned() else {
            return;
        };
        let home = places::home();
        for id in self.pane_ids() {
            self.with_pane(id, |this| {
                if this.pane.dir.starts_with(&mount.path) {
                    this.navigate(home.clone(), Pick::Nothing, cx);
                }
            });
        }
        // KIOFuse shares its mount across applications and offers no unmount call.
        if mount.backend != Backend::Gvfs {
            self.network.mounts.remove(key);
            cx.notify();
            return;
        }
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let target = address.clone();
            let result = cx
                .background_executor()
                .spawn(async move { desktop::unmount(&target, &desktop::run) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.network.mounts.remove(&key);
                    }
                    Err(e) => this.show_notice(format!("Cannot disconnect: {e}"), true, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ----- Dialog -----

    pub(super) fn open_network_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fallback = self.files_focus.clone();
        let previous = self.network.dialog.as_mut().map(|d| &mut d.modal);
        let modal = Modal::open(previous, &fallback, window, cx);
        self.network.dialog = Some(Dialog {
            modal,
            protocol: Protocol::Smb,
            field: TextField::default(),
            keep: true,
            error: None,
            found: Discovery::Looking,
        });
        self.discover(cx);
        cx.notify();
    }

    fn close_network_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.network.dialog {
            d.modal.close();
            cx.notify();
        }
    }

    fn discover(&mut self, cx: &mut Context<Self>) {
        self.network.discovery += 1;
        let ticket = self.network.discovery;
        if let Some(d) = &mut self.network.dialog {
            d.found = Discovery::Looking;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { desktop::discover(&desktop::run) })
                .await;
            this.update(cx, |this, cx| {
                let net = &mut this.network;
                if let Some(d) = net.dialog.as_mut().filter(|_| net.discovery == ticket) {
                    d.found = match result {
                        Ok(found) => Discovery::Done(found),
                        Err(e) => Discovery::Failed(e),
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn submit_network_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.network.dialog else {
            return;
        };
        match Address::parse(d.field.text(), d.protocol) {
            Err(e) => {
                d.error = Some(e);
                d.field.select_all();
                cx.notify();
            }
            Ok(address) => {
                if let Some(location) = d.keep.then(|| self.network.keep(&address)).flatten() {
                    self.save_network(Change::Add(location), cx);
                }
                self.close_network_dialog(cx);
                self.connect(address, cx);
            }
        }
    }

    fn network_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.network.dialog else {
            return;
        };
        cx.stop_propagation();
        let before = d.field.text().to_string();
        let paste = || cx.read_from_clipboard().and_then(|c| c.text());
        let result = d.field.key(&e.keystroke, paste);
        if d.field.text() != before {
            d.error = None;
            // A typed scheme picks its protocol.
            if d.field.text().contains("://") {
                if let Ok(a) = Address::parse(d.field.text(), d.protocol) {
                    d.protocol = a.protocol();
                }
            }
        }
        match result {
            FieldKey::Submit => self.submit_network_dialog(cx),
            FieldKey::Cancel => self.close_network_dialog(cx),
            FieldKey::Copied(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.notify();
            }
            FieldKey::Changed => cx.notify(),
            FieldKey::Ignored => {}
        }
    }

    fn with_dialog(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Dialog)) {
        if let Some(d) = &mut self.network.dialog {
            f(d);
            cx.notify();
        }
    }

    // ----- Rendering -----

    pub(super) fn server_menu_status(&self, address: &Address) -> (bool, bool) {
        (
            self.network.mounts.contains_key(address.as_str()),
            self.network
                .locations
                .iter()
                .any(|location| location.address == *address),
        )
    }

    /// The network places: one row per server, then Connect to server.
    pub(super) fn render_network(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let mut rows: Vec<AnyElement> = self
            .network
            .rows()
            .into_iter()
            .enumerate()
            .map(|(i, (name, address))| {
                let key = address.as_str().to_string();
                let mount = self.network.mounts.get(&key).map(|(_, m)| m.clone());
                let connecting = self.network.connecting.contains(&key);
                let on = mount
                    .as_ref()
                    .is_some_and(|m| self.pane.dir.starts_with(&m.path));
                let saved = self.network.locations.iter().any(|l| l.address == address);
                let aside = if connecting {
                    "Connecting…"
                } else {
                    address.protocol().name()
                };
                let group: SharedString = format!("net-row-{i}").into();
                let end = match (&mount, saved) {
                    (Some(m), _) if m.backend == Backend::Gvfs => Some(
                        self.row_button(("net-eject", i).into(), "eject", 14.)
                            .tooltip(tip("Disconnect", t))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.disconnect(&key, cx);
                            })),
                    ),
                    (_, true) => {
                        let address = address.clone();
                        Some(
                            self.row_button(("net-forget", i).into(), "close", 12.)
                                .invisible()
                                .group_hover(group.clone(), |s| s.visible())
                                .tooltip(tip("Remove from Network", t))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.forget_location(&address, cx);
                                })),
                        )
                    }
                    _ => None,
                };
                let row = self.place_row(("net", i).into(), "server", name, on);
                let row = match &mount {
                    Some(m) => self.sidebar_drop_target(row, m.path.clone(), cx),
                    None => row,
                };
                let status = if mount.is_some() {
                    format!("{}, connected", address.as_str())
                } else {
                    address.as_str().to_string()
                };
                row.group(group)
                    .on_mouse_down(MouseButton::Right, {
                        let address = address.clone();
                        cx.listener(move |b, event: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            b.open_server_menu(address.clone(), event.position, w, cx);
                        })
                    })
                    .tooltip(tip(status, t))
                    .child(self.aside(aside))
                    .children(end)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.connect(address.clone(), cx);
                        window.focus(&this.files_focus);
                    }))
                    .into_any_element()
            })
            .collect();
        rows.push(
            self.quiet_row("net-connect".into(), "server", "Connect to server…")
                .on_click(cx.listener(|this, _, window, cx| this.open_network_dialog(window, cx)))
                .into_any_element(),
        );
        rows
    }

    pub(super) fn render_network_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.network.dialog.as_mut()?.modal.tick(window, cx) else {
            self.network.dialog = None;
            return None;
        };
        let d = self.network.dialog.as_ref()?;
        let t = &self.theme;
        let focused = d.modal.focus.is_focused(window);

        let protocols = ui::segments(t).children(Protocol::ALL.into_iter().map(|p| {
            ui::segment(p.name(), p.name(), p == d.protocol, t).on_click(cx.listener(
                move |this, _, window, cx| {
                    let focus = this.network.dialog.as_ref().map(|d| d.modal.focus.clone());
                    this.with_dialog(cx, |d| d.protocol = p);
                    if let Some(focus) = focus {
                        window.focus(&focus);
                    }
                },
            ))
        }));

        let field = ui::input("net-address", focused, d.error.is_some(), t)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let focus = this.network.dialog.as_ref().map(|d| d.modal.focus.clone());
                    this.with_dialog(cx, |d| {
                        d.field
                            .mouse_down(e.position.x, e.click_count, e.modifiers.shift)
                    });
                    if let Some(focus) = focus {
                        window.focus(&focus);
                    }
                }),
            )
            .child(
                d.field
                    .render(t, focused, d.protocol.hint(), cx, |b: &mut Browser| {
                        b.network.dialog.as_mut().map(|d| &mut d.field)
                    }),
            );

        let keep = div()
            .id("net-keep")
            .flex()
            .items_center()
            .gap(px(10.))
            .pt(px(12.))
            .cursor_pointer()
            .child(ui::checkbox(if d.keep { Check::On } else { Check::Off }, t))
            .child("Keep it in places")
            .on_click(cx.listener(|this, _, _, cx| this.with_dialog(cx, |d| d.keep = !d.keep)));

        let refresh = self
            .row_button("net-refresh".into(), "refresh", 14.)
            .tooltip(tip("Look again", t))
            .on_click(cx.listener(|this, _, _, cx| this.discover(cx)));
        let hover = t.hover;
        let found: Vec<AnyElement> = match &d.found {
            Discovery::Looking => vec![ui::note("Looking…", t).into_any_element()],
            Discovery::Failed(e) => vec![ui::note(e.clone(), t).into_any_element()],
            Discovery::Done(list) if list.is_empty() => {
                vec![ui::note("No servers found on this network", t).into_any_element()]
            }
            Discovery::Done(list) => list
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let address = f.address.clone();
                    div()
                        .id(("net-found", i))
                        .flex()
                        .items_center()
                        .gap(px(11.))
                        .h(px(40.))
                        .mx(px(-8.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .hover(move |r| r.bg(hover))
                        .child(line_icon("server", 20., t.fg.opacity(0.78)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(one_line(f.name.clone()))
                                .child(
                                    one_line(address.label())
                                        .text_size(px(12.))
                                        .text_color(t.fg2),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(t.fg2)
                                .child(address.protocol().name()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_dialog(cx, |d| {
                                d.protocol = address.protocol();
                                d.field = TextField::at_end(address.as_str().to_string());
                                d.error = None;
                            })
                        }))
                        .into_any_element()
                })
                .collect(),
        };

        let body = div()
            .id("net-body")
            .child(div().flex().child(protocols))
            .child(ui::field_label("Address", t).pt(px(16.)))
            .child(field)
            .children(d.error.clone().map(|e| {
                div()
                    .pt(px(6.))
                    .text_size(px(12.5))
                    .text_color(t.error)
                    .child(body_text("network-error", e, t))
            }))
            .child(keep)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::heading("On this network"))
                    .child(div().pt(px(14.)).child(refresh)),
            )
            .children(found)
            .child(
                ui::note(
                    "The desktop asks for any password. Lark never sees or saves it.",
                    t,
                )
                .pt(px(14.)),
            );

        let sheet = div()
            .id("net-dialog")
            .key_context("NetworkDialog")
            .track_focus(&d.modal.focus)
            .on_key_down(cx.listener(Self::network_key))
            .flex()
            .flex_col()
            .child(dialog::title("Connect to server", t))
            .child(dialog::body(body, None, t))
            .child(dialog::actions(
                None,
                [
                    ui::button("net-cancel", "Cancel", false, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.close_network_dialog(cx))),
                    ui::button("net-go", "Connect", true, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.submit_network_dialog(cx))),
                ],
            ));

        Some(dialog::frame(
            &d.modal,
            p,
            480.,
            sheet,
            cx.listener(|this, _, _, cx| this.close_network_dialog(cx)),
            window,
            t,
        ))
    }
}

fn one_line(text: impl Into<SharedString>) -> Div {
    div()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .child(text.into())
}
