//! The details companion shares the preview's metadata, without its viewer.
use super::*;
use crate::browse::{pane::Pick, settings::Tag, tagged};
use crate::ui::{
    browser::trash_files,
    widgets::{tip, ArtStyle},
};
use gpui::{rgb, Div, MouseButton};

fn heading(name: String, t: &theme::Theme) -> Div {
    div()
        .mt(px(8.))
        .mb(px(18.))
        .text_size(px(15.))
        .font_weight(FontWeight(650.))
        .child(body_text("heading", name, t))
}

fn row(label: &'static str, value: impl Into<gpui::SharedString>, t: &theme::Theme) -> Div {
    control_row(label, body_text(label, value, t), t)
}

fn control_row(label: &'static str, value: impl IntoElement, t: &theme::Theme) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(px(12.))
        .mb(px(10.))
        .child(div().flex_none().text_color(t.fg2).child(label))
        .child(div().min_w_0().text_right().child(value))
}

impl Browser {
    pub(in crate::ui) fn render_inspector(
        &self,
        rect: Rect,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let mut panel = div()
            .id("inspector")
            .track_focus(&self.regions.inspector())
            .key_context("Details")
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                window.focus(&this.files_focus);
                cx.notify();
            }))
            .absolute()
            .top(px(40.))
            .bottom_0()
            .left_0()
            .right_0()
            .px(px(24.))
            .pt(px(4.))
            .pb(px(20.))
            .overflow_y_scroll()
            .text_size(px(13.))
            .text_color(t.fg);
        let Some(s) = self.inspector_subject() else {
            let entries = self.pane.selected_entries();
            let bytes = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
            let paths = entries.iter().map(|e| e.path.clone()).collect();
            return panel
                .child(heading(format!("{} selected", entries.len()), t))
                .child(row("Total size", format::size(bytes), t))
                .child(row(
                    "Location",
                    places::folder_label(&self.pane.dir, &self.roots()),
                    t,
                ))
                .child(control_row("Tags", self.tag_controls(paths, cx), t));
        };
        let path = &s.entry.path;
        let virtual_folder = tagged::is_virtual(path) || path == &trash_files();
        let details = self.details(&s).filter(|_| !virtual_folder);
        if rect.height > 470. && !self.pane.selected.is_empty() {
            let width = (rect.width - 48.).max(1.);
            let sample = match details.map(|d| &d.body) {
                Some(Body::Picture {
                    png,
                    width: w,
                    height: h,
                }) => {
                    let ratio = *w as f32 / (*h).max(1) as f32;
                    print(width.min(150. * ratio), 150f32.min(width / ratio), t)
                        .image_cache(self.preview.details_cache.clone())
                        .child(
                            img(png.clone())
                                .size_full()
                                .rounded(px(2.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                }
                _ => self.entry_art(&s.entry, 150f32.min(width), ArtStyle::Small),
            };
            panel = panel.child(
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .h(px(150.))
                    .mt(px(4.))
                    .mb(px(22.))
                    .child(sample),
            );
        }
        panel = panel
            .child(heading(s.entry.name.clone(), t))
            .child(row("Kind", s.entry.kind(), t))
            .child(row(
                if s.entry.is_dir { "Contents" } else { "Size" },
                s.amount(),
                t,
            ));
        if s.entry.is_dir && !virtual_folder && !self.in_trash() {
            if let Some(size) = self.measured_size(path) {
                panel = panel.child(row(
                    "Total size",
                    format!("{} · {} files", format::size(size.bytes), size.files),
                    t,
                ));
            }
            let pending = self.size_pending(path);
            let path = path.clone();
            panel = panel.child(
                crate::ui::widgets::controls::button(
                    "inspector-size",
                    if pending {
                        "Cancel calculation"
                    } else {
                        "Calculate size"
                    },
                    false,
                    true,
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.calculate_size(path.clone(), cx))),
            );
        }
        if let Some((w, h)) = details.and_then(|d| d.dimensions) {
            panel = panel.child(row("Dimensions", format!("{w} × {h}"), t));
        }
        if let Some(time) = details.and_then(|d| d.modified).or(s.entry.modified) {
            panel = panel.child(row("Modified", format::date_time(time), t));
        }
        if let Some(time) = details.and_then(|d| d.created) {
            panel = panel.child(row("Created", format::date_time(time), t));
        }
        if !virtual_folder {
            if let Some(parent) = path.parent() {
                panel = panel
                    .child(control_row(
                        "Tags",
                        self.tag_controls(vec![path.clone()], cx),
                        t,
                    ))
                    .child(control_row("Location", self.location(path, parent, cx), t));
            }
            if let Some(mode) = details.and_then(|d| d.mode) {
                let mode = div()
                    .font_family(MONO)
                    .child(body_text("mode", mode_string(mode), t));
                let mode = if self.in_trash() {
                    mode.into_any_element()
                } else {
                    mode.id("inspector-permissions")
                        .tab_index(0)
                        .hover(|d| d.underline())
                        .focus(|d| d.underline())
                        .tooltip(tip("Edit permissions in Properties", t))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_properties(window, cx)),
                        )
                        .into_any_element()
                };
                panel = panel.child(control_row("Permissions", mode, t));
            }
        }
        panel
    }

    fn location(&self, path: &Path, parent: &Path, cx: &mut Context<Self>) -> AnyElement {
        let label = places::folder_label(parent, &self.roots());
        if (parent == self.pane.dir && self.pane.filter.is_empty()) || self.in_trash() {
            return body_text("location", label, &self.theme).into_any_element();
        }
        let (path, parent) = (path.to_owned(), parent.to_owned());
        div()
            .id("inspector-where")
            .tab_index(0)
            .hover(|s| s.underline())
            .focus(|s| s.underline())
            .child(body_text("location", label, &self.theme))
            .tooltip(tip("Open containing folder", &self.theme))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.navigate(parent.clone(), Pick::Path(path.clone()), cx);
                window.focus(&this.files_focus);
            }))
            .into_any_element()
    }

    fn tag_controls(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Div {
        let paths = Arc::new(paths);
        let t = &self.theme;
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .children(Tag::ALL.into_iter().map(|tag| {
                let paths = paths.clone();
                let on = paths.iter().all(|p| self.saved.settings.has_tag(p, tag));
                div()
                    .id(("inspector-tag", tag as usize))
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .rounded(px(4.))
                    .hover(|d| d.bg(t.hover))
                    .focus(|d| d.bg(t.hover))
                    .tooltip(tip(tag.name(), t))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_tag(&paths, tag, cx)))
                    .child(
                        div()
                            .size(px(9.))
                            .ml(px(10.))
                            .mr(px(5.))
                            .rounded_full()
                            .bg(rgb(tag.color()))
                            .when(!on, |d| d.opacity(0.38)),
                    )
                    .when(on, |d| d.child(tag.name()))
            }))
    }
}
