//! Moving between folders and reading them: history, Up, reloads and the
//! Miller column chain.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, UniformListScrollHandle};

use super::{Browser, Column, PendingScroll};
use crate::browse::listing::{count_children, read_listing, Listing};
use crate::browse::pane::{visible_order, Pane, Pick};
use crate::browse::view::View;
use crate::browse::{places, tags};
use crate::ui::actions::{trash_spot, TrashSpot};
use crate::ui::preview::SETTLE;

impl Browser {
    /// False at a remote root and at the top of a Trash, whose parent is
    /// Trash's own storage rather than a place.
    pub(in crate::ui) fn can_go_up(&self) -> bool {
        self.pane.can_go_up()
            && trash_spot(&self.pane.dir) != TrashSpot::Top
            && !self.remote_roots().any(|r| r.path == self.pane.dir)
    }

    /// Ancestor folders shown as Miller columns left of the pane's folder.
    pub(in crate::ui) fn column_chain(&self) -> Vec<PathBuf> {
        let mut crumbs = places::crumbs(&self.pane.dir, &self.roots());
        crumbs.pop();
        crumbs.into_iter().map(|c| c.path).collect()
    }

    pub(in crate::ui) fn navigate(&mut self, dir: PathBuf, pick: Pick, cx: &mut Context<Self>) {
        if self.view() == View::Columns {
            self.keep_column_scroll();
        }
        if self.view() == View::Columns && !self.saved.settings.has_view(&dir) {
            self.saved.settings.set_view(&dir, View::Columns);
            self.save_settings(cx);
        }
        let backward = self.pane.dir.starts_with(&dir);
        self.visit(
            backward,
            |pane, top| {
                pane.navigate(dir, pick, top);
            },
            cx,
        );
    }

    /// Keep a visual copy of the old viewport before Pane clears its listing.
    fn visit(
        &mut self,
        backward: bool,
        change: impl FnOnce(&mut Pane, usize),
        cx: &mut Context<Self>,
    ) {
        let top = self.scroll_top();
        let snapshot = self.snapshot_page();
        let view = &mut **self;
        let previous = view.pane.dir.clone();
        change(&mut view.pane, top);
        if view.pane.dir != previous {
            view.slide
                .navigate(previous, &view.pane.dir, backward, snapshot);
            let (tab, _) = self.current_slot();
            self.tabs[tab].opener = None;
        }
        self.after_begin(cx);
    }

    pub(in crate::ui) fn can_step_back(&self) -> bool {
        self.pane.can_go_back() || (self.can_go_up() && self.pane.dir != self.favorites[0].path)
    }

