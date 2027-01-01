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
use crate::ui::theme::kde;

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
}

pub(super) enum Line {
    Heading(&'static str),
    Note(&'static str),
    Row(Row),
    /// Color schemes, drawn as previews side by side.
    Schemes(Vec<Row>),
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
                Line::Heading("Show"),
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
                Line::Heading("Views"),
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
                Line::Heading("Files"),
                row("Folders first", None, Control::Switch(Switch::FoldersFirst)),
                row(
                    "Show hidden files",
                    None,
                    Control::Switch(Switch::ShowHidden),
                ),
                Line::Heading("Desks and tiles"),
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
                let mut lines = vec![Line::Heading("Files and folders")];
                lines.extend(choices(controls::ITEM_MENU));
                lines.push(Line::Heading("Folder background"));
                lines.extend(choices(controls::FOLDER_MENU));
                lines
            }
            Section::Header => {
                let mut lines = vec![Line::Note("In a narrow tile, the tools move into More.")];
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

    /// The window, then Lark's palettes, recent KDE schemes and every KDE
    /// scheme.
    pub(super) fn appearance_lines(&self) -> Vec<Line> {
        let scheme = |label: &str, scheme: Scheme| Row {
            label: label.to_owned().into(),
            detail: None,
            control: Control::Scheme(scheme),
        };
        let kde = &self.saved.kde;
        let installed = |s: &kde::KdeScheme| scheme(&s.name, Scheme::Kde(s.id.clone()));
        let system = Row {
            detail: Some(
                "Plasma's colors on KDE, otherwise the desktop's light or dark setting.".into(),
            ),
            ..scheme("System", Scheme::System)
        };
        let mut lines = vec![
            row(
                "Translucent window",
                Some("Shows the blurred desktop behind the places and tiles."),
                Control::Switch(Switch::Translucent),
            ),
            row("Icon size", None, Control::Slider(Slider::IconSize)),
            Line::Heading("Color scheme"),
            Line::Schemes(vec![
                system,
                scheme("Daylight", Scheme::Daylight),
                scheme("Graphite", Scheme::Graphite),
            ]),
        ];
        let recent: Vec<_> = self
            .saved
            .settings
            .recent_kde()
            .iter()
            .filter_map(|id| kde.scheme(id))
            .collect();
        if !recent.is_empty() && kde.schemes.len() > 6 {
            lines.push(Line::Heading("Recent"));
            lines.push(Line::Schemes(recent.into_iter().map(installed).collect()));
        }
        lines.push(Line::Heading("KDE"));
        let current = (kde.globals.is_some()
            && (!kde.plasma || self.saved.settings.scheme == Scheme::KdeGlobals))
            .then(|| scheme("Current KDE colors", Scheme::KdeGlobals));
        let rest = kde.schemes.iter().filter(|s| {
            kde.schemes.len() <= 6 || !self.saved.settings.recent_kde().contains(&s.id)
        });
        let schemes: Vec<_> = current.into_iter().chain(rest.map(installed)).collect();
        if kde.globals.is_none() && kde.schemes.is_empty() {
            lines.push(Line::Note("No KDE color schemes installed."));
        } else if !schemes.is_empty() {
            lines.push(Line::Schemes(schemes));
        }
        lines
    }

    /// The section's controls in order, and the highlighted one.
    pub(super) fn preference_controls(&self) -> Option<(Vec<Control>, usize)> {
        let prefs = self.preferences.as_ref()?;
        let controls: Vec<Control> = self
            .preference_lines(prefs.section)
            .into_iter()
            .flat_map(|line| match line {
                Line::Row(row) => vec![row.control],
                Line::Schemes(rows) => rows.into_iter().map(|row| row.control).collect(),
                _ => Vec::new(),
            })
            .collect();
        let row = prefs.row.min(controls.len().saturating_sub(1));
        Some((controls, row))
    }
}

/// The control above (`step` of -1) or below `at`, where `lines` holds rows
/// of one control and previews `columns` to a row. Stops at the ends.
pub(super) fn vertical(lines: &[Line], columns: usize, at: usize, step: isize) -> usize {
    // Each visual row as the index of its first control and its length.
    let mut rows: Vec<(usize, usize)> = Vec::new();
    let mut next = 0;
    for line in lines {
        let count = match line {
            Line::Row(_) => 1,
            Line::Schemes(all) => all.len(),
            _ => 0,
        };
        let end = next + count;
        while next < end {
            let len = columns.min(end - next);
            rows.push((next, len));
            next += len;
        }
    }
    let Some(row) = rows.iter().position(|&(start, len)| at < start + len) else {
        return at;
    };
    let column = at - rows[row].0;
    let to = (row as isize + step).clamp(0, rows.len() as isize - 1) as usize;
    if to == row {
        return at;
    }
    let (start, len) = rows[to];
    start + column.min(len - 1)
}

/// A switch row for each catalog entry.
fn choices(list: &'static [Choice]) -> impl Iterator<Item = Line> {
    list.iter().map(|c| row(c.label, None, Control::Shown(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_and_down_cross_rows_of_previews_by_column() {
        let one = || row("a", None, Control::DefaultView);
        let schemes = |n: usize| {
            let scheme = |_| Row {
                label: "s".into(),
                detail: None,
                control: Control::Scheme(Scheme::System),
            };
            Line::Schemes((0..n).map(scheme).collect())
        };
        // Controls 0 and 1, then previews 2..8 as 2 3 4 5 and 6 7, then 8.
        let lines = [
            one(),
            one(),
            Line::Heading("h"),
            schemes(6),
            Line::Note("n"),
            one(),
        ];
        let go = |at, step| vertical(&lines, 4, at, step);
        assert_eq!(go(0, 1), 1);
        assert_eq!(go(1, 1), 2);
        assert_eq!(go(3, 1), 7);
        assert_eq!(go(5, 1), 7, "the shorter row's last preview");
        assert_eq!(go(7, 1), 8);
        assert_eq!(go(7, -1), 3);
        assert_eq!(go(8, 1), 8);
        assert_eq!(go(0, -1), 0);
        assert_eq!((go(4, 1000), go(4, -1000)), (8, 0));
    }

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
