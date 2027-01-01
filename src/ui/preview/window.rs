//! The preview's own window, kept above the Lark window it came from. It
//! shows the selection of that window's folder, which keeps the keys until a
//! click or F6 gives them to the viewer.
use super::*;
use crate::browse::session::Geometry;
use crate::ui::{actions, frame, menu::TextMenu, regions, window_options};
use gpui::{
    Action, AnyWindowHandle, Div, KeyUpEvent, MouseButton, MouseDownEvent, Stateful, Subscription,
    WeakEntity, WindowBackgroundAppearance, WindowKind, WindowOptions,
};

/// Around the frame, and around the window controls above it.
const INSET: f32 = 12.;
/// The drag strip along the top, which holds the window controls.
const STRIP: f32 = 42.;
/// The line under the frame: the name, its facts, Previous and Next.
const CAPTION: f32 = 42.;
/// The two rows of markup tools over a photo.
const TOOLS: f32 = 72.;
/// A file without a picture shows its icon at this size.
const ICON: f32 = 200.;
/// How far a new file slides in from the side it was stepped to.
const SLIDE: f32 = 16.;
/// How much of it shows at once, so a step never blinks.
const FAINT: f32 = 0.35;

/// What a viewer can fill in a `w`x`h` window, with `tools` px of markup
/// tools over it.
fn room((w, h): (f32, f32), tools: f32) -> Rect {
    Rect {
        x: INSET,
        y: STRIP + tools,
        width: (w - 2. * INSET).max(1.),
        height: (h - STRIP - tools - CAPTION).max(1.),
    }
}

fn centered(room: Rect, width: f32, height: f32) -> Rect {
    Rect {
        x: room.x + (room.width - width) / 2.,
        y: room.y + (room.height - height) / 2.,
        width,
        height,
    }
}

/// The largest frame in `room` for a picture of `aspect` above a `bar` px
/// tall bar.
fn fitted(room: Rect, aspect: f32, bar: f32) -> Rect {
    let most = (room.height - bar).max(1.);
    let width = room.width.min(most * aspect);
    centered(room, width, width / aspect + bar)
}

pub(super) fn open(window: &Window, cx: &mut Context<Browser>) {
    let folder = window.window_handle();
    let browser = cx.entity();
    // Opening draws the window, which needs the browser this call holds.
    cx.defer(move |cx| {
        let size = Geometry {
            width: 900.,
            height: 640.,
            maximized: false,
        };
        let options = WindowOptions {
            kind: WindowKind::Floating,
            window_background: WindowBackgroundAppearance::Transparent,
            ..window_options(cx, Some(size))
        };
        let opened = cx.open_window(options, |window, cx| {
            cx.new(|cx| PreviewWindow::new(&browser, folder, window, cx))
        });
        if opened.is_err() {
            browser.update(cx, |browser, cx| {
                browser.preview.placed = false;
                browser.preview.close();
                browser.show_notice("Can't open the preview window".into(), true, cx);
            });
        }
    });
}

struct PreviewWindow {
    browser: WeakEntity<Browser>,
    handle: AnyWindowHandle,
    folder: AnyWindowHandle,
    focus: FocusHandle,
    viewer: FocusHandle,
    title: String,
    /// Delete is down. A held key would trash file after file.
    trashing: bool,
    _subscriptions: [Subscription; 5],
}

