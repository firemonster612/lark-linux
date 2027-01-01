//! Inline rename (F2) and the editable location bar (Ctrl+L). One edit runs
//! at a time, in a `TextField` that owns every key and click while it has
//! focus. A rejected name or location keeps the field open with the error
//! below it.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    anchored, deferred, div, prelude::*, px, AnyElement, Context, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Subscription, Window,
};
use lark::ops;

use crate::browse::pane::Pick;
use crate::browse::places;
use crate::browse::settings::Tag;
use crate::browse::tagged;

use super::browser::{trash_files, Browser, PendingScroll};
use super::chrome::focus_halo;
use super::text_field::{FieldKey, TextField};
use super::theme;

/// The box of an inline rename: a 20 px line and its 2 px border.
pub(super) const RENAME_H: f32 = 24.;

pub(super) enum EditTarget {
    Rename(PathBuf),
    Location,
}

pub(super) struct Edit {
    target: EditTarget,
    field: TextField,
    /// Focus the field once it is on screen.
    focus_pending: bool,
    /// Why Enter was refused, shown below the field until the text changes.
    error: Option<String>,
    pending_location: Option<Rc<()>>,
}

/// Ends an edit when its field loses focus to something else in the window:
/// a valid rename is kept, a location edit is dropped. When focus goes
/// nowhere, for example because the focused field disappeared, the files
/// take it.
pub(super) fn watch_focus(
    edit_focus: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<Browser>,
) -> Vec<Subscription> {
    vec![
        cx.on_focus_out(edit_focus, window, |this, _, window, cx| {
            if window.is_window_active() {
                this.end_edit(true, cx);
            }
        }),
        cx.on_focus_lost(window, |this, window, _| window.focus(&this.files_focus)),
    ]
}

impl Browser {
    /// F2: renames the only selected item.
    pub(super) fn begin_rename(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        if self.in_trash() {
            let text = "Items in the Trash can't be renamed. Put them back first.";
            return self.show_notice(text.into(), true, cx);
        }
        self.rename_when_shown(path, cx);
    }

    /// Starts renaming `path` with its stem selected. The field takes focus
    /// once the entry is on screen, so this also works for a folder that is
    /// still being read.
    pub(super) fn rename_when_shown(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_dir = self
            .pane
            .entries()
            .iter()
            .find(|e| e.path == path)
            .is_none_or(|e| e.is_dir);
        let stem = stem_len(&name, is_dir);
        self.preview.open = false;
        self.menu = None;
        self.start_edit(EditTarget::Rename(path), TextField::new(name, 0..stem), cx);
    }

    /// Ctrl+L: edits the pane's location with all of it selected. Pressed
    /// again in the location bar it selects everything; during a rename it
    /// does nothing, so the rename keeps its keys.
    pub(super) fn begin_location(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut() {
            if matches!(edit.target, EditTarget::Location) {
                edit.field.select_all();
                cx.notify();
            }
            return;
        }
        self.begin_location_at(&self.pane.dir.clone(), cx);
    }

    pub(super) fn begin_location_at(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.menu = None;
        let text = location_text(dir, &trash_files());
        let len = text.len();
        self.start_edit(EditTarget::Location, TextField::new(text, 0..len), cx);
    }

    fn start_edit(&mut self, target: EditTarget, field: TextField, cx: &mut Context<Self>) {
        self.edit = Some(Edit {
            target,
            field,
            focus_pending: true,
            error: None,
            pending_location: None,
        });
        cx.notify();
    }

    /// The path being renamed, if any.
    pub(super) fn renaming(&self) -> Option<&Path> {
        match &self.edit.as_ref()?.target {
            EditTarget::Rename(path) => Some(path),
            EditTarget::Location => None,
        }
    }

    pub(super) fn editing_location(&self) -> bool {
        matches!(
            self.edit.as_ref().map(|e| &e.target),
            Some(EditTarget::Location)
        )
    }

