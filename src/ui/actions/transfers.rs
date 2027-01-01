//! A transfer lives on its destination drive. The queue is a companion on
//! the current desk, and can be closed without stopping the worker.
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, relative, Context, Div, Hsla, KeyDownEvent, Pixels, Stateful, Window,
};
use lark::ops::{ConflictOptions, Control, Drive};

use super::queue::Transfer;
use super::{Browser, Conflict};
use crate::browse::format;
use crate::ui::{
    scroll,
    theme::Theme,
    widgets::controls::{glass_checkbox, Check, STRONG},
    widgets::icon_button::icon_button,
    widgets::text_button::{danger_text_button, text_button},
    widgets::{body_text, line_icon, tip},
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

    /// Whether job `id` shows its progress, in the queue or on a drive.
    pub(super) fn job_on_screen(&self, id: u64) -> bool {
        let job = self.ops.jobs.iter().find(|job| job.id == id);
        self.tabs[self.tab].queue
            || job.is_some_and(|job| self.transfer_drive(&job.transfer).is_some())
    }

    /// Only a job on screen has progress left to glide. See `Job::sample`.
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
            text_button("queue-link", job.transfer.what.clone(), &self.theme)
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_queue(cx))),
        )
    }

    /// The queue, in a tile whose header ends at `bottom` in the window.
    pub(in crate::ui) fn render_queue(
        &self,
        bottom: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let heading = |text: String| {
            div()
                .min_w_0()
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(STRONG)
                .child(text)
        };
        let mut jobs = Vec::new();
        for job in self.ops.jobs.iter() {
            let id = job.id;
            let control = &job.control;
            let paused = control.is_paused();
            let conflict = control.taken();
            let phase = Phase::of(job.is_waiting(), control);
            let file = control
                .current()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| job.transfer.first.clone());
            let dest = &job.transfer.dest;
            let place = self
                .drives
                .iter()
                .find(|d| d.mount.as_ref() == Some(dest))
                .map_or_else(|| format::file_name(dest), |d| d.name.clone());
            let title = format!("{} to {place}", job.transfer.what);
            let cancel = (!control.is_cancelled()).then(|| {
                text_button(("Cancel", id), "Cancel", t)
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_job(id, cx)))
            });
            let (icon, color) = phase.mark(t);
            let body = match conflict.filter(|_| phase == Phase::Asking) {
                Some(taken) => {
                    let dests = [Some(dest), job.transfer.resolved_dest.as_ref()];
                    let detail = conflict_detail(&taken, dests, &place);
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .max_w(px(PROMPT_W))
                        .child(
                            div()
                                .id(("taken", id))
                                .tooltip(tip(taken.display().to_string(), t))
                                .child(body_text(("conflict", id), detail, t)),
                        )
                        .child(self.conflict_answers(id, control.conflict_options(), cx))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(6.))
                                .child(self.apply_remaining(id, job.apply_remaining, cx))
                                .children(cancel),
                        )
                }
                None => {
                    let pause = (!job.is_waiting() && !control.is_cancelled()).then(|| {
                        let label = if paused { "Resume" } else { "Pause" };
                        text_button((label, id), label, t).on_click(
                            cx.listener(move |this, _, _, cx| this.pause_job(id, !paused, cx)),
                        )
                    });
                    let bar = if phase == Phase::Running {
                        t.accent
                    } else {
                        t.fg2
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .text_color(t.glass_fg2)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(file),
                                )
                                .child(div().flex_none().text_color(t.fg).children(job.status())),
                        )
                        .child(
                            div().h(px(4.)).rounded_full().bg(t.line).child(
                                div()
                                    .h_full()
                                    .w(relative(job.progress.value()))
                                    .rounded_full()
                                    .bg(bar),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .pt(px(4.))
                                .children(pause)
                                .children(cancel),
                        )
                }
            };
            jobs.push(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(10.))
                    .pb(px(28.))
                    .child(div().pt(px(2.)).child(line_icon(icon, 16., color)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.))
                            .child(heading(title))
                            .child(body),
                    ),
            );
        }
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
            .px(px(20.))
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
                    .gap(px(10.))
                    .min_h(px(28.))
                    .mb(px(12.))
                    .child(line_icon("check", 16., t.fg2))
                    .child(div().flex_1().min_w_0().child(body_text(
                        ("transfer-feedback", flash.id),
                        flash.text.clone(),
                        t,
                    )))
                    .when_some(flash.undo, |row, order| {
                        row.child(text_button(("queue-undo", order), "Undo", t).on_click(
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.files_focus);
                                this.undo_order(order, cx);
                            }),
                        ))
                    })
            }))
            .children(jobs);
        div()
            .id("queue-tile")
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
            .child(self.queue_header(bottom, cx))
            .child(scroll::vertical(body, None, t.fg2))
    }
}