    pub(in crate::ui) fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.pane.can_go_back() {
            self.visit(
                true,
                |pane, top| {
                    pane.go_back(top);
                },
                cx,
            );
        } else if self.can_step_back() {
            self.go_up(cx);
        }
    }

    pub(in crate::ui) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.pane.can_go_forward() {
            self.visit(
                false,
                |pane, top| {
                    pane.go_forward(top);
                },
                cx,
            );
        }
    }

    pub(in crate::ui) fn go_up(&mut self, cx: &mut Context<Self>) {
        if !self.can_go_up() {
            return;
        }
        if self.view() == View::Columns {
            self.keep_column_scroll();
        }
        self.visit(
            true,
            |pane, top| {
                pane.go_up(top);
            },
            cx,
        );
    }

    pub(in crate::ui) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_folder(None, cx);
        self.load_places(cx);
    }

    /// Reloads the pane's folder and columns without the places, selecting
    /// `pick`, or else keeping the selection and scroll position. A desk not
    /// shown yet reads its folders then.
    pub(in crate::ui) fn reload_folder(&mut self, pick: Option<Pick>, cx: &mut Context<Self>) {
        if self.unread {
            return;
        }
        match pick {
            Some(pick) => self.pane.reload_selecting(pick, 0),
            None => {
                let top = self.scroll_top();
                self.pane.reload(top)
            }
        };
        self.columns.clear();
        self.after_begin(cx);
    }

    /// Starts reading the pane's folder after a navigation or reload.
    pub(in crate::ui) fn after_begin(&mut self, cx: &mut Context<Self>) {
        self.thumbs.cancel_queued();
        self.watch.renew();
        self.unread = false;
        self.scroll_columns_to_end = true;
        let id = self.pane_id;
        let generation = self.pane.generation();
        let epoch = self.saved.tag_epoch;
        let read = self.scoped_reader();
        cx.spawn(async move |this, cx| {
            let (result, observed) = cx
                .background_executor()
                .spawn(async move {
                    let listing = read();
                    let observed = listing.as_ref().map(tags::observe).unwrap_or_default();
                    (listing, observed)
                })
                .await;
            this.update(cx, |this, cx| {
                this.with_pane(id, |this| {
                    if this.pane.generation() == generation {
                        this.observe_tags(epoch, observed);
                    }
                    if this.loaded(generation, result, cx) {
                        this.count_items(cx);
                    }
                })
            })
            .ok();
        })
        .detach();
        self.sync_columns(cx);
        cx.notify();
    }

    /// Counts the items in the pane's folders that have no count, on a worker,
    /// one count at a time for each folder opened.
    pub(in crate::ui) fn count_items(&mut self, cx: &mut Context<Self>) {
        let Some(listing) = self
            .pane
            .listing
            .clone()
            .filter(|_| self.pane.misses_counts())
        else {
            return;
        };
        let generation = Some(self.pane.generation());
        if std::mem::replace(&mut self.counting, generation) == generation {
            return;
        }
        let mut counts = self.pane.counts.clone();
        let id = self.pane_id;
        self.run(
            move || {
                count_children(&listing.entries, &mut counts);
                (listing, counts)
            },
            move |this, (listing, counts), cx| {
                this.with_pane(id, |this| {
                    this.pane.counts_loaded(&listing, &counts);
                    if this.counting == generation {
                        this.counting = None;
                        let now = this.pane.listing.as_ref();
                        if now.is_some_and(|now| !Arc::ptr_eq(now, &listing)) {
                            this.count_items(cx);
                        }
                    }
                });
                cx.notify();
            },
            cx,
        );
    }

    pub(super) fn loaded(
        &mut self,
        generation: u64,
        result: Result<Listing, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let display = self.display;
        let Some(top) = self.pane.loaded(generation, result, display) else {
            return false;
        };
        self.pending_scroll = Some(if top == 0 && self.pane.lead.is_some() {
            PendingScroll::Lead
        } else {
            PendingScroll::Top(top)
        });
        self.sync_columns(cx);
        cx.notify();
        true
    }

    // ----- Miller columns -----

    /// Loads the folders the columns view needs and drops the rest. The
    /// selected folder waits for the selection to rest, so holding an arrow
    /// key doesn't read every folder it passes.
    pub(in crate::ui) fn sync_columns(&mut self, cx: &mut Context<Self>) {
        if self.view() != View::Columns {
            self.columns.clear();
            return;
        }
        let mut wanted = self.column_chain();
        let ancestors = wanted.len();
        if let Some(lead) = self.single_lead().filter(|e| e.is_dir) {
            wanted.push(lead.path.clone());
        }
        self.columns.retain(|dir, _| wanted.contains(dir));
        self.column_scrolls.retain(|dir, _| wanted.contains(dir));
        for (i, dir) in wanted.iter().enumerate() {
            if self.columns.contains_key(dir) {
                continue;
            }
            let settles = i >= ancestors;
            let highlight = wanted
                .get(i + 1)
                .cloned()
                .or_else(|| Some(self.pane.dir.clone()));
            let id = self.pane_id;
            let epoch = self.saved.tag_epoch;
            let key = dir.clone();
            let dir = dir.clone();
            let read = cx.spawn(async move |this, cx| {
                if settles {
                    cx.background_executor().timer(SETTLE).await;
                }
                let path = dir.clone();
                let (result, observed) = cx
                    .background_executor()
                    .spawn(async move {
                        let result = read_listing(&path);
                        let observed = result.as_ref().map(tags::observe).unwrap_or_default();
                        (result, observed)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.with_pane(id, |this| {
                        this.observe_tags(epoch, observed);
                        this.column_loaded(dir, highlight, result);
                    });
                    cx.notify();
                })
                .ok();
            });
            self.columns.insert(key, Column::Loading { _read: read });
        }
    }

    fn column_loaded(
        &mut self,
        dir: PathBuf,
        highlight: Option<PathBuf>,
        result: Result<Listing, String>,
    ) {
        let column = match result {
            Ok(listing) => {
                let visible = visible_order(&listing.entries, self.display, "");
                self.column_scrolls.entry(dir.clone()).or_insert_with(|| {
                    let handle = UniformListScrollHandle::new();
                    let pos = visible
                        .iter()
                        .position(|&ix| Some(&listing.entries[ix].path) == highlight.as_ref());
                    if let Some(pos) = pos {
                        handle.scroll_to_item(pos, gpui::ScrollStrategy::Center);
                    }
                    handle
                });
                Column::Ready {
                    listing: Arc::new(listing),
                    visible,
                }
            }
            Err(e) => Column::Failed(e),
        };
        self.columns.insert(dir, column);
    }

    pub(in crate::ui) fn refresh_display(&mut self, cx: &mut Context<Self>) {
        let display = self.display;
        self.pane.refresh(display);
        for column in self.columns.values_mut() {
            if let Column::Ready { listing, visible } = column {
                *visible = visible_order(&listing.entries, display, "");
            }
        }
        self.selection_changed(cx);
    }
}
