//! Keeps the row in use where it is when a menu's rows change while it is
//! open, as they do when what the selection allows is read on a worker. The
//! highlight follows its row, and the sheet grows away from it.

use gpui::{point, px, ScrollHandle, SharedString};

use super::{Anchor, Look, Row, MARGIN, PAD};

#[derive(Default)]
pub(super) struct Steady {
    seen: Vec<Seen>,
}

/// A stop as the last frame placed it.
struct Seen {
    name: SharedString,
    /// Height of the rows above its row.
    above: f32,
    height: f32,
}

fn look(rows: &[Row]) -> Vec<Seen> {
    let mut above = 0.;
    let mut seen = Vec::new();
    for row in rows {
        let height = row.height();
        seen.extend(row.stops().iter().map(|stop| Seen {
            name: stop.look.name(),
            above,
            height,
        }));
        above += height;
    }
    seen
}

impl Steady {
    /// Takes in `rows`. The row to hold is the highlighted one or, before
    /// the pointer has moved, the one where the menu opened.
    pub fn follow(
        &mut self,
        rows: &[Row],
        highlight: &mut Option<usize>,
        anchor: &mut Anchor,
        scroll: &ScrollHandle,
    ) {
        let pointer = f32::from(anchor.at.y);
        let bounds = scroll.bounds();
        // Where the unscrolled sheet starts, if a frame has drawn it.
        let top =
            (bounds.size.height > px(0.)).then(|| f32::from(bounds.top() + scroll.offset().y));
        if let Some(top) = self.place(rows, highlight, pointer, top) {
            anchor.top = Some(top);
            scroll.set_offset(point(px(0.), px((top - MARGIN).min(0.))));
        }
    }

    /// Updates `highlight` and returns where the sheet has to start now, or
    /// `None` when it can stay.
    fn place(
        &mut self,
        rows: &[Row],
        highlight: &mut Option<usize>,
        pointer: f32,
        top: Option<f32>,
    ) -> Option<f32> {
        let old = std::mem::replace(&mut self.seen, look(rows));
        let held = highlight.or_else(|| {
            let y = pointer - top? - PAD;
            old.iter()
                .position(|s| (s.above..s.above + s.height).contains(&y))
        });
        let held = held.filter(|&ix| ix < old.len())?;
        let name = &old[held].name;
        let same = |ix: &usize| self.seen.get(*ix).is_some_and(|s| s.name == *name);
        let now = Some(held)
            .filter(same)
            .or_else(|| self.seen.iter().position(|s| s.name == *name))
            // A command can change its name in place, as Shift does to Trash.
            .or_else(|| (self.seen.len() == old.len()).then_some(held));
        if highlight.is_some() {
            *highlight = now;
        }
        let moved = self.seen[now?].above - old[held].above;
        (moved != 0.).then(|| top.map(|top| top - moved)).flatten()
    }
}

impl Look {
    fn name(&self) -> SharedString {
        match self {
            Self::Item { label, .. } => label.clone(),
            Self::Tile { tooltip, .. } => tooltip.clone().into(),
            Self::Choice { label, .. } => (*label).into(),
            Self::Tag { tag, .. } => tag.name().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::super::{Stop, ITEM_H};
    use super::*;

    fn rows(labels: &[&'static str]) -> Vec<Row> {
        let stop = |label: &&'static str| {
            Row::Stop(Stop {
                look: Look::Item {
                    icon: None,
                    branch: None,
                    label: (*label).into(),
                    keys: "".into(),
                    current: false,
                },
                enabled: true,
                keep_open: false,
                run: Rc::new(|_, _, _| {}),
            })
        };
        labels.iter().map(stop).collect()
    }

    const TOP: Option<f32> = Some(200.);

    #[test]
    fn a_row_added_above_moves_the_sheet_and_not_the_highlighted_row() {
        let mut steady = Steady::default();
        let mut at = Some(1);
        steady.place(&rows(&["Open", "Copy", "Properties"]), &mut at, 0., TOP);
        let more = rows(&["Open", "Mount ISO", "Extract", "Copy", "Properties"]);
        let top = steady.place(&more, &mut at, 0., TOP);
        assert_eq!(at, Some(3), "Enter still runs Copy");
        assert_eq!(top, Some(200. - 2. * ITEM_H));
        // Nothing moves again until the rows change again.
        assert_eq!(steady.place(&more, &mut at, 0., top), None);
    }

    #[test]
    fn a_row_added_below_leaves_the_sheet_alone() {
        let mut steady = Steady::default();
        let mut at = Some(0);
        steady.place(&rows(&["Open", "Copy"]), &mut at, 0., TOP);
        let more = rows(&["Open", "Extract", "Copy"]);
        assert_eq!(steady.place(&more, &mut at, 0., TOP), None);
        assert_eq!(at, Some(0));
    }

    #[test]
    fn a_resting_pointer_holds_its_row_without_a_highlight() {
        let mut steady = Steady::default();
        let mut at = None;
        steady.place(&rows(&["Open", "Copy"]), &mut at, 0., TOP);
        let over_copy = 200. + PAD + 1.5 * ITEM_H;
        let more = rows(&["Extract", "Open", "Copy"]);
        let top = steady.place(&more, &mut at, over_copy, TOP);
        assert_eq!((at, top), (None, Some(200. - ITEM_H)));
        // At the corner, as most menus open, no row is under the pointer.
        let mut steady = Steady::default();
        steady.place(&rows(&["Open", "Copy"]), &mut at, 0., TOP);
        assert_eq!(steady.place(&more, &mut at, 200., TOP), None);
    }

    #[test]
    fn a_renamed_row_keeps_the_highlight_and_a_removed_one_loses_it() {
        let mut steady = Steady::default();
        let mut at = Some(0);
        steady.place(&rows(&["Move to Trash", "Rotate"]), &mut at, 0., TOP);
        let shifted = rows(&["Delete permanently", "Rotate"]);
        assert_eq!(steady.place(&shifted, &mut at, 0., TOP), None);
        assert_eq!(at, Some(0));
        at = Some(1);
        steady.place(&rows(&["Delete permanently"]), &mut at, 0., TOP);
        assert_eq!(at, None);
    }
}