    /// Moves focus into a new edit's field once it is on screen. Runs at the
    /// start of a render, before scrolling, so a renamed entry is scrolled to.
    pub(super) fn focus_edit(&mut self, window: &mut Window) {
        let Some(edit) = self.edit.as_ref().filter(|e| e.focus_pending) else {
            return;
        };
        if let EditTarget::Rename(path) = &edit.target {
            let pane = &self.pane;
            if !pane.visible.iter().any(|&ix| &pane.entry(ix).path == path) {
                return;
            }
            self.pending_scroll = Some(PendingScroll::Lead);
        }
        if let Some(edit) = self.edit.as_mut() {
            edit.focus_pending = false;
        }
        window.focus(&self.edit_focus);
    }

    /// Finishes the edit: `keep` applies a valid rename and says why it drops
    /// another. Otherwise the edit is dropped. A location edit always ends without navigating.
    fn end_edit(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.take() else {
            return;
        };
        if let (EditTarget::Rename(path), true) = (edit.target, keep) {
            match self.checked_name(&path, edit.field.text()) {
                Ok(Some(name)) => self.rename(path, name, cx),
                Ok(None) => {}
                Err(problem) => {
                    let kept = crate::browse::format::file_name(&path);
                    self.show_notice(format!("{kept} keeps its name. {problem}"), true, cx);
                }
            }
        }
        cx.notify();
    }

