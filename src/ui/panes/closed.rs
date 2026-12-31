//! Reopen recently closed desks without keeping their viewers or workers alive.

use std::path::PathBuf;

use gpui::{Context, Window};

use super::{Browser, Tab, TabStrip};

const MAX_CLOSED: usize = 20;

/// What reopening a tab restores: where it stood, its panes' folders and its
/// active pane and inspector.
pub(super) struct ClosedTab {
    at: usize,
    dirs: Vec<PathBuf>,
    active: usize,
    inspector: bool,
}

impl ClosedTab {
    pub(super) fn new(at: usize, tab: &Tab, inspector: bool) -> Self {
        ClosedTab {
            at,
            dirs: tab.panes.iter().map(|p| p.pane.dir.clone()).collect(),
            active: tab.active,
            inspector,
        }
    }
}

impl TabStrip {
    pub(super) fn remember(&mut self, closed: ClosedTab) {
        if self.closed.len() == MAX_CLOSED {
            self.closed.remove(0);
        }
        self.closed.push(closed);
    }
}

impl Browser {
    /// Ctrl+Shift+T: reopens the last closed tab where it stood, with its
    /// split, active pane and inspector.
    pub(super) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closed) = self.tab_strip.closed.pop() else {
            return;
        };
        self.tab_strip.thaw();
        let panes: Vec<_> = closed
            .dirs
            .into_iter()
            .map(|dir| self.new_pane(dir, cx))
            .collect();
        let ids: Vec<_> = panes.iter().map(|p| p.pane_id).collect();
        let mut tab = Tab::with_panes(panes);
        tab.active = closed.active.min(ids.len() - 1);
        self.park_companions(cx);
        // A closed desk was never pinned, so it comes back after the pins.
        self.tab = closed.at.min(self.tabs.len()).max(self.pinned_count());
        self.tabs.insert(self.tab, tab);
        self.preview.inspector = closed.inspector;
        for id in ids {
            self.with_pane(id, |this| this.after_begin(cx));
        }
        self.reveal_tab();
        self.focus_active(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_returns_the_most_recent_and_keeps_a_bounded_history() {
        let mut strip = TabStrip::default();
        for at in 0..MAX_CLOSED + 5 {
            strip.remember(ClosedTab {
                at,
                dirs: vec![PathBuf::from("/")],
                active: 0,
                inspector: false,
            });
        }
        assert_eq!(strip.closed.len(), MAX_CLOSED);
        assert_eq!(strip.closed.pop().map(|c| c.at), Some(MAX_CLOSED + 4));
        assert_eq!(strip.closed[0].at, 5);
    }
}
