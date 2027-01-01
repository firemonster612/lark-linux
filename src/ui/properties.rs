//! The Properties dialog for the selection, or for the folder when nothing
//! is selected: name and icon, facts as label and value rows, and editable
//! permissions. Each permission click applies at once to every item that
//! has its own permissions.

mod model;
pub(super) mod unix;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{div, img, prelude::*, px, AnyElement, Context, SharedString, Window};

use crate::browse::format;
use crate::browse::kind::file_type;
use crate::browse::listing::Entry;

use super::browser::Browser;
use super::theme;
use super::widgets::controls::{self as ui, Check};
use super::widgets::dialog::{self, Dialog, Modal, Sheet};
use crate::assets;
use model::{Agree, Class, ModeChange, Usage, ACCESS, SPECIAL};
use unix::{Item, Kind, Names};

const ART: f32 = 48.;

pub(super) struct Properties {
    pub(super) modal: Modal,
    /// `None` until the worker has read the items.
    items: Option<Vec<Item>>,
    /// The size count. Its pointer also tells a finished worker whether the
    /// modal it started for is still the open one.
    usage: Arc<Usage>,
    /// A permission change is running.
    busy: bool,
    error: Option<String>,
}

impl Drop for Properties {
    fn drop(&mut self) {
        self.usage
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Dialog for Properties {
    const NAME: &'static str = "Properties";
    const WIDTH: f32 = dialog::FORM;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.properties.as_mut().map(|p| &mut p.modal)
    }

    fn submit(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_properties(cx);
    }

    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_properties(cx);
    }
}

impl Properties {
    /// Items whose permissions a click changes. Links have none of their own.
    fn editable(&self) -> Vec<&Item> {
        self.items
            .iter()
            .flatten()
            .filter(|i| i.kind != Kind::Link)
            .collect()
    }

    fn modes(&self) -> Vec<u32> {
        self.editable().iter().map(|i| i.mode).collect()
    }
}