    /// The trimmed new name for `path`, `None` when it is unchanged, or why
    /// it can't be used. Checks the loaded folder only; `ops::rename` still
    /// refuses to replace anything that appeared since.
    fn checked_name(&self, path: &Path, text: &str) -> Result<Option<String>, String> {
        let name = text.trim();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy() == name)
        {
            return Ok(None);
        }
        if let Some(problem) = name_problem(name) {
            return Err(problem);
        }
        let taken = self
            .pane
            .entries()
            .iter()
            .any(|e| e.path != path && e.path.parent() == path.parent() && e.name == name);
        if taken {
            return Err(format!(
                "{name} already exists here. Lark won't overwrite it."
            ));
        }
        Ok(Some(name.to_string()))
    }

    /// Keeps the field open with `error` below it and its text selected.
    fn refuse_edit(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut() {
            edit.field.select_all();
            edit.error = Some(error);
        }
        cx.notify();
    }

    fn edit_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        // The field owns every key that reaches it, used or not.
        cx.stop_propagation();
        let before = edit.field.text().to_string();
        let result = edit.field.press(&event.keystroke, cx);
        let text = edit.field.text().to_string();
        if text != before {
            edit.error = None;
            edit.pending_location = None;
        }
        let renaming = match &edit.target {
            EditTarget::Rename(path) => Some(path.clone()),
            EditTarget::Location => None,
        };
        match result {
            FieldKey::Submit => match renaming {
                None if is_remote_url(&text) => {
                    self.edit = None;
                    self.connect_url(text.trim(), window, cx);
                }
                None => self.go_to_location(text, cx),
                Some(path) => match self.checked_name(&path, &text) {
                    Err(error) => self.refuse_edit(error, cx),
                    Ok(_) => {
                        self.end_edit(true, cx);
                        window.focus(&self.files_focus);
                    }
                },
            },
            FieldKey::Cancel => {
                self.end_edit(false, cx);
                window.focus(&self.files_focus);
            }
            _ => cx.notify(),
        }
    }

    fn rename(&mut self, path: PathBuf, name: String, cx: &mut Context<Self>) {
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        let from = path.clone();
        let order = self.history_order();
        self.run(
            move || {
                let prior = ops::Placed::new(path.clone(), path.clone());
                ops::rename(&path, &name).map(|to| prior.moved_to(to))
            },
            move |this, result, cx| match result {
                Ok(placed) => {
                    let to = placed.to.clone();
                    this.record_history(order, vec![ops::Change::Move(placed)]);
                    this.settings_moved(&[(from, to.clone())], cx);
                    this.refresh_after(&[parent], vec![to], cx);
                }
                Err(e) => this.show_notice(e, true, cx),
            },
            cx,
        );
    }

    /// Opens the location typed in the location bar: a folder, the folder
    /// of a file with the file selected, `trash:/` or a tag. Anything else
    /// keeps the field open with an error.
    fn go_to_location(&mut self, text: String, cx: &mut Context<Self>) {
        let cwd = if tagged::is_virtual(&self.pane.dir) {
            places::home()
        } else {
            self.pane.dir.clone()
        };
        let path = match parse_location(&text, &places::home(), &cwd, &trash_files()) {
            Ok(Location::Tag(dir)) => return self.open_location(dir, Pick::Nothing, cx),
            Ok(Location::Path(path)) => path,
            Err(error) => return self.refuse_edit(error, cx),
        };
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        let request = Rc::new(());
        edit.pending_location = Some(request.clone());
        let pane_id = self.pane_id;
        let generation = self.pane.generation();
        self.run(
            move || resolve_location(&path),
            move |this, result, cx| {
                let Some(edit) = this.edit.as_mut() else {
                    return;
                };
                if edit
                    .pending_location
                    .take_if(|pending| Rc::ptr_eq(pending, &request))
                    .is_none()
                    || this.pane_id != pane_id
                    || this.pane.generation() != generation
                {
                    return;
                }
                match result {
                    Ok((dir, pick)) => this.open_location(dir, pick, cx),
                    Err(_) => this.refuse_edit(format!("No folder at {}", text.trim()), cx),
                }
            },
            cx,
        );
    }

    /// Opens a path typed in the one field, as the location bar would.
    pub(super) fn open_typed_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (id, generation) = (self.pane_id, self.pane.generation());
        self.run(
            move || resolve_location(&path).map_err(|_| format!("No folder at {}", path.display())),
            move |this, result, cx| match result {
                Ok((dir, pick)) => {
                    this.with_pane(id, |this| {
                        if this.pane.generation() == generation {
                            this.navigate(dir, pick, cx);
                        }
                    });
                }
                Err(error) => this.show_notice(error, true, cx),
            },
            cx,
        );
    }

    /// Closes the location bar and opens `dir`. The files take focus once
    /// the field is gone.
    fn open_location(&mut self, dir: PathBuf, pick: Pick, cx: &mut Context<Self>) {
        self.edit = None;
        self.navigate(dir, pick, cx);
    }

    /// The edit's field, owning keys and clicks, with its error below it.
    /// Callers place it; `height` is the field's outer height.
    fn edit_field(&self, height: Pixels, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = &self.theme;
        let edit = self.edit.as_ref();
        let field = edit.map(|e| {
            e.field.render(t, true, "", cx, |this: &mut Self| {
                this.edit.as_mut().map(|e| &mut e.field)
            })
        });
        let error = edit.and_then(|e| e.error.clone()).map(|text| {
            let notice = div()
                .min_w(px(220.))
                .max_w(px(420.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(t.window_bg)
                .shadow(super::menu::floating(t))
                .font_family(super::theme::FONT)
                .text_size(px(12.5))
                .line_height(px(17.))
                .text_color(t.error)
                .text_left()
                .whitespace_normal()
                .child(text);
            // Below the field, or above it when the window ends first. The
            // transparent spacers keep a gap either way.
            let popover = div()
                .flex()
                .flex_col()
                .items_start()
                .child(div().h(height + px(3.)))
                .child(notice)
                .child(div().h(px(3.)));
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(deferred(anchored().child(popover)).with_priority(1))
        });
        let invalid = error.is_some();
        div()
            .id("edit")
            .key_context("TextInput")
            .track_focus(&self.edit_focus)
            .relative()
            .flex()
            .items_center()
            .min_w_0()
            .h(height)
            .bg(t.window_bg)
            .text_color(t.fg)
            .border_color(if invalid { t.error } else { t.focus })
            .on_key_down(cx.listener(Self::edit_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(edit) = this.edit.as_mut() {
                        let (x, shift) = (event.position.x, event.modifiers.shift);
                        edit.field.mouse_down(x, event.click_count, shift);
                        window.focus(&this.edit_focus);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(field)
            .children(error)
    }

    /// The inline rename box, as wide as its item's room for a name.
    pub(super) fn rename_field(&self, cx: &mut Context<Self>) -> AnyElement {
        self.edit_field(px(RENAME_H), cx)
            .w_full()
            .px(px(4.))
            .rounded(px(4.))
            .border_2()
            .text_size(px(super::widgets::NAME_SIZE))
            .line_height(px(20.))
            .into_any_element()
    }

    /// The location bar in place of the breadcrumbs, filling their width at
    /// the trail's height. Its ring spreads in as it opens and again in red
    /// when a location is refused.
    pub(super) fn location_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let height = if self.is_split() {
            theme::PANE_FIELD_H
        } else {
            theme::FIELD_H
        };
        let invalid = self.edit.as_ref().is_some_and(|e| e.error.is_some());
        let ring = if invalid {
            t.error.opacity(0.25)
        } else {
            t.ring
        };
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h(height)
            .child(focus_halo(("location-halo", invalid as usize), ring, t))
            .child(
                self.edit_field(height, cx)
                    .flex_1()
                    .px(px(12.))
                    .rounded(theme::FIELD_R)
                    .border_1()
                    .text_size(px(13.5)),
            )
            .into_any_element()
    }
}

/// Bytes of `name` that F2 selects: before the extension for files, all of
/// it for folders and dotfiles.
pub(super) fn stem_len(name: &str, is_dir: bool) -> usize {
    match name.rfind('.') {
        Some(dot) if dot > 0 && !is_dir => dot,
        _ => name.len(),
    }
}

/// Why Linux would refuse `name` as a file name.
pub(super) fn name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        Some("A name can't be empty.".into())
    } else if name == "." || name == ".." {
        Some(format!("\"{name}\" is reserved. Pick another name."))
    } else if name.contains(['/', '\0']) {
        Some("Names can't contain \"/\".".into())
    } else {
        None
    }
}

/// Text of a location as shown in the location bar: `tags:/Name` for a tag,
/// `recent:/` for Recent, `trash:/` and paths under it for the home Trash,
/// otherwise the path.
pub(super) fn location_text(dir: &Path, trash: &Path) -> String {
    if let Some(tag) = tagged::tag_at(dir) {
        return format!("tags:/{}", tag.name());
    }
    if dir == crate::browse::recent::location() {
        return "recent:/".into();
    }
    match dir.strip_prefix(trash) {
        Ok(rest) => format!("trash:/{}", rest.display()),
        Err(_) => dir.to_string_lossy().into_owned(),
    }
}

#[derive(Debug, PartialEq)]
enum Location {
    /// A tag location or Recent, which exists without checking the disk.
    Tag(PathBuf),
    /// A path to check on a worker.
    Path(PathBuf),
}

/// Reads the location bar. `~` is the home folder and relative paths start
/// from `cwd`. `trash:/` opens the Trash and `tags:/Name` or `tag:Name` a tag,
/// ignoring case.
fn parse_location(text: &str, home: &Path, cwd: &Path, trash: &Path) -> Result<Location, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Type a folder path, trash:/ or tags:/Name.".into());
    }
    if let Some(rest) = strip_scheme(text, "trash:") {
        return Ok(Location::Path(trash.join(rest)));
    }
    if strip_scheme(text, "recent:").is_some_and(|rest| rest.trim_matches('/').is_empty()) {
        return Ok(Location::Tag(crate::browse::recent::location()));
    }
    if let Some(rest) = strip_scheme(text, "tags:").or_else(|| strip_scheme(text, "tag:")) {
        let name = rest.trim_end_matches('/');
        return Tag::ALL
            .into_iter()
            .find(|tag| tag.name().eq_ignore_ascii_case(name))
            .map(|tag| Location::Tag(tagged::location(tag)))
            .ok_or_else(|| format!("No tag named {name}"));
    }
    let path = match text.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => cwd.join(text),
    };
    Ok(Location::Path(path))
}

