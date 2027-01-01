//! The location trail in each folder header. A click on a
//! folder opens it at once; a click on the current folder or on empty space
//! edits the path. A right-click, Shift+F10 or the Menu key opens a
//! segment's menu. When space runs out the folders after the first fold into
//! "…", then the current folder's name shortens.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

use gpui::{
    canvas, div, font, img, point, prelude::*, px, rgb, transparent_black, AnyElement, App, Bounds,
    ClickEvent, Context, FocusHandle, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Window,
};

use crate::browse::pane::Pick;
use crate::browse::places::{self, Place};
use crate::browse::settings::Tag;
use crate::browse::{recent, tagged};
use crate::ui::browser::{trash_files, Browser};
use crate::ui::editing::location_text;
use crate::ui::menu::Crumb;
use crate::ui::panes::PaneId;
use crate::ui::theme;
use crate::ui::widgets::tip_below;

use super::{keep_focus, SMALL_DOWN};

const TEXT: Pixels = px(13.);
const SEGMENT_INSET: f32 = 5.;
const SEP_W: f32 = 9.;

#[derive(Clone, Debug, PartialEq)]
struct Segment {
    label: String,
    path: PathBuf,
    tag: Option<Tag>,
}

/// A segment as laid out in its trail.
#[derive(Clone)]
struct Shown {
    segment: Segment,
    /// The folders a "…" segment stands for, outermost first. It opens the
    /// deepest of them.
    folded: Vec<Segment>,
    /// Left edge within the trail.
    x: f32,
}

/// Trail interaction state, shared by every pane's trail.
#[derive(Default)]
pub(crate) struct Trail {
    /// Each pane's segments at the last render.
    laid_out: HashMap<PaneId, Vec<Shown>>,
    /// Focus for each pane's segments by slot, for arrow keys and menus.
    focus: HashMap<(PaneId, usize), FocusHandle>,
    /// Each pane's trail bounds at the last paint.
    bounds: Rc<RefCell<HashMap<PaneId, Bounds<Pixels>>>>,
}

