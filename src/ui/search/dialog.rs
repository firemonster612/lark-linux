//! The Find Files dialog. It edits a `Criteria` and runs it in the active
//! pane, optionally saving it under a name for the sidebar.
//!
//! It owns the keyboard while open. Tab and Shift+Tab move between rows.
//! Text rows take typing. On Look in and Kind, Left and Right change the
//! choice. On Tags, Left and Right move between tags and Space toggles one.
//! Enter searches, and saves too from the Save as row. Escape closes.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClipboardItem, Context, KeyDownEvent, MouseButton,
    MouseDownEvent, Window,
};

use super::super::browser::Browser;
use super::super::text_field::{FieldKey, TextField};
use super::super::theme::Theme;
use super::super::widgets::controls as ui;
use super::super::widgets::dialog::{self, Modal};
use crate::browse::search::{Criteria, Kind, SavedSearch, Scope, CONTENT_KIB};
use crate::browse::settings::Tag;
use crate::browse::{format, places};

const SHEET_W: f32 = 560.;

/// A row the keyboard can be on, in display order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Name,
    Glob,
    Scope,
    Kind,
    MinSize,
    MaxSize,
    Since,
    Through,
    Tags,
    Content,
    Label,
}

const STOPS: [Stop; 11] = [
    Stop::Name,
    Stop::Glob,
    Stop::Scope,
    Stop::Kind,
    Stop::MinSize,
    Stop::MaxSize,
    Stop::Since,
    Stop::Through,
    Stop::Tags,
    Stop::Content,
    Stop::Label,
];

type Getter = fn(&mut Browser) -> Option<&mut TextField>;

fn getter<const I: usize>(b: &mut Browser) -> Option<&mut TextField> {
    b.searches.dialog.as_mut().map(|d| &mut d.fields[I])
}

/// `TextField::render` needs a plain function per field.
const GETTERS: [Getter; 8] = [
    getter::<0>,
    getter::<1>,
    getter::<2>,
    getter::<3>,
    getter::<4>,
    getter::<5>,
    getter::<6>,
    getter::<7>,
];

impl Stop {
    /// The index of this row's text field, if it has one.
    fn field(self) -> Option<usize> {
        Some(match self {
            Stop::Name => 0,
            Stop::Glob => 1,
            Stop::MinSize => 2,
            Stop::MaxSize => 3,
            Stop::Since => 4,
            Stop::Through => 5,
            Stop::Content => 6,
            Stop::Label => 7,
            Stop::Scope | Stop::Kind | Stop::Tags => return None,
        })
    }

    fn placeholder(self) -> &'static str {
        match self {
            Stop::Name => "Part of the name",
            Stop::Glob => "*.pdf or IMG_????.jpg",
            Stop::MinSize => "Min, e.g. 1 MB",
            Stop::MaxSize => "Max, e.g. 2 GiB",
            Stop::Since => "From YYYY-MM-DD",
            Stop::Through => "To YYYY-MM-DD",
            Stop::Content => "Text inside the file",
            Stop::Label => "Name it to keep it in places",
            Stop::Scope | Stop::Kind | Stop::Tags => "",
        }
    }
}

pub(in crate::ui) struct Dialog {
    replacing: Option<String>,
    rename_only: bool,
    fields: [TextField; 8],
    scope: Scope,
    kind: Kind,
    tags: BTreeSet<Tag>,
    /// The folder the search starts from, unless it covers all of Home.
    dir: PathBuf,
    active: Stop,
    /// The tag Space toggles while on the Tags row.
    tag_cursor: usize,
    error: Option<&'static str>,
    modal: Modal,
}

impl Dialog {
    pub(super) fn is_open(&self) -> bool {
        self.modal.is_open()
    }

    fn criteria(&self) -> Criteria {
        let text = |stop: Stop| {
            let i = stop.field().expect("text row");
            self.fields[i].text().to_owned()
        };
        Criteria {
            name: text(Stop::Name),
            glob: text(Stop::Glob),
            scope: self.scope,
            kind: self.kind,
            tags: self.tags.clone(),
            min_size: text(Stop::MinSize),
            max_size: text(Stop::MaxSize),
            since: text(Stop::Since),
            through: text(Stop::Through),
            content: text(Stop::Content),
        }
    }

    fn label(&self) -> &str {
        self.fields[7].text().trim()
    }

    fn step(&mut self, by: isize) {
        let at = STOPS.iter().position(|&s| s == self.active).unwrap_or(0);
        let next = (at as isize + by).rem_euclid(STOPS.len() as isize) as usize;
        self.active = STOPS[next];
        if let Some(i) = self.active.field() {
            self.fields[i].select_all();
        }
    }
}

