use super::*;
use crate::browse::listing::Entry;
use crate::ui::widgets::line_icon;
use gpui::{div, prelude::*, px, Div};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Synced,
    Syncing,
    Offline,
    Online,
    Error,
}

impl Browser {
    pub(in crate::ui) fn cloud_badge(&self, entry: &Entry, large: bool) -> Option<Div> {
        let path = &entry.path;
        let state = self.cloud.status.get(path).copied().or_else(|| {
            self.cloud
                .pins
                .iter()
                .any(|p| path.starts_with(p.local()))
                .then_some(Status::Offline)
        })?;
        let t = &self.theme;
        let (icon, color) = match state {
            Status::Synced => ("check", t.fg),
            Status::Syncing => ("refresh", t.accent),
            Status::Offline => ("offline", t.fg),
            Status::Online => ("cloud", t.fg2),
            Status::Error => ("cloud-error", t.error),
        };
        let size = if large { 21. } else { 15. };
        Some(
            div()
                .absolute()
                .bottom(px(-2.))
                .right(px(-3.))
                .size(px(size))
                .rounded_full()
                .bg(t.window_bg)
                .border_1()
                .border_color(t.line)
                .flex()
                .justify_center()
                .items_center()
                .child(line_icon(icon, size - 5., color)),
        )
    }

    pub(in crate::ui) fn watch_cloud(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok((serial, rc, folders, pins)) = this.update(cx, |b, _| {
                let mut folders = Vec::new();
                let ids: Vec<_> = b.tabs[b.tab].panes.iter().map(|p| p.pane_id).collect();
                for id in ids {
                    b.with_pane(id, |b| {
                        let Some(target) = b.cloud.target(&b.pane.dir, true) else {
                            return;
                        };
                        let cols = if b.view() == crate::browse::view::View::Icons {
                            b.grid_columns()
                        } else {
                            1
                        };
                        let start = b.scroll_top().saturating_sub(cols);
                        let paths = b
                            .pane
                            .visible
                            .iter()
                            .skip(start)
                            .take((b.rows_per_page() + 4) * cols)
                            .map(|&ix| {
                                let e = &b.pane.entries()[ix];
                                (e.path.clone(), e.is_dir)
                            })
                            .collect::<Vec<_>>();
                        folders.push((id, b.pane.generation(), target.account, paths));
                    });
                }
                (
                    b.cloud.serial,
                    b.cloud.rclone(),
                    folders,
                    b.cloud.pins.clone(),
                )
            }) else {
                break;
            };
            if folders.is_empty() {
                continue;
            }
            let results = cx
                .background_executor()
                .spawn(async move {
                    let mut states = Vec::new();
                    for (id, generation, account, paths) in folders {
                        let mut db = account
                            .native()
                            .then(dropbox::Client::connect)
                            .and_then(Result::ok);
                        let queue = rc
                            .as_ref()
                            .filter(|_| !account.native())
                            .and_then(|r| control::Queue::read(r, &account.name).ok());
                        let mut status = HashMap::new();
                        for (path, folder) in paths {
                            let Some(target) = account.target(&path, folder) else {
                                continue;
                            };
                            let state = if account.native() {
                                db.as_mut()
                                    .and_then(|client| client.status(&path, folder))
                                    .unwrap_or(Status::Error)
                            } else {
                                let pinned = pins.iter().any(|pin| pin.matches(&target));
                                queue_status(queue.as_ref(), Path::new(&target.relative), pinned)
                            };
                            status.insert(path, state);
                        }
                        states.push((id, generation, status));
                    }
                    states
                })
                .await;
            if this
                .update(cx, |b, cx| {
                    if b.cloud.serial != serial {
                        return;
                    }
                    let mut status = HashMap::new();
                    for (id, generation, states) in results {
                        b.with_pane(id, |b| {
                            if b.pane.generation() == generation {
                                status.extend(states)
                            }
                        });
                    }
                    if status != b.cloud.status {
                        b.cloud.status = status;
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
    }

    pub(super) fn cloud_place(&self, i: usize, a: &Account, on: bool) -> gpui::Stateful<Div> {
        use crate::ui::sidebar::{gauge, usage};
        use crate::ui::widgets::nav_row::nav_label;
        let id = ("cloud", i).into();
        if let Some(view) = &a.view {
            return self
                .place_row(id, "folder", view.label.clone(), on)
                .ml(px(14.));
        }
        let Some(space) = self
            .cloud
            .space
            .get(&a.name)
            .filter(|_| self.saved.settings.show_storage)
        else {
            return self.place_row(id, a.icon(), a.name.clone(), on);
        };
        let detail = usage(space.total, space.total.saturating_sub(space.used));
        self.row_base(id, on)
            .h(px(44.))
            .gap(px(9.))
            .px(px(2.))
            .child(gauge(
                a.icon(),
                Some(space.used as f32 / space.total as f32),
                false,
                &self.theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(nav_label(a.name.clone()))
                    .child(self.aside(detail).pl_0()),
            )
    }
}

fn queue_status(queue: Option<&control::Queue>, path: &Path, pinned: bool) -> Status {
    let Some(queue) = queue else {
        return Status::Error;
    };
    if queue.failed
        || queue
            .files
            .iter()
            .any(|(p, failed)| *failed && p.starts_with(path))
    {
        return Status::Error;
    }
    if queue.pending(path) {
        return Status::Syncing;
    }
    if pinned {
        Status::Offline
    } else {
        Status::Online
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_and_errors_override_pin_state() {
        let q = control::Queue {
            files: vec![("folder/edit".into(), false), ("retry".into(), true)],
            ..Default::default()
        };
        for (path, pin, status) in [
            ("folder", true, Status::Syncing),
            ("retry", false, Status::Error),
            ("ready", true, Status::Offline),
            ("remote", false, Status::Online),
        ] {
            assert_eq!(queue_status(Some(&q), Path::new(path), pin), status);
        }
        assert_eq!(queue_status(None, Path::new("x"), true), Status::Error);
    }
}
