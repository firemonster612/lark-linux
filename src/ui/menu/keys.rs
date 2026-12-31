//! The keyboard in an open menu: moving the highlight and choosing.

use gpui::{Context, Window};

use super::{stops, tile_range, Browser, Row, Run};

#[derive(Clone, Copy)]
pub(super) enum Step {
    Up,
    Down,
    First,
    Last,
    Next,
    Previous,
}

impl Browser {
    pub(super) fn menu_stops(&mut self) -> Option<(Vec<Row>, Option<usize>)> {
        let menu = self.menu.as_ref()?;
        let (kind, id, highlight) = (menu.kind.clone(), menu.pane_id, menu.highlight);
        let rows = self.with_pane(id, |this| this.menu_rows(&kind))?;
        Some((rows, highlight))
    }

    pub(super) fn move_highlight(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some((rows, at)) = self.keyboard_rows() else {
            return;
        };
        let enabled: Vec<usize> = stops(&rows)
            .enumerate()
            .filter(|(_, s)| s.enabled)
            .map(|(i, _)| i)
            .collect();
        let (Some(&first), Some(&last)) = (enabled.first(), enabled.last()) else {
            return;
        };
        let vertical = matches!(step, Step::Up | Step::Down);
        let step = match step {
            Step::Up => Step::Previous,
            Step::Down => Step::Next,
            step => step,
        };
        let at = if vertical {
            at.zip(tile_range(&rows))
                .filter(|(at, tiles)| tiles.contains(at))
                .and_then(|(_, tiles)| {
                    if matches!(step, Step::Next) {
                        enabled.iter().rfind(|i| tiles.contains(i))
                    } else {
                        enabled.iter().find(|i| tiles.contains(i))
                    }
                })
                .copied()
                .or(at)
        } else {
            at
        };
        let at_ix = at.and_then(|at| enabled.iter().position(|&i| i == at));
        let next = match (step, at_ix) {
            (Step::First, _) | (Step::Next, None) => first,
            (Step::Last, _) | (Step::Previous, None) => last,
            (Step::Next, Some(i)) => enabled[(i + 1) % enabled.len()],
            (Step::Previous, Some(i)) => enabled[(i + enabled.len() - 1) % enabled.len()],
            (Step::Up | Step::Down, _) => unreachable!(),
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
