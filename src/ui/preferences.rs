//! The Settings dialog, with its sections listed at the left. Every change
//! applies and saves at once. While open it owns the keyboard: Up and Down move, Tab switches between the section list and the
//! controls, Left and Right adjust a slider or the default view, Enter and
//! Space toggle or choose, Escape closes.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    actions, canvas, div, point, prelude::*, px, AnyElement, Bounds, BoxShadow, Context,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, ScrollHandle, Stateful, Window,
};

use crate::browse::settings::{step_within, Scrolling};
use crate::browse::view::View;

use super::app_actions::{self, Extension};
use super::browser::Browser;
use super::motion::Spring;
use super::scroll;
use super::surface;
use super::theme::{self, Theme};
use super::widgets::controls::{self as ui, STRONG};
use super::widgets::dialog::{self, Modal};
use super::widgets::nav_row::{nav_glyph, nav_label, nav_row};

pub(super) mod controls;
mod sections;
mod shortcuts;
use sections::{Control, Line, Row, Section, Slider, Switch};

actions!(
    lark,
    [
        PrefsUp,
        PrefsDown,
        PrefsLeft,
        PrefsRight,
        PrefsHome,
        PrefsEnd,
        PrefsSwitchArea,
        PrefsActivate,
        PrefsClose,
    ]
);

const SHEET_W: f32 = 760.;
const SHEET_H: f32 = 560.;
const NAV_W: f32 = 200.;
/// Below this sheet width the section list shows icons only.
const NARROW: f32 = 600.;
const SLIDER_W: f32 = 150.;
const THUMB: f32 = 16.;

pub(super) struct Preferences {
    section: Section,
    /// The keyboard is on the section list rather than the controls.
    in_nav: bool,
    /// The highlighted control, counting only rows of the section.
    row: usize,
    /// The last move came from the keyboard, so the highlight shows.
    keyboard: bool,
    pub(super) modal: Modal,
    scroll: ScrollHandle,
    /// Slider tracks, measured at paint for pointer math.
    tracks: [Rc<Cell<Bounds<Pixels>>>; Slider::COUNT],
    dragging: Option<Slider>,
    /// Installed extension actions, None until the scan finishes.
    extensions: Option<Vec<Extension>>,
    /// The row the user last changed in this section. Only its control
    /// animates, so opening the page or a section draws controls at rest.
    changed: Option<usize>,
    /// How far that control has moved to its new state.
    travel: Spring,
    shortcuts: shortcuts::ShortcutEditor,
}

