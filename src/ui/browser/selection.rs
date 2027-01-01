//! Selecting with the mouse and keys, and opening what is selected.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui::{prelude::*, ClickEvent, Context, Div, MouseButton, MouseDownEvent, Stateful, Window};

use crate::browse::format;
use crate::browse::listing::missing_target;
use crate::browse::pane::Pick;
use crate::browse::view::View;

use super::{Browser, PendingScroll};

impl Browser {
    pub(in crate::ui) fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.pending_scroll = Some(PendingScroll::Nearest);
        if self.view() == View::Columns {
            self.scroll_columns_to_end = true;
            self.sync_columns(cx);
        }
        cx.notify();
    }

    /// Mouse handling for the pane's row at visible position `pos`: a left
    /// press and click select, a drag carries entries, a right press opens the
    /// menu, and a folder's row takes drops.
    pub(in crate::ui) fn item_mouse(
        &self,
        row: Stateful<Div>,
        pos: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entry = self.pane.entry(self.pane.visible[pos]);
        let row = row.child(self.painted.cell(self.pane.visible[pos]));
        let row = self
            .drag_source(row, entry.clone(), cx)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    cx.stop_propagation();
                    this.item_mouse_down(pos, event, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event, _, cx| this.item_click(pos, event, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event, window, cx| {
                    cx.stop_propagation();
                    this.item_menu(pos, event, window, cx);
                }),
            );
        if entry.is_dir {
            self.drop_target(row, entry.path.clone(), self.theme.ring, cx)
        } else {
            row
        }
    }

    /// Left press on the entry at visible position `pos`. Selection changes
    /// wait for `item_click`, which GPUI skips when the press becomes a drag.
    fn item_mouse_down(
        &mut self,
        pos: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.files_focus);
        let m = event.modifiers;
        if event.click_count >= 2 && !m.shift {
            let entry = self.pane.entry(self.pane.visible[pos]);
            if m.control && entry.is_dir {
                self.open_beside(entry.path.clone(), window, cx);
            } else {
                self.open(window, cx);
            }
        } else if self.pane.press(pos, m.control, m.shift) {
            self.selection_changed(cx);
        }
    }

    /// Left click (press and release without a drag) on the entry at `pos`.
    fn item_click(&mut self, pos: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        let ClickEvent::Mouse(click) = event else {
            return;
        };
        let m = click.down.modifiers;
        if click.down.click_count >= 2 && !m.shift {
            return; // The press opened the entry.
        }
        self.pane.click(pos, m.control, m.shift);
        self.selection_changed(cx);
    }

    /// Mouse down on an entry in a column that is not the pane's folder.
    pub(in crate::ui) fn column_mouse_down(
        &mut self,
        dir: PathBuf,
        entry: PathBuf,
        is_dir: bool,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.files_focus);
        if event.click_count >= 2 {
            if is_dir && event.modifiers.control {
                self.open_beside(entry, window, cx);
            } else if is_dir {
                self.navigate(entry, Pick::Nothing, cx);
            } else if self.single_lead().is_some_and(|e| e.path == entry) {
                self.open(window, cx);
            } else {
                self.open_files(vec![entry], cx);
            }
        } else {
            self.navigate(dir, Pick::Path(entry), cx);
        }
    }

    pub(super) fn move_selection(
        &mut self,
        dx: isize,
        dy: isize,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        if self.preview.open && dy.abs() <= 1 {
            let stride = if self.view() == View::Icons {
                self.grid_columns() as isize
            } else {
                1
            };
            return self.move_preview(dx + dy * stride, extend, cx);
        }
        let delta = match self.view() {
            View::Icons => dx + dy * self.grid_columns() as isize,
            View::List => dy,
            View::Columns if dx > 0 && !extend => return self.enter_lead_column(cx),
            View::Columns if dx < 0 && !extend => return self.leave_column(cx),
            View::Columns => dy,
        };
        if delta != 0 {
            self.pane.move_by(delta, extend);
            self.selection_changed(cx);
        }
    }

    fn enter_lead_column(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = self
            .single_lead()
            .filter(|e| e.is_dir)
            .map(|e| e.path.clone())
        {
            self.navigate(dir, Pick::First, cx);
        }
    }

    fn leave_column(&mut self, cx: &mut Context<Self>) {
        if !self.column_chain().is_empty() {
            self.go_up(cx);
        }
    }

    // ----- Opening -----

    pub(in crate::ui) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.open {
            if self.in_trash() {
                return;
            }
            if self.pane.lead.is_none() {
                self.pane.move_to(0, false);
            }
        }
        let Some(lead) = self.pane.lead_entry() else {
            return;
        };
        if lead.is_dir {
            let dir = self
                .cloud
                .offline_path(&lead.path)
                .unwrap_or_else(|| lead.path.clone());
            self.navigate(dir, Pick::Nothing, cx);
            return;
        }
        let archive = self
            .single_lead()
            .is_some_and(|e| !e.broken && super::archive::supported(&e.path));
        if archive && !self.in_trash() {
            self.browse_archive(window, cx);
            return;
        }
        if self.preview.open {
            self.open_files(vec![lead.path.clone()], cx);
            return;
        }
        let files = self
            .pane
            .selected_entries()
            .into_iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        self.open_files(files, cx);
    }

    pub(in crate::ui) fn open_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files = self.cloud_files(files);

        cx.spawn(async move |this, cx| {
            let (failed, missing) = cx
                .background_executor()
                .spawn(async move {
                    let failed = |(p, document): &(PathBuf, _)| {
                        let opened = missing_target(p).is_none()
                            && super::cloud::open_file(p, document, xdg_open);
                        if opened {
                            // Opening worked even if Recent can't record it.
                            let _ = crate::browse::recent::note_open(p);
                        }
                        !opened
                    };
                    let failed: Vec<PathBuf> =
                        files.into_iter().filter(failed).map(|(p, _)| p).collect();
                    let missing = failed.first().and_then(|p| missing_target(p));
                    (failed, missing)
                })
                .await;
            let Some(first) = failed.first() else { return };
            let name = format::file_name(first);
            let text = match (missing, failed.len()) {
                (Some(target), _) => {
                    format!("{name} links to {}, which is missing", target.display())
                }
                (None, 1) => format!("No app could open {name}"),
                (None, n) => format!("No app could open {name} and {} more", n - 1),
            };
            this.update(cx, |this, cx| this.show_notice(text, true, cx))
                .ok();
        })
        .detach();
    }
}

/// Blocking: asks the desktop to open `path`; false when nothing could.
fn xdg_open(path: &Path) -> bool {
    Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use crate::ui::test_window;

    #[test]
    fn opening_a_broken_link_names_what_is_missing_and_alt_enter_opens_properties() {
        if !test_window::alone("ui::browser::selection::tests::opening_a_broken_link_names_what_is_missing_and_alt_enter_opens_properties") {
            return;
        }
        let dir = test_window::folder(&[]);
        // An archive's name, which would open the archive dialog.
        std::os::unix::fs::symlink("../gone/trip.zip", dir.join("trip.zip")).unwrap();
        let mut app = gpui::TestAppContext::single();
        let (browser, window) = test_window::open(&mut app, dir);
        window.simulate_keystrokes("down enter");
        browser.read_with(window, |browser, _| {
            let notice = browser.notice.as_ref().map(|notice| notice.text());
            assert_eq!(
                notice,
                Some("trip.zip links to ../gone/trip.zip, which is missing")
            );
            assert!(browser.properties.is_none());
        });
        window.simulate_keystrokes("alt-enter");
        browser.read_with(window, |browser, _| assert!(browser.properties.is_some()));
    }
}
