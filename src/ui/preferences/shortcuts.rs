//! Settings' Shortcuts section: every command with its keys, under a field
//! that filters them by name or key. A click on a command, or Enter on it,
//! records the next key combination. Keys another command has are named
//! first, and pressing them again moves them over. Escape cancels. The
//! filter is the dialog's text box, so Enter in it records the first match.

use std::collections::BTreeMap;

use gpui::{div, prelude::*, px, AnyElement, Context, KeyDownEvent, SharedString, Window};

use super::super::browser::Browser;
use super::super::keymap::{self, Area};
use super::super::text_field::TextField;
use super::super::widgets::controls as ui;
use super::super::widgets::dialog::{text_box, Dialog, TextBox};
use super::sections::{Control, Line, Row};
use super::Preferences;

/// Shortcut editing while Settings is open.
#[derive(Default)]
pub(super) struct ShortcutEditor {
    pub(super) filter: TextField,
    /// The command whose keys the next key combination sets.
    pub(super) recording: Option<&'static str>,
    /// Keys pressed while recording that another command has: the keys and
    /// that command.
    clash: Option<(String, &'static str)>,
    reset: Option<Vec<(String, &'static str)>>,
}

/// Whether `query`, already lowercase, is in the command's name or keys.
/// Keys match written either way, as "ctrl+t" or "ctrl-t".
fn matches(label: &str, keys: &[String], query: &str) -> bool {
    let query = query.trim();
    let as_keys = query.replace('-', "+");
    label.to_lowercase().contains(query)
        || keys
            .iter()
            .any(|k| keymap::display(k).to_lowercase().contains(&as_keys))
}

fn reset_clash(
    id: &str,
    defaults: &[&str],
    changes: &BTreeMap<String, Vec<String>>,
    accepted: &[(String, &'static str)],
) -> Option<(String, &'static str)> {
    let mut staged = changes.clone();
    for (key, other) in accepted {
        let mut keys = keymap::keys_of(other, &staged);
        keys.retain(|k| k != key);
        staged.insert((*other).to_owned(), keys);
    }
    defaults
        .iter()
        .find_map(|&key| keymap::clash(id, key, &staged).map(|other| (key.to_owned(), other.id)))
}

impl Browser {
    fn editor(&self) -> Option<&ShortcutEditor> {
        self.preferences.as_ref().map(|p| &p.shortcuts)
    }

    fn editor_mut(&mut self) -> Option<&mut ShortcutEditor> {
        self.preferences.as_mut().map(|p| &mut p.shortcuts)
    }

    /// Each area's commands that match the filter.
    pub(super) fn shortcut_lines(&self) -> Vec<Line> {
        let Some(editor) = self.editor() else {
            return Vec::new();
        };
        let changes = self.saved.settings.shortcuts();
        let query = editor.filter.text().to_lowercase();
        let mut lines = Vec::new();
        let commands = keymap::commands();
        for area in Area::ALL {
            let rows: Vec<Line> = commands
                .iter()
                .filter(|c| c.area == area)
                .filter(|c| matches(c.label, &keymap::keys_of(c.id, changes), &query))
                .map(|c| {
                    Line::Row(Row {
                        label: c.label.into(),
                        detail: self.recording_note(c.id),
                        control: Control::Shortcut(c.id),
                    })
                })
                .collect();
            if !rows.is_empty() {
                lines.push(Line::Heading(area.name()));
                lines.extend(rows);
            }
        }
        if lines.is_empty() {
            lines.push(Line::Note("No command or keys match."));
        }
        lines
    }

    /// What to press, or whose keys were pressed, while `id` records.
    fn recording_note(&self, id: &str) -> Option<SharedString> {
        let editor = self.editor()?;
        if editor.recording != Some(id) {
            return None;
        }
        let text = match &editor.clash {
            Some((keys, other)) => {
                let label = keymap::commands()
                    .into_iter()
                    .find(|c| c.id == *other)
                    .map_or("another command", |c| c.label);
                format!(
                    "{} is used by {label}. Press it again to use it here, or Escape to cancel.",
                    keymap::display(keys)
                )
            }
            None => "Press the new keys, or Escape to cancel.".into(),
        };
        Some(text.into())
    }

    /// The filter and Reset all, above the list.
    pub(super) fn render_shortcut_filter(
        &self,
        prefs: &Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let look = TextBox {
            placeholder: "Filter by name or keys",
            ..TextBox::default()
        };
        let filter = &prefs.shortcuts.filter;
        let changed = !self.saved.settings.shortcuts().is_empty();
        div()
            .flex()
            .gap(px(8.))
            .child(text_box::<Preferences>(0, filter, look, &prefs.modal, window, cx, t).flex_1())
            .child(
                ui::button("reset-all-shortcuts", "Reset all", false, changed, t)
                    .why("Every command has its default keys", t)
                    .when(changed, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.reset_all_shortcuts(cx)))
                    }),
            )
    }

    /// Escape in the filter clears it first.
    pub(super) fn leave_filter_or_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prefs) = &mut self.preferences else {
            return;
        };
        let filter = &mut prefs.shortcuts.filter;
        if prefs.modal.first().is_focused(window) && !filter.text().is_empty() {
            *filter = TextField::default();
            prefs.row = 0;
            cx.notify();
        } else {
            self.close_preferences(cx);
        }
    }

    /// Starts recording keys for the highlighted command.
    pub(super) fn record_highlighted(&mut self) {
        if let Some((controls, row)) = self.preference_controls() {
            if let Some(Control::Shortcut(id)) = controls.get(row) {
                self.record_shortcut(id);
            }
        }
    }

    pub(super) fn record_shortcut(&mut self, id: &'static str) {
        if let Some(prefs) = &mut self.preferences {
            // Off the filter, which would type the keys.
            prefs.modal.focus_sheet();
            let editor = &mut prefs.shortcuts;
            editor.recording = Some(id);
            editor.reset = None;
            editor.clash = None;
        }
    }

    /// While recording, takes the key combination pressed. In Shortcuts
    /// otherwise, a printable key starts filtering.
    pub(super) fn shortcut_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor() else {
            return;
        };
        let Some(id) = editor.recording else {
            let m = e.keystroke.modifiers;
            let typed = e.keystroke.key_char.is_some() && !m.control && !m.alt && !m.platform;
            if let Some(prefs) = self.preferences.as_mut().filter(|_| typed) {
                window.focus(&prefs.modal.first());
                prefs.shortcuts.filter.key(&e.keystroke, || None);
                Preferences::edited(self, 0, cx);
                cx.stop_propagation();
                cx.notify();
            }
            return;
        };
        cx.stop_propagation();
        let stroke = &e.keystroke;
        if stroke.key == "escape" && !stroke.modifiers.modified() {
            if let Some(editor) = self.editor_mut() {
                editor.recording = None;
                editor.clash = None;
                editor.reset = None;
            }
            return cx.notify();
        }
        // A modifier alone waits for the rest of the combination.
        let Some(keys) = keymap::parse(&stroke.unparse()) else {
            return;
        };
        if let Some(mut accepted) = editor.reset.clone() {
            if let Some((key, other)) = editor.clash.as_ref().filter(|(key, _)| *key == keys) {
                accepted.push((key.clone(), *other));
                self.finish_shortcut_reset(id, accepted, cx);
            }
            return;
        }
        let changes = self.saved.settings.shortcuts().clone();
        if let Some(other) = keymap::clash(id, &keys, &changes) {
            let pressed_again = self
                .editor()
                .and_then(|e| e.clash.as_ref())
                .is_some_and(|(k, o)| *k == keys && *o == other.id);
            if !pressed_again {
                if let Some(editor) = self.editor_mut() {
                    editor.clash = Some((keys, other.id));
                }
                return cx.notify();
            }
            let rest = keymap::keys_of(other.id, &changes)
                .into_iter()
                .filter(|k| *k != keys)
                .collect();
            let defaults = keymap::defaults(other.id);
            self.saved.settings.set_shortcut(other.id, rest, &defaults);
        }
        let defaults = keymap::defaults(id);
        self.saved.settings.set_shortcut(id, vec![keys], &defaults);
        if let Some(editor) = self.editor_mut() {
            editor.recording = None;
            editor.clash = None;
        }
        self.shortcuts_changed(cx);
    }

    /// Gives `id` its default keys again once each clash has been confirmed.
    fn finish_shortcut_reset(
        &mut self,
        id: &'static str,
        accepted: Vec<(String, &'static str)>,
        cx: &mut Context<Self>,
    ) {
        let changes = self.saved.settings.shortcuts();
        let defaults = keymap::defaults(id);
        if let Some(clash) = reset_clash(id, &defaults, changes, &accepted) {
            self.record_shortcut(id);
            if let Some(editor) = self.editor_mut() {
                editor.clash = Some(clash);
                editor.reset = Some(accepted);
            }
            return cx.notify();
        }
        for (key, other) in accepted {
            let rest = keymap::keys_of(other, self.saved.settings.shortcuts())
                .into_iter()
                .filter(|k| *k != key)
                .collect();
            self.saved
                .settings
                .set_shortcut(other, rest, &keymap::defaults(other));
        }
        let keys = defaults.iter().map(|k| k.to_string()).collect();
        self.saved.settings.set_shortcut(id, keys, &defaults);
        if let Some(editor) = self.editor_mut() {
            editor.recording = None;
            editor.clash = None;
            editor.reset = None;
        }
        self.shortcuts_changed(cx);
    }

    pub(super) fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.saved.settings.reset_shortcuts();
        if let Some(editor) = self.editor_mut() {
            editor.recording = None;
            editor.clash = None;
            editor.reset = None;
        }
        self.shortcuts_changed(cx);
    }

    /// Binds the keys again and saves them.
    fn shortcuts_changed(&mut self, cx: &mut Context<Self>) {
        keymap::apply(self.saved.settings.shortcuts(), cx);
        self.save_settings(cx);
        cx.notify();
    }

    /// A command's keys as keycaps, or the box that takes new ones, and
    /// Reset when the user changed them. Only the highlighted row's Reset,
    /// `lit`, is a tab stop.
    pub(super) fn render_shortcut(
        &self,
        id: &'static str,
        lit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let changes = self.saved.settings.shortcuts();
        let keys = keymap::keys_of(id, changes);
        let shown = if self.editor().is_some_and(|e| e.recording == Some(id)) {
            div()
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .shadow(vec![ui::ring(t)])
                .bg(t.window_bg)
                .text_size(px(12.5))
                .text_color(t.fg2)
                .child("Press keys…")
        } else if keys.is_empty() {
            div().text_size(px(12.5)).text_color(t.fg2).child("None")
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(keys.iter().enumerate().flat_map(|(i, keys)| {
                    let or =
                        (i > 0).then(|| div().text_size(px(12.)).text_color(t.fg2).child("or"));
                    or.into_iter()
                        .chain([ui::keycaps(&keymap::display(keys), t)])
                }))
        };
        let reset = changes.contains_key(id).then(|| {
            let name = SharedString::from(format!("reset-{id}"));
            ui::button(name, "Reset", false, true, t)
                .h(px(28.))
                .when(!lit, |d| d.without_stop())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.finish_shortcut_reset(id, Vec::new(), cx);
                }))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .children(reset)
            .child(shown)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resetting_checks_each_default_before_committing() {
        let changes = BTreeMap::from([
            ("reload".into(), vec!["ctrl-alt-r".into()]),
            ("find".into(), vec!["f5".into()]),
            ("new-desk".into(), vec!["ctrl-r".into()]),
        ]);
        let defaults = keymap::defaults("reload");
        let first = reset_clash("reload", &defaults, &changes, &[]).unwrap();
        assert_eq!(first, ("f5".into(), "find"));
        let second =
            reset_clash("reload", &defaults, &changes, std::slice::from_ref(&first)).unwrap();
        assert_eq!(second, ("ctrl-r".into(), "new-desk"));
        assert!(reset_clash("reload", &defaults, &changes, &[first, second]).is_none());
        assert_eq!(keymap::keys_of("find", &changes), ["f5"]);
    }

    #[test]
    fn filter_matches_names_and_keys_either_way() {
        let keys = ["ctrl-shift-n".to_owned()];
        assert!(matches("New folder", &keys, "new f"));
        assert!(matches("New folder", &keys, "ctrl+shift+n"));
        assert!(matches("New folder", &keys, "ctrl-shift"));
        assert!(!matches("New folder", &keys, "alt"));
        assert!(matches("New folder", &keys, ""));
    }
}