impl PreviewWindow {
    fn new(
        browser: &Entity<Browser>,
        folder: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preview = &browser.read(cx).preview;
        let (focus, viewer) = (preview.window_focus.clone(), preview.focus.clone());
        window.focus(&focus);
        PreviewWindow {
            browser: browser.downgrade(),
            handle: window.window_handle(),
            folder,
            focus,
            viewer,
            title: String::new(),
            trashing: false,
            _subscriptions: [
                cx.observe_in(browser, window, |_, browser, window, cx| {
                    if !browser.read(cx).keeps_preview() {
                        window.remove_window();
                    }
                }),
                cx.observe_release_in(browser, window, |_, _, window, _| window.remove_window()),
                cx.on_release(|this, cx| {
                    let _ = this.browser.update(cx, |browser, cx| {
                        browser.forget_menu(this.handle);
                        browser.preview_closed(cx);
                    });
                }),
                cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.trashing = false;
                        let _ = this
                            .browser
                            .update(cx, |browser, cx| browser.dismiss_menu_in(window, cx));
                    }
                }),
                // Text or a button with the keyboard can go with its file. The
                // folder gets its keys back only on Escape or F6.
                cx.on_focus_lost(window, |this, window, _| window.focus(&this.viewer)),
            ],
        }
    }

    /// Runs `action` as if it were pressed in the folder.
    fn send(&self, action: &dyn Action, cx: &mut App) {
        let Ok(files) = self.browser.read_with(cx, |b, _| b.files_focus.clone()) else {
            return;
        };
        let _ = self.folder.update(cx, |_, window, cx| {
            files.dispatch_action(action, window, cx)
        });
    }

    /// `send`, unless the viewer or a button has the keyboard.
    fn send_unclaimed(&self, action: &dyn Action, window: &Window, cx: &mut App) {
        if self.focus.is_focused(window) {
            self.send(action, cx);
        } else {
            cx.propagate();
        }
    }

    /// Up and Down cross the folder's rows. From the viewer they step.
    fn step(&self, delta: isize, action: &dyn Action, window: &Window, cx: &mut App) {
        if self.focus.is_focused(window) {
            return self.send(action, cx);
        }
        let _ = self
            .browser
            .update(cx, |browser, cx| browser.move_preview(delta, false, cx));
    }

    fn turn_page(&self, delta: isize, cx: &mut App) {
        let doc = self.browser.read_with(cx, |b, _| b.preview.view());
        if let Ok(Some(doc)) = doc {
            doc.update(cx, |doc: &mut document::Document, cx| {
                doc.step_page(delta, cx)
            });
        }
    }

    fn switch_region(&self, window: &mut Window) {
        window.focus(if self.focus.is_focused(window) {
            &self.viewer
        } else {
            &self.focus
        });
    }

    fn on_keys(&self, root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &Dismiss, window, _| {
            if this.focus.is_focused(window) {
                window.remove_window();
            } else {
                window.focus(&this.focus);
            }
        }))
        .on_action(cx.listener(|this, _: &TogglePreview, window, cx| {
            if this.focus.is_focused(window) || this.viewer.is_focused(window) {
                window.remove_window();
            } else {
                cx.propagate();
            }
        }))
        .on_key_up(cx.listener(|this, event: &KeyUpEvent, window, _| {
            let keys = window.bindings_for_action_in(&actions::MoveToTrash, &this.focus);
            let mut keys = keys.iter().flat_map(|binding| binding.keystrokes());
            if keys.any(|key| key.inner().key == event.keystroke.key) {
                this.trashing = false;
            }
        }))
        .on_action(cx.listener(|this, a: &MoveUp, window, cx| this.step(-1, a, window, cx)))
        .on_action(cx.listener(|this, a: &MoveDown, window, cx| this.step(1, a, window, cx)))
        .on_action(cx.listener(|this, a: &MoveLeft, _, cx| this.send(a, cx)))
        .on_action(cx.listener(|this, a: &MoveRight, _, cx| this.send(a, cx)))
        .on_action(cx.listener(|this, a: &Open, window, cx| this.send_unclaimed(a, window, cx)))
        .on_action(cx.listener(|this, _: &actions::MoveToTrash, window, cx| {
            if this.focus.is_focused(window) {
                if !std::mem::replace(&mut this.trashing, true) {
                    let _ = this
                        .browser
                        .update(cx, |browser, cx| browser.trash_previewed(cx));
                }
            } else {
                cx.propagate();
            }
        }))
        .on_action(
            cx.listener(|this, a: &actions::Undo, window, cx| this.send_unclaimed(a, window, cx)),
        )
        .on_action(
            cx.listener(|this, a: &actions::Redo, window, cx| this.send_unclaimed(a, window, cx)),
        )
        .on_action(cx.listener(|this, menu: &TextMenu, window, cx| {
            let _ = this
                .browser
                .update(cx, |browser, cx| browser.open_text_menu(menu, window, cx));
        }))
        .on_action(cx.listener(|this, _: &PageUp, _, cx| this.turn_page(-1, cx)))
        .on_action(cx.listener(|this, _: &PageDown, _, cx| this.turn_page(1, cx)))
        .on_action(
            cx.listener(|this, _: &regions::NextRegion, window, _| this.switch_region(window)),
        )
        .on_action(
            cx.listener(|this, _: &regions::PreviousRegion, window, _| this.switch_region(window)),
        )
        .on_action(|_: &regions::NextControl, window, _| window.focus_next())
        .on_action(|_: &regions::PreviousControl, window, _| window.focus_prev())
    }
}

