use std::fs;

use super::*;

#[derive(Clone, Copy, Default)]
pub(super) struct Capabilities {
    pub symlink: bool,
    pub mount_iso: bool,
    pub admin: bool,
    pub extractable: bool,
}

impl Capabilities {
    fn for_path(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let symlink = fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
        let regular = fs::metadata(path).is_ok_and(|m| m.is_file());
        let iso = regular
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("iso"));
        Self {
            symlink,
            mount_iso: iso && super::iso::available(),
            admin: !crate::browse::tagged::is_virtual(path) && super::admin::installed(),
            extractable: regular && lark::archive::extractable(path),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum CopyAs {
    Path,
    Name,
    Quoted,
    Uri,
}

impl CopyAs {
    fn format(self, paths: &[PathBuf]) -> String {
        paths
            .iter()
            .map(|path| match self {
                Self::Name => path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned(),
                Self::Path => path.to_string_lossy().into_owned(),
                Self::Quoted => format!("'{}'", path.to_string_lossy().replace('\'', "'\\''")),
                Self::Uri => url::Url::from_file_path(path)
                    .map_or_else(|_| path.display().to_string(), |u| u.into()),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(super) fn can_rotate(path: &Path) -> bool {
    lark::ops::rotation_format(path).is_some()
}

impl Browser {
    pub(super) fn load_menu_capabilities(&mut self, focus: FocusHandle, cx: &mut Context<Self>) {
        if self.in_trash() {
            return;
        }
        let path = self.single_lead().map(|entry| entry.path.clone());
        self.run(
            move || Capabilities::for_path(path.as_deref()),
            move |b, capabilities, cx| {
                if let Some(menu) = b.menu.as_mut().filter(|menu| menu.focus == focus) {
                    menu.capabilities = capabilities;
                    cx.notify();
                }
            },
            cx,
        );
    }

    pub(super) fn copy_as(&mut self, format: CopyAs, cx: &mut Context<Self>) {
        let text = format.format(&self.selected_paths());
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.show_notice("Copied to clipboard".into(), false, cx);
    }

    pub(super) fn forget_recent(&mut self, cx: &mut Context<Self>) {
        if self.pane.dir != crate::browse::recent::location() {
            return;
        }
        let paths = self.selected_paths();
        self.run(
            move || crate::browse::recent::forget(&paths),
            |b, result, cx| match result {
                Ok(()) => b.refresh_after(&[crate::browse::recent::location()], Vec::new(), cx),
                Err(e) => b.show_notice(format!("Could not forget recent files. {e}"), true, cx),
            },
            cx,
        );
    }

    pub(super) fn show_link_target(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        let id = self.pane_id;
        let generation = self.pane.generation();
        self.run(
            move || fs::canonicalize(path),
            move |b, result, cx| match result {
                Ok(target) => {
                    let dir = target.parent().unwrap_or(&target).to_path_buf();
                    b.with_pane(id, |b| {
                        if b.pane.generation() == generation {
                            b.navigate(dir, Pick::Path(target), cx);
                        }
                    });
                }
                Err(e) => b.show_notice(format!("Link target unavailable. {e}"), true, cx),
            },
            cx,
        );
    }

    pub(super) fn mount_iso(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        let id = self.pane_id;
        let generation = self.pane.generation();
        self.run(
            move || super::iso::mount(&path),
            move |b, result, cx| match result {
                Ok((dir, notice)) => {
                    b.navigate_unless_moved(id, generation, dir, cx);
                    b.load_places(cx);
                    if let Some(notice) = notice {
                        b.show_notice(notice, false, cx);
                    }
                }
                Err(e) => b.show_notice(format!("Could not mount ISO. {e}"), true, cx),
            },
            cx,
        );
    }

    pub(super) fn rotate_image(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        let source = path.clone();
        let order = self.history_order();
        self.run(
            move || lark::ops::rotate_image(&source, right),
            move |b, result, cx| match result {
                Ok(change) => {
                    b.record_history(order, vec![change]);
                    if let Some(dir) = path.parent() {
                        b.refresh_after(&[dir.to_owned()], Vec::new(), cx);
                    }
                    b.show_notice("Image rotated".into(), false, cx);
                }
                Err(e) => b.show_notice(format!("Could not rotate image. {e}"), true, cx),
            },
            cx,
        );
    }

    pub(super) fn open_drive_at(
        &mut self,
        drive: lark::ops::Drive,
        beside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = move |b: &mut Self, dir, window: &mut Window, cx: &mut Context<Self>| {
            if beside {
                b.open_in_other_pane(dir, window, cx);
            } else {
                b.open_tab(dir, window, cx);
            }
        };
        if let Some(dir) = drive.mount {
            open(self, dir, window, cx);
            return;
        }
        let window = window.window_handle();
        let pane = self.pane_id;
        let generation = self.pane.generation();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { lark::ops::mount(&drive.device) })
                .await;
            window
                .update(cx, |_, w, cx| {
                    this.update(cx, |b, cx| match result {
                        Ok(dir) => {
                            if b.pane_id == pane && b.pane.generation() == generation {
                                open(b, dir, w, cx);
                            }
                            b.load_places(cx);
                        }
                        Err(e) => b.show_notice(e, true, cx),
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_as_formats_and_quotes_each_path() {
        let paths = [PathBuf::from("/tmp/a b's"), PathBuf::from("/tmp/c#")];
        assert_eq!(CopyAs::Path.format(&paths), "/tmp/a b's\n/tmp/c#");
        assert_eq!(CopyAs::Name.format(&paths), "a b's\nc#");
        assert_eq!(CopyAs::Quoted.format(&paths), "'/tmp/a b'\\''s'\n'/tmp/c#'");
        assert_eq!(
            CopyAs::Uri.format(&paths),
            "file:///tmp/a%20b's\nfile:///tmp/c%23"
        );
    }
}
