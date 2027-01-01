//! A departing page cannot use the virtual list. Its rows would read the
//! incoming listing. Retain only the cells painted in the last viewport.
use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, Bounds, Div, FontWeight, Pixels, Point, Window,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::super::positioned;
use crate::browse::{listing::Entry, view::View};
use crate::ui::{
    browser::Browser,
    columns,
    grid::{self, art_bounds},
    list,
    motion::{Presence, Rect, Spring, SpringRect, QUICK, SNAPPY},
    widgets::ROW_ART_W,
};

#[derive(Default)]
pub(in crate::ui) struct Painted {
    origin: Cell<Point<Pixels>>,
    cells: RefCell<Vec<(usize, Bounds<Pixels>)>>,
}

impl Painted {
    pub fn cell_bounds(&self, entries: &[Entry], path: &Path) -> Option<Bounds<Pixels>> {
        self.cells
            .borrow()
            .iter()
            .find_map(|&(i, bounds)| (entries.get(i)?.path == path).then_some(bounds))
    }

    pub fn origin(&self) -> Point<Pixels> {
        self.origin.get()
    }

    pub fn page(self: &Rc<Self>) -> impl IntoElement {
        self.cells.borrow_mut().clear();
        let painted = self.clone();
        canvas(move |b, _, _| painted.origin.set(b.origin), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    pub fn cell(self: &Rc<Self>, index: usize) -> impl IntoElement {
        let painted = self.clone();
        canvas(
            move |b, _, _| painted.cells.borrow_mut().push((index, b)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

struct Item {
    rect: Rect,
    entry: Entry,
    second_line: String,
}

pub(in crate::ui) struct Snapshot {
    view: View,
    items: Vec<Item>,
}

impl Browser {
    pub(in crate::ui) fn snapshot_page(&self) -> Snapshot {
        let painted = &self.painted;
        let entries = self.pane.entries();
        let items = painted
            .cells
            .borrow()
            .iter()
            .filter_map(|&(ix, b)| {
                let entry = entries.get(ix)?;
                let pos = b.origin - painted.origin.get();
                let rect = Rect {
                    x: pos.x.into(),
                    y: pos.y.into(),
                    width: b.size.width.into(),
                    height: b.size.height.into(),
                };
                Some(Item {
                    rect,
                    entry: entry.clone(),
                    second_line: self.second_line(entry, ix),
                })
            })
            .collect();
        Snapshot {
            view: self.view(),
            items,
        }
    }
}

impl Snapshot {
    pub fn render(&self, browser: &Browser, window: &Window) -> Div {
        div()
            .absolute()
            .inset_0()
            .children(self.items.iter().map(|item| {
                let r = item.rect;
                let e = &item.entry;
                let cell = positioned(r).flex().items_center();
                let row = match self.view {
                    View::Icons => None,
                    View::List => Some((list::ROW_PAD_L, list::ART_GAP)),
                    View::Columns => Some((columns::ROW_PAD, columns::ROW_GAP)),
                };
                if let Some((pad, gap)) = row {
                    let room = r.width - pad - ROW_ART_W - gap - pad;
                    let (name, _) = browser.item_name(window, e, room, FontWeight::NORMAL);
                    return cell
                        .gap(px(gap))
                        .pl(px(pad))
                        .child(browser.row_art(e))
                        .child(name);
                }
                let picture = browser.thumbs.get(&e.path, e.modified).is_some();
                let icon_size = browser.saved.settings.icon_size;
                let (max_w, max_h) = art_bounds(picture, e.is_dir, icon_size, (r.width, r.height));
                let (art, w, h) = browser.item_art(e, max_w, max_h);
                cell.flex_col()
                    .child(
                        div()
                            .mt(px(grid::PAD))
                            .h(px(r.height - 2. * grid::PAD - grid::CAPTION_H))
                            .mb(px(grid::PAD))
                            .flex()
                            .items_center()
                            .child(div().w(px(w)).h(px(h)).child(art)),
                    )
                    .child(
                        browser
                            .item_name(window, e, r.width - 2. * grid::PAD, FontWeight::NORMAL)
                            .0,
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(browser.theme.fg2)
                            .child(item.second_line.clone()),
                    )
            }))
    }
}

/// Page offsets use units of one viewport. Retain the last page's trajectory
/// so an immediate Back reverses from its current position and velocity.
pub(in crate::ui) struct PageSlide {
    offset: Spring,
    visibility: Presence,
    previous: Option<Departure>,
    overlay: Option<SpringRect>,
}

struct Departure {
    path: PathBuf,
    page: Snapshot,
    offset: Spring,
    visibility: Presence,
    backward: bool,
}

impl Default for PageSlide {
    fn default() -> Self {
        Self {
            offset: SNAPPY,
            visibility: Presence::shown(),
            previous: None,
            overlay: None,
        }
    }
}

impl PageSlide {
    /// Brings the page in where it stands, for another desk or view.
    pub fn fade_in(&mut self) {
        *self = PageSlide::default();
        self.visibility = Presence::hidden_with(QUICK);
        self.visibility.show();
    }

    pub fn navigate(&mut self, from: PathBuf, to: &Path, backward: bool, page: Snapshot) {
        let dir = if backward { -1. } else { 1. };
        let (mut offset, mut visibility) = match self.previous.take() {
            Some(old) if old.path == to => (old.offset, old.visibility),
            _ => (Spring::new(dir), Presence::hidden()),
        };
        offset.set(0.);
        visibility.show();
        let mut outgoing = std::mem::replace(&mut self.offset, offset);
        outgoing.set(-dir * 0.65);
        let mut exiting = std::mem::replace(&mut self.visibility, visibility);
        exiting.hide();
        if self.overlay.is_none() && !backward {
            self.overlay = page
                .items
                .iter()
                .find(|item| item.entry.path == to)
                .map(|item| SpringRect::new(item.rect));
        }
        self.previous = Some(Departure {
            path: from,
            page,
            offset: outgoing,
            visibility: exiting,
            backward,
        });
    }
}

impl Browser {
    pub(in crate::ui) fn animated_page(
        &mut self,
        body: AnyElement,
        window: &mut Window,
        cx: &App,
    ) -> Div {
        let switch = self.switch_layer(window, cx);
        let width = f32::from(self.content_width);
        let height = f32::from(self.content_height);
        let x = self.slide.offset.tick(window, cx) * width;
        let opacity = self.slide.visibility.tick(window, cx).unwrap_or_default();
        let mut layer = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden();
        let mut overlay = None;
        let view = &mut **self;
        if let Some(old) = view.slide.previous.as_mut() {
            if let Some(alpha) = old.visibility.tick(window, cx) {
                let left = old.offset.tick(window, cx) * width;
                let full = Rect {
                    x: 0.,
                    y: -5.,
                    width,
                    height: height + 5.,
                };
                let mut target = full;
                if old.backward {
                    view.slide.overlay.get_or_insert_with(|| {
                        SpringRect::new(Rect {
                            y: -3.,
                            height: height + 3.,
                            ..full
                        })
                    });
                    // The newly loaded parent has to paint once before its
                    // returning child has an on-screen position.
                    for &(ix, b) in view.painted.cells.borrow().iter() {
                        if view
                            .pane
                            .entries()
                            .get(ix)
                            .is_some_and(|e| e.path == old.path)
                        {
                            let pos = b.origin - view.painted.origin.get();
                            target = Rect {
                                x: pos.x.into(),
                                y: pos.y.into(),
                                width: b.size.width.into(),
                                height: b.size.height.into(),
                            };
                            break;
                        }
                    }
                }
                if let Some(paper) = &mut view.slide.overlay {
                    paper.set(target);
                    overlay = Some(
                        positioned(paper.tick(window, cx))
                            .rounded(px(5.))
                            .opacity(0.9 * alpha),
                    );
                }
                let old = self.slide.previous.as_ref().unwrap();
                layer = layer.child(
                    old.page
                        .render(self, window)
                        .left(px(left))
                        .w_full()
                        .opacity(alpha),
                );
            } else {
                view.slide.previous = None;
                view.slide.overlay = None;
            }
        }
        let paper = if self.is_active_pane() {
            self.theme.window_bg
        } else {
            self.theme.paper_low
        };
        layer
            .child(
                div()
                    .relative()
                    .left(px(x))
                    .opacity(opacity)
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.painted.page())
                    .child(body)
                    .children(switch),
            )
            .children(overlay.map(|d| d.bg(paper)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Snapshot {
        Snapshot {
            view: View::Icons,
            items: Vec::new(),
        }
    }

    #[test]
    fn back_during_arrival_retains_position_and_velocity() {
        let mut slide = PageSlide::default();
        slide.navigate("/parent".into(), Path::new("/parent/child"), false, page());
        let departing = &mut slide.previous.as_mut().unwrap().offset;
        departing.advance(std::time::Duration::from_millis(32));
        let position = departing.value();
        let velocity = departing.velocity();
        assert!(position < 0. && velocity < 0.);
        slide.navigate("/parent/child".into(), Path::new("/parent"), true, page());
        assert_eq!(slide.offset.value(), position);
        assert_eq!(slide.offset.velocity(), velocity);
        assert_eq!(slide.offset.target(), 0.);
    }
}