impl Browser {
    /// Opens Settings, or focuses it when already open.
    pub(super) fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prefs) = self.preferences.as_ref().filter(|p| p.modal.is_open()) {
            return window.focus(&prefs.modal.focus);
        }
        let fallback = self.files_focus.clone();
        let previous = self.preferences.as_mut().map(|p| &mut p.modal);
        let modal = Modal::open(previous, &fallback, window, cx);
        self.preferences = Some(Preferences {
            section: Section::Appearance,
            in_nav: true,
            row: 0,
            keyboard: false,
            modal,
            scroll: ScrollHandle::new(),
            tracks: Default::default(),
            dragging: None,
            extensions: None,
            changed: None,
            travel: Spring::new(1.),
            shortcuts: shortcuts::ShortcutEditor::new(cx),
        });
        // Picks up schemes and extensions installed since the last scan.
        self.scan_schemes(cx);
        self.run(
            app_actions::installed,
            |this, found, cx| {
                if let Some(prefs) = &mut this.preferences {
                    prefs.extensions = Some(found);
                    cx.notify();
                }
            },
            cx,
        );
        cx.notify();
    }

    fn close_preferences(&mut self, cx: &mut Context<Self>) {
        if let Some(prefs) = &mut self.preferences {
            prefs.modal.close();
            cx.notify();
        }
    }

    // ----- Changing preferences -----

    fn flip(&mut self, switch: Switch, cx: &mut Context<Self>) {
        match switch {
            Switch::Translucent => self.flip_setting(|s| &mut s.translucent_window, cx),
            Switch::Tags => self.flip_setting(|s| &mut s.show_tags, cx),
            Switch::Drives => self.flip_setting(|s| &mut s.show_drives, cx),
            Switch::Storage => self.flip_setting(|s| &mut s.show_storage, cx),
            Switch::AppActions => self.flip_setting(|s| &mut s.show_app_actions, cx),
            Switch::RememberViews => self.toggle_remember_views(cx),
            Switch::ShowHidden => self.toggle_hidden_files(cx),
            Switch::FoldersFirst => self.toggle_folders_first(cx),
            Switch::TabPanes => self.flip_setting(|s| &mut s.tab_panes, cx),
            Switch::ReopenDesks => self.flip_setting(|s| &mut s.reopen_desks, cx),
            Switch::Momentum => self.flip_scrolling(|s| &mut s.momentum, cx),
            Switch::SmoothWheel => self.flip_scrolling(|s| &mut s.smooth_wheel, cx),
        }
    }

    fn flip_scrolling(&mut self, field: fn(&mut Scrolling) -> &mut bool, cx: &mut Context<Self>) {
        let mut settings = scroll::settings(cx);
        let value = field(&mut settings);
        *value = !*value;
        self.set_scrolling(settings, cx);
    }

    fn set_scrolling(&mut self, settings: Scrolling, cx: &mut Context<Self>) {
        scroll::set_settings(settings, cx);
        self.save_settings(cx);
        cx.notify();
    }

    fn step_slider(&mut self, slider: Slider, steps: i32, cx: &mut Context<Self>) {
        let mut scrolling = scroll::settings(cx);
        let (range, step) = slider.range();
        let changed = match slider {
            Slider::IconSize => return self.step_icon_size(steps, cx),
            Slider::SidebarWidth => return self.step_sidebar_width(steps, cx),
            Slider::TrackpadSpeed => step_within(&mut scrolling.trackpad_speed, range, step, steps),
            Slider::WheelLines => {
                let mut lines = scrolling.wheel_lines.unwrap_or(0);
                let changed = step_within(&mut lines, range, step, steps);
                scrolling.wheel_lines = (lines > 0).then_some(lines);
                changed
            }
        };
        if changed {
            self.set_scrolling(scrolling, cx);
        }
    }

    /// Moves the default view one place along Icons, List, Columns.
    fn step_default_view(&mut self, step: isize, wrap: bool, cx: &mut Context<Self>) {
        const VIEWS: [View; 3] = [View::Icons, View::List, View::Columns];
        let at = VIEWS
            .iter()
            .position(|v| *v == self.saved.settings.default_view)
            .unwrap_or(0) as isize;
        let next = if wrap {
            (at + step).rem_euclid(3)
        } else {
            (at + step).clamp(0, 2)
        };
        if next != at {
            self.mark_changed();
            self.set_default_view(VIEWS[next as usize], cx);
        }
    }

    /// Records the highlighted row as the one whose control should animate.
    fn mark_changed(&mut self) {
        if let Some(prefs) = &mut self.preferences {
            prefs.changed = Some(prefs.row);
            prefs.travel.jump(0.);
            prefs.travel.set(1.);
        }
    }

    fn activate_control(&mut self, control: Control, cx: &mut Context<Self>) {
        self.mark_changed();
        match control {
            Control::Switch(switch) => self.flip(switch, cx),
            Control::Scheme(scheme) => self.set_scheme(scheme, cx),
            Control::DefaultView => self.step_default_view(1, true, cx),
            Control::Slider(_) => {}
            Control::Shown(choice) => self.flip_shown(choice.id, choice.on, cx),
            Control::Extension(id) => self.flip_shown(&id, true, cx),
            Control::Shortcut(id) => self.record_shortcut(id),
            Control::ResetShortcuts => self.reset_all_shortcuts(cx),
        }
    }

    /// Sets a slider from a pointer at `x` over its track.
    fn drag_slider(&mut self, slider: Slider, x: Pixels, cx: &mut Context<Self>) {
        let Some(track) = self
            .preferences
            .as_ref()
            .map(|p| p.tracks[slider as usize].get())
        else {
            return;
        };
        let (range, step) = slider.range();
        let (lo, hi) = (f32::from(*range.start()), f32::from(*range.end()));
        let usable = (track.size.width - px(THUMB)).max(px(1.));
        let fraction = ((x - track.left() - px(THUMB / 2.)) / usable).clamp(0., 1.);
        let want = lo + fraction * (hi - lo);
        let current = f32::from(slider.value(&self.saved.settings, scroll::settings(cx)));
        let steps = ((want - current) / f32::from(step)).round() as i32;
        self.step_slider(slider, steps, cx);
    }

    // ----- Keyboard -----

    fn prefs_mut(&mut self) -> Option<&mut Preferences> {
        let prefs = self.preferences.as_mut()?;
        prefs.keyboard = true;
        Some(prefs)
    }

    /// Up and Down by one (`step` of ±1), or Home and End (±large).
    fn prefs_move(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.preference_controls().map_or(0, |(c, _)| c.len());
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        if prefs.in_nav {
            let at = Section::ALL
                .iter()
                .position(|s| *s == prefs.section)
                .unwrap_or(0);
            let next = (at as isize + step).clamp(0, Section::ALL.len() as isize - 1);
            prefs.section = Section::ALL[next as usize];
            prefs.row = 0;
            prefs.changed = None;
            prefs.scroll = ScrollHandle::new();
        } else if count > 0 {
            let row = prefs.row.min(count - 1) as isize;
            prefs.row = (row + step).clamp(0, count as isize - 1) as usize;
        }
        self.reveal_preference_row();
        cx.notify();
    }

    /// Scrolls the highlighted control into view.
    fn reveal_preference_row(&self) {
        let Some(prefs) = &self.preferences else {
            return;
        };
        let lines = self.preference_lines(prefs.section);
        let child = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| matches!(l, Line::Row(_)))
            .nth(prefs.row)
            .map(|(i, _)| i);
        if let (Some(child), false) = (child, prefs.in_nav) {
            prefs.scroll.scroll_to_item(child);
        }
    }

    fn prefs_side(&mut self, step: i32, cx: &mut Context<Self>) {
        let control = self.preference_controls().map(|(c, row)| c[row].clone());
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        match (prefs.in_nav, control) {
            (true, _) if step > 0 => prefs.in_nav = false,
            (true, _) => {}
            (false, Some(Control::Slider(slider))) => self.step_slider(slider, step, cx),
            (false, Some(Control::DefaultView)) => self.step_default_view(step as isize, false, cx),
            (false, _) if step < 0 => prefs.in_nav = true,
            (false, _) => {}
        }
        cx.notify();
    }

    fn prefs_switch_area(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prefs) = self.prefs_mut() {
            prefs.in_nav = !prefs.in_nav;
            // Leaves the Shortcuts filter, whose own keys would keep the
            // keyboard there.
            if prefs.shortcuts.filter_focus.is_focused(window) {
                window.focus(&prefs.modal.focus);
            }
        }
        self.reveal_preference_row();
        cx.notify();
    }

    fn prefs_activate(&mut self, cx: &mut Context<Self>) {
        let control = self.preference_controls().map(|(c, row)| c[row].clone());
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        if prefs.in_nav {
            prefs.in_nav = false;
            self.reveal_preference_row();
        } else if let Some(control) = control {
            self.activate_control(control, cx);
        }
        cx.notify();
    }

    // ----- Rendering -----

    pub(super) fn render_preferences(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prefs = self.preferences.as_mut()?;
        let Some(p) = prefs.modal.tick(window, cx) else {
            self.preferences = None;
            return None;
        };
        let travel = prefs.travel.tick(window, cx);
        let prefs = self.preferences.as_ref()?;
        let (section, in_nav, keyboard) = (prefs.section, prefs.in_nav, prefs.keyboard);
        let (focus, scroll) = (prefs.modal.focus.clone(), prefs.scroll.clone());
        let viewport = window.viewport_size();
        let narrow = f32::from(viewport.width) - 48. < NARROW;
        let height = (f32::from(viewport.height) - 48.).min(SHEET_H);
        let t = &self.theme;

        let nav = div()
            .id("prefs-nav")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(if narrow { 56. } else { NAV_W }))
            .h_full()
            .p(px(10.))
            .bg(t.paper_low)
            .child(
                div()
                    .h(px(46.))
                    .px(px(8.))
                    .pt(px(10.))
                    .text_size(px(16.))
                    .font_weight(STRONG)
                    .when(!narrow, |d| d.child("Settings")),
            )
            .children(Section::ALL.iter().map(|&s| {
                let on = s == section;
                self.section_item(s, on, on && in_nav && keyboard, narrow, cx)
            }));

        let highlight = self.preference_controls().map(|(_, row)| row);
        let mut next = 0;
        let lines: Vec<AnyElement> = self
            .preference_lines(section)
            .into_iter()
            .map(|line| match line {
                Line::Heading(text) => ui::heading(text).into_any_element(),
                Line::Note(text) => ui::note(text, t).py(px(6.)).into_any_element(),
                Line::Filter => self.render_shortcut_filter(window, cx),
                Line::Row(row) => {
                    let ix = next;
                    next += 1;
                    let lit = !in_nav && keyboard && highlight == Some(ix);
                    self.render_preference_row(ix, row, lit, travel, cx)
                }
            })
            .collect();

        let content = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(dialog::body(
                div().id("prefs-rows").flex_1().pt(px(14.)).children(lines),
                Some(&scroll),
                t,
            ))
            .child(dialog::actions(
                None,
                [ui::button("prefs-done", "Done", true, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.close_preferences(cx)))],
            ));

        // While a shortcut records, no binding may take its keys.
        let recording = self
            .preferences
            .as_ref()
            .is_some_and(|p| p.shortcuts.recording.is_some());
        let sheet = div()
            .id("prefs")
            .key_context(if recording {
                "Recording"
            } else {
                "Preferences"
            })
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, e, window, cx| {
                if this
                    .preferences
                    .as_ref()
                    .is_some_and(|p| p.section == Section::Shortcuts)
                {
                    this.shortcut_key(e, window, cx);
                }
            }))
            .flex()
            .h(px(height))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some(prefs) = &mut this.preferences else {
                    return;
                };
                match prefs.dragging {
                    Some(slider) if e.pressed_button == Some(MouseButton::Left) => {
                        this.drag_slider(slider, e.position.x, cx)
                    }
                    Some(_) => prefs.dragging = None,
                    None => {}
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(prefs) = &mut this.preferences {
                        prefs.dragging = None;
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &PrefsUp, _, cx| this.prefs_move(-1, cx)))
            .on_action(cx.listener(|this, _: &PrefsDown, _, cx| this.prefs_move(1, cx)))
            .on_action(cx.listener(|this, _: &PrefsHome, _, cx| this.prefs_move(-1000, cx)))
            .on_action(cx.listener(|this, _: &PrefsEnd, _, cx| this.prefs_move(1000, cx)))
            .on_action(cx.listener(|this, _: &PrefsLeft, _, cx| this.prefs_side(-1, cx)))
            .on_action(cx.listener(|this, _: &PrefsRight, _, cx| this.prefs_side(1, cx)))
            .on_action(cx.listener(|this, _: &PrefsSwitchArea, window, cx| {
                this.prefs_switch_area(window, cx)
            }))
            .on_action(cx.listener(|this, _: &PrefsActivate, _, cx| this.prefs_activate(cx)))
            .on_action(cx.listener(|this, _: &PrefsClose, window, cx| {
                this.leave_filter_or_close(window, cx)
            }))
            .child(nav)
            .child(content);

        Some(dialog::frame(
            &self.preferences.as_ref()?.modal,
            p,
            SHEET_W,
            sheet,
            cx.listener(|this, _, _, cx| this.close_preferences(cx)),
            window,
            t,
        ))
    }

    /// A section in the list, drawn as a place. The dialog keeps the
    /// keyboard, so the row is no tab stop and `ring` shows its focus.
    fn section_item(
        &self,
        s: Section,
        on: bool,
        ring: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = &self.theme;
        nav_row(s.name(), on, t)
            .tab_stop(false)
            .when(ring, |d| d.border_color(t.accent))
            .child(nav_glyph(s.icon(), on, t))
            .when(!narrow, |d| d.child(nav_label(s.name())))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(prefs) = &mut this.preferences {
                    if prefs.section != s {
                        prefs.section = s;
                        prefs.row = 0;
                        prefs.changed = None;
                        prefs.scroll = ScrollHandle::new();
                    }
                    prefs.in_nav = true;
                    prefs.keyboard = false;
                    cx.notify();
                }
            }))
    }

    fn render_preference_row(
        &self,
        ix: usize,
        Row {
            label,
            detail,
            control,
        }: Row,
        lit: bool,
        travel: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let s = &self.saved.settings;
        let swatch = match &control {
            Control::Scheme(scheme) => Some(scheme_swatch(&theme::resolve(
                scheme,
                self.saved.kde.as_ref(),
                self.saved.system_dark,
            ))),
            _ => None,
        };
        let moved = self.preferences.as_ref().and_then(|p| p.changed) == Some(ix);
        let travel = if moved { travel } else { 1. };
        let widget: AnyElement = match &control {
            Control::Switch(switch) => {
                ui::switch(switch.on(s, scroll::settings(cx)), travel, t).into_any_element()
            }
            Control::Scheme(scheme) => ui::radio(s.scheme == *scheme, t).into_any_element(),
            Control::Slider(slider) => self.render_pref_slider(*slider, cx).into_any_element(),
            Control::DefaultView => self.render_view_choice(ix, cx).into_any_element(),
            Control::Shown(choice) => {
                ui::switch(s.shows(choice.id, choice.on), travel, t).into_any_element()
            }
            Control::Extension(id) => ui::switch(s.shows(id, true), travel, t).into_any_element(),
            Control::Shortcut(id) => self.render_shortcut(id, cx),
            Control::ResetShortcuts => self.render_reset_all(cx),
        };
        let clickable = !matches!(control, Control::Slider(_) | Control::DefaultView);
        let hover = t.hover;
        div()
            .id(("pref-row", ix))
            .flex()
            .items_center()
            .gap(px(12.))
            .mx(px(-8.))
            .px(px(8.))
            .rounded(px(6.))
            .when(clickable, |d| d.hover(move |d| d.bg(hover)))
            .when(lit, |d| d.bg(t.hover))
            .children(swatch)
            .child(ui::setting(label, detail, widget, t).flex_1())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(prefs) = &mut this.preferences {
                    prefs.row = ix;
                    prefs.in_nav = false;
                    prefs.keyboard = false;
                }
                if clickable {
                    this.activate_control(control.clone(), cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// A track in rule color filled with ink up to a white knob, and the
    /// value beside it.
    fn render_pref_slider(&self, slider: Slider, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let track = self
            .preferences
            .as_ref()
            .map(|p| p.tracks[slider as usize].clone())
            .unwrap_or_default();
        let (range, _) = slider.range();
        let value = slider.value(&self.saved.settings, scroll::settings(cx));
        let (lo, hi) = (f32::from(*range.start()), f32::from(*range.end()));
        let thumb_x = (f32::from(value) - lo) / (hi - lo) * (SLIDER_W - THUMB);
        let bar = |w: f32, color| {
            div()
                .absolute()
                .top(px(8.))
                .w(px(w))
                .h(px(4.))
                .rounded_full()
                .bg(color)
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .w(px(48.))
                    .text_right()
                    .text_size(px(12.5))
                    .text_color(t.fg2)
                    .child(slider.label(value)),
            )
            .child(
                div()
                    .id(("pref-slider", slider as usize))
                    .relative()
                    .w(px(SLIDER_W))
                    .h(px(20.))
                    .child(
                        canvas(move |bounds, _, _| track.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .child(bar(SLIDER_W, t.fg.opacity(0.15)))
                    .child(bar(thumb_x + THUMB / 2., t.fg))
                    .child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .left(px(thumb_x))
                            .size(px(THUMB))
                            .rounded_full()
                            .bg(gpui::white())
                            .shadow(vec![BoxShadow {
                                color: gpui::hsla(0., 0., 0., 0.3),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(3.),
                                spread_radius: px(0.),
                            }]),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if let Some(prefs) = &mut this.preferences {
                                prefs.dragging = Some(slider);
                            }
                            this.drag_slider(slider, e.position.x, cx);
                        }),
                    ),
            )
    }

    /// Icons, List and Columns as segmented choices in row `ix`.
    fn render_view_choice(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let current = self.saved.settings.default_view;
        let views = [
            (View::Icons, "Icons"),
            (View::List, "List"),
            (View::Columns, "Columns"),
        ];
        ui::segments(t).children(views.into_iter().map(|(view, name)| {
            ui::segment(name, name, view == current, t).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(prefs) = &mut this.preferences {
                        prefs.row = ix;
                        prefs.changed = Some(ix);
                    }
                    this.set_default_view(view, cx);
                },
            ))
        }))
    }
}

/// A tiny window in the scheme's colors: glass, a paper sheet, ink and the
/// accent.
fn scheme_swatch(theme: &Theme) -> impl IntoElement {
    let (glass, _) = theme.glass(false);
    div()
        .flex()
        .flex_none()
        .gap(px(3.))
        .w(px(40.))
        .h(px(28.))
        .p(px(3.))
        .rounded(px(5.))
        .bg(glass)
        .shadow(vec![surface::ring(theme.line, 1.)])
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .w(px(8.))
                .pt(px(2.))
                .child(div().h(px(3.)).rounded_full().bg(theme.accent))
                .child(div().h(px(3.)).rounded_full().bg(theme.fg2.opacity(0.6))),
        )
        .child(
            div()
                .flex_1()
                .rounded(px(2.))
                .bg(theme.window_bg)
                .p(px(3.))
                .child(div().w(px(12.)).h(px(3.)).rounded_full().bg(theme.fg)),
        )
}