impl Render for PreviewWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(browser) = self.browser.upgrade() else {
            return div().into_any_element();
        };
        let (panel, menu, title, theme) = browser.update(cx, |browser, cx| {
            browser.sync_preview(cx);
            browser.preview.apply_theme(&browser.theme, cx);
            let panel = browser.render_preview(window, cx);
            let menu = browser.render_menu(window, cx);
            let title = browser.preview.shown.as_ref().map(|s| &s.entry.name);
            (panel, menu, title.cloned(), browser.theme.clone())
        });
        if let Some(title) = title.filter(|title| *title != self.title) {
            window.set_window_title(&title);
            self.title = title;
        }
        frame::glass(window, &theme, false)
            .id("preview-window")
            .key_context("Preview")
            .track_focus(&self.focus)
            .map(|root| self.on_keys(root, cx))
            .child(panel)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(STRIP))
                    .occlude()
                    .child(frame::drag_surface())
                    .child(
                        div()
                            .absolute()
                            .right(px(6.))
                            .top(px((STRIP - BUTTON) / 2.))
                            .child(frame::controls(window, &theme)),
                    ),
            )
            .when(frame::floats(window), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(theme.line),
                )
                .children(frame::resize_handles())
            })
            .children(menu)
            .into_any_element()
    }
}

