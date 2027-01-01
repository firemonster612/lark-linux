//! Searching from a pane: the reader behind the one field's search of Home
//! and advanced searches, the bar above a searching pane, and saved
//! searches in the sidebar. The Find Files dialog lives in `dialog`.
//!
//! Scans run on a worker through `Criteria::scan`. Each holds only a weak
//! reference to the pane's search, so navigating, reloading or starting
//! another search stops it.

mod dialog;

use std::any::Any;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use gpui::{div, prelude::*, px, AnyElement, Context, ElementId, KeyDownEvent};

use super::browser::Browser;
use super::theme;
use super::widgets::{controls::ring, line_icon, tip};
use crate::browse::listing::Listing;
use crate::browse::pane::Pick;
use crate::browse::places;
use crate::browse::search::{Criteria, SavedSearch, Scope};

/// The Find Files dialog while it is open.
#[derive(Default)]
pub(super) struct Searches {
    dialog: Option<dialog::Dialog>,
}

impl Searches {
    pub fn is_open(&self) -> bool {
        self.dialog.as_ref().is_some_and(|d| d.is_open())
    }
}

impl Browser {
    /// Reads the pane's folder, or runs its search. Call it on the UI thread
    /// and run the returned closure on a worker.
    pub(super) fn scoped_reader(&mut self) -> impl FnOnce() -> Result<Listing, String> + Send {
        let local = self.listing_reader();
        let hidden = self.display.listing.show_hidden;
        let home = places::home();
        let scan = match (self.pane.search.clone(), self.pane.home_search.clone()) {
            (Some(criteria), _) => {
                let token: Weak<Criteria> = Arc::downgrade(&criteria);
                let token: Weak<dyn Any + Send + Sync> = token;
                Some((
                    Criteria::clone(&criteria),
                    criteria.root(&self.pane.dir, &home),
                    (!criteria.tags.is_empty()).then(|| self.saved.settings.saved_part()),
                    token,
                ))
            }
            (None, Some(owner)) => {
                let token: Weak<()> = Arc::downgrade(&owner);
                let token: Weak<dyn Any + Send + Sync> = token;
                Some((Criteria::named(&self.pane.filter), home, None, token))
            }
            (None, None) => None,
        };
        move || match scan {
            None => local(),
            Some((criteria, root, settings, token)) => {
                criteria.scan(&root, hidden, settings.as_ref(), || {
                    token.strong_count() == 0
                })
            }
        }
    }

    /// Lists matches for `criteria` from `dir` in the active pane. Back
    /// returns to the folder.
    pub(super) fn run_search(&mut self, dir: PathBuf, criteria: Criteria, cx: &mut Context<Self>) {
        if self.pane.search.is_none() || self.pane.dir != dir {
            let top = self.scroll_top();
            self.pane.navigate(dir, Pick::Nothing, top);
        }
        self.pane.start_search(criteria);
        self.after_begin(cx);
    }

    pub(super) fn end_search(&mut self, cx: &mut Context<Self>) {
        self.pane.end_search();
        self.after_begin(cx);
    }

    pub(super) fn remove_saved_search(&mut self, label: &str, cx: &mut Context<Self>) {
        if self.saved.settings.remove_search(label) {
            self.save_settings(cx);
            cx.notify();
        }
    }

