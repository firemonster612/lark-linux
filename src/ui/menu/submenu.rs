//! One level of fly-outs. The parent keeps keyboard focus and the two
//! sheets have separate scroll positions and highlights.
use super::keys::neighbors;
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
    OpenIn,
    Rotate,
    Actions,
}

/// How far a submenu covers its parent, which ends it at the lit row's edge.
const OVERLAP: f32 = PAD;

pub(super) struct Submenu {
    pub branch: Branch,
    anchor: Anchor,
    pub highlight: Option<usize>,
    pub scroll: ScrollHandle,
    steady: Steady,
    presence: Presence,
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
        menu.by_keys = false;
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
        let mut presence = Presence::hidden_with(QUICK);
        presence.show();
        menu.submenu = branch.map(|branch| Submenu {
            branch,
            presence,
            anchor: Anchor {
                at: Point::default(),
                corner: Corner::TopLeft,
                top: None,
            },
            highlight: keyboard.then_some(0),
            scroll: ScrollHandle::new(),
            steady: Steady::default(),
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
            if let Some(tiles) = neighbors(&rows, at) {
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
        if self.menu.as_ref()?.submenu.is_some() {
            return self.submenu_stops();
        }
        self.menu_stops()
    }

    fn submenu_stops(&mut self) -> Option<(Vec<Row>, Option<usize>)> {
        let rows = self.submenu_rows(self.menu.as_ref()?.submenu.as_ref()?.branch);
        let sub = self.menu.as_mut()?.submenu.as_mut()?;
        sub.steady
            .follow(&rows, &mut sub.highlight, &mut sub.anchor, &sub.scroll);
        Some((rows, sub.highlight))
    }

    pub(super) fn render_submenu(
        &mut self,
        parent: &[Row],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (rows, highlight) = self.submenu_stops()?;
        let sub = self.menu.as_mut()?.submenu.as_mut()?;
        let p = sub.presence.tick(window, cx).unwrap_or(1.);
        let menu = self.menu.as_ref()?;
        let sub = menu.submenu.as_ref()?;
        let index = parent
            .iter()
            .position(|row| matches!(row, Row::Stop(stop) if stop.branch() == Some(sub.branch)))?;
        if rows.is_empty() {
            return None;
        }
        let bounds = menu.scroll.bounds();
        // `bounds` is a frame old, before late rows moved the sheet.
        let sheet_top = menu
            .anchor
            .top
            .map_or(bounds.top(), |top| px(top.max(MARGIN)));
        let top =
            sheet_top + menu.scroll.offset().y + px(parent[..index].iter().map(Row::height).sum());
        let viewport = window.viewport_size();
        let h = rows.iter().map(Row::height).sum::<f32>() + 2. * PAD;
        let y = top.clamp(
            px(MARGIN),
            (viewport.height - px(h + MARGIN)).max(px(MARGIN)),
        );
        let w = sheet::width(&rows, window);
        let right = bounds.right() - px(OVERLAP);
        let (x, corner) = if right + px(w + MARGIN) <= viewport.width {
            (right, Corner::TopLeft)
        } else {
            let left = (bounds.left() + px(OVERLAP)).max(px(w + MARGIN));
            (left, Corner::TopRight)
        };
        let list = self.menu_rows_view(&rows, highlight, Level::Child, &sub.scroll, cx);
        let anchor = Anchor {
            at: point(x, y),
            corner,
            ..sub.anchor
        };
        let sheet = self.menu_sheet(list, &rows, anchor, p, window).occlude();
        Some(div().id("submenu").absolute().size_full().child(sheet))
    }
}