impl Browser {
    /// The trail of the pane `self` derefs to.
    pub(super) fn render_trail(&mut self, available: f32, cx: &mut Context<Self>) -> AnyElement {
        let id = self.pane_id;
        let (shown, title_size) = self.lay_out_trail(available, cx);
        let last = shown.len() - 1;
        let handles: Vec<FocusHandle> = (0..shown.len())
            .map(|k| {
                // Only the current folder is a tab stop; arrows reach the rest.
                self.trail
                    .focus
                    .entry((id, k))
                    .or_insert_with(|| cx.focus_handle().tab_index(0))
                    .clone()
                    .tab_stop(k == last)
            })
            .collect();
        self.trail.laid_out.insert(id, shown.clone());

        let t = &self.theme;
        let active = self.is_active_pane();
        let trash = trash_files();
        let menu = self.crumb_menu_dir(id).map(Path::to_path_buf);
        let edit_label = self.with_key("Edit path", "edit-location");
        let mut children = Vec::new();
        for (k, (s, focus)) in shown.into_iter().zip(handles).enumerate() {
            if k > 0 {
                children.push(
                    div()
                        .flex_none()
                        .w(px(SEP_W))
                        .relative()
                        .top(px(SMALL_DOWN))
                        .opacity(0.55)
                        .text_color(t.fg2)
                        .text_center()
                        .child("/")
                        .into_any_element(),
                );
            }
            let current = k == last;
            let dir = s.segment.path.clone();
            let tip_text = if current {
                edit_label.clone()
            } else {
                location_text(&dir, &trash)
            };
            let menu_open = menu.as_ref() == Some(&dir);
            let emblem = if dir == self.favorites[0].path {
                Some("home")
            } else if dir == trash {
                Some("trash")
            } else if dir == recent::location() {
                Some("recent")
            } else {
                places::emblem(&dir, &self.favorites)
            };
            let droppable = !current && s.segment.tag.is_none();
            let segment = div()
                .id(("segment", k))
                .track_focus(&focus)
                .flex()
                .items_center()
                .rounded(px(5.))
                .border_2()
                .border_color(transparent_black())
                .whitespace_nowrap()
                .focus(|d| d.border_color(t.focus))
                .hover(|d| d.bg(t.hover))
                .active(|d| d.bg(t.pressed()))
                .when(current, |d| {
                    d.ml(px(2.))
                        .pl(px(2.))
                        .pr(px(6.))
                        .gap(px(8.))
                        .h(px(38.))
                        .min_w_0()
                        .flex_shrink()
                        .overflow_hidden()
                        .text_color(t.fg)
                        .text_size(title_size)
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight(650.)
                        })
                        .child(
                            img(crate::assets::folder_art(emblem, 96))
                                .size(px(28.))
                                .flex_none(),
                        )
                })
                .when(!current, |d| {
                    d.flex_none()
                        .relative()
                        .top(px(SMALL_DOWN))
                        .cursor_pointer()
                        .h(px(28.))
                        .px(px(3.))
                        .text_color(t.fg2)
                })
                .when(menu_open, |d| d.bg(t.hover))
                .tooltip(tip_below(tip_text, self.head_bottom, t))
                .children(s.segment.tag.map(|tag| {
                    div()
                        .flex_none()
                        .size(px(10.))
                        .rounded_full()
                        .bg(rgb(tag.color()))
                }))
                .child(
                    div()
                        .min_w_0()
                        .flex_shrink()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(s.segment.label),
                )
                .on_mouse_down(MouseButton::Left, keep_focus)
                .on_click(cx.listener({
                    let dir = dir.clone();
                    move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if current {
                            this.edit_trail(id, window, cx);
                        } else {
                            this.open_segment(id, dir.clone(), window, cx);
                        }
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_trail_menu(id, Some(k), None, false, window, cx);
                    }),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    this.segment_key(id, k, event, window, cx)
                }));
            let segment = if droppable {
                self.drop_target(segment, dir, t.ring, cx)
            } else {
                segment
            };
            children.push(segment.into_any_element());
        }

        let bounds = self.trail.bounds.clone();
        div()
            .id(("trail", id))
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .overflow_hidden()
            .h(px(42.))
            .cursor_text()
            .text_size(TEXT)
            .line_height(px(24.))
            .on_mouse_down(MouseButton::Left, keep_focus)
            .on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.edit_trail(id, window, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_trail_menu(id, None, Some(event.position.x), false, window, cx);
                }),
            )
            .child(
                canvas(
                    move |b, _, _| {
                        bounds.borrow_mut().insert(id, b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(children)
            .into_any_element()
    }

    /// Collapse by tile width first, then fold a deep path to the measured space.
    fn lay_out_trail(&self, available: f32, cx: &App) -> (Vec<Shown>, Pixels) {
        let segments = segments(&self.pane.dir, &self.roots());
        let segments = visible_segments(&segments, self.content_width.into());
        let (mut size, weight) = if self.is_active_pane() {
            (px(18.), FontWeight::BOLD)
        } else {
            (px(16.), FontWeight(650.))
        };
        let last = segments.len() - 1;
        let widths: Vec<f32> = segments
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if i == last {
                    text_width(&s.label, size, weight, cx) + 50.
                } else {
                    text_width(&s.label, TEXT, FontWeight::NORMAL, cx) + 2. * SEGMENT_INSET
                }
            })
            .collect();
        let ellipsis = text_width("…", TEXT, FontWeight::NORMAL, cx) + 2. * SEGMENT_INSET;
        let (hidden, tight) = collapse(&widths, ellipsis, available);

        let mut parts: Vec<(Segment, Vec<Segment>, f32)> = Vec::new();
        if hidden == 0 {
            parts.extend(
                segments
                    .iter()
                    .zip(&widths)
                    .map(|(s, &w)| (s.clone(), vec![], w)),
            );
        } else {
            let more = Segment {
                label: "…".into(),
                path: segments[hidden].path.clone(),
                tag: None,
            };
            parts.push((segments[0].clone(), vec![], widths[0]));
            parts.push((more, segments[1..=hidden].to_vec(), ellipsis));
            parts.extend(
                segments[hidden + 1..]
                    .iter()
                    .zip(&widths[hidden + 1..])
                    .map(|(s, &w)| (s.clone(), vec![], w)),
            );
        }
        if tight {
            // Even the folded ancestors would take space from the title.
            parts.drain(..parts.len() - 1);
        }
        if widths[last] > available {
            // GPUI clips a flex child at the parent edge before applying
            // text-overflow. Reserve the ellipsis explicitly for the title.
            if let Some((title, _, _)) = parts.last_mut() {
                // At the narrow end of a split, keep roughly twelve
                // graphemes readable before giving way to the ellipsis.
                let mut glyphs = title.label.graphemes(true);
                let mut sample: String = glyphs.by_ref().take(12).collect();
                if glyphs.next().is_some() {
                    sample.push('…');
                }
                let space = available - 50.;
                let needed = text_width(&sample, size, weight, cx);
                if needed > space && needed > 0. {
                    size = (size * (space / needed)).max(TEXT);
                }
                if text_width(&title.label, size, weight, cx) > space {
                    let mut room = space - text_width("…", size, weight, cx);
                    let end = title.label.grapheme_indices(true).find(|(_, glyph)| {
                        room -= text_width(glyph, size, weight, cx);
                        room < 0.
                    });
                    if let Some((index, _)) = end {
                        title.label.truncate(index);
                        title.label.push('…');
                    }
                }
            }
        }
        let mut x = 0.;
        let shown = parts
            .into_iter()
            .map(|(segment, folded, width)| {
                let shown = Shown { segment, folded, x };
                x += width + SEP_W;
                shown
            })
            .collect();
        (shown, size)
    }

    /// Focus that F6 put on a trail moves to its current folder, or into the
    /// location or filter field while editing. Forget the state of closed panes.
    pub(in crate::ui) fn sync_region_focus(&mut self, window: &mut Window) {
        let live = self.pane_ids();
        self.trail.laid_out.retain(|id, _| live.contains(id));
        self.trail.focus.retain(|(id, _), _| live.contains(id));
        self.trail
            .bounds
            .borrow_mut()
            .retain(|id, _| live.contains(id));

        let ids: Vec<PaneId> = self.tabs[self.tab]
            .panes
            .iter()
            .map(|p| p.pane_id)
            .collect();
        for id in ids {
            if !self.regions.trail(id).is_focused(window) {
                continue;
            }
            let to = if self.editing_location() {
                Some(self.edit_focus.clone())
            } else {
                let last = self.trail.laid_out.get(&id).map(|s| s.len() - 1);
                last.and_then(|k| self.trail.focus.get(&(id, k))).cloned()
            };
            if let Some(to) = to {
                window.focus(&to);
            }
        }
    }

    // ----- Clicks -----

    /// A click on a folder segment: opens it in `pane` and gives that pane's
    /// files the keyboard.
    fn open_segment(
        &mut self,
        pane: PaneId,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_pane(pane, window, cx);
        if let Some(files) = self.with_pane(pane, |this| {
            this.open_ancestor(dir, cx);
            this.files_focus.clone()
        }) {
            window.focus(&files);
        }
        cx.notify();
    }

    /// A click on the current folder or empty trail, or the menu's Edit
    /// path: edits the pane's location.
    fn edit_trail(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_pane(pane, window, cx);
        self.begin_location(cx);
    }

    /// Opens `dir` with the folder the pane came down through selected, as
    /// Up does. The pane's own folder stays as it is.
    pub(in crate::ui) fn open_ancestor(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if dir == self.pane.dir {
            return;
        }
        let child = self
            .pane
            .dir
            .ancestors()
            .find(|a| a.parent() == Some(dir.as_path()))
            .map(Path::to_path_buf);
        self.navigate(dir, child.map_or(Pick::Nothing, Pick::Path), cx);
    }

    fn segment_key(
        &mut self,
        pane: PaneId,
        slot: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys = &event.keystroke;
        let plain = !keys.modifiers.modified();
        let last = self.trail.laid_out.get(&pane).map_or(0, |s| s.len() - 1);
        let to = match keys.key.as_str() {
            "left" if plain => slot.checked_sub(1),
            "right" if plain => (slot < last).then_some(slot + 1),
            "home" if plain => Some(0),
            "end" if plain => Some(last),
            "escape" => {
                if let Some(files) = self.with_pane(pane, |this| this.files_focus.clone()) {
                    window.focus(&files);
                }
                None
            }
            "f10" if keys.modifiers.shift => {
                self.open_trail_menu(pane, Some(slot), None, true, window, cx);
                None
            }
            "menu" => {
                self.open_trail_menu(pane, Some(slot), None, true, window, cx);
                None
            }
            _ => return,
        };
        cx.stop_propagation();
        if let Some(focus) = to.and_then(|k| self.trail.focus.get(&(pane, k))) {
            window.focus(focus);
        }
    }

    // ----- Segment menu -----

    /// Opens the menu of segment `slot`, or of the pane's folder when `None`,
    /// below the segment or at `x` under a right-click on the trail. A
    /// `keyboard` menu starts with its first item chosen and returns focus to
    /// the segment when dismissed.
    fn open_trail_menu(
        &mut self,
        pane: PaneId,
        slot: Option<usize>,
        x: Option<Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.trail.laid_out.get(&pane) else {
            return;
        };
        let last = shown.len() - 1;
        let k = slot.unwrap_or(last);
        let Some(s) = shown.get(k) else {
            return;
        };
        let host = self
            .trail
            .bounds
            .borrow()
            .get(&pane)
            .copied()
            .unwrap_or_default();
        let position = point(
            x.unwrap_or(host.origin.x + px(1. + s.x)),
            host.bottom() + px(4.),
        );
        let crumb = Crumb {
            dir: s.segment.path.clone(),
            current: k == last,
            folded: s
                .folded
                .iter()
                .map(|f| (f.label.clone(), f.path.clone()))
                .collect(),
        };
        self.open_crumb_menu(pane, crumb, position, keyboard, window, cx);
    }
}

