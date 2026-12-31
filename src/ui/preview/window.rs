//! The preview's own window, kept above the Lark window it came from. It
//! shows the selection of that window's folder, which keeps the keys until a
//! click or F6 gives them to the viewer.
use super::*;
use crate::browse::session::Geometry;
use crate::ui::{actions, frame, menu::TextMenu, regions, window_options};
use gpui::{
    rgb, Action, AnyWindowHandle, Div, KeyUpEvent, MouseButton, MouseDownEvent, Stateful,
    Subscription, WeakEntity, WindowBackgroundAppearance, WindowKind, WindowOptions,
};

/// The drag strip along the top, which holds the window controls.
const STRIP: f32 = 36.;
const CAPTION: f32 = 92.;
const TOOLS: f32 = 76.;

/// The picture's place in a `w`x`h` window, above its caption.
fn contain((w, h): (f32, f32), aspect: Option<f32>, editing: bool) -> Rect {
    let extra = if editing { TOOLS } else { 0. };
    let room = (h - CAPTION - 72. - extra).max(1.);
    let max_w = (w - 64.).max(1.);
    let (width, height) = if let Some(r) = aspect {
        (max_w.min(room * r), room.min(max_w / r))
    } else {
        let side = max_w.min(room).min(200.);
        (side, side)
    };
    Rect {
        x: (w - width) / 2.,
        y: extra + ((h - extra - height - CAPTION) / 2.).max(40.),
        width,
        height,
    }
}