/// Whether the location bar holds a network address for `connect_url`.
fn is_remote_url(text: &str) -> bool {
    const SCHEMES: [&str; 6] = ["smb", "sftp", "dav", "davs", "webdav", "webdavs"];
    text.trim()
        .split_once("://")
        .is_some_and(|(scheme, _)| SCHEMES.iter().any(|s| scheme.eq_ignore_ascii_case(s)))
}

/// `text` after `scheme` (matched ignoring ASCII case) and any slashes.
fn strip_scheme<'a>(text: &'a str, scheme: &str) -> Option<&'a str> {
    let head = text.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| text[scheme.len()..].trim_start_matches('/'))
}

/// Checks the original spelling, then resolves through the last `..` so
/// trailing names still identify the entries the user typed, including links.
fn resolve_location(path: &Path) -> std::io::Result<(PathBuf, Pick)> {
    let is_dir = path.metadata()?.is_dir();
    let mut path: PathBuf = path.components().collect();
    if let Some(prefix) = path.ancestors().find(|ancestor| ancestor.ends_with("..")) {
        let mut resolved = prefix.canonicalize()?;
        resolved.extend(path.strip_prefix(prefix).unwrap().components());
        path = resolved;
    }
    if is_dir {
        Ok((path, Pick::Nothing))
    } else {
        let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        Ok((dir, Pick::Path(path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, os::unix::fs::symlink};

    #[test]
    fn stems_keep_extensions_and_whole_folder_names() {
        assert_eq!(stem_len("photo.final.jpg", false), 11);
        assert_eq!(stem_len(".bashrc", false), 7);
        assert_eq!(stem_len("v1.2", true), 4);
    }

    #[test]
    fn names_linux_refuses() {
        assert!(name_problem("").is_some());
        assert!(name_problem("..").is_some());
        assert!(name_problem("a/b").is_some());
        assert!(name_problem("a\0b").is_some());
        assert_eq!(name_problem("Résumé 2024 写真.pdf"), None);
    }

    #[test]
    fn location_paths_expand_home_and_relative() {
        let (home, cwd) = (Path::new("/home/u"), Path::new("/home/u/Pictures"));
        let trash = Path::new("/home/u/.local/share/Trash/files");
        let at = |text: &str| parse_location(text, home, cwd, trash);
        let path = |p: &str| Ok(Location::Path(PathBuf::from(p)));
        assert_eq!(at(" ~ "), path("/home/u"));
        assert_eq!(at("~/Music"), path("/home/u/Music"));
        assert_eq!(at("2024"), path("/home/u/Pictures/2024"));
        assert_eq!(at("/etc"), path("/etc"));
        assert_eq!(at("~bob"), path("/home/u/Pictures/~bob"));
        assert_eq!(
            at("../Music/./x/.."),
            path("/home/u/Pictures/../Music/x/..")
        );
        assert_eq!(at("/../.."), path("/../.."));
        assert_eq!(at("Café 写真"), path("/home/u/Pictures/Café 写真"));
        assert!(at("  ").is_err());
    }

    #[test]
    fn location_resolves_parents_after_symlinks() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let dir = env::temp_dir().join(format!("lark-editing-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let scratch = Scratch(dir);
        let root = scratch.0.canonicalize().unwrap();
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir_all(b.join("child")).unwrap();
        fs::write(b.join("file"), "contents").unwrap();
        symlink(b.join("child"), a.join("link")).unwrap();
        symlink("file", b.join("file-link")).unwrap();

        let resolve = |text| {
            let Location::Path(path) = parse_location(text, &root, &a, &root).unwrap() else {
                panic!("expected a filesystem path");
            };
            resolve_location(&path)
        };
        assert_eq!(resolve("link/..").unwrap(), (b.clone(), Pick::Nothing));
        assert_eq!(
            resolve("link/../file-link").unwrap(),
            (b.clone(), Pick::Path(b.join("file-link")))
        );
        assert!(resolve("link/../file-link/").is_err());
        assert!(resolve("missing/..").is_err());
    }

    #[test]
    fn virtual_locations_round_trip() {
        let (home, trash) = (
            Path::new("/home/u"),
            Path::new("/home/u/.local/share/Trash/files"),
        );
        let at = |text: &str| parse_location(text, home, home, trash);
        assert_eq!(at("trash:/"), Ok(Location::Path(trash.into())));
        assert_eq!(at("TRASH:"), Ok(Location::Path(trash.into())));
        assert_eq!(at("trash:/old/x"), Ok(Location::Path(trash.join("old/x"))));
        let work = tagged::location(Tag::Work);
        assert_eq!(at("tags:/work/"), Ok(Location::Tag(work.clone())));
        assert_eq!(at("tag:Work"), Ok(Location::Tag(work.clone())));
        assert!(at("tags:/Nope").is_err());

        for dir in [work, trash.into(), trash.join("old"), home.join("Music")] {
            let text = location_text(&dir, trash);
            let back = match at(&text).unwrap() {
                Location::Tag(p) | Location::Path(p) => p,
            };
            assert_eq!(back, dir, "{text}");
        }
        assert_eq!(location_text(trash, trash), "trash:/");
    }
}