impl Browser {
    /// Opens Properties for the selection, or for the folder when nothing is
    /// selected. Replaces a Properties modal already open.
    pub(super) fn show_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut paths = self.selected_paths();
        if paths.is_empty() {
            paths.push(self.pane.dir.clone());
        }
        self.properties_for(paths, window, cx);
    }

    pub(super) fn properties_for(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = self.files_focus.clone();
        let previous = self.properties.as_mut().map(|p| &mut p.modal);
        let modal = Modal::open(previous, &fallback, window, cx);
        let usage = Arc::new(Usage::default());
        self.properties = Some(Properties {
            modal,
            items: None,
            usage: usage.clone(),
            busy: false,
            error: None,
        });
        cx.notify();
        self.run(
            move || {
                let mut items = Vec::new();
                let mut failed = Vec::new();
                let mut names = Names::default();
                for path in paths {
                    match unix::read_item(&path, &mut names) {
                        Ok(item) => items.push(item),
                        Err(e) => failed.push(failure(&path, &e)),
                    }
                }
                (items, failed)
            },
            move |this, (items, failed), cx| {
                let Some(props) = this.live_properties(&usage) else {
                    return;
                };
                props.error = summarize("read", failed);
                let roots: Vec<PathBuf> = items.iter().map(|i| i.path.clone()).collect();
                props.items = Some(items);
                this.count_usage(roots, usage, cx);
                cx.notify();
            },
            cx,
        );
    }

    fn close_properties(&mut self, cx: &mut Context<Self>) {
        if let Some(props) = &mut self.properties {
            props.modal.close();
            cx.notify();
        }
    }

    /// The open modal, if it is still the one `usage` belongs to.
    fn live_properties(&mut self, usage: &Arc<Usage>) -> Option<&mut Properties> {
        self.properties
            .as_mut()
            .filter(|p| Arc::ptr_eq(&p.usage, usage))
    }

    /// Counts sizes on a thread of its own, since a large tree can take
    /// minutes, and redraws the running totals until it finishes or the
    /// modal closes.
    fn count_usage(&mut self, roots: Vec<PathBuf>, usage: Arc<Usage>, cx: &mut Context<Self>) {
        let worker = usage.clone();
        std::thread::spawn(move || {
            unix::count_usage(&roots, &worker);
            worker.finish();
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let more = this.update(cx, |this, cx| {
                let live = this.live_properties(&usage).is_some();
                if live {
                    cx.notify();
                }
                live && !usage.is_done()
            });
            if !matches!(more, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// Flips `bit` on every editable item, reading each mode fresh on disk.
    fn toggle_permission(&mut self, bit: u32, cx: &mut Context<Self>) {
        let Some(props) = &mut self.properties else {
            return;
        };
        if props.busy {
            return;
        }
        let change = ModeChange::toggle(&props.modes(), bit);
        let targets: Vec<_> = props
            .editable()
            .iter()
            .map(|i| (i.path.clone(), i.id))
            .collect();
        if targets.is_empty() {
            return;
        }
        props.busy = true;
        props.error = None;
        let usage = props.usage.clone();
        let order = self.history_order();
        cx.notify();
        self.run(
            move || {
                targets
                    .into_iter()
                    .map(|(path, id)| {
                        let result = unix::chmod_checked(&path, id, change);
                        let result = result.map_err(|e| failure(&path, &e));
                        (path, result)
                    })
                    .collect::<Vec<_>>()
            },
            move |this, mut results, cx| {
                let changes = results
                    .iter_mut()
                    .filter_map(|(_, result)| {
                        result.as_mut().ok().and_then(|(_, change)| change.take())
                    })
                    .rev()
                    .collect();
                this.record_history(order, changes);
                let Some(props) = this.live_properties(&usage) else {
                    return;
                };
                let mut modes = HashMap::new();
                let mut failed = Vec::new();
                for (path, result) in results {
                    match result {
                        Ok((mode, _)) => {
                            modes.insert(path, mode);
                        }
                        Err(e) => failed.push(e),
                    }
                }
                for item in props.items.iter_mut().flatten() {
                    if let Some(mode) = modes.get(&item.path) {
                        item.mode = *mode;
                    }
                }
                props.busy = false;
                props.error = summarize("change", failed);
                cx.notify();
            },
            cx,
        );
    }

    // ----- Rendering -----

    pub(super) fn render_properties(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.properties.as_mut()?.modal.tick(window, cx) else {
            self.properties = None;
            return None;
        };
        let props = self.properties.as_ref()?;
        let t = &self.theme;

        let items = props.items.as_deref();
        let art = Some(self.properties_art(items));
        let mut sheet = Sheet::new(dialog::title_beside(art, title(items), t));
        sheet = match items {
            None => sheet.row(ui::note("Reading…", t)),
            Some([]) => sheet,
            Some(items) => sheet
                .row(
                    div()
                        .flex()
                        .flex_col()
                        .children(self.facts(items, &props.usage)),
                )
                .row(div().flex_none().h(px(1.)).bg(t.line))
                .row(ui::heading("Permissions"))
                .row(self.permissions(props, cx)),
        };
        if let Some(error) = &props.error {
            sheet = sheet.status(error.clone(), true, t);
        }
        sheet = sheet.buttons([ui::button("properties-done", "Done", true, true, t)
            .on_click(cx.listener(|this, _, _, cx| this.close_properties(cx)))]);
        Some(sheet.show::<Properties>(&props.modal, p, window, cx, t))
    }

    fn properties_art(&self, items: Option<&[Item]>) -> AnyElement {
        match items {
            Some([item]) => {
                let entry = Entry {
                    name: format::file_name(&item.path),
                    path: item.path.clone(),
                    is_dir: item.kind == Kind::Folder || item.link_to_folder,
                    size: item.size,
                    modified: item.modified,
                    broken: false,
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(ART))
                    .child(self.entry_art(&entry, ART))
                    .into_any_element()
            }
            _ => img(assets::file_art(&file_type(""), theme::art_px(ART)))
                .size(px(ART))
                .flex_none()
                .into_any_element(),
        }
    }

    /// Label and value rows, as the details on the glass show them.
    fn facts(&self, items: &[Item], usage: &Usage) -> Vec<AnyElement> {
        let t = &self.theme;
        let mut rows = vec![("Kind", kind_summary(items))];
        let has_folder = items.iter().any(|i| i.kind == Kind::Folder);
        rows.push((
            if has_folder { "Contents" } else { "Size" },
            size_summary(items, usage),
        ));
        match items {
            [item] => {
                if let Some(parent) = item.path.parent() {
                    rows.push(("Location", parent.display().to_string()));
                }
                if let Some(target) = &item.link_target {
                    rows.push(("Points to", target.display().to_string()));
                }
            }
            _ => {
                let location = model::shared(items.iter().map(|i| i.path.parent()))
                    .flatten()
                    .map_or_else(|| "Several folders".into(), |p| p.display().to_string());
                rows.push(("Location", location));
            }
        }
        let owner = model::shared(items.iter().map(|i| i.owner.clone()));
        let group = model::shared(items.iter().map(|i| i.group.clone()));
        rows.push(("Owner", owner.unwrap_or_else(|| "Mixed".into())));
        rows.push(("Group", group.unwrap_or_else(|| "Mixed".into())));
        if let [item] = items {
            for (label, time) in [
                ("Modified", item.modified),
                ("Accessed", item.accessed),
                ("Changed", item.changed),
                ("Created", item.created),
            ] {
                if let Some(time) = time {
                    rows.push((label, format::date_time(time)));
                }
            }
        }
        rows.into_iter()
            .map(|(label, value)| ui::fact(label, value, t).into_any_element())
            .collect()
    }

    /// A table of who may do what, the special bits, and the mode they make.
    fn permissions(&self, props: &Properties, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let editable = props.editable();
        let modes = props.modes();
        let reason = if editable.is_empty() {
            Some("Links have no permissions of their own.")
        } else if !editable.iter().all(|i| unix::may_chmod(i.uid)) {
            Some("Only the owner can change permissions.")
        } else {
            None
        };
        let skips_links = editable.len() < props.items.iter().flatten().count();
        let note = reason.or_else(|| {
            skips_links.then_some("Changes skip links, which have no permissions of their own.")
        });
        let mode = model::shared(modes.iter().copied())
            .or_else(|| model::shared(props.items.iter().flatten().map(|i| i.mode)));
        let access = ACCESS.map(|a| div().text_color(t.fg2).child(a).into_any_element());
        let special =
            SPECIAL.map(|(bit, label)| self.permission_box(bit, Some(label), &modes, reason, cx));
        div()
            .flex()
            .flex_col()
            .child(ui::cells("", access, t))
            .children(Class::ALL.map(|class| {
                let boxes = class
                    .bits()
                    .map(|bit| self.permission_box(bit, None, &modes, reason, cx));
                ui::cells(class.label(), boxes, t)
            }))
            .child(ui::cells("Special", special, t))
            .children(mode.map(|mode| {
                let text = format!("{} ({})", model::octal(mode), model::symbolic(mode));
                ui::fact("Mode", text, t)
            }))
            .children(note.map(|note| ui::note(note, t).pt(px(8.))))
    }

    /// A check box for one permission bit across the editable items: a check
    /// when all have it, a dash when some do. `locked` says why it can't
    /// change.
    fn permission_box(
        &self,
        bit: u32,
        label: Option<&'static str>,
        modes: &[u32],
        locked: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let state = match Agree::of(modes, bit) {
            Agree::All => Check::On,
            Agree::Some => Check::Mixed,
            Agree::None => Check::Off,
        };
        let id = SharedString::from(format!("perm-{bit:o}"));
        let enabled = locked.is_none();
        ui::checkbox(id, state, label.map(SharedString::from), enabled, t)
            .why(locked.unwrap_or_default(), t)
            .when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| this.toggle_permission(bit, cx)))
            })
            .into_any_element()
    }
}

