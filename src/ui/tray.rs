//! A window-local selection, independent of the desktop clipboard.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{div, point, prelude::*, px, rgba, App, BoxShadow, Context, Div, FontWeight, Window};
use lark::ops::MoveSources;

use super::actions::{trash_spot, Clip, TrashSpot};
use super::browser::Browser;
use super::drag::dragging_files;
use super::motion::{self, Presence, Rect, SpringRect};
use super::widgets::tip;
use crate::browse::{
    format,
    listing::{read_entry, Entry},
    view::View,
};

#[derive(Default)]
pub(super) struct Tray {
    pub entries: Vec<Entry>,
    sources: MoveSources,
    flights: Vec<Flight>,
    checking: bool,
}

struct Flight {
    entry: Entry,
    rect: SpringRect,
    target: Rect,
}

impl Tray {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn hold(&mut self, entries: Vec<Entry>, mut sources: MoveSources) -> Result<(), &'static str> {
        if entries
            .iter()
            .any(|e| trash_spot(&e.path) != TrashSpot::Outside)
        {
            return Err("Put items back before holding them in the tray.");
        }
        let mut held: HashSet<_> = self.entries.iter().map(|e| e.path.clone()).collect();
        let new: Vec<_> = entries
            .into_iter()
            .filter(|e| held.insert(e.path.clone()))
            .collect();
        sources.retain(&entry_paths(&new));
        self.sources.extend(sources);
        self.entries.extend(new);
        Ok(())
    }

    fn fly(&mut self, entry: Entry, start: Rect, target: Rect) {
        if let Some(old) = self.flights.iter_mut().find(|f| f.entry.path == entry.path) {
            old.target = target;
        } else {
            self.flights.push(Flight {
                entry,
                rect: SpringRect::new(start),
                target,
            });
        }
    }
}

fn entry_paths(entries: &[Entry]) -> Vec<PathBuf> {
    entries.iter().map(|e| e.path.clone()).collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
struct DropPlan {
    paths: Vec<PathBuf>,
    skipped: usize,
    already_here: HashSet<PathBuf>,
}

/// Check the whole drop before starting any transfer. A broken symlink
/// can still be transferred when its own metadata matches.
fn prepare(
    paths: Vec<PathBuf>,
    sources: &MoveSources,
    dest: &Path,
    cut: bool,
) -> Result<DropPlan, &'static str> {
    let real = dest.canonicalize().ok();
    let mut plan = DropPlan::default();
    for path in paths {
        let Ok(meta) = path.symlink_metadata() else {
            plan.skipped += 1;
            continue;
        };
        if !sources.matches(&path, &meta) {
            plan.skipped += 1;
            continue;
        }
        if meta.is_dir()
            && (dest.starts_with(&path)
                || real
                    .as_ref()
                    .is_some_and(|d| path.canonicalize().is_ok_and(|src| d.starts_with(src))))
        {
            return Err("Choose a different folder");
        }
        if cut
            && path.parent().is_some_and(|parent| {
                parent == dest
                    || real
                        .as_ref()
                        .is_some_and(|d| parent.canonicalize().is_ok_and(|p| &p == d))
            })
        {
            plan.already_here.insert(path);
        } else {
            plan.paths.push(path);
        }
    }
    Ok(plan)
}

fn anchor(window: &Window) -> Rect {
    Rect {
        x: 22.,
        y: f32::from(window.viewport_size().height) - 64.,
        width: 38.,
        height: 29.,
    }
}

fn pointer(window: &Window) -> Rect {
    let p = window.mouse_position();
    Rect {
        x: f32::from(p.x) - 19.,
        y: f32::from(p.y) - 14.,
        width: 38.,
        height: 29.,
    }
}