    /// The bar above a pane that is searching: what it matches and where.
    pub(super) fn render_scope(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        let bar = || {
            div()
                .id("scope")
                .flex()
                .flex_none()
                .h(px(40.))
                .items_center()
                .px(px(12.))
                .gap(px(4.))
                .text_size(px(12.))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let text = |content: String| {
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .whitespace_nowrap()
                .overflow_hidden()
                .child(content)
        };

        if let Some(criteria) = &self.pane.search {
            let place = places::folder_label(&self.pane.dir, &self.roots());
            let scope = match criteria.scope {
                Scope::Folder => format!("in {place}"),
                Scope::Subfolders => format!("in {place} and subfolders"),
                Scope::Home => "in all of Home".into(),
            };
            let summary = match criteria.summary() {
                s if s.is_empty() => scope,
                s => format!("{s} {scope}"),
            };
            return Some(
                bar()
                    .child(line_icon("search", 13., t.fg2))
                    .child(text(summary).ml(px(4.)))
                    .child(
                        chip("search-edit", "Edit…", t)
                            .tooltip(tip("Change filters or save this search", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_search_dialog(window, cx)
                            })),
                    )
                    .child(
                        chip("search-done", "Done", t)
                            .tooltip(tip("Show the folder again", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.end_search(cx);
                                window.focus(&this.files_focus);
                            })),
                    )
                    .into_any_element(),
            );
        }

        // The one field's search: the text, in all of Home.
        if self.pane.filter.is_empty() || self.pane.home_search.is_none() {
            return None;
        }
        Some(
            bar()
                .child(line_icon("search", 13., t.fg2))
                .child(
                    text(format!(
                        "\u{201c}{}\u{201d} in all of Home",
                        self.pane.filter
                    ))
                    .ml(px(4.)),
                )
                .child(
                    chip("search-more", "More filters", t)
                        .tooltip(tip("Search by type, size, date, tags or contents", t))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_search_dialog(window, cx)),
                        ),
                )
                .child(
                    chip("search-done", "Done", t)
                        .tooltip(tip("Show the folder again", t))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_filter(String::new(), cx);
                            window.focus(&this.files_focus);
                        })),
                )
                .into_any_element(),
        )
    }

    /// Saved searches as places. Clicking runs the search in the active
    /// pane. Delete, or the button that appears on hover, removes it.
    pub(super) fn render_saved_searches(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let saved = self.saved.settings.searches();
        saved
            .iter()
            .enumerate()
            .map(|(i, search)| {
                let on = self.pane.search.as_deref() == Some(&search.criteria)
                    && self.pane.dir == search.dir;
                let group: gpui::SharedString = format!("saved-search-{i}").into();
                let (run, remove, key) =
                    (search.clone(), search.label.clone(), search.label.clone());
                self.place_row(
                    ("saved-search", i).into(),
                    "saved-search",
                    search.label.clone(),
                    on,
                )
                .group(group.clone())
                .on_mouse_down(gpui::MouseButton::Right, {
                    let label = search.label.clone();
                    cx.listener(move |b, event: &gpui::MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        b.open_saved_search_menu(label.clone(), event.position, w, cx);
                    })
                })
                .tooltip(tip(saved_tip(search), t))
                .child(
                    self.row_button(ElementId::from(("saved-search-remove", i)), "close", 12.)
                        .invisible()
                        .group_hover(group, |s| s.visible())
                        .tooltip(tip("Remove Saved Search", t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_saved_search(&remove, cx);
                        })),
                )
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "delete" {
                        cx.stop_propagation();
                        this.remove_saved_search(&key, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let root = run.dir.clone();
                    this.run_search(root, run.criteria.clone(), cx);
                    window.focus(&this.files_focus);
                }))
                .into_any_element()
            })
            .collect()
    }
}

/// A saved search's filters and starting folder.
fn saved_tip(search: &SavedSearch) -> String {
    let from = match search.criteria.scope {
        Scope::Home => "All of Home".to_owned(),
        Scope::Folder | Scope::Subfolders => search.dir.display().to_string(),
    };
    match search.criteria.summary() {
        s if s.is_empty() => from,
        s => format!("{s}\n{from}"),
    }
}

/// A small pill button.
fn chip(
    id: impl Into<ElementId>,
    label: &'static str,
    t: &theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .tab_index(0)
        .flex_none()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(7.))
        .hover(|d| d.bg(t.hover))
        .focus(|d| d.shadow(vec![ring(t)]))
        .child(label)
}
