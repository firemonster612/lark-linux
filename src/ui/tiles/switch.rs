//! During an icon/list switch the destination list owns hit testing and
//! scrolling. Paint only the visible pictures and labels over it until they
//! arrive. Both endpoints come from the virtual lists' actual layouts.
use super::super::positioned;
use crate::browse::view::View;
use crate::ui::{
    browser::Browser,
    motion::{self, Presence, Rect, Spring, SpringRect},
    widgets::Mark,
};
use gpui::{canvas, div, prelude::*, px, App, Bounds, Div, Pixels, Point, Window};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;

const LIMIT: usize = 200;

#[derive(Default)]
struct Parts {
    art: Bounds<Pixels>,
    name: Bounds<Pixels>,
}

struct Moving {
    art: SpringRect,
    name: SpringRect,
    visible: Presence,
}

#[derive(Default)]
pub(in crate::ui) struct Switch {
    last: Option<(u64, View)>,
    layout: Rc<RefCell<BTreeMap<usize, Parts>>>,
    moving: BTreeMap<usize, Moving>,
    list: Option<Spring>,
}

impl Switch {
    pub(in crate::ui) fn active(&self) -> bool {
        !self.moving.is_empty()
    }

    /// Bring in the destination metadata as the pictures approach their
    /// final positions. The same spring runs backwards on reversal.
    pub(in crate::ui) fn details(&self) -> f32 {
        let Some(list) = &self.list else { return 1. };
        let distance = (list.target() - list.value()).abs();
        (1. - distance).clamp(0., 1.).powi(3)
    }

    pub(in crate::ui) fn art(&self, index: usize) -> impl IntoElement {
        self.measure(index, |p, b| p.art = b)
    }

    pub(in crate::ui) fn name(&self, index: usize) -> impl IntoElement {
        let grid = matches!(self.last, Some((_, View::Icons)));
        self.measure(index, move |p, mut b| {
            if grid {
                // Exclude the name chip's horizontal inset.
                b.origin.x += px(6.);
                b.size.width -= px(12.);
            }
            p.name = b;
        })
    }

