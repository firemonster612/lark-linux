//! A transfer lives on its destination drive. The queue is a companion on
//! the current desk, and can be closed without stopping the worker.
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, relative, Context, Div, FontWeight, KeyDownEvent, Stateful, Window,
};
use lark::ops::{Drive, Taken};

use super::queue::Transfer;
use super::{folder_name, Browser, Conflict};
use crate::browse::format;
use crate::ui::{
    scroll,
    widgets::controls::STRONG,
    widgets::{body_text, tip},
};

pub(super) struct Flash {
    id: u64,
    dest: PathBuf,
    text: String,
    undo: Option<u64>,
}

pub(in crate::ui) struct Detail {
    pub text: String,
    pub progress: Option<f32>,
    pub undo: Option<u64>,
}

pub(super) fn resolve_destination(dest: PathBuf) -> PathBuf {
    dest.canonicalize().unwrap_or(dest)
}

fn mount_index(drives: &[Drive], dest: &Path) -> Option<usize> {
    drives
        .iter()
        .enumerate()
        .filter_map(|(i, drive)| {
            let mount = drive.mount.as_ref()?;
            dest.starts_with(mount)
                .then_some((i, mount.components().count()))
        })
        .max_by_key(|&(_, depth)| depth)
        .map(|(i, _)| i)
}

impl Browser {
    pub(super) fn drive_for(&self, dest: &Path) -> Option<usize> {
        if self.sidebar_width() == px(0.) || !self.saved.settings.show_drives {
            return None;
        }
        mount_index(&self.drives, dest)
    }

    fn transfer_drive(&self, transfer: &Transfer) -> Option<usize> {
        self.drive_for(transfer.resolved_dest.as_deref()?)
    }

    pub(in crate::ui) fn advance_transfers(&mut self, window: &mut Window, cx: &Context<Self>) {
        for job in self.ops.jobs.iter_mut() {
            job.progress.tick(window, cx);
        }
    }

    pub(in crate::ui) fn transfer_detail(&self, index: usize) -> Option<Detail> {
        let flashes = || {
            self.ops
                .flashes
                .iter()
                .rev()
                .filter(|f| self.drive_for(&f.dest) == Some(index))
        };
        if let Some(job) = self
            .ops
            .jobs
            .iter()
            .find(|job| self.transfer_drive(&job.transfer) == Some(index))
        {
            let mut text = job.transfer.what.clone();
            if job.control.taken().is_some() {
                text = "Name conflict".into();
            } else if let Some(status) = job.status() {
                text.push_str(", ");
                text.push_str(&status);
            }
            return Some(Detail {
                text,
                progress: Some(job.progress.value()),
                undo: if self.tabs[self.tab].queue {
                    None
                } else {
                    flashes().find_map(|f| f.undo)
                },
            });
        }
        flashes().next().map(|f| Detail {
            text: f.text.clone(),
            progress: None,
            undo: f.undo,
        })
    }

