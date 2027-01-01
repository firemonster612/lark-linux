//! The details companion shares the preview's metadata, without its viewer.
use super::*;
use crate::browse::{pane::Pick, settings::Tag, tagged};
use crate::ui::actions::dialogs::unread;
use crate::ui::{
    browser::trash_files,
    frame, scroll,
    widgets::{controls::STRONG, icon_button::icon_button, text_button::text_button, tip},
};
use gpui::{rgb, transparent_black, Div, MouseButton, Stateful};

/// The details' margin, and the column their labels take.
const SIDE: f32 = 20.;
const LABELS: f32 = 92.;
/// A row's least height, a line of text in it, and a tag's target.
const ROW_H: f32 = 28.;
const LINE_H: f32 = 20.;
const DOT: f32 = 10.;

fn heading(name: String, t: &theme::Theme) -> Div {
    div()
        .flex_none()
        .mb(px(8.))
        .text_size(px(15.))
        .font_weight(STRONG)
        .child(body_text("heading", name, t))
}

fn row(label: &'static str, value: impl Into<gpui::SharedString>, t: &theme::Theme) -> Div {
    control_row(label, body_text(label, value, t), t)
}

/// A label, and its value or control in the column beside it. A long value
/// wraps in its column.
fn control_row(label: &'static str, value: impl IntoElement, t: &theme::Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .min_h(px(ROW_H))
        .py(px((ROW_H - LINE_H) / 2.))
        .child(
            div()
                .flex_none()
                .w(px(LABELS))
                .text_color(t.glass_fg2)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

/// A control taller than a line, centered on the line it stands in.
fn on_line(height: f32, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .my(px((LINE_H - height) / 2.))
        .child(control)
}

/// A value that goes somewhere when clicked.
fn link(id: &'static str, text: impl IntoElement, t: &theme::Theme) -> Stateful<Div> {
    let (ring, hover, pressed) = (t.focus, t.hover, t.pressed());
    div()
        .id(id)
        .tab_index(0)
        .underline()
        .rounded(px(4.))
        .border_2()
        .border_color(transparent_black())
        // The ring's room lies outside the column.
        .m(px(-2.))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .focus(move |s| s.border_color(ring))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(text)
}

impl Browser {
    /// The details in a tile `rect` large. An edge that hides facts is marked.
    pub(in crate::ui) fn render_inspector(
        &self,
        rect: Rect,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        scroll::vertical(self.inspector_panel(rect, cx), None, t.fg2)
            .marking(frame::edge(t, self.blurred))
    }

    fn inspector_panel(&self, rect: Rect, cx: &mut Context<Self>) -> Stateful<Div> {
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
            .flex()
            .flex_col()
            .px(px(SIDE))
            .pt(px(8.))
            .pb(px(20.))
            .text_size(px(13.))
            .line_height(px(LINE_H))
            .text_color(t.fg);
        let Some(s) = self.inspector_subject() else {
            let entries = self.pane.selected_entries();
            let bytes = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
            let tagged = |tag| {
                let settings = &self.saved.settings;
                entries.iter().all(|e| settings.has_tag(&e.path, tag))
            };
            return panel
                .child(heading(format!("{} selected", entries.len()), t))
                .child(row("Total size", format::size(bytes), t))
                .child(row(
                    "Location",
                    places::folder_label(&self.pane.dir, &self.roots()),
                    t,
                ))
                .child(control_row("Tags", self.tag_controls(None, tagged, cx), t));
        };
        let path = &s.entry.path;
        let virtual_folder = tagged::is_virtual(path) || path == &trash_files();
        let details = self.details(&s).filter(|_| !virtual_folder);
        if rect.height > 470. && !self.pane.selected.is_empty() {
            let width = (rect.width - 2. * SIDE).max(1.);
            let sample = match details.map(|d| &d.body) {
                Some(Body::Picture {
                    png,
                    width: w,
                    height: h,
                }) => {
                    let ratio = *w as f32 / (*h).max(1) as f32;
                    print(width.min(150. * ratio), 150f32.min(width / ratio), t)
                        .rounded(px(4.))
                        .image_cache(self.preview.details_cache.clone())
                        .child(
                            img(png.clone())
                                .size_full()
                                .rounded(px(4.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                }
                _ => self.entry_art(&s.entry, 150f32.min(width)),
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .h(px(150.))
                    .mt(px(8.))
                    .mb(px(28.))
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
            panel = panel.child(control_row("Total size", self.total_size(path, cx), t));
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
                        self.tag_controls(
                            Some(path),
                            |tag| self.saved.settings.has_tag(path, tag),
                            cx,
                        ),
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
                    div()
                        .flex()
                        .child(
                            link("inspector-permissions", mode, t)
                                .tooltip(tip("Edit permissions in Properties", t))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_properties(window, cx)
                                })),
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
        let name = body_text("location", label, &self.theme);
        div()
            .flex()
            .child(
                link("inspector-where", name, &self.theme)
                    .min_w_0()
                    .tooltip(tip("Open containing folder", &self.theme))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate(parent.clone(), Pick::Path(path.clone()), cx);
                        window.focus(&this.files_focus);
                    })),
            )
            .into_any_element()
    }

    /// The size of everything in the folder `path`, once it was added up, and
    /// the button that does so.
    fn total_size(&self, path: &Path, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let pending = self.size_pending(path);
        let target = path.to_owned();
        let calculate = cx.listener(move |this, _, _, cx| this.calculate_size(target.clone(), cx));
        match self.measured_size(path).filter(|_| !pending) {
            Some(size) => {
                let files = if size.files == 1 { "file" } else { "files" };
                let mut text = format!("{}, {} {files}", format::size(size.bytes), size.files);
                if let Some(unread) = unread(size.skipped) {
                    text = format!("{text}. {unread}");
                }
                on_line(30., div().min_w_0().child(body_text("Total size", text, t))).child(
                    icon_button("inspector-size", "refresh", true, t)
                        .tooltip(tip("Calculate again", t))
                        .on_click(calculate),
                )
            }
            None => {
                let label = if pending { "Cancel" } else { "Calculate" };
                on_line(
                    ROW_H,
                    text_button("inspector-size", label, t).on_click(calculate),
                )
            }
        }
    }

    /// Toggles for the tags of `path`, or of the selection without one.
    fn tag_controls(
        &self,
        path: Option<&Path>,
        tagged: impl Fn(Tag) -> bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let (ring, hover, pressed) = (t.focus, t.hover, t.pressed());
        div()
            .flex()
            .flex_wrap()
            .items_center()
            // The first dot starts where the values above it do.
            .ml(px((DOT - ROW_H) / 2.))
            .my(px((LINE_H - ROW_H) / 2.))
            .children(Tag::ALL.into_iter().map(|tag| {
                let path = path.map(Path::to_path_buf);
                let on = tagged(tag);
                div()
                    .id(("inspector-tag", tag as usize))
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(ROW_H))
                    .rounded_full()
                    .border_2()
                    .border_color(if on { t.fg } else { transparent_black() })
                    .hover(move |d| d.bg(hover))
                    .active(move |d| d.bg(pressed))
                    .focus(move |d| d.border_color(ring))
                    .tooltip(tip(tag.name(), t))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let paths = match &path {
                            Some(path) => vec![path.clone()],
                            None => this.pane.selected_paths(),
                        };
                        this.toggle_tag(&paths, tag, cx)
                    }))
                    .child(
                        div()
                            .size(px(DOT))
                            .rounded_full()
                            .bg(rgb(tag.color()))
                            .border_1()
                            .border_color(gpui::hsla(0., 0., 0., 0.1)),
                    )
            }))
    }
}
