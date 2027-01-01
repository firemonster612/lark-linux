//! The keyboard in an open menu: moving the highlight and choosing.

use std::ops::Range;

use gpui::{Context, Window};

use super::{stops, Browser, Row, Run};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Step {
    Up,
    Down,
    First,
    Last,
    Next,
    Previous,
}

/// The stops that share a row with `stop`, when it has company there: tiles,
/// tags and choices.
pub(super) fn neighbors(rows: &[Row], stop: usize) -> Option<Range<usize>> {
    let mut start = 0;
    for row in rows {
        let end = start + row.stops().len();
        if (start..end).contains(&stop) {
            return (end - start > 1).then_some(start..end);
        }
        start = end;
    }
    None
}

/// The enabled stop `step` leads to from `at`, around the ends. Up and Down
/// leave a row of several stops and enter one at its first.
fn next_stop(rows: &[Row], at: Option<usize>, step: Step) -> Option<usize> {
    let enabled: Vec<usize> = stops(rows)
        .enumerate()
        .filter(|(_, s)| s.enabled)
        .map(|(i, _)| i)
        .collect();
    let (&first, &last) = (enabled.first()?, enabled.last()?);
    let at = at.filter(|at| enabled.contains(at));
    let row = at.and_then(|at| neighbors(rows, at));
    let after = |at: usize| enabled.iter().copied().find(|&i| i > at).unwrap_or(first);
    let before = |at: usize| enabled.iter().copied().rfind(|&i| i < at).unwrap_or(last);
    let next = match (step, at) {
        (Step::First, _) | (Step::Next | Step::Down, None) => first,
        (Step::Last, _) | (Step::Previous | Step::Up, None) => last,
        (Step::Next, Some(at)) => after(at),
        (Step::Previous, Some(at)) => before(at),
        (Step::Down, Some(at)) => after(row.map_or(at, |row| row.end - 1)),
        (Step::Up, Some(at)) => before(row.map_or(at, |row| row.start)),
    };
    let entered = neighbors(rows, next).filter(|_| matches!(step, Step::Up | Step::Down));
    Some(entered.map_or(next, |row| {
        enabled
            .iter()
            .copied()
            .find(|i| row.contains(i))
            .unwrap_or(next)
    }))
}

impl Browser {
    pub(super) fn menu_stops(&mut self) -> Option<(Vec<Row>, Option<usize>)> {
        let menu = self.menu.as_ref()?;
        let (kind, id) = (menu.kind.clone(), menu.pane_id);
        let rows = self.with_pane(id, |this| this.menu_rows(&kind))?;
        let menu = self.menu.as_mut()?;
        menu.steady
            .follow(&rows, &mut menu.highlight, &mut menu.anchor, &menu.scroll);
        Some((rows, menu.highlight))
    }

    pub(super) fn move_highlight(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some((rows, at)) = self.keyboard_rows() else {
            return;
        };
        let Some(next) = next_stop(&rows, at, step) else {
            return;
        };
        self.highlight_stop(&rows, next);
        cx.notify();
    }

    /// Highlights a stop and scrolls its row into view.
    pub(super) fn highlight_stop(&mut self, rows: &[Row], stop: usize) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        menu.hover_task = None;
        menu.by_keys = true;
        let scroll = if let Some(sub) = &mut menu.submenu {
            sub.highlight = Some(stop);
            &sub.scroll
        } else {
            menu.highlight = Some(stop);
            &menu.scroll
        };
        let mut seen = 0;
        let row = rows.iter().position(|row| {
            seen += row.stops().len();
            seen > stop
        });
        if let Some(row) = row {
            scroll.scroll_to_item(row);
        }
    }

    pub(super) fn choose_highlight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((rows, Some(at))) = self.keyboard_rows() else {
            return;
        };
        let chosen = stops(&rows)
            .nth(at)
            .filter(|s| s.enabled)
            .map(|s| (s.run.clone(), s.keep_open));
        if let Some((run, keep_open)) = chosen {
            self.choose(run, keep_open, window, cx);
        }
    }

    /// Runs a chosen control on the menu's pane.
    pub(super) fn choose(
        &mut self,
        run: Run,
        keep_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.menu.as_ref().map(|m| m.pane_id) else {
            return;
        };
        if !keep_open {
            self.dismiss_menu(window, cx);
        }
        // A command may create a tab or split, so it must run without a
        // temporary pane override that would leave it targeting the old pane.
        self.activate_pane(id, window, cx);
        if self.pane_id == id {
            run(self, window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::super::{Look, Stop};
    use super::*;

    fn stop(label: &'static str, enabled: bool) -> Stop {
        Stop {
            look: Look::Choice { label, on: false },
            enabled,
            keep_open: false,
            run: Rc::new(|_, _, _| {}),
        }
    }

    #[test]
    fn up_and_down_cross_rows_and_left_and_right_cross_what_is_in_them() {
        // 0 to 2 are tiles, 3 is a row, 4 to 6 are tags and 7 is a row.
        let rows = [
            Row::Tiles(vec![
                stop("Cut", false),
                stop("Copy", true),
                stop("Trash", true),
            ]),
            Row::Separator,
            Row::Stop(stop("Open", true)),
            Row::Group(
                "tag",
                "Tags",
                vec![stop("Red", true), stop("Green", true), stop("Blue", true)],
            ),
            Row::Stop(stop("Properties", true)),
        ];
        let go = |at, step| next_stop(&rows, at, step);
        assert_eq!(go(None, Step::Down), Some(1), "the first tile is disabled");
        assert_eq!(go(Some(1), Step::Down), Some(3));
        assert_eq!(go(Some(3), Step::Down), Some(4));
        assert_eq!(go(Some(5), Step::Down), Some(7));
        assert_eq!(go(Some(7), Step::Up), Some(4));
        assert_eq!(go(Some(6), Step::Up), Some(3));
        assert_eq!(go(Some(3), Step::Up), Some(1));
        assert_eq!(go(Some(1), Step::Up), Some(7));
        assert_eq!(go(Some(7), Step::Down), Some(1));
        assert_eq!(go(Some(4), Step::Next), Some(5));
        assert_eq!(go(Some(3), Step::Last), Some(7));
        assert_eq!(neighbors(&rows, 5), Some(4..7));
        assert_eq!(neighbors(&rows, 3), None);
    }
}