    pub(super) fn flash_drive(
        &mut self,
        dest: PathBuf,
        text: String,
        undo: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let id = self.ops.next_id();
        self.ops.flashes.push(Flash {
            id,
            dest,
            text,
            undo,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            this.update(cx, |this, cx| {
                this.ops.flashes.retain(|f| f.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn clear_drive_undo(&mut self, order: u64) {
        self.ops.flashes.retain(|f| f.undo != Some(order));
    }

    pub(super) fn close_empty_queue_later(&mut self, cx: &mut Context<Self>) {
        if self.ops.jobs.iter().next().is_some() {
            return;
        }
        let last = self.ops.last_job;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            this.update(cx, |this, cx| {
                if this.ops.last_job == last {
                    for tab in &mut this.tabs {
                        tab.queue = false;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Keep a route to the queue when Places or the drives are hidden.
    pub(in crate::ui) fn queue_link(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let job = self.ops.jobs.iter().next()?;
        if self.transfer_drive(&job.transfer).is_some() {
            return None;
        }
        Some(
            div()
                .id("queue-link")
                .tab_index(0)
                .occlude()
                .flex_none()
                .px(px(6.))
                .py(px(4.))
                .rounded(px(5.))
                .hover(|s| s.bg(self.theme.hover))
                .focus(|s| s.underline())
                .text_size(px(13.))
                .child(job.transfer.what.clone())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_queue(cx))),
        )
    }

    pub(in crate::ui) fn render_queue(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let heading = |text: String| {
            div()
                .mt(px(8.))
                .mb(px(18.))
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(STRONG)
                .child(text)
        };
        let button = |id: u64, label: &'static str| {
            div()
                .id((label, id))
                .tab_index(0)
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .flex()
                .items_center()
                .h(px(30.))
                .px(px(9.))
                .font_weight(FontWeight::SEMIBOLD)
                .rounded(px(5.))
                .focus(|s| s.underline())
                .hover(|s| s.bg(t.hover))
                .child(label)
        };
        let jobs = self.ops.jobs.iter().map(|job| {
            let id = job.id;
            let control = &job.control;
            let paused = control.is_paused();
            let conflict = control.taken();
            let file = control
                .current()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| job.transfer.first.clone());
            let dest = &job.transfer.dest;
            let name = self
                .drives
                .iter()
                .find(|d| d.mount.as_ref() == Some(dest))
                .map_or_else(|| folder_name(dest), |d| d.name.clone());
            let title = format!("{} to {name}", job.transfer.what);
            let mut controls = div().flex().flex_wrap().gap(px(4.)).mt(px(22.)).ml(px(-8.));
            if conflict.is_some() {
                let options = control.conflict_options();
                for (label, choice, available) in [
                    ("Keep both", Conflict::KeepBoth, true),
                    ("Skip", Conflict::Skip, true),
                    ("Replace", Conflict::Replace, options.replace),
                    ("Merge", Conflict::Merge, options.merge),
                ] {
                    if available {
                        controls = controls.child(button(id, label).on_click(
                            cx.listener(move |this, _, _, cx| this.choose_conflict(id, choice, cx)),
                        ));
                    }
                }
                let checked = job.apply_remaining;
                controls = controls.child(
                    div().w_full().child(
                        button(
                            id,
                            if checked {
                                "✓ Apply to all remaining"
                            } else {
                                "Apply to all remaining"
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(job) = this.ops.jobs.get_mut(id) {
                                job.apply_remaining = !job.apply_remaining;
                                cx.notify();
                            }
                        })),
                    ),
                );
            } else if !job.is_waiting() && !control.is_cancelled() {
                controls = controls.child(
                    button(id, if paused { "Resume" } else { "Pause" }).on_click(
                        cx.listener(move |this, _, _, cx| this.pause_job(id, !paused, cx)),
                    ),
                );
            }
            controls = controls.child(
                button(id, "Cancel")
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_job(id, cx))),
            );
            div()
                .flex_none()
                .mb(px(18.))
                .child(heading(title))
                .child(if let Some(taken) = conflict {
                    div().child(body_text(("conflict", id), conflict_detail(&taken), t))
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(file),
                        )
                        .child(div().flex_none().text_color(t.fg2).children(job.status()))
                })
                .child(
                    div()
                        .mt(px(12.))
                        .h(px(3.))
                        .rounded(px(2.))
                        .bg(t.line)
                        .child(
                            div()
                                .h_full()
                                .w(relative(job.progress.value()))
                                .rounded(px(2.))
                                .bg(t.accent),
                        ),
                )
                .child(controls)
        });
        let body = div()
            .id("queue-body")
            .when(
                self.ops.failure_id().is_none() && self.queue_feedback().is_some(),
                |d| d.track_focus(&self.regions.feedback),
            )
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(24.))
            .pt(px(4.))
            .pb(px(20.))
            .when(
                self.ops.jobs.iter().next().is_none() && self.ops.flashes.is_empty(),
                |d| {
                    d.child(heading(if self.ops.queue_status.is_empty() {
                        "Queue empty".into()
                    } else {
                        self.ops.queue_status.clone()
                    }))
                },
            )
            .children(self.ops.flashes.iter().rev().map(|flash| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .mb(px(8.))
                    .child(div().child(body_text(
                        ("transfer-feedback", flash.id),
                        flash.text.clone(),
                        t,
                    )))
                    .when_some(flash.undo, |row, order| {
                        row.child(button(order, "Undo").on_click(cx.listener(
                            move |this, _, window, cx| {
                                window.focus(&this.files_focus);
                                this.undo_order(order, cx);
                            },
                        )))
                    })
            }))
            .children(jobs);
        div()
            .id("queue-tile")
            .group("queue")
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .line_height(px(18.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.toggle_queue(cx);
                    window.focus(&this.files_focus);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .flex_none()
                    .h(px(40.))
                    .pt(px(10.))
                    .pr(px(10.))
                    .child(
                        self.row_button("queue-close".into(), "close", 18.)
                            .tab_index(0)
                            .opacity(0.)
                            .group_hover("queue", |s| s.opacity(1.))
                            .focus(|s| s.opacity(1.).bg(t.hover))
                            .tooltip(tip("Close queue", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_queue(cx);
                                window.focus(&this.files_focus);
                            })),
                    ),
            )
            .child(scroll::vertical(body, None, t.fg2))
    }
}

/// Longest conflicting name shown before its middle is cut.
const NAME_MAX: usize = 32;

/// "“a.txt” already exists here" or "“a.txt” and 2 others already exist here".
fn conflict_detail(taken: &Taken) -> String {
    let name = format::shorten(&taken.first.to_string_lossy(), NAME_MAX);
    match taken.count.saturating_sub(1) {
        0 => format!("“{name}” already exists here"),
        1 => format!("“{name}” and 1 other already exist here"),
        others => format!("“{name}” and {others} others already exist here"),
    }
}

impl Browser {
    /// Failures need room for paths and stay actionable after a notice expires.
    pub(in crate::ui) fn render_failures(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let button = |id: u64, label: &'static str| {
            div()
                .id((label, id))
                .tab_index(0)
                .flex_none()
                .px(px(6.))
                .py(px(4.))
                .rounded(px(5.))
                .focus(|d| d.underline())
                .hover(|s| s.bg(t.hover))
                .font_weight(STRONG)
                .child(label)
        };
        div()
            .id("failures")
            .absolute()
            .right(px(14.))
            .bottom(px(12.))
            .w(px(340.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!self.ops.failed.is_empty(), |d| {
                d.track_focus(&self.regions.feedback)
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    window.focus(&this.files_focus);
                    cx.stop_propagation();
                }
            }))
            .children(self.ops.failed.iter().map(|failure| {
                let id = failure.id;
                div()
                    .id(("failure", id))
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(6.))
                    .bg(t.window_bg)
                    .shadow(crate::ui::surface::float(t))
                    .border_1()
                    .border_color(t.line)
                    .text_size(px(13.))
                    .tooltip(tip(failure.text.clone(), t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .line_clamp(5)
                            .child(body_text("failure-text", failure.text.clone(), t)),
                    )
                    .child(
                        button(id, failure.label)
                            .on_click(cx.listener(move |this, _, _, cx| this.retry(id, cx))),
                    )
                    .child(
                        button(id, "×")
                            .text_color(t.fg2)
                            .tooltip(tip("Dismiss", t))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ops.failed.retain(|f| f.id != id);
                                cx.notify();
                            })),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepest_mount_wins_at_a_component_boundary() {
        let drives = ["/", "/media", "/media/Archive"].map(|m| Drive {
            name: m.into(),
            device: m.into(),
            mount: Some(m.into()),
            can_eject: false,
            space: None,
        });
        assert_eq!(mount_index(&drives, Path::new("/media/Archive/a")), Some(2));
        assert_eq!(mount_index(&drives, Path::new("/media/Archives")), Some(1));
        assert_eq!(mount_index(&drives, Path::new("/home")), Some(0));
    }

    #[test]
    fn a_symlinked_destination_uses_its_target_drive() {
        let temp = tempfile::tempdir().unwrap();
        let mount = temp.path().join("mount");
        std::fs::create_dir(&mount).unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&mount, &link).unwrap();
        let drives = [temp.path().to_owned(), mount].map(|path| Drive {
            name: path.display().to_string(),
            device: path.clone(),
            mount: Some(path),
            can_eject: false,
            space: None,
        });
        assert_eq!(mount_index(&drives, &resolve_destination(link)), Some(1));
    }

    #[test]
    fn conflict_detail_names_the_first_taken_file() {
        let detail = |first: &str, count| {
            conflict_detail(&Taken {
                first: first.into(),
                count,
            })
        };
        assert_eq!(detail("a.txt", 1), "“a.txt” already exists here");
        assert_eq!(detail("a.txt", 2), "“a.txt” and 1 other already exist here");
        assert_eq!(
            detail("a.txt", 4),
            "“a.txt” and 3 others already exist here"
        );
        let long = detail("Screenshot 2026-12-09 at 10.42.17 in the morning.png", 3);
        assert_eq!(
            long,
            "“Screenshot 2026-12-09 at…ing.png” and 2 others already exist here"
        );
    }
}
