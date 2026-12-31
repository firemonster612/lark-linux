//! The cloud rows in the places column: one per account, then Add account.

use std::path::PathBuf;

use gpui::{prelude::*, AnyElement, Context, KeyDownEvent, MouseButton};

use crate::browse::pane::Pick;
use crate::ui::browser::Browser;
use crate::ui::widgets::tip;

use super::dialog::Page;
use super::{rclone, Account};

impl Browser {
    /// The cloud places: one row per account, then Add account.
    pub(in crate::ui) fn render_cloud(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for (i, a) in self.cloud.accounts.iter().enumerate() {
            rows.push(self.cloud_row(i, a, cx).into_any_element());
            for (j, pin) in self
                .cloud
                .pins
                .iter()
                .enumerate()
                .filter(|(_, p)| p.account == a.name && p.remote == a.remote())
            {
                let local = pin.local();
                let folder = pin.folder;
                let label = local
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let open = local.clone();
                rows.push(
                    self.place_row(
                        ("offline-place", j).into(),
                        "offline",
                        label,
                        self.pane.dir.starts_with(&local),
                    )
                    .ml(gpui::px(14.))
                    .tooltip(tip(
                        format!("Offline copy of {}", pin.relative),
                        &self.theme,
                    ))
                    .on_click(
                        cx.listener(move |b, _, _, cx| b.open_offline(open.clone(), folder, cx)),
                    )
                    .on_key_down(cx.listener(move |b, e: &KeyDownEvent, _, cx| {
                        if activates(e) {
                            cx.stop_propagation();
                            b.open_offline(local.clone(), folder, cx)
                        }
                    }))
                    .into_any_element(),
                );
            }
        }
        rows.push(
            self.quiet_row("cloud-add".into(), "cloud", "Add account")
                .on_click(
                    cx.listener(|this, _, window, cx| {
                        this.open_cloud_dialog(Page::Pick, window, cx)
                    }),
                )
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if activates(e) {
                        cx.stop_propagation();
                        this.open_cloud_dialog(Page::Pick, window, cx)
                    }
                }))
                .into_any_element(),
        );
        rows
    }

    fn open_offline(&mut self, path: PathBuf, folder: bool, cx: &mut Context<Self>) {
        if folder {
            self.navigate(path, Pick::Nothing, cx);
        } else {
            self.open_files(vec![path], cx);
        }
    }

    fn cloud_row(&self, i: usize, a: &Account, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let on = a
            .mount
            .as_ref()
            .is_some_and(|m| self.pane.dir.starts_with(m));
        let busy = self.cloud.busy.contains(&a.name);
        let status = match (&a.mount, a.owned) {
            _ if busy => "Working…".to_string(),
            (Some(m), _) if a.native() => format!("Dropbox desktop at {}", m.display()),
            (None, _) => format!("{}, click to connect", rclone::kind_label(&a.kind)),
            (Some(m), true) => format!(
                "{}, connected at {}",
                rclone::kind_label(&a.kind),
                m.display()
            ),
            (Some(m), false) => format!("Mounted outside Lark at {}", m.display()),
        };
        let (open, key, eject, manage) = (
            a.name.clone(),
            a.name.clone(),
            a.name.clone(),
            a.name.clone(),
        );
        let row = self.cloud_place(i, a, on);
        let row = match &a.mount {
            Some(m) => self.sidebar_drop_target(row, m.clone(), cx),
            None => row,
        };
        row.when(a.mount.is_none() && !busy, |row| row.opacity(0.6))
            .tooltip(tip(status, t))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.cloud_open(open.clone(), cx);
                window.focus(&this.files_focus);
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if activates(e) {
                    cx.stop_propagation();
                    this.cloud_open(key.clone(), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_cloud_menu(manage.clone(), e.position, window, cx);
                }),
            )
            .when(busy, |row| row.child(self.aside("…")))
            .when(!busy && a.owned && a.mount.is_some(), |row| {
                row.child(
                    self.row_button(("cloud-eject", i).into(), "eject", 14.)
                        .tooltip(tip("Disconnect", t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.cloud_disconnect(eject.clone(), cx);
                        })),
                )
            })
    }
}

/// Enter or Space on a focused row.
fn activates(e: &KeyDownEvent) -> bool {
    let m = &e.keystroke.modifiers;
    !(m.alt || m.control || m.platform || m.shift)
        && matches!(e.keystroke.key.as_str(), "enter" | "space")
}
