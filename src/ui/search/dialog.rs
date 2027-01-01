//! The Find Files dialog. It edits a `Criteria` and runs it in the active
//! pane, optionally saving it under a name for the sidebar. Enter in a text
//! box searches, and saves too once Save as has a new name. On Tags, Left
//! and Right move between tags and Space toggles one.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FocusHandle, KeyDownEvent, Window};

use super::super::browser::Browser;
use super::super::text_field::TextField;
use super::super::widgets::controls as ui;
use super::super::widgets::dialog::{self, cycle, text_box, Modal, Sheet, TextBox};
use crate::browse::search::{Criteria, Kind, SavedSearch, Scope, CONTENT_KIB};
use crate::browse::settings::Tag;
use crate::browse::{format, places};

/// The dialog's text boxes, in display order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    Name,
    Glob,
    MinSize,
    MaxSize,
    Since,
    Through,
    Content,
    Label,
}

const TEXTS: usize = Text::Label as usize + 1;

impl Text {
    fn placeholder(self) -> &'static str {
        match self {
            Text::Name => "Part of the name",
            Text::Glob => "*.pdf or IMG_????.jpg",
            Text::MinSize => "Min, e.g. 1 MB",
            Text::MaxSize => "Max, e.g. 2 GB",
            Text::Since => "From YYYY-MM-DD",
            Text::Through => "To YYYY-MM-DD",
            Text::Content => "Text inside the file",
            Text::Label => "Name it to keep it in places",
        }
    }
}

pub(in crate::ui) struct Dialog {
    replacing: Option<String>,
    rename_only: bool,
    fields: [TextField; TEXTS],
    /// The saved name of the search the dialog opened on, or empty.
    known: String,
    scope: Scope,
    kind: Kind,
    tags: BTreeSet<Tag>,
    /// The folder the search starts from, unless it covers all of Home.
    dir: PathBuf,
    /// The row of tags, which Left and Right stay in.
    tag_row: FocusHandle,
    error: Option<&'static str>,
    modal: Modal,
}

impl Dialog {
    pub(super) fn is_open(&self) -> bool {
        self.modal.is_open()
    }

    fn criteria(&self) -> Criteria {
        let text = |text: Text| self.fields[text as usize].text().to_owned();
        Criteria {
            name: text(Text::Name),
            glob: text(Text::Glob),
            scope: self.scope,
            kind: self.kind,
            tags: self.tags.clone(),
            min_size: text(Text::MinSize),
            max_size: text(Text::MaxSize),
            since: text(Text::Since),
            through: text(Text::Through),
            content: text(Text::Content),
        }
    }

    fn label(&self) -> &str {
        self.fields[Text::Label as usize].text().trim()
    }
}

impl dialog::Dialog for Dialog {
    const NAME: &'static str = "SearchDialog";
    const WIDTH: f32 = dialog::WIDE;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.searches.dialog.as_mut().map(|d| &mut d.modal)
    }

    /// Renaming shows only the name, as the first box.
    fn text(b: &mut Browser, ix: usize) -> Option<&mut TextField> {
        let d = b.searches.dialog.as_mut()?;
        d.fields.get_mut(if d.rename_only {
            Text::Label as usize
        } else {
            ix
        })
    }

    fn edited(b: &mut Browser, _: usize, _: &mut Context<Browser>) {
        if let Some(d) = &mut b.searches.dialog {
            d.error = None;
        }
    }

    fn submit(b: &mut Browser, window: &mut Window, cx: &mut Context<Browser>) {
        if let Some(d) = &b.searches.dialog {
            let save = enter_saves(d.replacing.is_some(), d.label(), &d.known);
            b.submit_search(save, window, cx);
        }
    }

    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_search_dialog(cx);
    }
}

/// Whether Enter saves the search as well as running it: always while
/// editing a saved one, otherwise once it has a new name.
fn enter_saves(editing: bool, label: &str, known: &str) -> bool {
    editing || (!label.is_empty() && label != known)
}

