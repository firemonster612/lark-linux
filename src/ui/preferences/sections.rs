//! What Settings shows: its sections, the rows in each, and the control on
//! each row.

use std::ops::RangeInclusive;

use gpui::SharedString;

use crate::browse::settings::{
    Scheme, Scrolling, Settings, ICON_SIZES, ICON_SIZE_STEP, SIDEBAR_WIDTHS, SIDEBAR_WIDTH_STEP,
    TRACKPAD_SPEEDS, WHEEL_LINES,
};
use crate::ui::app_actions::Source;
use crate::ui::browser::Browser;

use super::controls;
use super::controls::Choice;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Section {
    Appearance,
    Places,
    General,
    Scrolling,
    Menus,
    Header,
    Extensions,
    Shortcuts,
}

impl Section {
    pub(super) const ALL: [Section; 8] = [
        Section::Appearance,
        Section::Places,
        Section::General,
        Section::Scrolling,
        Section::Menus,
        Section::Header,
        Section::Extensions,
        Section::Shortcuts,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::Places => "Places",
            Section::General => "General",
            Section::Scrolling => "Scrolling",
            Section::Menus => "Menus",
            Section::Header => "Folder header",
            Section::Extensions => "Extensions",
            Section::Shortcuts => "Shortcuts",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Section::Appearance => "theme",
            Section::Places => "favorite",
            Section::General => "prefs",
            Section::Scrolling => "mouse",
            Section::Menus => "list",
            Section::Header => "details",
            Section::Extensions => "terminal",
            Section::Shortcuts => "keyboard",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Switch {
    Translucent,
    Tags,
    Drives,
    Storage,
    AppActions,
    RememberViews,
    ShowHidden,
    FoldersFirst,
    TabPanes,
    ReopenDesks,
    Momentum,
    SmoothWheel,
}

impl Switch {
    pub(super) fn on(self, s: &Settings, scrolling: Scrolling) -> bool {
        match self {
            Switch::Translucent => s.translucent_window,
            Switch::Tags => s.show_tags,
            Switch::Drives => s.show_drives,
            Switch::Storage => s.show_storage,
            Switch::AppActions => s.show_app_actions,
            Switch::RememberViews => s.remember_views,
            Switch::ShowHidden => s.listing.show_hidden,
            Switch::FoldersFirst => s.listing.folders_first,
            Switch::TabPanes => s.tab_panes,
            Switch::ReopenDesks => s.reopen_desks,
            Switch::Momentum => scrolling.momentum,
            Switch::SmoothWheel => scrolling.smooth_wheel,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Slider {
    IconSize,
    SidebarWidth,
    TrackpadSpeed,
    WheelLines,
}

impl Slider {
    pub(super) const COUNT: usize = Self::WheelLines as usize + 1;

    pub(super) fn range(self) -> (RangeInclusive<u16>, u16) {
        match self {
            Slider::IconSize => (ICON_SIZES, ICON_SIZE_STEP),
            Slider::SidebarWidth => (SIDEBAR_WIDTHS, SIDEBAR_WIDTH_STEP),
            Slider::TrackpadSpeed => (TRACKPAD_SPEEDS, 5),
            Slider::WheelLines => (0..=*WHEEL_LINES.end(), 1),
        }
    }

    pub(super) fn value(self, s: &Settings, scrolling: Scrolling) -> u16 {
        match self {
            Slider::IconSize => s.icon_size,
            Slider::SidebarWidth => s.sidebar_width,
            Slider::TrackpadSpeed => scrolling.trackpad_speed,
            Slider::WheelLines => scrolling.wheel_lines.unwrap_or(0),
        }
    }

    pub(super) fn label(self, value: u16) -> String {
        match self {
            Slider::IconSize | Slider::SidebarWidth => format!("{value} px"),
            Slider::TrackpadSpeed => format!("{value}%"),
            Slider::WheelLines if value == 0 => "Plasma".into(),
            Slider::WheelLines => value.to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Control {
    Switch(Switch),
    Slider(Slider),
    DefaultView,
    Scheme(Scheme),
    /// A menu command or folder header tool Settings can hide.
    Shown(&'static Choice),
    /// An extension action, by id.
    Extension(String),
    /// A command's keys, by shortcut id.
    Shortcut(&'static str),
    ResetShortcuts,
}

pub(super) enum Line {
    Heading(&'static str),
    Note(&'static str),
    /// The Shortcuts filter.
    Filter,
    Row(Row),
}

/// A labelled control, with an optional line of detail under the label.
pub(super) struct Row {
    pub(super) label: SharedString,
    pub(super) detail: Option<SharedString>,
    pub(super) control: Control,
}

pub(super) fn row(
    label: impl Into<SharedString>,
    detail: Option<&'static str>,
    control: Control,
) -> Line {
    Line::Row(Row {
        label: label.into(),
        detail: detail.map(SharedString::from),
        control,
    })
}

impl Browser {
    pub(super) fn preference_lines(&self, section: Section) -> Vec<Line> {
        match section {
            Section::Appearance => self.appearance_lines(),
            Section::Places => vec![
                row(
                    "Width",
                    Some("Dragging the edge of the places changes it too."),
                    Control::Slider(Slider::SidebarWidth),
                ),
                Line::Heading("Show in places"),
                row("Drives", None, Control::Switch(Switch::Drives)),
                row(
                    "Space on drives",
                    Some("A ring around each drive and how much of it is used."),
                    Control::Switch(Switch::Storage),
                ),
                row("Devices", None, Control::Shown(&controls::DEVICES)),
                row("Tags", None, Control::Switch(Switch::Tags)),
            ],
            Section::General => vec![
                row("Default view", None, Control::DefaultView),
                row(
                    "Remember view per folder",
                    Some(if self.saved.settings.remember_views {
                        "Each folder keeps the view you last chose for it."
                    } else {
                        "Switching views changes the view of every folder."
                    }),
                    Control::Switch(Switch::RememberViews),
                ),
                row("Folders first", None, Control::Switch(Switch::FoldersFirst)),
                row(
                    "Show hidden files",
                    Some("Ctrl+H"),
                    Control::Switch(Switch::ShowHidden),
                ),
                row(
                    "Reopen desks from last time",
                    Some(
                        "Desks come back with their folders, tiles and selection when Lark starts.",
                    ),
                    Control::Switch(Switch::ReopenDesks),
                ),
                row(
                    "Tab switches tiles",
                    Some(if self.saved.settings.tab_panes {
                        "With two folder tiles, F6 reaches a tile's tools."
                    } else {
                        "With two folder tiles, Tab moves through a tile's tools."
                    }),
                    Control::Switch(Switch::TabPanes),
                ),
            ],
            Section::Scrolling => vec![
                Line::Heading("Trackpad"),
                row(
                    "Speed",
                    Some("100% matches other KDE apps."),
                    Control::Slider(Slider::TrackpadSpeed),
                ),
                row(
                    "Momentum",
                    Some("Keep scrolling briefly after you lift your fingers."),
                    Control::Switch(Switch::Momentum),
                ),
                Line::Heading("Mouse wheel"),
                row(
                    "Lines per notch",
                    Some("Move the slider all the way left to follow Plasma."),
                    Control::Slider(Slider::WheelLines),
                ),
                row(
                    "Smooth scrolling",
                    None,
                    Control::Switch(Switch::SmoothWheel),
                ),
            ],
            Section::Menus => {
                let mut lines = vec![
                    Line::Note("Choose the commands the menus show."),
                    Line::Heading("Files and folders"),
                ];
                lines.extend(choices(controls::ITEM_MENU));
                lines.push(Line::Heading("Folder background"));
                lines.extend(choices(controls::FOLDER_MENU));
                lines
            }
            Section::Header => {
                let mut lines = vec![Line::Note(
                    "The tools beside each folder's name. Sort is always there, and the others fold away when a tile is narrow.",
                )];
                lines.extend(choices(controls::TOOLBAR));
                lines
            }
            Section::Extensions => self.extension_lines(),
            Section::Shortcuts => self.shortcut_lines(),
        }
    }

    /// The master switch, then each installed action by source.
    pub(super) fn extension_lines(&self) -> Vec<Line> {
        let mut lines = vec![row(
            "Show extensions",
            Some("Add actions from KDE service menus and Lark actions to file and folder menus."),
            Control::Switch(Switch::AppActions),
        )];
        let found = self
            .preferences
            .as_ref()
            .and_then(|p| p.extensions.as_ref());
        for (source, heading, empty) in [
            (
                Source::Kde,
                "KDE service menus",
                "No compatible KDE service menus installed.",
            ),
            (
                Source::Lark,
                "Lark actions",
                "Add .action files to ~/.local/share/lark/actions to run your own commands.",
            ),
        ] {
            lines.push(Line::Heading(heading));
            let Some(found) = found else {
                lines.push(Line::Note("Looking for extensions…"));
                continue;
            };
            let before = lines.len();
            lines.extend(found.iter().filter(|e| e.source == source).map(|e| {
                Line::Row(Row {
                    label: e.label.clone().into(),
                    detail: Some(e.file.clone().into()),
                    control: Control::Extension(e.id.clone()),
                })
            }));
            if lines.len() == before {
                lines.push(Line::Note(empty));
            }
        }
        lines
    }

    /// Icon size, then Lark's palettes, recent KDE schemes and every KDE scheme.
    pub(super) fn appearance_lines(&self) -> Vec<Line> {
        let scheme =
            |label: SharedString, scheme: Scheme| row(label, None, Control::Scheme(scheme));
        let mut lines = vec![
            row(
                "Translucent window",
                Some("Shows the blurred desktop behind the places and tiles."),
                Control::Switch(Switch::Translucent),
            ),
            row("Icon size", None, Control::Slider(Slider::IconSize)),
            Line::Heading("Color scheme"),
            row(
                "System",
                Some("Plasma's colors on KDE, otherwise the desktop's light or dark setting."),
                Control::Scheme(Scheme::System),
            ),
            scheme("Daylight".into(), Scheme::Daylight),
            scheme("Graphite".into(), Scheme::Graphite),
        ];
        let Some(kde) = &self.saved.kde else {
            lines.extend([Line::Heading("KDE"), Line::Note("Loading color schemes…")]);
            return lines;
        };
        let recent: Vec<_> = self
            .saved
            .settings
            .recent_kde()
            .iter()
            .filter_map(|id| kde.scheme(id))
            .collect();
        if !recent.is_empty() && kde.schemes.len() > 6 {
            lines.push(Line::Heading("Recent"));
            lines.extend(
                recent
                    .into_iter()
                    .map(|s| scheme(s.name.clone().into(), Scheme::Kde(s.id.clone()))),
            );
        }
        lines.push(Line::Heading("KDE"));
        if kde.globals.is_some()
            && (!kde.plasma || self.saved.settings.scheme == Scheme::KdeGlobals)
        {
            lines.push(scheme("Current KDE colors".into(), Scheme::KdeGlobals));
        }
        lines.extend(
            kde.schemes
                .iter()
                .filter(|s| {
                    kde.schemes.len() <= 6 || !self.saved.settings.recent_kde().contains(&s.id)
                })
                .map(|s| scheme(s.name.clone().into(), Scheme::Kde(s.id.clone()))),
        );
        if kde.globals.is_none() && kde.schemes.is_empty() {
            lines.push(Line::Note("No KDE color schemes installed."));
        }
        lines
    }

    /// The section's controls in order, and the highlighted one.
    pub(super) fn preference_controls(&self) -> Option<(Vec<Control>, usize)> {
        let prefs = self.preferences.as_ref()?;
        let controls: Vec<Control> = self
            .preference_lines(prefs.section)
            .into_iter()
            .filter_map(|line| match line {
                Line::Row(row) => Some(row.control),
                _ => None,
            })
            .collect();
        let row = prefs.row.min(controls.len().saturating_sub(1));
        Some((controls, row))
    }
}

/// A switch row for each catalog entry.
fn choices(list: &'static [Choice]) -> impl Iterator<Item = Line> {
    list.iter().map(|c| row(c.label, None, Control::Shown(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_read_their_settings() {
        let mut s = Settings::default();
        s.show_storage = false;
        s.remember_views = true;
        let on: Vec<_> = [
            Switch::Translucent,
            Switch::Tags,
            Switch::Drives,
            Switch::Storage,
            Switch::AppActions,
            Switch::RememberViews,
            Switch::ShowHidden,
            Switch::FoldersFirst,
            Switch::TabPanes,
            Switch::ReopenDesks,
        ]
        .map(|sw| sw.on(&s, s.scrolling))
        .into();
        assert_eq!(
            on,
            [true, true, true, false, true, true, false, true, false, true]
        );
    }
}
