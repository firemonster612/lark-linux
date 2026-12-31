use super::*;

impl Browser {
    pub(super) fn desk_rows(&self, key: u64) -> Vec<Row> {
        let pinned = self.tabs.iter().any(|t| t.key() == key && t.pinned);
        let pin = if pinned { "Unpin desk" } else { "Pin desk" };
        let mut rows = vec![item(g::PIN, pin, "", true, move |b, _, cx| {
            b.toggle_pin(key, cx)
        })];
        if self.shown("menu.new_tab") {
            rows.push(item(
                g::NEW_DESK,
                "New desk",
                "Ctrl+T",
                true,
                |_, window, cx| window.dispatch_action(Box::new(NewTab), cx),
            ));
        }
        add(
            &mut rows,
            self.shown(controls::DUPLICATE_DESK.choice.id),
            [command(controls::DUPLICATE_DESK, true, move |b, w, cx| {
                b.duplicate_desk(key, w, cx)
            })],
        );
        rows.extend([
            Row::Separator,
            item(
                g::CLOSE_TILE,
                "Close desk",
                "",
                !pinned && self.tabs.len() > 1,
                move |b, w, cx| b.close_tab_key(key, w, cx),
            ),
        ]);
        for (right, name) in [
            (false, controls::CLOSE_OTHERS),
            (true, controls::CLOSE_RIGHT),
        ] {
            add(
                &mut rows,
                self.shown(name.choice.id),
                [command(
                    name,
                    !self.other_desks(key, right).is_empty(),
                    move |b, w, cx| {
                        for other in b.other_desks(key, right).into_iter().rev() {
                            b.close_tab_key(other, w, cx);
                        }
                    },
                )],
            );
        }
        rows
    }

    fn duplicate_desk(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.key() == key) else {
            return;
        };
        let first = tab.panes[0].pane.dir.clone();
        let second = tab.panes.get(1).map(|p| p.pane.dir.clone());
        let focus_first = tab.active == 0;
        self.open_tab(first, window, cx);
        if let Some(second) = second {
            self.open_in_other_pane(second, window, cx);
            if focus_first {
                self.focus_other_pane(window, cx);
            }
        }
    }

    fn other_desks(&self, key: u64, right: bool) -> Vec<u64> {
        let Some(at) = self.tabs.iter().position(|tab| tab.key() == key) else {
            return Vec::new();
        };
        self.tabs
            .iter()
            .enumerate()
            .filter(|(index, tab)| !tab.pinned && *index != at && (!right || *index > at))
            .map(|(_, tab)| tab.key())
            .collect()
    }
}