/// Where a job stands in the queue, told apart by its mark and the color of
/// its bar.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Waiting,
    Running,
    Paused,
    /// Needs an answer about a taken name.
    Asking,
    Stopping,
}

impl Phase {
    fn of(waiting: bool, control: &Control) -> Self {
        if control.is_cancelled() {
            Phase::Stopping
        } else if waiting {
            Phase::Waiting
        } else if control.taken().is_some() {
            Phase::Asking
        } else if control.is_paused() {
            Phase::Paused
        } else {
            Phase::Running
        }
    }

    fn mark(self, t: &Theme) -> (&'static str, Hsla) {
        match self {
            Phase::Waiting => ("recent", t.fg2),
            Phase::Running => ("play", t.accent),
            Phase::Paused => ("pause", t.fg),
            Phase::Asking => ("cloud-error", t.glass_error()),
            Phase::Stopping => ("close", t.fg2),
        }
    }
}

/// The most room a conflict's question takes in a wide tile.
const PROMPT_W: f32 = 320.;
/// Longest conflicting path shown before its middle is cut.
const PATH_MAX: usize = 48;

/// What is in the way, as its path from one of `dests`, the folder the files
/// go to as given and as resolved. `place` names that folder.
fn conflict_detail(taken: &Path, dests: [Option<&PathBuf>; 2], place: &str) -> String {
    let inside = dests
        .into_iter()
        .flatten()
        .find_map(|dest| taken.strip_prefix(dest).ok());
    let path = inside.map_or_else(
        || format::file_name(taken),
        |path| path.display().to_string(),
    );
    let path = format::shorten(&path, PATH_MAX);
    format!("“{path}” already exists in “{place}”")
}

impl Browser {
    /// What can be done about a taken name, sharing one line. Replace comes
    /// last, in red.
    fn conflict_answers(
        &self,
        id: u64,
        options: ConflictOptions,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let answer = |button: Stateful<Div>, choice| {
            button
                .flex_auto()
                .px(px(4.))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_conflict(id, choice, cx)))
        };
        let plain =
            |label: &'static str, choice| answer(text_button((label, id), label, t), choice);
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(plain("Keep both", Conflict::KeepBoth))
            .child(plain("Skip", Conflict::Skip))
            .when(options.merge, |d| d.child(plain("Merge", Conflict::Merge)))
            .when(options.replace, |d| {
                let button = danger_text_button(("Replace", id), "Replace", t);
                d.child(answer(button, Conflict::Replace))
            })
    }

    /// The check box that gives the next answer to every later conflict.
    fn apply_remaining(&self, id: u64, on: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let state = if on { Check::On } else { Check::Off };
        let label = Some("Apply to all remaining".into());
        glass_checkbox(("apply-remaining", id), state, label, &self.theme).on_click(cx.listener(
            move |this, _, _, cx| {
                if let Some(job) = this.ops.jobs.get_mut(id) {
                    job.apply_remaining = !job.apply_remaining;
                    cx.notify();
                }
            },
        ))
    }
}

impl Browser {
    /// Failures need room for paths and stay actionable after a notice expires.
    pub(in crate::ui) fn render_failures(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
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
                    .gap(px(10.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(t.window_bg)
                    .shadow(crate::ui::menu::floating(t))
                    .text_size(px(13.))
                    .tooltip(tip(failure.text.clone(), t))
                    .child(line_icon("cloud-error", 16., t.error))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .line_clamp(5)
                            .child(body_text("failure-text", failure.text.clone(), t)),
                    )
                    .child(
                        text_button(("retry", id), failure.label, t)
                            .on_click(cx.listener(move |this, _, _, cx| this.retry(id, cx))),
                    )
                    .child(
                        icon_button("dismiss", "close", true, t)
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
    fn a_conflict_names_the_path_from_the_destination() {
        let (given, real) = (PathBuf::from("/link"), PathBuf::from("/media/Archive"));
        let says =
            |taken: &str| conflict_detail(Path::new(taken), [Some(&given), Some(&real)], "Archive");
        assert_eq!(says("/link/a.txt"), "“a.txt” already exists in “Archive”");
        // Inside merged folders the name alone could be any of several files.
        assert_eq!(
            says("/media/Archive/Trip/2026/a.txt"),
            "“Trip/2026/a.txt” already exists in “Archive”"
        );
        let long =
            says("/link/Screenshots/2026/Screenshot 2026-12-09 at 10.42.17 in the morning.png");
        assert!(long.contains('…') && long.ends_with("ing.png” already exists in “Archive”"));
    }
}