fn visible_segments(segments: &[Segment], width: f32) -> &[Segment] {
    let count = if width <= 380. {
        1
    } else if width <= 480. {
        2
    } else {
        segments.len()
    };
    &segments[segments.len().saturating_sub(count)..]
}

/// Paths begin at the nearest named root, including the user's Home.
fn segments(dir: &Path, starts: &[Place]) -> Vec<Segment> {
    if let Some(tag) = tagged::tag_at(dir) {
        return vec![Segment {
            label: tag.name().into(),
            path: dir.into(),
            tag: Some(tag),
        }];
    }
    let start = starts
        .iter()
        .filter(|s| dir.starts_with(&s.path))
        .max_by_key(|s| s.path.components().count());
    let (mut out, mut path) = match start {
        Some(s) => (vec![segment(&s.label, &s.path)], s.path.clone()),
        None if dir.parent().is_none() => return vec![segment("Computer", dir)],
        None => (Vec::new(), PathBuf::from("/")),
    };
    let rest = dir
        .strip_prefix(&path)
        .map(Path::to_path_buf)
        .unwrap_or_default();
    for part in rest.components() {
        path.push(part);
        let label = if path == Path::new("/home") {
            "Home".into()
        } else {
            part.as_os_str().to_string_lossy().into_owned()
        };
        out.push(segment(&label, &path));
    }
    out
}