/// The item `by` steps from `current` in `all`, without wrapping.
fn shift<T: Copy + PartialEq>(all: &[T], current: T, by: isize) -> T {
    let at = all.iter().position(|&x| x == current).unwrap_or(0) as isize;
    all[(at + by).clamp(0, all.len() as isize - 1) as usize]
}

impl Browser {
    /// Opens Find Files on the active pane's search, or on its filter text.
    pub(in crate::ui) fn open_search_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self.searches.dialog.as_ref().filter(|d| d.modal.is_open()) {
            return window.focus(&dialog.modal.focus);
        }
        let home = places::home();
        let virtual_dir = self.in_tag_location();
        let criteria = self
            .pane
            .search
            .as_deref()
            .cloned()
            .unwrap_or_else(|| Criteria {
                name: self.pane.filter.clone(),
                scope: if self.pane.home_search.is_some() || virtual_dir {
                    Scope::Home
                } else {
                    Scope::Subfolders
                },
                ..Criteria::default()
            });
        let dir = if virtual_dir {
            home
        } else {
            self.pane.dir.clone()
        };
        let label = self
            .saved
            .settings
            .searches()
            .iter()
            .find(|s| s.criteria == criteria && s.dir == dir)
            .map(|s| s.label.clone())
            .unwrap_or_default();
        self.show_search_dialog(
            SavedSearch {
                dir,
                criteria,
                label,
            },
            None,
            window,
            cx,
        );
    }

    pub(in crate::ui) fn edit_saved_search(
        &mut self,
        label: &str,
        rename: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(search) = self
            .saved
            .settings
            .searches()
            .iter()
            .find(|s| s.label == label)
            .cloned()
        else {
            return;
        };
        self.show_search_dialog(search, Some(rename), window, cx);
    }

    fn show_search_dialog(
        &mut self,
        search: SavedSearch,
        edit: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SavedSearch {
            dir,
            criteria,
            label,
        } = search;
        let rename_only = edit == Some(true);
        let replacing = edit.map(|_| label.clone());
        let text = [
            &criteria.name,
            &criteria.glob,
            &criteria.min_size,
            &criteria.max_size,
            &criteria.since,
            &criteria.through,
            &criteria.content,
            &label,
        ];
        let fallback = self.files_focus.clone();
        let previous = self.searches.dialog.as_mut().map(|d| &mut d.modal);
        let modal = Modal::open(previous, &fallback, window, cx);
        let mut fields = text.map(|s| TextField::at_end(s.clone()));
        fields[if rename_only { 7 } else { 0 }].select_all();
        self.searches.dialog = Some(Dialog {
            replacing,
            rename_only,
            fields,
            scope: criteria.scope,
            kind: criteria.kind,
            tags: criteria.tags,
            dir,
            active: if rename_only { Stop::Label } else { Stop::Name },
            tag_cursor: 0,
            error: None,
            modal,
        });
        cx.notify();
    }

    fn close_search_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.searches.dialog {
            dialog.modal.close();
            cx.notify();
        }
    }

    /// Runs the dialog's search, saving it first when `save` is set.
    fn submit_search(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.searches.dialog.as_mut() else {
            return;
        };
        let criteria = dialog.criteria();
        let checked = criteria.validate().and_then(|()| match dialog.label() {
            "" if save => Err("Enter a name to save this search."),
            _ => Ok(()),
        });
        if let Err(why) = checked {
            dialog.error = Some(why);
            return cx.notify();
        }
        let dir = dialog.dir.clone();
        let rename = dialog.rename_only;
        if save {
            let label = dialog.label().to_owned();
            if let Some(old) = &dialog.replacing {
                if old != &label
                    && self
                        .saved
                        .settings
                        .searches()
                        .iter()
                        .any(|s| s.label == label)
                {
                    dialog.error = Some("A saved search already has that name.");
                    return cx.notify();
                }
                self.saved.settings.remove_search(old);
            }
            self.saved.settings.save_search(SavedSearch {
                label,
                dir: dir.clone(),
                criteria: criteria.clone(),
            });
            self.save_settings(cx);
        }
        if let Some(dialog) = &mut self.searches.dialog {
            dialog.modal.close();
        }
        if !rename {
            self.run_search(dir, criteria, cx);
        }
        window.focus(&self.files_focus);
    }

    fn search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.searches.dialog.as_mut() else {
            return;
        };
        cx.stop_propagation();
        let key = &event.keystroke;
        match key.key.as_str() {
            "tab" => {
                if !dialog.rename_only {
                    dialog.step(if key.modifiers.shift { -1 } else { 1 });
                }
                return cx.notify();
            }
            "escape" => return self.close_search_dialog(cx),
            "enter" => {
                let save = dialog.replacing.is_some()
                    || (dialog.active == Stop::Label && !dialog.label().is_empty());
                return self.submit_search(save, window, cx);
            }
            _ => {}
        }
        if let Some(i) = dialog.active.field() {
            let paste = || cx.read_from_clipboard().and_then(|c| c.text());
            match dialog.fields[i].key(key, paste) {
                FieldKey::Changed => dialog.error = None,
                FieldKey::Copied(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                FieldKey::Submit | FieldKey::Cancel | FieldKey::Ignored => return,
            }
            return cx.notify();
        }
        let by = match key.key.as_str() {
            "left" => -1,
            "right" => 1,
            "space" if dialog.active == Stop::Tags => {
                let tag = Tag::ALL[dialog.tag_cursor];
                if !dialog.tags.remove(&tag) {
                    dialog.tags.insert(tag);
                }
                dialog.error = None;
                return cx.notify();
            }
            _ => return,
        };
        match dialog.active {
            Stop::Scope => dialog.scope = shift(&Scope::ALL, dialog.scope, by),
            Stop::Kind => dialog.kind = shift(&Kind::ALL, dialog.kind, by),
            Stop::Tags => {
                dialog.tag_cursor = shift(&[0, 1, 2, 3, 4, 5], dialog.tag_cursor, by);
            }
            _ => return,
        }
        dialog.error = None;
        cx.notify();
    }

    pub(in crate::ui) fn render_search_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.searches.dialog.as_mut()?.modal.tick(window, cx) else {
            self.searches.dialog = None;
            return None;
        };
        let dialog = self.searches.dialog.as_ref()?;
        let t = &self.theme;
        let focused = dialog.modal.focus.is_focused(window);
        if dialog.rename_only {
            let input = self.search_input(Stop::Label, focused, cx);
            let sheet = div()
                .id("search")
                .key_context("SearchDialog")
                .track_focus(&dialog.modal.focus)
                .flex()
                .flex_col()
                .on_key_down(cx.listener(Self::search_key))
                .child(dialog::title("Rename saved search", t))
                .child(dialog::body(
                    div().id("search-rename-body").child(row("Name", input, t)),
                    None,
                    t,
                ))
                .child(dialog::actions(
                    dialog.error.map(|e| dialog::status(e, true, t)),
                    [
                        ui::button("search-cancel", "Cancel", false, true, t)
                            .on_click(cx.listener(|b, _, _, cx| b.close_search_dialog(cx))),
                        ui::button("search-save", "Rename", true, true, t)
                            .on_click(cx.listener(|b, _, w, cx| b.submit_search(true, w, cx))),
                    ],
                ));
            return Some(dialog::frame(
                &dialog.modal,
                p,
                SHEET_W,
                sheet,
                cx.listener(|b, _, _, cx| b.close_search_dialog(cx)),
                window,
                t,
            ));
        }
        let place = match dialog.scope {
            Scope::Home => "Home".to_owned(),
            Scope::Folder | Scope::Subfolders => places::folder_label(&dialog.dir, &self.roots()),
        };
        let can_save = !dialog.label().is_empty();

        let scopes = Scope::ALL.map(|scope| {
            let on = dialog.scope == scope;
            self.search_choice(("scope", scope as usize), scope.label(), on, cx, move |d| {
                d.scope = scope;
                d.active = Stop::Scope;
            })
        });
        let kinds = Kind::ALL.map(|kind| {
            let on = dialog.kind == kind;
            self.search_choice(("kind", kind as usize), kind.label(), on, cx, move |d| {
                d.kind = kind;
                d.active = Stop::Kind;
            })
        });
        let on_tags = focused && dialog.active == Stop::Tags;
        let tags: Vec<_> = Tag::ALL
            .into_iter()
            .enumerate()
            .map(|(i, tag)| {
                let on = dialog.tags.contains(&tag);
                let cursor = on_tags && dialog.tag_cursor == i;
                ui::segment(("tag", i), tag.name(), on, t)
                    .when(cursor, |d| d.shadow(vec![ui::ring(t)]))
                    .child(div().size(px(9.)).rounded_full().bg(rgb(tag.color())))
                    .flex_row_reverse()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(d) = this.searches.dialog.as_mut() {
                            if !d.tags.remove(&tag) {
                                d.tags.insert(tag);
                            }
                            (d.active, d.tag_cursor, d.error) = (Stop::Tags, i, None);
                            window.focus(&d.modal.focus);
                            cx.notify();
                        }
                    }))
            })
            .collect();

        let track = |stop: Stop| {
            let lit = focused && dialog.active == stop;
            ui::segments(t)
                .flex_shrink()
                .min_w_0()
                .flex_wrap()
                .when(lit, |d| d.shadow(vec![ui::ring(t)]))
        };
        let limit = format::size(CONTENT_KIB * 1024);
        let content_hint = format!("Reads the first {limit} of each text file.");
        let body = div()
            .id("search-fields")
            .gap(px(12.))
            .pt(px(6.))
            .child(row("Name", self.search_input(Stop::Name, focused, cx), t))
            .child(row(
                "Pattern",
                self.search_input(Stop::Glob, focused, cx),
                t,
            ))
            .child(row(
                "Look in",
                div().flex().child(track(Stop::Scope).children(scopes)),
                t,
            ))
            .child(row(
                "Kind",
                div().flex().child(track(Stop::Kind).children(kinds)),
                t,
            ))
            .child(row(
                "Size",
                self.search_pair(Stop::MinSize, Stop::MaxSize, focused, cx),
                t,
            ))
            .child(row(
                "Modified",
                self.search_pair(Stop::Since, Stop::Through, focused, cx),
                t,
            ))
            .child(row(
                "Tags",
                div().flex().flex_wrap().gap(px(4.)).children(tags),
                t,
            ))
            .child(row(
                "Contains",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.search_input(Stop::Content, focused, cx))
                    .child(ui::note(content_hint, t)),
                t,
            ))
            .child(row(
                "Save as",
                self.search_input(Stop::Label, focused, cx),
                t,
            ));

        let sheet = div()
            .id("search")
            .key_context("SearchDialog")
            .track_focus(&dialog.modal.focus)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::search_key))
            .child(dialog::title(format!("Find in {place}"), t))
            .child(dialog::body(body, None, t))
            .child(dialog::actions(
                dialog.error.map(|e| dialog::status(e, true, t)),
                [
                    ui::button("search-cancel", "Cancel", false, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.close_search_dialog(cx))),
                    ui::button("search-save", "Save and search", false, can_save, t).when(
                        can_save,
                        |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.submit_search(true, window, cx)
                            }))
                        },
                    ),
                    ui::button("search-run", "Search", true, true, t).on_click(
                        cx.listener(|this, _, window, cx| this.submit_search(false, window, cx)),
                    ),
                ],
            ));

        Some(dialog::frame(
            &dialog.modal,
            p,
            SHEET_W,
            sheet,
            cx.listener(|this, _, _, cx| this.close_search_dialog(cx)),
            window,
            t,
        ))
    }

    /// One choice in the Look in or Kind row.
    fn search_choice(
        &self,
        id: (&'static str, usize),
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Dialog) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        ui::segment(id, label, on, &self.theme).on_click(cx.listener(move |this, _, window, cx| {
            if let Some(d) = this.searches.dialog.as_mut() {
                pick(d);
                d.error = None;
                window.focus(&d.modal.focus);
                cx.notify();
            }
        }))
    }

    /// Two inputs for the ends of a range.
    fn search_pair(&self, a: Stop, b: Stop, focused: bool, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.search_input(a, focused, cx).flex_1())
            .child(div().text_color(self.theme.fg2).child("to"))
            .child(self.search_input(b, focused, cx).flex_1())
    }

    /// A text row's input. Clicking it makes it the one that takes keys.
    fn search_input(
        &self,
        stop: Stop,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = &self.theme;
        let dialog = self
            .searches
            .dialog
            .as_ref()
            .expect("search dialog is open");
        let i = stop.field().expect("text row");
        let active = focused && dialog.active == stop;
        ui::input(("search-input", i), active, false, t)
            .child(dialog.fields[i].render(t, active, stop.placeholder(), cx, GETTERS[i]))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let Some(d) = this.searches.dialog.as_mut() else {
                        return;
                    };
                    d.active = stop;
                    let (x, shift) = (event.position.x, event.modifiers.shift);
                    d.fields[i].mouse_down(x, event.click_count, shift);
                    window.focus(&d.modal.focus);
                    cx.notify();
                }),
            )
    }
}

/// A labeled row of the dialog.
fn row(label: &'static str, control: impl IntoElement, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .gap(px(16.))
        .child(
            div()
                .flex_none()
                .w(px(76.))
                .pt(px(6.))
                .text_size(px(13.))
                .text_color(t.fg2)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
}