    fn measure(
        &self,
        index: usize,
        set: impl FnOnce(&mut Parts, Bounds<Pixels>) + 'static,
    ) -> impl IntoElement {
        let layout = self.layout.clone();
        let measure = self.last.is_some();
        canvas(
            move |bounds, _, _| {
                if !measure {
                    return;
                }
                let mut items = layout.borrow_mut();
                if items.len() <= LIMIT {
                    set(items.entry(index).or_default(), bounds);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn advance(
        &mut self,
        view: Option<(u64, View)>,
        origin: Point<Pixels>,
        now: Instant,
    ) -> Vec<(usize, Rect, Rect, f32)> {
        let last = std::mem::replace(&mut self.last, view);
        let mut layout = self.layout.borrow_mut();
        let same_folder = matches!((last, view), (Some((a, _)), Some((b, _))) if a == b);
        let changed = last != view;
        if !same_folder || layout.len() > LIMIT {
            self.moving.clear();
        } else if changed || !self.moving.is_empty() {
            let local = |b: Bounds<Pixels>| {
                let p = b.origin - origin;
                Rect {
                    x: p.x.into(),
                    y: p.y.into(),
                    width: b.size.width.into(),
                    height: b.size.height.into(),
                }
            };
            // On the first frame the measured rectangles are still the
            // source. On reversal keep the current positions and velocities.
            if !changed {
                for (i, item) in &mut self.moving {
                    item.visible.set(layout.contains_key(i));
                }
            }
            for (&i, parts) in layout.iter() {
                let art = local(parts.art);
                let name = local(parts.name);
                let item = self.moving.entry(i).or_insert_with(|| Moving {
                    art: SpringRect::new(art),
                    name: SpringRect::new(name),
                    visible: if changed {
                        Presence::shown()
                    } else {
                        Presence::hidden()
                    },
                });
                if !changed {
                    item.visible.show();
                    item.art.set(art);
                    item.name.set(name);
                }
            }
        }
        layout.clear();
        if self.moving.is_empty() {
            self.list = None;
            return Vec::new();
        }
        let target = if matches!(view, Some((_, View::List))) {
            1.
        } else {
            0.
        };
        let list = self.list.get_or_insert_with(|| Spring::new(1. - target));
        list.set(target);
        list.step(now);
        let mut frame = Vec::new();
        let mut settled = !changed && list.settled();
        self.moving.retain(|&i, item| {
            let Some(alpha) = item.visible.step(now) else {
                return false;
            };
            let art = item.art.step(now);
            let name = item.name.step(now);
            settled &=
                alpha == 1. && item.visible.is_shown() && item.art.settled() && item.name.settled();
            frame.push((i, art, name, alpha));
            true
        });
        if settled || self.moving.is_empty() {
            self.list = None;
            self.moving.clear();
            frame.clear();
        }
        frame
    }
}

impl Browser {
    pub(in crate::ui) fn switch_layer(&mut self, window: &mut Window, cx: &App) -> Option<Div> {
        let view = self.view();
        // The outgoing count is known exactly. Bound the incoming work
        // before its virtual list measures the first frame, too.
        let capacity = match view {
            View::Columns => 0,
            View::Icons => {
                self.grid_columns()
                    * ((f32::from(self.content_height) / self.grid_row_height()).ceil() as usize
                        + 1)
            }
            View::List => {
                (f32::from(self.content_height) / f32::from(crate::ui::theme::ROW_H)).ceil()
                    as usize
                    + 1
            }
        };
        let key = (motion::enabled(cx)
            && capacity > 0
            && self.pane.visible.len().min(capacity) <= LIMIT
            && self.renaming().is_none())
        .then(|| (self.pane.generation(), view));
        let origin = self.painted.origin();
        let frame = self.switch.advance(key, origin, Instant::now());
        if frame.is_empty() {
            return None;
        }
        window.request_animation_frame();
        let active = window.is_window_active() && self.is_active_pane();
        let mut layer = div().absolute().inset_0();
        for (ix, art, name, alpha) in frame {
            let Some(entry) = self.pane.entries().get(ix) else {
                continue;
            };
            let (picture, w, h) = self.item_art(entry, art.width, art.height);
            let mark = Mark::new(self.pane.selected.contains(&ix), active, false);
            let (label, _) = self.item_name(window, entry, name.width + 1., mark.weight());
            let thumb = div().w(px(w)).h(px(h)).child(picture);
            let label =
                label.when_some(mark.fill(&self.theme), |d, fill| d.bg(fill).rounded(px(4.)));
            layer = layer
                .child(
                    positioned(art)
                        .opacity(alpha)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(thumb),
                )
                .child(
                    positioned(name)
                        .flex()
                        .opacity(alpha)
                        .text_color(self.theme.fg)
                        .child(label),
                );
        }
        Some(layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn layout(switch: &Switch, items: &[(usize, f32)]) {
        let mut layout = switch.layout.borrow_mut();
        for &(index, x) in items {
            let item = layout.entry(index).or_default();
            item.art.origin.x = px(x);
            item.name.origin.x = px(x + 10.);
        }
    }

    #[test]
    fn switch_tracks_shared_items_fades_others_and_reverses() {
        let mut switch = Switch::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let grid = Some((1, View::Icons));
        let list = Some((1, View::List));
        let origin = Point::default();
        assert!(switch.advance(grid, origin, start).is_empty());
        let icons = [(0, 200.), (1, 320.)];
        let rows = [(0, 20.), (2, 20.)];
        layout(&switch, &icons);
        let source = switch.advance(list, origin, start);
        assert_eq!(source[0].1.x, 200.);
        layout(&switch, &rows);
        switch.advance(list, origin, start);
        layout(&switch, &rows);
        let current = switch.advance(list, origin, at(40));
        let x = current[0].1.x;
        assert!((20.0..200.0).contains(&x));
        assert_eq!(current[0].3, 1.);
        assert!((current[0].2.x - x - 10.).abs() < 0.01);
        assert!(current[1].3 > 0. && current[1].3 < 1.);
        assert!(current[2].3 > 0. && current[2].3 < 1.);
        layout(&switch, &rows);
        assert_eq!(switch.advance(grid, origin, at(40))[0].1.x, x);
        layout(&switch, &icons);
        assert_eq!(switch.advance(grid, origin, at(41))[0].1.x, x);
        for i in 1..=24 {
            layout(&switch, &icons);
            switch.advance(grid, origin, at(41 + 16 * i));
        }
        assert!(!switch.active());
    }

    #[test]
    fn skips_large_viewports_and_never_reuses_a_different_listing() {
        let mut switch = Switch::default();
        let origin = Point::default();
        let now = Instant::now();
        switch.advance(Some((1, View::Icons)), origin, now);
        for i in 0..=LIMIT {
            layout(&switch, &[(i, 10.)]);
        }
        assert!(switch
            .advance(Some((1, View::List)), origin, now)
            .is_empty());
        layout(&switch, &[(1, 12.)]);
        assert!(switch
            .advance(Some((2, View::Icons)), origin, now)
            .is_empty());
        layout(&switch, &[(1, 20.)]);
        assert!(switch.advance(None, origin, now).is_empty());
    }
}