impl Browser {
    pub(super) fn hold_selection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let entries: Vec<_> = self.pane.selected_entries().into_iter().cloned().collect();
        if entries.is_empty() {
            return;
        }
        let (start, end) = (pointer(window), anchor(window));
        self.capture_hold(move || entries, start, end, cx);
    }

    pub(super) fn hold_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (start, end) = (pointer(window), anchor(window));
        self.capture_hold(
            move || paths.iter().filter_map(|path| read_entry(path)).collect(),
            start,
            end,
            cx,
        );
    }

    fn capture_hold(
        &mut self,
        read: impl FnOnce() -> Vec<Entry> + Send + 'static,
        start: Rect,
        end: Rect,
        cx: &mut Context<Self>,
    ) {
        self.run(
            move || {
                let entries = read();
                let sources = MoveSources::capture_held(&entry_paths(&entries));
                (entries, sources)
            },
            move |this, (entries, sources), cx| this.hold_entries(entries, sources, start, end, cx),
            cx,
        );
    }

    fn hold_entries(
        &mut self,
        entries: Vec<Entry>,
        sources: MoveSources,
        start: Rect,
        end: Rect,
        cx: &mut Context<Self>,
    ) {
        let old = self.tray.entries.len();
        if let Err(message) = self.tray.hold(entries, sources) {
            return self.show_notice(message.into(), true, cx);
        }
        if motion::enabled(cx) && self.sidebar_width() > px(0.) {
            // Bound paint work even on Select All in a large directory.
            for i in (old..self.tray.entries.len()).rev().take(48) {
                let entry = self.tray.entries[i].clone();
                let bounds = self.painted.cell_bounds(self.pane.entries(), &entry.path);
                let from = bounds.map_or(start, |b| {
                    if self.view() == View::Icons {
                        Rect {
                            x: b.left().into(),
                            y: b.top().into(),
                            width: b.size.width.into(),
                            height: (f32::from(b.size.height) - 42.).max(1.),
                        }
                    } else {
                        Rect {
                            x: f32::from(b.left()) + 8.,
                            y: b.top().into(),
                            width: 36.,
                            height: 36.,
                        }
                    }
                });
                self.tray.fly(entry, from, end);
            }
        }
        cx.notify();
    }

    pub(super) fn drop_here(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable() {
            return self.show_notice("Choose a destination folder".into(), false, cx);
        }
        window.focus(&self.files_focus);
        self.drop_tray(self.pane.dir.clone(), cut, window, cx);
    }

    pub(super) fn drop_tray(
        &mut self,
        dest: PathBuf,
        cut: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.tray.checking || self.tray.is_empty() {
            return;
        }
        let start = anchor(window);
        let target = self.tabs[self.tab]
            .panes
            .iter()
            .find(|p| p.pane.dir == dest)
            .map_or_else(
                || pointer(window),
                |pane| {
                    let origin = pane.painted.origin();
                    Rect {
                        x: f32::from(origin.x) + 32.,
                        y: f32::from(origin.y) + 16.,
                        width: 100.,
                        height: 80.,
                    }
                },
            );
        self.tray.checking = true;
        let paths = entry_paths(&self.tray.entries);
        let original = self.tray.sources.clone();
        let to = dest.clone();
        let n = self.tray.entries.len();
        self.run(
            move || (prepare(paths, &original, &to, cut), original),
            move |this, (result, original), cx| {
                this.tray.checking = false;
                let DropPlan {
                    paths,
                    skipped,
                    already_here,
                } = match result {
                    Ok(result) => result,
                    Err(reason) => return this.show_notice(reason.into(), true, cx),
                };
                let dropping: Vec<_> = this.tray.entries[..n]
                    .iter()
                    .rev()
                    .take(3)
                    .filter(|entry| paths.contains(&entry.path))
                    .cloned()
                    .collect();
                this.tray
                    .entries
                    .extract_if(..n, |entry| !already_here.contains(&entry.path))
                    .for_each(drop);
                this.tray.sources.retain(&entry_paths(&this.tray.entries));
                let mut notice = Vec::new();
                if skipped > 0 {
                    notice.push(format!(
                        "Skipped {} from the tray. Files changed or are missing.",
                        format::items(skipped)
                    ));
                }
                if !already_here.is_empty() {
                    notice.push("The files are already in this folder.".into());
                }
                if !notice.is_empty() {
                    this.show_notice(notice.join(" "), false, cx);
                }
                if !paths.is_empty() {
                    if motion::enabled(cx) && this.sidebar_width() > px(0.) {
                        for entry in dropping {
                            this.tray.fly(entry, start, target);
                        }
                    }
                    this.transfer_from_tray(Clip { paths, cut }, dest, original, cx);
                }
                cx.notify();
            },
            cx,
        );
    }

    fn card(&self, entry: &Entry, r: Rect) -> Div {
        let (art, w, h) = self.item_art(entry, r.width, r.height);
        let photo = self.thumbs.get(&entry.path, entry.modified).is_some();
        let shadow = |y, blur, spread, color| BoxShadow {
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            color: rgba(color).into(),
        };
        div()
            .absolute()
            .left(px(r.x + (r.width - w) / 2.))
            .top(px(r.y + (r.height - h) / 2.))
            .w(px(w))
            .h(px(h))
            .when(photo, |d| {
                d.border(px(1.5))
                    .border_color(self.theme.window_bg)
                    .rounded(px(2.))
                    .shadow(vec![
                        shadow(1., 1., 0., 0x00000033),
                        shadow(4., 6., -3., 0x00000066),
                    ])
            })
            .child(art)
    }

    pub(super) fn tray_flights(&mut self, window: &mut Window, cx: &App) -> Vec<Div> {
        let mut cards = Vec::new();
        let mut flights = std::mem::take(&mut self.tray.flights);
        flights.retain_mut(|f| {
            f.rect.set(f.target);
            let r = f.rect.tick(window, cx);
            if f.rect.settled() {
                return false;
            }
            cards.push(self.card(&f.entry, r));
            true
        });
        self.tray.flights = flights;
        cards
    }

    pub(super) fn render_tray(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let dragging = dragging_files(cx);
        let empty = self.tray.is_empty();
        let state = window.use_keyed_state("tray", cx, |_, cx| {
            (Presence::hidden(), Presence::hidden(), cx.focus_handle())
        });
        let (opacity, outline, focus) = state.update(cx, |(tray, target, focus), cx| {
            tray.set(dragging || !empty);
            target.set(dragging);
            (
                tray.tick(window, cx),
                target.tick(window, cx),
                focus.clone(),
            )
        });
        let opacity = opacity?;
        let controls_opacity = if focus.contains_focused(window, cx) {
            1.
        } else {
            0.
        };
        let t = &self.theme;
        let mut row = div()
            .id("tray-target")
            .group("tray")
            .track_focus(&focus)
            .flex()
            .items_center()
            .size_full()
            .rounded(px(6.))
            .border(px(1.5))
            .border_dashed()
            .border_color(t.fg2.opacity(outline.unwrap_or_default()))
            .pl(px(8.))
            .pr(px(6.))
            .gap(px(12.));
        if empty {
            row = row
                .justify_center()
                .text_color(t.fg2)
                .text_size(px(13.))
                .when(outline.is_some(), |d| d.child("Hold here"));
        } else {
            let cards = self
                .tray
                .entries
                .iter()
                .rev()
                .take(3)
                .enumerate()
                .rev()
                .map(|(i, e)| {
                    let left = self.tray.entries.len().min(3) - 1 - i;
                    self.card(
                        e,
                        Rect {
                            x: left as f32 * 7.,
                            y: i as f32 * 5.,
                            width: 38.,
                            height: 29.,
                        },
                    )
                });
            let stack = div()
                .id("tray-stack")
                .relative()
                .flex_none()
                .w(px(if self.sidebar_width() < px(200.) {
                    46.
                } else {
                    52.
                }))
                .h(px(42.))
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .tooltip(tip("Drag onto a folder", t))
                .children(cards)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .cursor(gpui::CursorStyle::OpenHand),
                );
            let (ink, hover) = (t.fg, t.hover);
            let verb = |label: &'static str, cut| {
                div()
                    .id(label)
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .h(px(22.))
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(t.fg2)
                    .rounded(px(5.))
                    .hover(move |d| d.text_color(ink).bg(hover))
                    .focus(|d| d.underline().text_color(ink))
                    .child(label)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.drop_here(cut, window, cx)),
                    )
            };
            let narrow = self.sidebar_width() < px(200.);
            let controls = div()
                .id("tray-verbs")
                .flex()
                .gap(px(2.))
                .ml(px(-6.))
                .mt(px(2.))
                .when(narrow, |d| d.flex_col())
                .opacity(controls_opacity)
                .group_hover("tray", |s| s.opacity(1.))
                .whitespace_nowrap()
                .child(verb("Drop here", false))
                .child(verb("Move here", true));
            row = row
                .child(self.file_source(stack, None, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format::items(self.tray.entries.len())),
                        )
                        .child(controls),
                )
                .child(
                    self.row_button("tray-empty".into(), "close", 12.)
                        .absolute()
                        .right(px(2.))
                        .top(px(1.))
                        .tab_index(0)
                        .opacity(controls_opacity)
                        .group_hover("tray", |s| s.opacity(1.))
                        .focus(|s| s.opacity(1.).bg(hover))
                        .tooltip(tip("Empty the tray", t))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !this.tray.checking {
                                this.tray = Tray::default();
                                window.focus(&this.files_focus);
                                cx.notify();
                            }
                        })),
                );
        }
        Some(
            div()
                .flex_none()
                .ml(px(8.))
                .mr(px(4.))
                .mb(px(14.))
                .mt(px(10.))
                .h(px(if self.sidebar_width() < px(200.) {
                    78.
                } else {
                    62.
                }))
                .opacity(opacity)
                .child(self.tray_target(row, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::browser::trash_files;
    use std::fs;

    fn hold(tray: &mut Tray, entry: Entry) -> Result<(), &'static str> {
        let sources = MoveSources::capture_held(std::slice::from_ref(&entry.path));
        tray.hold(vec![entry], sources)
    }

    #[test]
    fn holds_a_path_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let entry = read_entry(dir.path()).unwrap();
        let mut tray = Tray::default();
        for _ in 0..2 {
            hold(&mut tray, entry.clone()).unwrap();
        }
        assert_eq!(tray.entries.len(), 1);
    }

    #[test]
    fn skips_missing_paths_but_keeps_broken_links() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&missing, &link).unwrap();
        let paths = vec![missing, link.clone()];
        let sources = MoveSources::capture_held(&paths);
        assert_eq!(
            prepare(paths, &sources, dir.path(), false),
            Ok(DropPlan {
                paths: vec![link],
                skipped: 1,
                ..DropPlan::default()
            })
        );
    }

    #[test]
    fn skips_a_replacement_at_a_held_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("held");
        fs::write(&path, "original").unwrap();
        let mut tray = Tray::default();
        hold(&mut tray, read_entry(&path).unwrap()).unwrap();
        fs::rename(&path, dir.path().join("original")).unwrap();
        fs::write(&path, "different").unwrap();
        let paths = tray.entries.iter().map(|e| e.path.clone()).collect();
        assert_eq!(
            prepare(paths, &tray.sources, dir.path(), true),
            Ok(DropPlan {
                skipped: 1,
                ..DropPlan::default()
            })
        );
        assert_eq!(fs::read_to_string(path).unwrap(), "different");
    }

    #[test]
    fn leaves_items_held_when_moving_to_the_same_folder_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("held");
        fs::write(&path, "original").unwrap();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&folder, &alias).unwrap();
        let paths = vec![path.clone()];
        let sources = MoveSources::capture_held(&paths);
        assert_eq!(
            prepare(paths, &sources, &alias, true),
            Ok(DropPlan {
                already_here: HashSet::from([path]),
                ..DropPlan::default()
            })
        );
    }

    #[test]
    fn refuses_self_and_descendants_through_links() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        let child = folder.join("child");
        fs::create_dir_all(&child).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&child, &link).unwrap();
        let paths = vec![folder.clone()];
        let sources = MoveSources::capture_held(&paths);
        for dest in [&folder, &child, &link] {
            assert!(prepare(paths.clone(), &sources, dest, false).is_err());
        }
    }

    #[test]
    fn refuses_trash() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = read_entry(dir.path()).unwrap();
        entry.path = trash_files().join("old");
        let mut tray = Tray::default();
        assert!(hold(&mut tray, entry).is_err());
        assert!(tray.is_empty());
    }
}
