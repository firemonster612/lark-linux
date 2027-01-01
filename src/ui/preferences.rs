//! The Settings dialog, with its sections listed at the left. Every change
//! applies and saves at once. While open it owns the keyboard: Up and Down
//! move, Tab goes from the section list to the controls and on to the
//! buttons, Left and Right adjust a slider or the default view and cross the
//! color schemes, Enter and Space toggle or choose, Escape closes.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    actions, div, prelude::*, px, AnyElement, Bounds, Context, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, ScrollHandle, Stateful, Window,
};

use crate::browse::settings::{step_within, Scrolling};
use crate::browse::view::View;

use super::app_actions::{self, Extension};
use super::browser::Browser;
use super::scroll;
use super::surface;
use super::text_field::TextField;
use super::theme::{self, Theme};
use super::widgets::controls::{self as ui, STRONG};
use super::widgets::dialog::{self, Modal};
use super::widgets::nav_row::{nav_glyph, nav_label, nav_row};
use super::widgets::{line_icon, tip};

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
        PrefsNextArea,
        PrefsPreviousArea,
        PrefsActivate,
        PrefsClose,
    ]
);

const SHEET_H: f32 = 576.;
const NAV_W: f32 = 200.;
/// The section list when it shows icons only, below this sheet width.
const NAV_NARROW_W: f32 = 60.;
/// There all eight sections fit the shortest window, 320 high.
const NARROW_ROW_H: f32 = 32.;
const NARROW: f32 = 600.;

pub(super) struct Preferences {
    section: Section,
    /// The keyboard is on the section list rather than the controls.
    in_nav: bool,
    /// The highlighted control, counting only rows of the section.
    row: usize,
    /// The last move came from the keyboard, so the highlight shows.
    keyboard: bool,
    pub(super) modal: Modal,
    nav_scroll: ScrollHandle,
    /// Color schemes to a row, as last drawn.
    columns: usize,
    /// Slider tracks, measured at paint for pointer math.
    tracks: [Rc<Cell<Bounds<Pixels>>>; Slider::COUNT],
    dragging: Option<Slider>,
    /// Installed extension actions, None until the scan finishes.
    extensions: Option<Vec<Extension>>,
    shortcuts: shortcuts::ShortcutEditor,
}

impl Preferences {
    fn show_section(&mut self, section: Section) {
        if self.section != section {
            self.section = section;
            self.row = 0;
            self.modal.scroll_to_top();
        }
        let at = Section::ALL.iter().position(|s| *s == section);
        self.nav_scroll.scroll_to_item(at.unwrap_or(0));
    }
}