fn segment(label: &str, path: &Path) -> Segment {
    Segment {
        label: label.into(),
        path: path.into(),
        tag: None,
    }
}

/// How many folders after the first to fold into one "…" segment so that
/// segments of `widths` fit `available`, and whether the current folder must
/// still shorten. The first and current segments always show.
fn collapse(widths: &[f32], ellipsis: f32, available: f32) -> (usize, bool) {
    let n = widths.len();
    let width = |hidden: usize| {
        let (sum, count) = if hidden == 0 {
            (widths.iter().sum::<f32>(), n)
        } else {
            let rest: f32 = widths[hidden + 1..].iter().sum();
            (widths[0] + ellipsis + rest, n - hidden + 1)
        };
        sum + SEP_W * count.saturating_sub(1) as f32
    };
    let mut hidden = 0;
    while width(hidden) > available && hidden + 2 < n {
        hidden += 1;
    }
    (hidden, width(hidden) > available)
}

/// Width of `text` in the UI font, from glyph advances.
pub(super) fn text_width(text: &str, size: Pixels, weight: FontWeight, cx: &App) -> f32 {
    let system = cx.text_system();
    let mut f = font(theme::FONT);
    f.weight = weight;
    let id = system.resolve_font(&f);
    text.chars()
        .map(|c| {
            system
                .advance(id, size, c)
                .map_or(f32::from(size) * 0.6, |a| f32::from(a.width))
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(dir: &str) -> Vec<String> {
        let place = |label: &str, path: &str| Place {
            label: label.into(),
            path: path.into(),
            icon: "drive",
        };
        let starts = [
            place("Home", "/home/maya"),
            place("T7", "/run/media/maya/T7"),
            place("Trash", "/home/maya/.local/share/Trash/files"),
        ];
        segments(Path::new(dir), &starts)
            .into_iter()
            .map(|s| s.label)
            .collect()
    }

    #[test]
    fn segments_follow_path_components() {
        assert_eq!(labels("/home/maya/Videos"), ["Home", "Videos"]);
        assert_eq!(labels("/usr/share"), ["usr", "share"]);
        assert_eq!(labels("/"), ["Computer"]);
        assert_eq!(labels("/run/media/maya/T7/Backup"), ["T7", "Backup"]);
        assert_eq!(labels("/home/maya/.local/share/Trash/files"), ["Trash"]);
        let maya = &segments(Path::new("/home/maya/Videos"), &[])[1];
        assert_eq!(maya.path, Path::new("/home/maya"));
    }

    #[test]
    fn tile_width_controls_ancestors() {
        let path = segments(Path::new("/one/two/three"), &[]);
        assert_eq!(visible_segments(&path, 481.), path);
        assert_eq!(visible_segments(&path, 480.), &path[1..]);
        assert_eq!(visible_segments(&path, 380.), &path[2..]);
    }

    #[test]
    fn a_tag_is_one_segment() {
        let tag = Tag::ALL[0];
        let shown = segments(&tagged::location(tag), &[]);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].label, tag.name());
        assert_eq!(shown[0].tag, Some(tag));
    }

    #[test]
    fn collapse_folds_folders_after_the_first_then_shortens() {
        let widths = [50., 40., 40., 40., 60.];
        let full = 230. + 4. * SEP_W;
        assert_eq!(collapse(&widths, 20., full), (0, false));
        // Folding one folder into "…" saves its width less the ellipsis.
        assert_eq!(collapse(&widths, 20., full - 10.), (1, false));
        // Down to first, "…" and current: 130 plus two separators.
        assert_eq!(collapse(&widths, 20., 130. + 2. * SEP_W), (3, false));
        assert_eq!(collapse(&widths, 20., 100.), (3, true));
        assert_eq!(collapse(&[50., 60.], 20., 80.), (0, true));
        assert_eq!(collapse(&[300.], 20., 80.), (0, true));
    }
}
