//! Keyboard travel between the window's visible regions.
use std::collections::HashMap;

use gpui::{actions, prelude::*, App, Context, Div, FocusHandle, KeyUpEvent, Stateful, Window};

use super::browser::Browser;
use super::panes::{PaneId, Tab};
use crate::browse::view::View;

actions!(
    lark,
    [NextRegion, PreviousRegion, NextControl, PreviousControl]
);

struct PaneRegions {
    trail: FocusHandle,
    sort: FocusHandle,
}

pub(super) struct Regions {
    pub(super) feedback: FocusHandle,
    pub(super) feedback_action: Option<(u64, bool)>,
    sidebar: FocusHandle,
    inspector: FocusHandle,
    sidebar_visible: bool,
    panes: HashMap<PaneId, PaneRegions>,
    /// Enter did its work going down, so nothing may click when it comes up.
    enter_done: bool,
}

impl Regions {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            feedback: cx.focus_handle(),
            feedback_action: None,
            sidebar: cx.focus_handle(),
            inspector: cx.focus_handle(),
            sidebar_visible: true,
            panes: HashMap::new(),
            enter_done: false,
        }
    }

    /// Keeps the held Enter from clicking what has the keyboard when it
    /// comes up. A dialog that closes on Enter calls this.
    pub(super) fn skip_enter_release(&mut self) {
        self.enter_done = true;
    }

    pub(super) fn sync(&mut self, tab: &Tab, sidebar_visible: bool, cx: &App) {
        self.sidebar_visible = sidebar_visible;
        self.panes
            .retain(|id, _| tab.panes.iter().any(|pane| pane.pane_id == *id));
        for pane in &tab.panes {
            self.panes
                .entry(pane.pane_id)
                .or_insert_with(|| PaneRegions {
                    trail: cx.focus_handle().tab_stop(true),
                    sort: cx.focus_handle().tab_stop(true),
                });
        }
    }

    pub(super) fn sidebar(&self) -> FocusHandle {
        self.sidebar.clone()
    }
    pub(super) fn inspector(&self) -> FocusHandle {
        self.inspector.clone()
    }
    pub(super) fn trail(&self, id: PaneId) -> FocusHandle {
        self.panes[&id].trail.clone()
    }
    pub(super) fn sort(&self, id: PaneId) -> FocusHandle {
        self.panes[&id].sort.clone()
    }
}

impl Browser {
    pub(super) fn on_region_actions(
        &self,
        root: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        root.on_action(
            cx.listener(|this, _: &NextRegion, window, cx| this.cycle_region(false, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &PreviousRegion, window, cx| this.cycle_region(true, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &NextControl, window, cx| this.tab_control(false, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &PreviousControl, window, cx| this.tab_control(true, window, cx)),
        )
        .capture_key_up(cx.listener(|this, e: &KeyUpEvent, _, cx| {
            if e.keystroke.key == "enter" && std::mem::take(&mut this.regions.enter_done) {
                cx.stop_propagation();
            }
        }))
    }

    fn tab_control(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split() && self.saved.settings.tab_panes && self.files_focus.is_focused(window) {
            self.focus_other_pane(window, cx);
            return;
        }
        if reverse {
            window.focus_prev();
        } else {
            window.focus_next();
        }
        // A tab stop inside the other pane must redirect subsequent commands to it.
        if let Some(focus) = window.focused(cx) {
            for pane in &self.tabs[self.tab].panes {
                let id = pane.pane_id;
                if pane.files_focus.contains_focused(window, cx)
                    || self.regions.trail(id).contains_focused(window, cx)
                {
                    self.activate_pane(id, window, cx);
                    window.focus(&focus);
                    break;
                }
            }
        }
        cx.notify();
    }

    fn cycle_region(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let r = &self.regions;
        let mut order = vec![];
        if self.feedback_action().is_some() {
            order.push((None, r.feedback.clone()));
        }
        if r.sidebar_visible {
            order.push((None, r.sidebar()));
        }
        for pane in &self.tabs[self.tab].panes {
            let id = pane.pane_id;
            order.push((Some(id), r.trail(id)));
            if self.saved.settings.view(&pane.pane.dir) == View::List
                && !pane.pane.visible.is_empty()
            {
                order.push((Some(id), r.sort(id)));
            }
            order.push((Some(id), pane.files_focus.clone()));
        }
        if self.preview.inspector {
            order.push((None, r.inspector()));
        }
        // The sort header is nested in Files. Prefer the actual focus target.
        let current = order
            .iter()
            .position(|(_, h)| h.is_focused(window))
            .or_else(|| {
                order
                    .iter()
                    .position(|(_, h)| h.contains_focused(window, cx))
            });
        let n = order.len();
        let next = match current {
            Some(i) if reverse => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if reverse => n - 1,
            None => 0,
        };
        let (pane, handle) = &order[next];
        if let Some(id) = pane {
            self.activate_pane(*id, window, cx);
        }
        window.focus(handle);
        if handle == &self.regions.feedback {
            window.focus_next();
            if !handle.contains_focused(window, cx) {
                window.focus(handle);
            }
        }
        cx.notify();
    }
}