/// The item's name, or how many items there are.
fn title(items: Option<&[Item]>) -> String {
    match items {
        None | Some([]) => "Properties".into(),
        Some([item]) => format::file_name(&item.path),
        Some(items) => format::items(items.len()),
    }
}

fn kind_label(item: &Item) -> String {
    match item.kind {
        Kind::Folder => "Folder".into(),
        Kind::File => file_type(&format::file_name(&item.path)).kind.into(),
        Kind::Link if item.link_to_folder => "Link to folder".into(),
        Kind::Link => "Link".into(),
        Kind::Other(label) => label.into(),
    }
}

/// One item's kind, or counts of files and folders: "3 files, 1 folder".
fn kind_summary(items: &[Item]) -> String {
    if let [item] = items {
        return kind_label(item);
    }
    let folders = items.iter().filter(|i| i.kind == Kind::Folder).count();
    let others = items.len() - folders;
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match (others, folders) {
        (0, f) => plural(f, "folder"),
        (o, 0) => plural(o, "file"),
        (o, f) => format!("{}, {}", plural(o, "file"), plural(f, "folder")),
    }
}

/// "1.2 MB", or for folders "1.2 MB in 40 files and 3 folders", marked while
/// the count runs.
fn size_summary(items: &[Item], usage: &Usage) -> String {
    let bytes = format::size(Usage::get(&usage.bytes));
    let has_folder = items.iter().any(|i| i.kind == Kind::Folder);
    let mut text = if has_folder {
        let files = Usage::get(&usage.files);
        let folders = Usage::get(&usage.folders);
        let file_word = if files == 1 { "file" } else { "files" };
        let folder_word = if folders == 1 { "folder" } else { "folders" };
        format!("{bytes} in {files} {file_word} and {folders} {folder_word}")
    } else {
        bytes
    };
    if !usage.is_done() {
        text.push_str(" (counting…)");
    } else if Usage::get(&usage.skipped) > 0 {
        text.push_str(" (some items couldn't be read)");
    }
    text
}