impl dialog::Dialog for Preferences {
    const NAME: &'static str = "Preferences";
    const WIDTH: f32 = 784.;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.preferences.as_mut().map(|p| &mut p.modal)
    }

    /// The Shortcuts filter.
    fn text(b: &mut Browser, _: usize) -> Option<&mut TextField> {
        b.preferences.as_mut().map(|p| &mut p.shortcuts.filter)
    }

    /// Highlights the first match, which Enter records keys for.
    fn edited(b: &mut Browser, _: usize, _: &mut Context<Browser>) {
        if let Some(prefs) = b.prefs_mut() {
            prefs.row = 0;
            prefs.in_nav = false;
            prefs.modal.scroll_to_top();
        }
    }

    fn submit(b: &mut Browser, _: &mut Window, _: &mut Context<Browser>) {
        b.record_highlighted();
    }

    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_preferences(cx);
    }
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
            nav_scroll: ScrollHandle::new(),
            columns: 1,
            tracks: Default::default(),
            dragging: None,
            extensions: None,
            shortcuts: Default::default(),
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
        self.release_slider(cx);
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
            self.set_default_view(VIEWS[next as usize], cx);
        }
    }

    fn activate_control(&mut self, control: Control, cx: &mut Context<Self>) {
        match control {
            Control::Switch(switch) => self.flip(switch, cx),
            Control::Scheme(scheme) => self.set_scheme(scheme, cx),
            Control::DefaultView => self.step_default_view(1, true, cx),
            Control::Slider(_) => {}
            Control::Shown(choice) => self.flip_shown(choice.id, choice.on, cx),
            Control::Extension(id) => self.flip_shown(&id, true, cx),
            Control::Shortcut(id) => self.record_shortcut(id),
        }
    }

    /// Whether a slider is held. Its value is saved when it is let go.
    pub(super) fn holds_slider(&self) -> bool {
        self.preferences
            .as_ref()
            .is_some_and(|p| p.dragging.is_some())
    }

    fn release_slider(&mut self, cx: &mut Context<Self>) {
        let dragging = self.preferences.as_mut().map(|p| &mut p.dragging);
        if dragging.is_some_and(|d| d.take().is_some()) {
            self.save_settings(cx);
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
        let want = lo + ui::fraction_at(x, track) * (hi - lo);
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
    fn prefs_move(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prefs) = &self.preferences else {
            return;
        };
        let lines = self.preference_lines(prefs.section);
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        // From a button back to the rows. The filter keeps the keyboard.
        if prefs.modal.first().is_focused(window) {
            prefs.in_nav = false;
        } else {
            window.focus(&prefs.modal.focus);
        }
        if prefs.in_nav {
            let at = Section::ALL
                .iter()
                .position(|s| *s == prefs.section)
                .unwrap_or(0);
            let next = (at as isize + step).clamp(0, Section::ALL.len() as isize - 1);
            prefs.show_section(Section::ALL[next as usize]);
        } else {
            prefs.row = sections::vertical(&lines, prefs.columns, prefs.row, step);
            prefs.modal.reveal();
        }
        cx.notify();
    }

    fn prefs_side(&mut self, step: i32, cx: &mut Context<Self>) {
        let controls = self.preference_controls();
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        let (control, beside) = match &controls {
            Some((all, row)) => (
                all.get(*row),
                row.checked_add_signed(step as isize)
                    .filter(|&to| matches!(all.get(to), Some(Control::Scheme(_)))),
            ),
            None => (None, None),
        };
        match (prefs.in_nav, control) {
            (true, _) if step > 0 => {
                prefs.in_nav = false;
                prefs.modal.reveal();
            }
            (true, _) => {}
            (false, Some(Control::Slider(slider))) => self.step_slider(*slider, step, cx),
            (false, Some(Control::DefaultView)) => self.step_default_view(step as isize, false, cx),
            (false, Some(Control::Scheme(_))) if beside.is_some() => {
                prefs.row = beside.unwrap_or(prefs.row);
                prefs.modal.reveal();
            }
            (false, _) if step < 0 => prefs.in_nav = true,
            (false, _) => {}
        }
        cx.notify();
    }

    /// Tab: the sections, the controls, then each button, and round again.
    fn prefs_switch_area(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        let on_sheet = prefs.modal.focus.is_focused(window);
        if on_sheet && prefs.in_nav != back {
            prefs.in_nav = back;
            prefs.modal.reveal();
        } else if prefs.modal.step(back, window, cx) && !on_sheet {
            window.focus(&prefs.modal.focus);
            prefs.in_nav = !back;
        }
        cx.notify();
    }

    fn prefs_activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let control = self
            .preference_controls()
            .and_then(|(c, row)| c.get(row).cloned());
        let Some(prefs) = self.prefs_mut() else {
            return;
        };
        if !prefs.modal.focus.is_focused(window) {
            // A button has the keyboard and takes the key itself.
            return cx.propagate();
        }
        if prefs.in_nav {
            prefs.in_nav = false;
            prefs.modal.reveal();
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
        let viewport = window.viewport_size();
        let narrow = f32::from(viewport.width) - 2. * dialog::MARGIN < NARROW;
        let height = (f32::from(viewport.height) - 2. * dialog::MARGIN).min(SHEET_H);
        let nav_w = if narrow { NAV_NARROW_W } else { NAV_W };
        prefs.columns = if narrow { 3 } else { 4 };
        let prefs = self.preferences.as_ref()?;
        let t = &self.theme;
        // While a shortcut records, no binding may take its keys.
        let context = if prefs.shortcuts.recording.is_some() {
            "Recording"
        } else {
            "Preferences"
        };
        let content = div()
            .id("prefs")
            .key_context(context)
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
                match this.preferences.as_ref().and_then(|p| p.dragging) {
                    Some(slider) if e.pressed_button == Some(MouseButton::Left) => {
                        this.drag_slider(slider, e.position.x, cx)
                    }
                    _ => this.release_slider(cx),
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_slider(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_slider(cx)),
            )
            .on_action(cx.listener(|this, _: &PrefsUp, w, cx| this.prefs_move(-1, w, cx)))
            .on_action(cx.listener(|this, _: &PrefsDown, w, cx| this.prefs_move(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrefsHome, w, cx| this.prefs_move(-1000, w, cx)))
            .on_action(cx.listener(|this, _: &PrefsEnd, w, cx| this.prefs_move(1000, w, cx)))
            .on_action(cx.listener(|this, _: &PrefsLeft, _, cx| this.prefs_side(-1, cx)))
            .on_action(cx.listener(|this, _: &PrefsRight, _, cx| this.prefs_side(1, cx)))
            .on_action(cx.listener(|this, _: &PrefsNextArea, window, cx| {
                this.prefs_switch_area(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PrefsPreviousArea, window, cx| {
                this.prefs_switch_area(true, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &PrefsActivate, window, cx| this.prefs_activate(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PrefsClose, window, cx| {
                this.leave_filter_or_close(window, cx)
            }))
            .child(self.render_sections(prefs, narrow, nav_w, window, cx))
            .child(self.render_section(prefs, window, cx));
        Some(dialog::frame::<Preferences>(
            &prefs.modal,
            p,
            Some(nav_w),
            content,
            window,
            cx,
            t,
        ))
    }

    /// The section list, on the sheet's lower paper.
    fn render_sections(
        &self,
        prefs: &Preferences,
        narrow: bool,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let lit = prefs.in_nav && prefs.keyboard && prefs.modal.focus.is_focused(window);
        let rows = Section::ALL.map(|s| {
            let on = s == prefs.section;
            self.section_item(s, on, on && lit, narrow, cx)
        });
        let sections = scroll::vertical(
            div()
                .id("prefs-nav")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .px(px(12.))
                // The chosen row's shadow needs room under the title.
                .pt(px(if narrow { 8. } else { 4. }))
                .pb(px(if narrow { 8. } else { 12. }))
                .children(rows),
            Some(&prefs.nav_scroll),
            t.fg,
        );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .children((!narrow).then(|| dialog::title("Settings", t).px(px(20.))))
            .child(if narrow {
                // A scrollbar would touch the chips.
                sections.without_bars()
            } else {
                sections
            })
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
            .when(ring, |d| d.border_color(t.focus))
            .child(nav_glyph(s.icon(), on, t))
            .map(|d| {
                if narrow {
                    d.h(px(NARROW_ROW_H)).tooltip(tip(s.name(), t))
                } else {
                    d.child(nav_label(s.name()))
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(prefs) = &mut this.preferences {
                    prefs.show_section(s);
                    prefs.in_nav = true;
                    prefs.keyboard = false;
                    window.focus(&prefs.modal.focus);
                    cx.notify();
                }
            }))
    }

    /// The chosen section: its name, its settings in groups, and Done.
    fn render_section(
        &self,
        prefs: &Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let in_rows =
            prefs.modal.focus.is_focused(window) || prefs.modal.first().is_focused(window);
        let highlight = self.preference_controls().map(|(_, row)| row);
        let filter = (prefs.section == Section::Shortcuts)
            .then(|| self.render_shortcut_filter(prefs, window, cx));
        let mut next = 0;
        let mut place = || {
            let current = !prefs.in_nav && highlight == Some(next);
            next += 1;
            Place {
                ix: next - 1,
                current,
                lit: current && prefs.keyboard && in_rows,
            }
        };
        let mut body = div().gap(px(8.));
        let mut group: Vec<AnyElement> = Vec::new();
        for line in self.preference_lines(prefs.section) {
            if let Line::Row(row) = line {
                group.push(self.render_preference_row(prefs.section, place(), row, cx));
                continue;
            }
            if !group.is_empty() {
                body = body.child(ui::group(std::mem::take(&mut group), t));
            }
            body = match line {
                Line::Heading(text) => body.child(ui::heading(text).flex_none().pt(px(12.))),
                Line::Note(text) => body.child(ui::note(text, t).flex_none()),
                Line::Schemes(rows) => body.child(
                    div()
                        .flex_none()
                        .grid()
                        .grid_cols(prefs.columns as u16)
                        .gap(px(12.))
                        .children(
                            rows.into_iter()
                                .map(|row| self.render_scheme(place(), row, cx)),
                        ),
                ),
                Line::Row(_) => body,
            };
        }
        if !group.is_empty() {
            body = body.child(ui::group(group, t));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(dialog::title(prefs.section.name(), t))
            .children(filter.map(|filter| {
                div()
                    .flex_none()
                    .px(px(dialog::PAD))
                    .pt(px(4.))
                    .pb(px(12.))
                    .child(filter)
            }))
            .child(dialog::body(&prefs.modal, body, t))
            .child(dialog::actions(
                &prefs.modal,
                None,
                [ui::button("prefs-done", "Done", true, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.close_preferences(cx)))],
                t,
            ))
    }

    /// Makes the row at `ix` the highlighted one, as a click on it does.
    fn point_at_preference(&mut self, ix: usize, window: &mut Window) {
        if let Some(prefs) = &mut self.preferences {
            prefs.row = ix;
            prefs.in_nav = false;
            prefs.keyboard = false;
            if !prefs.modal.first().is_focused(window) {
                window.focus(&prefs.modal.focus);
            }
        }
    }

    fn render_preference_row(
        &self,
        section: Section,
        place: Place,
        row: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let s = &self.saved.settings;
        let Row {
            label,
            detail,
            control,
        } = row;
        let ix = place.ix;
        // Named by section, so a switch of the next one doesn't slide here.
        let id = (section.name(), ix);
        let widget: AnyElement = match &control {
            Control::Switch(switch) => {
                ui::switch(id, switch.on(s, scroll::settings(cx)), t).into_any_element()
            }
            Control::Shown(choice) => {
                ui::switch(id, s.shows(choice.id, choice.on), t).into_any_element()
            }
            Control::Extension(action) => {
                ui::switch(id, s.shows(action, true), t).into_any_element()
            }
            // Drawn as a preview, never in a row.
            Control::Scheme(_) => div().into_any_element(),
            Control::Slider(slider) => self.render_pref_slider(*slider, cx).into_any_element(),
            Control::DefaultView => self.render_view_choice(ix, cx).into_any_element(),
            Control::Shortcut(id) => self.render_shortcut(id, place.current, cx),
        };
        let clickable = !matches!(control, Control::Slider(_) | Control::DefaultView);
        let (hover, pressed) = (t.hover, t.fg.opacity(0.12));
        div()
            .id(("pref-row", ix))
            .relative()
            .px(px(7.))
            .rounded(px(5.))
            .border_2()
            .border_color(if place.lit {
                t.focus
            } else {
                gpui::transparent_black()
            })
            .when(clickable, |d| {
                d.hover(move |d| d.bg(hover)).active(move |d| d.bg(pressed))
            })
            .child(ui::setting(label, detail, widget, t))
            .when(place.lit, |d| d.child(ui::shown()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.point_at_preference(ix, window);
                if clickable {
                    this.activate_control(control.clone(), cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// A color scheme as a small window in its colors, over its name.
    fn render_scheme(&self, place: Place, row: Row, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let Row {
            label,
            detail,
            control,
        } = row;
        let (on, preview) = match &control {
            Control::Scheme(scheme) => (
                self.saved.settings.scheme == *scheme,
                theme::resolve(scheme, &self.saved.kde, self.saved.system_dark),
            ),
            _ => (false, t.clone()),
        };
        let edge = if place.lit {
            ui::ring_around(t)
        } else if on {
            vec![surface::ring(t.fg, 4.), surface::ring(t.window_bg, 2.)]
        } else {
            vec![surface::ring(ui::outline(t), 1.)]
        };
        let (ix, hover) = (place.ix, t.fg2);
        div()
            .id(("pref-scheme", ix))
            .group("scheme")
            .relative()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .tooltip(tip(detail.unwrap_or_else(|| label.clone()), t))
            .child(
                scheme_preview(&preview)
                    .shadow(edge)
                    .when(!on && !place.lit, |d| {
                        d.group_hover("scheme", move |d| d.shadow(vec![surface::ring(hover, 1.)]))
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.5))
                    .text_color(if on { t.fg } else { t.fg2 })
                    .when(on, |d| {
                        d.font_weight(STRONG).child(line_icon("check", 12., t.fg))
                    })
                    .child(div().min_w_0().truncate().child(label)),
            )
            .when(place.lit, |d| d.child(ui::shown()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.point_at_preference(ix, window);
                this.activate_control(control.clone(), cx);
                cx.notify();
            }))
    }

    /// The value, then its slider.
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
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(t.fg2)
                    .child(slider.label(value)),
            )
            .child(
                ui::slider(
                    ("pref-slider", slider as usize),
                    (f32::from(value) - lo) / (hi - lo),
                    track,
                    t,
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

    /// Icons, List and Columns in row `ix`, which has the keyboard for them.
    fn render_view_choice(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        ui::segments(
            "pref-view",
            [
                (View::Icons, "Icons"),
                (View::List, "List"),
                (View::Columns, "Columns"),
            ],
            self.saved.settings.default_view,
            cx.listener(move |this, view: &View, window, cx| {
                cx.stop_propagation();
                this.point_at_preference(ix, window);
                this.set_default_view(*view, cx);
            }),
            &self.theme,
        )
        .without_stop()
    }
}

/// Where a control is in its section, and whether the keyboard is on it.
#[derive(Clone, Copy)]
struct Place {
    ix: usize,
    /// The one Up and Down move from.
    current: bool,
    /// Shows the focus ring.
    lit: bool,
}

/// A tiny Lark in the scheme's colors: the places on the glass, and a paper
/// tile with a title and folders in the accent.
fn scheme_preview(theme: &Theme) -> gpui::Div {
    let (glass, _) = theme.glass(false);
    let bar = |w: f32, h: f32, color| div().flex_none().w(px(w)).h(px(h)).rounded_full().bg(color);
    let quiet = theme.fg2.opacity(0.6);
    let place = |on: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(3.))
            .h(px(9.))
            .px(px(3.))
            .rounded(px(2.))
            .when(on, |d| d.bg(theme.window_bg))
            .child(bar(3., 3., if on { theme.accent } else { quiet }))
            .child(bar(11., 2., if on { theme.fg } else { quiet }))
    };
    let folder = || {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.))
            .child(div().w(px(15.)).h(px(12.)).rounded(px(2.)).bg(theme.accent))
            .child(bar(13., 2., quiet))
    };
    div()
        .flex()
        .flex_none()
        .gap(px(5.))
        .w_full()
        .h(px(76.))
        .p(px(6.))
        .rounded(px(7.))
        .bg(glass)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .flex_none()
                .pt(px(1.))
                .children([place(true), place(false), place(false), place(false)]),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .p(px(7.))
                .rounded(px(4.))
                .bg(theme.window_bg)
                .shadow(surface::sheet(theme))
                .child(bar(28., 4., theme.fg))
                .child(
                    div()
                        .flex()
                        .gap(px(7.))
                        .children([folder(), folder(), folder()]),
                ),
        )
}
