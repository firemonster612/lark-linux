//! Settings' Shortcuts section: every command with its keys, under a field
//! that filters them by name or key. A click on a command, or Enter on it,
//! records the next key combination. Keys another command has are named
//! first, and pressing them again moves them over. Escape cancels.

use std::collections::BTreeMap;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClipboardItem, Context, FocusHandle, KeyDownEvent,
    SharedString, Window,
};

use super::super::browser::Browser;
use super::super::keymap::{self, Area};
use super::super::text_field::{FieldKey, TextField};
use super::super::widgets::controls as ui;
use super::sections::{row, Control, Line, Row};

/// Shortcut editing while Settings is open.
pub(super) struct ShortcutEditor {
    filter: TextField,
    pub(super) filter_focus: FocusHandle,
    /// The command whose keys the next key combination sets.
    pub(super) recording: Option<&'static str>,
    /// Keys pressed while recording that another command has: the keys and
    /// that command.
    clash: Option<(String, &'static str)>,
    reset: Option<Vec<(String, &'static str)>>,
}

impl ShortcutEditor {
    pub(super) fn new(cx: &mut App) -> Self {
        ShortcutEditor {
            filter: TextField::default(),
            filter_focus: cx.focus_handle(),
            recording: None,
            clash: None,
            reset: None,
        }
    }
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

    /// The filter, Reset all, then each area's commands that match.
    pub(super) fn shortcut_lines(&self) -> Vec<Line> {
        let Some(editor) = self.editor() else {
            return Vec::new();
        };
        let changes = self.saved.settings.shortcuts();
        let query = editor.filter.text().to_lowercase();
        let mut lines = vec![
            Line::Filter,
            row(
                "Reset all shortcuts",
                Some("Gives every command its keys from when Lark was installed."),
                Control::ResetShortcuts,
            ),
        ];
        let before = lines.len();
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
        if lines.len() == before {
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

    /// The filter's text box.
    pub(super) fn render_shortcut_filter(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = self.editor() else {
            return div().into_any_element();
        };
        let t = &self.theme;
        let focused = editor.filter_focus.is_focused(window);
        let focus = editor.filter_focus.clone();
        ui::input("shortcut-filter", focused, false, t)
            .key_context("TextInput")
            .track_focus(&editor.filter_focus)
            .flex_none()
            .mb(px(6.))
            .on_click(move |_, window, _| window.focus(&focus))
            .on_key_down(cx.listener(Self::filter_key))
            .child(
                editor
                    .filter
                    .render(
                        t,
                        focused,
                        "Filter by name or keys",
                        cx,
                        |this: &mut Browser| {
                            this.preferences.as_mut().map(|p| &mut p.shortcuts.filter)
                        },
                    )
                    .flex_1(),
            )
            .into_any_element()
    }

    fn filter_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor().is_none_or(|e| e.recording.is_some()) {
            return;
        }
        cx.stop_propagation();
        let paste = || cx.read_from_clipboard().and_then(|c| c.text());
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let before = editor.filter.text().to_owned();
        let result = editor.filter.key(&e.keystroke, paste);
        let changed = editor.filter.text() != before;
        match result {
            FieldKey::Submit => self.record_highlighted(),
            FieldKey::Cancel => self.leave_filter_or_close(window, cx),
            FieldKey::Copied(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            FieldKey::Changed | FieldKey::Ignored => {}
        }
        if changed {
            if let Some(prefs) = &mut self.preferences {
                prefs.row = 0;
            }
        }
        cx.notify();
    }

    /// Escape in the filter clears it first.
    pub(super) fn leave_filter_or_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prefs) = &mut self.preferences else {
            return;
        };
        let editor = &mut prefs.shortcuts;
        if editor.filter_focus.is_focused(window) && !editor.filter.text().is_empty() {
            editor.filter = TextField::default();
            prefs.row = 0;
            cx.notify();
        } else {
            self.close_preferences(cx);
        }
    }

    /// Starts recording keys for the highlighted command.
    fn record_highlighted(&mut self) {
        if let Some((controls, row)) = self.preference_controls() {
            if let Some(Control::Shortcut(id)) = controls.get(row) {
                self.record_shortcut(id);
            }
        }
    }

    pub(super) fn record_shortcut(&mut self, id: &'static str) {
        if let Some(editor) = self.editor_mut() {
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
            if typed && !editor.filter_focus.is_focused(window) {
                window.focus(&editor.filter_focus.clone());
                self.filter_key(e, window, cx);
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
            if let Some(editor) = self.editor_mut() {
                editor.recording = Some(id);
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

    /// A command's keys on a chip, ringed while recording, and Reset when
    /// the user changed them.
    pub(super) fn render_shortcut(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let changes = self.saved.settings.shortcuts();
        let recording = self.editor().is_some_and(|e| e.recording == Some(id));
        let keys = keymap::keys_of(id, changes);
        let text = if recording {
            "…".to_owned()
        } else if keys.is_empty() {
            "None".to_owned()
        } else {
            keymap::display_all(&keys)
        };
        let chip = div()
            .flex()
            .items_center()
            .h(px(26.))
            .px(px(8.))
            .rounded(px(5.))
            .bg(t.hover)
            .border_2()
            .border_color(if recording {
                t.accent
            } else {
                gpui::transparent_black()
            })
            .text_size(px(12.5))
            .text_color(if keys.is_empty() { t.fg2 } else { t.fg })
            .whitespace_nowrap()
            .child(text);
        let reset = changes.contains_key(id).then(|| {
            ui::button(
                SharedString::from(format!("reset-{id}")),
                "Reset",
                false,
                true,
                t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.finish_shortcut_reset(id, Vec::new(), cx);
            }))
        });
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .children(reset)
            .child(chip)
            .into_any_element()
    }

    pub(super) fn render_reset_all(&self, cx: &mut Context<Self>) -> AnyElement {
        let any = !self.saved.settings.shortcuts().is_empty();
        let button = ui::button("reset-all-shortcuts", "Reset all", false, any, &self.theme);
        if any {
            button
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.reset_all_shortcuts(cx);
                }))
                .into_any_element()
        } else {
            button.into_any_element()
        }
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
