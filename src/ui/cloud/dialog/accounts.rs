//! The saved accounts and their connection controls. Filtered Google places
//! share their parent account and cannot be removed as rclone remotes.
use super::*;

/// The saved accounts, with no question open.
pub(super) fn listing() -> Page {
    Page::Accounts {
        confirm: None,
        highlight: None,
    }
}

impl Browser {
    pub(super) fn accounts_body(
        &self,
        confirm: Option<&str>,
        highlight: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let button = |id: (&'static str, usize), label| ui::button(id, label, false, true, t);
        let mut list = div().flex().flex_col().children(
            self.cloud
                .error
                .clone()
                .map(|e| ui::failure(e, t).pb(px(8.))),
        );
        if self.cloud.rclone.is_none() {
            list = list.child(ui::note("Reading accounts…", t));
        } else if self.cloud.accounts.is_empty() && self.cloud.rclone().is_some() {
            list = list.children(self.cloud.error.is_none().then(|| {
                ui::empty(
                    "cloud",
                    "No cloud accounts",
                    "Add one to see its files in places.",
                    t,
                )
            }));
        }
        for (i, a) in self
            .cloud
            .accounts
            .iter()
            .filter(|a| !a.is_view())
            .enumerate()
        {
            let busy = self.cloud.busy.contains(&a.name);
            let status = match (&a.mount, a.owned) {
                _ if busy => "working…".to_string(),
                (Some(m), _) if a.native() => format!("desktop app at {}", m.display()),
                (None, _) => "not connected".into(),
                (Some(m), true) => format!("connected at {}", m.display()),
                (Some(m), false) => format!("mounted outside Lark at {}", m.display()),
            };
            let name = a.name.clone();
            let actions: Vec<Control> = if confirm == Some(a.name.as_str()) {
                let gone = name.clone();
                vec![
                    button(("cloud-keep", i), "Keep").on_click(cx.listener(|this, _, _, cx| {
                        this.set_cloud_page(listing());
                        cx.notify();
                    })),
                    ui::danger_button(("cloud-remove-yes", i), "Remove", true, t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_cloud_page(listing());
                            this.cloud_remove(gone.clone(), cx);
                        }),
                    ),
                ]
            } else if busy {
                Vec::new()
            } else {
                let mut row = Vec::new();
                let open = name.clone();
                row.push(
                    button(
                        ("cloud-open", i),
                        if a.mount.is_some() { "Open" } else { "Connect" },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_cloud_dialog(cx);
                        this.cloud_open(open.clone(), cx);
                    })),
                );
                if a.owned && a.mount.is_some() {
                    let eject = name.clone();
                    row.push(button(("cloud-disconnect", i), "Disconnect").on_click(
                        cx.listener(move |this, _, _, cx| this.cloud_disconnect(eject.clone(), cx)),
                    ));
                }
                if a.mount.is_none() {
                    let ask = name.clone();
                    row.push(button(("cloud-remove", i), "Remove").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.set_cloud_page(Page::Accounts {
                                confirm: Some(ask.clone()),
                                highlight: None,
                            });
                            cx.notify();
                        },
                    )));
                }
                row
            };
            let detail = if confirm == Some(a.name.as_str()) {
                "Remove from rclone? The files in the cloud stay.".to_string()
            } else {
                format!(
                    "{}, {status}",
                    a.provider()
                        .map_or_else(|| rclone::kind_label(&a.kind), |p| p.label().into())
                )
            };
            let name = body_text(("account-name", i), a.name.clone(), t);
            let detail = body_text(("account-info", i), detail, t);
            list = list.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(52.))
                    .mx(px(-8.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .when(highlight == Some(a.name.as_str()), |d| {
                        d.bg(t.hover).font_weight(ui::STRONG)
                    })
                    .child(line_icon(a.icon(), 20., t.fg.opacity(0.78)))
                    .child(ui::two_lines(name, detail, t))
                    .child(div().flex().flex_none().gap(px(8.)).children(actions)),
            );
        }
        list.into_any_element()
    }
}