/// "notes.txt: You don't have permission." without the OS error number.
fn failure(path: &Path, e: &std::io::Error) -> String {
    let reason = match e.kind() {
        std::io::ErrorKind::PermissionDenied => "you don't have permission".into(),
        std::io::ErrorKind::NotFound => "it no longer exists".into(),
        _ => {
            let s = e.to_string();
            s.split(" (os error").next().unwrap_or(&s).to_string()
        }
    };
    format!("{}: {reason}", format::file_name(path))
}

/// "Couldn't read notes.txt: …", or a count with the first failure.
fn summarize(verb: &str, failed: Vec<String>) -> Option<String> {
    match failed.as_slice() {
        [] => None,
        [one] => Some(format!("Couldn't {verb} {one}")),
        [first, rest @ ..] => Some(format!(
            "Couldn't {verb} {} items. {first}, and {} more.",
            failed.len(),
            rest.len()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_item_without_os_codes() {
        let e = std::io::Error::from_raw_os_error(libc::EROFS);
        let text = failure(Path::new("/media/disk/notes.txt"), &e);
        assert!(text.starts_with("notes.txt: "), "{text}");
        assert!(!text.contains("os error"), "{text}");
        assert_eq!(summarize("change", vec![]), None);
        assert_eq!(
            summarize("change", vec!["a: x".into(), "b: y".into()]).unwrap(),
            "Couldn't change 2 items. a: x, and 1 more."
        );
    }

    #[test]
    fn size_summary_marks_a_running_count() {
        let usage = Usage::default();
        Usage::add(&usage, &usage.bytes, 1500);
        let root = unix::read_item(Path::new("/"), &mut Names::default()).unwrap();
        assert!(size_summary(std::slice::from_ref(&root), &usage).ends_with("(counting…)"));
        usage.finish();
        assert_eq!(
            size_summary(&[root], &usage),
            "1.5 kB in 0 files and 0 folders"
        );
    }
}