fn viewer_area((w, h): (f32, f32)) -> Rect {
    Rect {
        x: 24.,
        y: 48.,
        width: (w - 48.).max(1.),
        height: (h - 48. - 124.).max(1.),
    }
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
            browser.sync_preview(window, cx);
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
                            .top(px(6.))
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
        let focused = self.preview.focus.is_focused(window);
        let editing = photo.is_some() && (focused || self.preview.mark_up.is_some());
        if focused && photo.is_some() {
            self.preview.mark_up = None;
        }
        let panel = self.preview_panel(cx);
        let Some(s) = self.preview.shown.clone() else {
            return panel.track_focus(&self.preview.focus);
        };
        let entry = &s.entry;
        let dimensions = self.details(&s).and_then(|d| d.dimensions).or_else(|| {
            let thumb = self.thumbs.get(&entry.path, entry.modified)?;
            Some((thumb.width, thumb.height))
        });
        let aspect = dimensions.map(|(w, h)| w.max(1) as f32 / h.max(1) as f32);
        let size = window.viewport_size();
        let area = (size.width.into(), size.height.into());
        let art = contain(area, aspect, editing);
        let view = self.preview.viewer.as_ref().and_then(|v| v.view.clone());
        let text = match self.details(&s).map(|d| &d.body) {
            Some(Body::Text(lines) | Body::Hex(lines)) if self.preview.viewer.is_none() => {
                Some(lines.clone())
            }
            _ => None,
        };
        let stage = if (view.is_some() && photo.is_none()) || text.is_some() {
            viewer_area(area)
        } else {
            art
        };
        let caption = stage.y + stage.height + 22.;
        let spring = self
            .preview
            .caption
            .get_or_insert_with(|| Spring::new(caption));
        spring.set(caption);
        let top = spring.tick(window, cx);
        let mut panel = panel.child(self.caption(&s, top, cx));
        if let Some(photo) = &photo {
            // A loaded photo already owns its RenderImage. Paint it in place
            // of the print without layering two shadows.
            if !photo.read(cx).loading() {
                self.preview.arrival = Presence::shown();
            }
        } else if view.is_some() || text.is_some() {
            self.preview.arrival.show();
        }
        let opacity = self.preview.arrival.tick(window, cx).unwrap_or_default();
        if opacity < 1. {
            panel = panel.child(
                positioned(art)
                    .opacity(1. - opacity)
                    .child(self.still(entry, art))
                    .children(self.plain_picture(&s)),
            );
        }
        let content = view.map(IntoElement::into_any_element).or_else(|| {
            let lines = text?;
            Some(text_block(lines, &self.theme, stage.width, stage.height).into_any_element())
        });
        let Some(content) = content.filter(|_| self.preview.arrival.is_shown()) else {
            return panel.track_focus(&self.preview.focus);
        };
        panel = panel.child(
            positioned(stage)
                .opacity(opacity)
                .rounded(px(2.))
                .shadow(surface::print(&self.theme))
                .overflow_hidden()
                .child(content),
        );
        let Some(photo) = photo else {
            return panel.track_focus(&self.preview.focus);
        };
        // The photo tracks the viewer's focus itself.
        panel.when(editing, |panel| {
            panel.child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .top(px(stage.y - TOOLS - 4.))
                    .child(photo.update(cx, |photo, cx| photo.toolbar(cx))),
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
            return print(rect.width, rect.height, &self.theme)
                .image_cache(self.preview.cache.clone())
                .child(
                    img(thumb.png.clone())
                        .size_full()
                        .rounded(px(2.))
                        .object_fit(ObjectFit::Fill),
                )
                .into_any_element();
        }
        let side = rect.width.min(rect.height);
        self.entry_art(entry, side, crate::ui::widgets::ArtStyle::Small)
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
                        .rounded(px(2.))
                        .object_fit(ObjectFit::Contain),
                ),
        )
    }

    fn caption(&self, s: &Subject, top: f32, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let (at, count) = self.preview_place();
        let details = self.details(s);
        let size = details
            .and_then(|d| d.dimensions)
            .map(|(w, h)| format!("{w} × {h}"));
        let tags = self.saved.settings.tags(&s.entry.path).map(|tag| {
            div()
                .size(px(9.))
                .mx(px(2.))
                .rounded_full()
                .bg(rgb(tag.color()))
        });
        let step = |icon, label, delta, cx: &mut Context<Self>| {
            chrome::tool(icon, label, count > 1, self).on_click(cx.listener(
                move |this, _, window, cx| {
                    window.focus(&this.preview.window_focus);
                    this.move_preview(delta, false, cx);
                },
            ))
        };
        let note = match details.map(|d| &d.body) {
            Some(Body::Failed(note)) if self.preview.viewer.is_none() => Some(*note),
            _ => None,
        };
        div()
            .absolute()
            .top(px(top))
            .left(px(20.))
            .right(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .text_color(t.fg2)
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_weight(FontWeight(650.))
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .text_color(t.fg)
                    .child(body_text("caption-name", s.entry.name.clone(), t)),
            )
            .child(
                div()
                    .mt(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(18.))
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .whitespace_nowrap()
                    .children(size.map(|s| body_text("dimensions", s, t)))
                    .child(body_text("amount", s.amount(), t))
                    .when(
                        self.saved.settings.tags(&s.entry.path).next().is_some(),
                        |d| d.child(div().flex().items_center().children(tags)),
                    ),
            )
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(step("back", "Previous", -1, cx))
                    .when(count > 0, |d| {
                        d.child(body_text("position", format!("{at} of {count}"), t))
                    })
                    .child(step("forward", "Next", 1, cx)),
            )
            .children(note.map(|note| {
                div()
                    .text_size(px(12.))
                    .child(body_text("failure", note, t))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn print_and_caption_fit_the_window() {
        let area = (900., 640.);
        let landscape = contain(area, Some(1.5), false);
        assert_eq!((landscape.width, landscape.height), (714., 476.));
        assert_eq!(landscape.x * 2. + landscape.width, 900.);
        assert_eq!(landscape.y, 40.);
        assert_eq!(contain(area, Some(0.5), false).height, 476.);
        assert_eq!(contain(area, Some(0.5), true).y, 40. + TOOLS);
        assert_eq!(contain(area, None, false).width, 200.);
    }
}