impl Browser {
    fn render_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let photo = self.preview.view::<photo::Photo>();
        let player = self.preview.view::<player::Player>();
        let kind = self.preview.viewer.as_ref().map(|slot| slot.key.viewer);
        let focused = self.preview.focus.is_focused(window);
        // By kind, so the next photo takes the same room before it loads.
        let marking = kind == Some(Viewer::Photo) && (focused || self.preview.mark_up.is_some());
        if focused && photo.is_some() {
            self.preview.mark_up = None;
        }
        let panel = self.preview_panel(cx);
        let Some(s) = self.preview.shown.clone() else {
            return panel.track_focus(&self.preview.focus);
        };
        let entry = &s.entry;
        let dimensions = photo
            .as_ref()
            .and_then(|photo| photo.read(cx).image_size())
            .or_else(|| player.as_ref()?.read(cx).frame_size())
            .or_else(|| self.details(&s)?.dimensions)
            .or_else(|| {
                let thumb = self.thumbs.get(&entry.path, entry.modified)?;
                Some((thumb.width, thumb.height))
            });
        let aspect = dimensions.map(|(w, h)| w.max(1) as f32 / h.max(1) as f32);
        let size = window.viewport_size();
        let area: (f32, f32) = (size.width.into(), size.height.into());
        self.preview.screen_px = (area.0.max(area.1) * window.scale_factor()).ceil() as u32;
        let room = room(area, if marking { TOOLS } else { 0. });
        let bar = if kind == Some(Viewer::Player) {
            BAR_H
        } else {
            0.
        };
        let picture = aspect.map(|aspect| fitted(room, aspect, bar));
        let art = picture.map_or_else(
            || {
                let side = room.width.min(room.height).min(ICON);
                centered(room, side, side)
            },
            |frame| Rect {
                height: frame.height - bar,
                ..frame
            },
        );
        let stage = match kind {
            Some(Viewer::Photo) => art,
            Some(Viewer::Player) => picture.map_or(room, |frame| {
                let Some(player) = &player else {
                    return frame;
                };
                let width = player.update(cx, |p, _| {
                    let width = frame.width.max(p.min_width().min(room.width));
                    p.pillared = width > frame.width;
                    width
                });
                centered(room, width, frame.height)
            }),
            _ => room,
        };
        let view = self.preview.viewer.as_ref().and_then(|v| v.view.clone());
        let text = match self.details(&s).map(|d| &d.body) {
            Some(Body::Text(lines) | Body::Hex(lines)) if self.preview.viewer.is_none() => {
                Some(lines.clone())
            }
            _ => None,
        };
        if let Some(photo) = &photo {
            // A loaded photo already owns its RenderImage, so it takes the
            // thumbnail's place at once.
            if !photo.read(cx).loading() {
                self.preview.arrival = Presence::shown();
            }
        } else if (view.is_some() || text.is_some())
            && !player.is_some_and(|player| player.read(cx).loading())
        {
            self.preview.arrival.show();
        }
        let opacity = self.preview.arrival.tick(window, cx).unwrap_or_default();
        let entered = self.preview.entrance.tick(window, cx).unwrap_or_default();
        let still = (opacity < 1.).then(|| {
            positioned(art)
                .opacity(1. - opacity)
                .child(self.still(entry, art))
                .children(self.plain_picture(&s))
        });
        let content = view.map(IntoElement::into_any_element).or_else(|| {
            let lines = text?;
            Some(text_block(lines, &self.theme, stage.width, stage.height).into_any_element())
        });
        let content = content.filter(|_| self.preview.arrival.is_shown());
        let framed = content.is_some();
        let content = content.map(|content| {
            positioned(stage)
                .opacity(opacity)
                .rounded(px(FRAME_R))
                .shadow(vec![surface::ring(self.theme.line, 1.)])
                .overflow_hidden()
                .child(content)
        });
        let panel = panel.child(self.caption(&s, cx)).child(
            div()
                .absolute()
                .top_0()
                .left(px(self.preview.side * SLIDE * (1. - entered)))
                .size_full()
                .opacity(FAINT + (1. - FAINT) * entered)
                .children(still)
                .children(content),
        );
        let Some(photo) = photo.filter(|_| framed) else {
            return panel.track_focus(&self.preview.focus);
        };
        // The photo tracks the viewer's focus itself.
        panel.when(marking, |panel| {
            panel.child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .right(px(INSET))
                    .top(px(STRIP))
                    .child(photo.update(cx, |photo, cx| photo.toolbar(room.width, cx))),
            )
        })
    }

    fn preview_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("preview")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                // Text keeps its selection for a right-click's menu.
                if event.button != MouseButton::Right {
                    window.focus(&this.preview.focus);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &TogglePreview, window, cx| {
                let player = this.preview.view::<player::Player>();
                match player.filter(|_| this.preview.focus.is_focused(window)) {
                    Some(player) => player.update(cx, |p, cx| p.toggle(cx)),
                    None => cx.propagate(),
                }
            }))
    }

    /// The thumbnail or icon, until the viewer is ready.
    fn still(&self, entry: &Entry, rect: Rect) -> AnyElement {
        if let Some(thumb) = self.thumbs.get(&entry.path, entry.modified) {
            return div()
                .size_full()
                .rounded(px(FRAME_R))
                .shadow(vec![surface::ring(self.theme.line, 1.)])
                .image_cache(self.preview.cache.clone())
                .child(
                    img(thumb.png.clone())
                        .size_full()
                        .rounded(px(FRAME_R))
                        .object_fit(ObjectFit::Fill),
                )
                .into_any_element();
        }
        let side = rect.width.min(rect.height);
        self.entry_art(entry, side)
    }

    fn plain_picture(&self, subject: &Subject) -> Option<Div> {
        let Body::Picture { png, .. } = &self.details(subject)?.body else {
            return None;
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .image_cache(self.preview.cache.clone())
                .child(
                    img(png.clone())
                        .size_full()
                        .rounded(px(FRAME_R))
                        .object_fit(ObjectFit::Contain),
                ),
        )
    }

    /// The line under the frame: the name and its facts from the left edge,
    /// Previous and Next at the right.
    fn caption(&self, s: &Subject, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let (at, count) = self.preview_place();
        let details = self.details(s);
        let size = details
            .and_then(|d| d.dimensions)
            .map(|(w, h)| format!("{w} × {h}"));
        let tags = self.tag_dots(&s.entry.path);
        let step = |icon, label, delta, cx: &mut Context<Self>| {
            chrome::tool(icon, label, count > 1, self).on_click(
                // The press gave the viewer the keyboard, and it stays there.
                cx.listener(move |this, _, _, cx| this.move_preview(delta, false, cx)),
            )
        };
        let note = match details.map(|d| &d.body) {
            Some(Body::Failed(note)) if self.preview.viewer.is_none() => Some(*note),
            _ => None,
        };
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(px(CAPTION))
            // The glyph in Next ends under the frame's edge.
            .pl(px(INSET))
            .pr(px(INSET - 7.))
            .flex()
            .items_center()
            .gap(px(12.))
            .text_size(px(12.))
            .text_color(t.fg2)
            .whitespace_nowrap()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight(650.))
                    .text_size(px(13.5))
                    .text_color(t.fg)
                    .child(body_text("caption-name", s.entry.name.clone(), t)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .children(size.map(|s| body_text("dimensions", s, t)))
                    .child(body_text("amount", s.amount(), t))
                    .children(tags)
                    .children(note.map(|note| body_text("failure", note, t))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .child(step("back", "Previous", -1, cx))
                    .when(count > 0, |d| {
                        d.child(body_text("position", format!("{at} of {count}"), t))
                    })
                    .child(step("forward", "Next", 1, cx)),
            )
    }
}

#[cfg(test)]
mod tests;
