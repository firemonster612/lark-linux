//! One level of fly-outs. The parent keeps keyboard focus and the two
//! sheets have separate scroll positions and highlights.
use super::*;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Branch {
    Applications,
    Cloud,
    Devices,
    Templates,
    Wallpaper,
    CopyAs,
    Rotate,
    Actions,
}

pub(super) struct Submenu {
    pub branch: Branch,
    pub highlight: Option<usize>,
    pub scroll: ScrollHandle,
}

impl Stop {
    pub(super) fn branch(&self) -> Option<Branch> {
        match self.look {
            Look::Item { branch, .. } => branch,
            _ => None,
        }
    }
}

impl Browser {
    pub(super) fn hover_menu(
        &mut self,
        ix: usize,
        branch: Option<Branch>,
        level: Level,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        if !hovered {
            if level == Level::Main && menu.highlight == Some(ix) && branch.is_some() {
                menu.hover_task = None;
            }
            return;
        }
        menu.hover_task = None;
        if level == Level::Child {
            if let Some(sub) = &mut menu.submenu {
                sub.highlight = Some(ix);
            }
        } else {
            menu.highlight = Some(ix);
            if menu.submenu.as_ref().map(|s| s.branch) != branch {
                // Crossing another row diagonally on the way to the
                // submenu must not immediately take it away.
                menu.hover_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    this.update(cx, |this, cx| this.set_submenu(branch, false, cx))
                        .ok();
                }));
            }
        }
        cx.notify();
    }

    pub(super) fn set_submenu(
        &mut self,
        branch: Option<Branch>,
        keyboard: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        menu.hover_task = None;
        menu.submenu = branch.map(|branch| Submenu {
            branch,
            highlight: keyboard.then_some(0),
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(super) fn menu_side(&mut self, right: bool, cx: &mut Context<Self>) {
        if let Some(sub) = self.menu.as_ref().and_then(|m| m.submenu.as_ref()) {
            if !right {
                self.set_submenu(None, false, cx);
            } else if sub.highlight.is_none() {
                self.move_highlight(Step::First, cx);
            }
            return;
        }
        if let Some((rows, Some(at))) = self.menu_stops() {
            if let Some(tiles) = tile_range(&rows).filter(|tiles| tiles.contains(&at)) {
                let enabled: Vec<_> = stops(&rows)
                    .enumerate()
                    .filter(|(i, stop)| tiles.contains(i) && stop.enabled)
                    .map(|(i, _)| i)
                    .collect();
                if let Some(i) = enabled.iter().position(|&i| i == at) {
                    let step = if right { 1 } else { enabled.len() - 1 };
                    self.highlight_stop(&rows, enabled[(i + step) % enabled.len()]);
                    cx.notify();
                }
                return;
            }
        }
        if right {
            if let Some((rows, Some(at))) = self.menu_stops() {
                if let Some(branch) = stops(&rows).nth(at).and_then(Stop::branch) {
                    self.set_submenu(Some(branch), true, cx);
                    return;
                }
            }
        }
        self.move_highlight(if right { Step::Next } else { Step::Previous }, cx);
    }

    pub(super) fn keyboard_rows(&mut self) -> Option<(Vec<Row>, Option<usize>)> {
        if let Some(sub) = self.menu.as_ref()?.submenu.as_ref() {
            return Some((self.submenu_rows(sub.branch), sub.highlight));
        }
        self.menu_stops()
    }

    pub(super) fn render_submenu(
        &self,
        parent: &[Row],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.menu.as_ref()?;
        let sub = menu.submenu.as_ref()?;
        let index = parent
            .iter()
            .position(|row| matches!(row, Row::Stop(stop) if stop.branch() == Some(sub.branch)))?;
        let rows = self.submenu_rows(sub.branch);
        if rows.is_empty() {
            return None;
        }
        let bounds = menu.scroll.bounds();
        let top = bounds.top()
            + menu.scroll.offset().y
            + px(parent[..index].iter().map(Row::height).sum());
        let viewport = window.viewport_size();
        let h = rows.iter().map(Row::height).sum::<f32>() + 2. * PAD;
        let y = top.clamp(
            px(MARGIN),
            (viewport.height - px(h + MARGIN)).max(px(MARGIN)),
        );
        let x = if bounds.right() + px(MENU_W + MARGIN) <= viewport.width {
            bounds.right()
        } else {
            (bounds.left() - px(MENU_W)).max(px(MARGIN))
        };
        let list = self.menu_rows_view(&rows, sub.highlight, Level::Child, &sub.scroll, cx);
        let sheet = self
            .menu_sheet(list, &rows, point(x, y), Corner::TopLeft, 1., window)
            .occlude();
        Some(div().id("submenu").absolute().size_full().child(sheet))
    }
}