/// Whether saving `new` would replace another saved search. `editing` is
/// the name of the one being edited.
fn name_taken(saved: &[SavedSearch], editing: Option<&str>, new: &SavedSearch) -> bool {
    editing != Some(new.label.as_str()) && saved.iter().any(|s| s.label == new.label && s != new)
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
        let mut modal = Modal::open(previous, &fallback, window, cx);
        modal.focus_first();
        let mut fields = text.map(|s| TextField::at_end(s.clone()));
        fields[if rename_only { Text::Label } else { Text::Name } as usize].select_all();
        self.searches.dialog = Some(Dialog {
            replacing,
            rename_only,
            fields,
            known: label,
            scope: criteria.scope,
            kind: criteria.kind,
            tags: criteria.tags,
            dir,
            tag_row: cx.focus_handle(),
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
            let search = SavedSearch {
                label: dialog.label().to_owned(),
                dir: dir.clone(),
                criteria: criteria.clone(),
            };
            let editing = dialog.replacing.clone();
            if name_taken(self.saved.settings.searches(), editing.as_deref(), &search) {
                dialog.error = Some("A saved search already has that name.");
                return cx.notify();
            }
            let old = editing.unwrap_or_else(|| search.label.clone());
            self.saved.settings.save_search(&old, search);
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

    fn toggle_search_tag(&mut self, tag: Tag, cx: &mut Context<Self>) {
        self.change_search(
            |d| {
                if !d.tags.remove(&tag) {
                    d.tags.insert(tag);
                }
            },
            cx,
        );
    }

    fn change_search(&mut self, change: impl FnOnce(&mut Dialog), cx: &mut Context<Self>) {
        if let Some(d) = &mut self.searches.dialog {
            change(d);
            d.error = None;
            cx.notify();
        }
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
        let cancel = ui::button("search-cancel", "Cancel", false, true, t)
            .on_click(cx.listener(|this, _, _, cx| this.close_search_dialog(cx)));
        let mut sheet = if dialog.rename_only {
            let name = self.search_box(Text::Label, 0, window, cx);
            let rename = ui::button("search-save", "Rename", true, true, t)
                .on_click(cx.listener(|this, _, w, cx| this.submit_search(true, w, cx)));
            Sheet::new(dialog::title("Rename saved search", t))
                .row(ui::row("Name", name, t))
                .buttons([cancel, rename])
        } else {
            let place = match dialog.scope {
                Scope::Home => "Home".to_owned(),
                Scope::Folder | Scope::Subfolders => {
                    places::folder_label(&dialog.dir, &self.roots())
                }
            };
            let named = !dialog.label().is_empty();
            let save = ui::button("search-save", "Save and search", false, named, t)
                .why("Name the search under Save as first", t)
                .when(named, |d| {
                    d.on_click(cx.listener(|this, _, w, cx| this.submit_search(true, w, cx)))
                });
            let run = ui::button("search-run", "Search", true, true, t)
                .on_click(cx.listener(|this, _, w, cx| this.submit_search(false, w, cx)));
            Sheet::new(dialog::title(format!("Find in {place}"), t))
                .rows(self.search_rows(dialog, window, cx))
                .buttons([cancel, save, run])
        };
        if let Some(error) = dialog.error {
            sheet = sheet.status(error, true, t);
        }
        Some(sheet.show::<Dialog>(&dialog.modal, p, window, cx, t))
    }

    fn search_rows(
        &self,
        dialog: &Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Div> {
        let t = &self.theme;
        let scope = ui::segments(
            "search-scope",
            Scope::ALL.map(|scope| (scope, scope.label())),
            dialog.scope,
            cx.listener(|this, scope: &Scope, _, cx| {
                let scope = *scope;
                this.change_search(|d| d.scope = scope, cx);
            }),
            t,
        );
        let kind = ui::segments(
            "search-kind",
            Kind::ALL.map(|kind| (kind, kind.label())),
            dialog.kind,
            cx.listener(|this, kind: &Kind, _, cx| {
                let kind = *kind;
                this.change_search(|d| d.kind = kind, cx);
            }),
            t,
        );
        let tags = Tag::ALL.map(|tag| {
            let dot = div().size(px(9.)).rounded_full().bg(rgb(tag.color()));
            let on = dialog.tags.contains(&tag);
            ui::toggle(("search-tag", tag as usize), tag.name(), dot, on, t)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_search_tag(tag, cx)))
        });
        let tags = div()
            .track_focus(&dialog.tag_row)
            .flex()
            .flex_wrap()
            .gap(px(2.))
            // The first dot lines up with the other controls' text.
            .ml(px(2.))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let back = match e.keystroke.key.as_str() {
                    "left" => true,
                    "right" => false,
                    _ => return,
                };
                if let Some(d) = &this.searches.dialog {
                    cycle(&d.tag_row, back, window, cx);
                    cx.stop_propagation();
                }
            }))
            .children(tags);
        let limit = format::size(CONTENT_KIB * 1024);
        let content = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.search_text(Text::Content, window, cx))
            .child(ui::note(
                format!("Reads the first {limit} of each text file."),
                t,
            ));
        vec![
            ui::row("Name", self.search_text(Text::Name, window, cx), t),
            ui::row("Pattern", self.search_text(Text::Glob, window, cx), t),
            ui::row("Look in", div().flex().child(scope), t),
            ui::row("Kind", div().flex().child(kind), t),
            ui::row(
                "Size",
                self.search_range(Text::MinSize, Text::MaxSize, window, cx),
                t,
            ),
            ui::row(
                "Modified",
                self.search_range(Text::Since, Text::Through, window, cx),
                t,
            ),
            ui::row("Tags", tags, t),
            ui::row("Contains", content, t),
            ui::row("Save as", self.search_text(Text::Label, window, cx), t),
        ]
    }

    /// Two boxes for the ends of a range.
    fn search_range(
        &self,
        from: Text,
        to: Text,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.search_text(from, window, cx).flex_1())
            .child(div().text_color(self.theme.fg2).child("to"))
            .child(self.search_text(to, window, cx).flex_1())
    }

    fn search_text(
        &self,
        text: Text,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        self.search_box(text, text as usize, window, cx)
    }

    /// The box for `text`, as text box `ix` of the dialog.
    fn search_box(
        &self,
        text: Text,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let d = self
            .searches
            .dialog
            .as_ref()
            .expect("search dialog is open");
        let look = TextBox {
            placeholder: text.placeholder(),
            ..TextBox::default()
        };
        let field = &d.fields[text as usize];
        text_box::<Dialog>(ix, field, look, &d.modal, window, cx, &self.theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(label: &str, name: &str) -> SavedSearch {
        SavedSearch {
            label: label.into(),
            dir: "/home/u".into(),
            criteria: Criteria {
                name: name.into(),
                ..Criteria::default()
            },
        }
    }

    #[test]
    fn a_new_search_never_replaces_one_with_its_name() {
        let saved = [search("Invoices", "invoice"), search("Photos", "img")];
        assert!(name_taken(&saved, None, &search("Invoices", "receipt")));
        assert!(!name_taken(&saved, None, &search("Invoices", "invoice")));
        assert!(!name_taken(&saved, None, &search("Receipts", "receipt")));
        // Editing one may keep its name, but not take another's.
        let edit = Some("Invoices");
        assert!(!name_taken(&saved, edit, &search("Invoices", "receipt")));
        assert!(name_taken(&saved, edit, &search("Photos", "invoice")));
    }

    #[test]
    fn enter_saves_once_the_search_has_a_new_name() {
        assert!(!enter_saves(false, "", ""));
        assert!(enter_saves(false, "Invoices", ""));
        assert!(!enter_saves(false, "Invoices", "Invoices"));
        assert!(enter_saves(true, "Invoices", "Invoices"));
    }
}
