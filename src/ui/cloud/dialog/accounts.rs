//! The saved accounts and their connection controls. Filtered Google places
//! share their parent account and cannot be removed as rclone remotes.
use super::*;

impl Browser {
    pub(super) fn accounts_body(
        &self,
        confirm: Option<&str>,
        highlight: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(self.missing_rclone());
        if let Some(e) = &self.cloud.error {
            list = list.child(ui::note(e.clone(), t).text_color(t.error));
        }
        if self.cloud.accounts.is_empty() && self.cloud.error.is_none() {
            list = list.child(ui::note(
                "No cloud accounts yet. Add one to see its files in places.",
                t,
            ));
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
            let actions: Vec<Stateful<Div>> = if confirm == Some(a.name.as_str()) {
                let gone = name.clone();
                vec![
                    button(("cloud-keep", i), "Keep", false, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.set_cloud_page(Page::Accounts {
                                confirm: None,
                                highlight: None,
                            });
                            cx.notify();
                        },
                    )),
                    button(("cloud-remove-yes", i), "Remove", true, t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.set_cloud_page(Page::Accounts {
                                confirm: None,
                                highlight: None,
                            });
                            this.cloud_remove(gone.clone(), cx);
                        },
                    )),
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
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_cloud_dialog(cx);
                        this.cloud_open(open.clone(), cx);
                    })),
                );
                if a.owned && a.mount.is_some() {
                    let eject = name.clone();
                    row.push(
                        button(("cloud-disconnect", i), "Disconnect", false, t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.cloud_disconnect(eject.clone(), cx)
                            }),
                        ),
                    );
                }
                if a.mount.is_none() {
                    let ask = name.clone();
                    row.push(button(("cloud-remove", i), "Remove", false, t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_cloud_page(Page::Accounts {
                                confirm: Some(ask.clone()),
                                highlight: None,
                            });
                            cx.notify();
                        }),
                    ));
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
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .min_h(px(48.))
                    .mx(px(-8.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .when(highlight == Some(a.name.as_str()), |d| {
                        d.bg(t.hover).font_weight(STRONG)
                    })
                    .child(line_icon(a.icon(), 20., t.fg.opacity(0.78)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(body_text(("account-name", i), a.name.clone(), t))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.fg2)
                                    .font_weight(FontWeight::NORMAL)
                                    .child(body_text(("account-info", i), detail, t)),
                            ),
                    )
                    .child(div().flex().gap(px(4.)).children(actions)),
            );
        }
        list.into_any_element()
    }
}
