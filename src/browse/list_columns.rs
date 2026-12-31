//! The List view's columns: which show, in what order and how wide. Name
//! always shows first and takes the room the others leave, never less than
//! `NAME_MIN`. When a tile is too narrow, columns drop from the right.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::view::SortKey;

/// The narrowest the Name column gets before columns drop.
pub const NAME_MIN: f32 = 160.;
/// The range a dragged column edge stays within.
pub const MIN_WIDTH: f32 = 48.;
pub const MAX_WIDTH: f32 = 600.;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Name,
    Kind,
    Size,
    Modified,
    /// The MIME type.
    Type,
    Created,
    Accessed,
    Permissions,
    Owner,
    Tags,
    /// The folder an item is in. Only search results, tags and Recent show
    /// it, since there items come from many folders.
    Path,
}

impl Column {
    pub const ALL: [Column; 11] = [
        Column::Name,
        Column::Kind,
        Column::Size,
        Column::Modified,
        Column::Type,
        Column::Created,
        Column::Accessed,
        Column::Permissions,
        Column::Owner,
        Column::Tags,
        Column::Path,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Column::Name => "Name",
            Column::Kind => "Kind",
            Column::Size => "Size",
            Column::Modified => "Modified",
            Column::Type => "Type",
            Column::Created => "Created",
            Column::Accessed => "Accessed",
            Column::Permissions => "Permissions",
            Column::Owner => "Owner",
            Column::Tags => "Tags",
            Column::Path => "Path",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            Column::Name => NAME_MIN,
            Column::Kind => 150.,
            Column::Size | Column::Owner => 90.,
            Column::Modified | Column::Created | Column::Accessed => 125.,
            Column::Type => 160.,
            Column::Permissions => 105.,
            Column::Tags => 80.,
            Column::Path => 220.,
        }
    }

    /// The sort a click on the column's header picks, for sortable columns.
    pub fn sort_key(self) -> Option<SortKey> {
        match self {
            Column::Name => Some(SortKey::Name),
            Column::Kind => Some(SortKey::Kind),
            Column::Size => Some(SortKey::Size),
            Column::Modified => Some(SortKey::Modified),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnLayout {
    /// Every column but Name, once each, in the order they show.
    order: Vec<Column>,
    hidden: BTreeSet<Column>,
    /// Widths the user dragged; the rest take their defaults.
    widths: BTreeMap<Column, f32>,
}

impl Default for ColumnLayout {
    fn default() -> Self {
        ColumnLayout {
            order: Column::ALL[1..].to_vec(),
            hidden: [
                Column::Type,
                Column::Created,
                Column::Accessed,
                Column::Permissions,
                Column::Owner,
                Column::Tags,
            ]
            .into(),
            widths: BTreeMap::new(),
        }
    }
}

impl ColumnLayout {
    /// The layout with every column but Name listed once, in its saved
    /// order, newer columns last, and widths in range. Call after reading.
    pub fn normalized(mut self) -> Self {
        let mut seen = BTreeSet::new();
        self.order.retain(|&c| c != Column::Name && seen.insert(c));
        for c in &Column::ALL[1..] {
            if seen.insert(*c) {
                self.order.push(*c);
                if !self.widths.contains_key(c) {
                    self.hidden.insert(*c);
                }
            }
        }
        self.hidden.remove(&Column::Name);
        self.widths.remove(&Column::Name);
        for w in self.widths.values_mut() {
            *w = w.clamp(MIN_WIDTH, MAX_WIDTH);
        }
        self
    }

    /// Every column in order, Name first, with whether it shows.
    pub fn columns(&self) -> impl Iterator<Item = (Column, bool)> + '_ {
        std::iter::once((Column::Name, true)).chain(self.order.iter().map(|&c| (c, self.shown(c))))
    }

    pub fn shown(&self, column: Column) -> bool {
        !self.hidden.contains(&column)
    }

    pub fn width(&self, column: Column) -> f32 {
        self.widths
            .get(&column)
            .copied()
            .unwrap_or(column.default_width())
    }

    /// Shows or hides `column`. Name always shows.
    pub fn toggle(&mut self, column: Column) {
        if column != Column::Name && !self.hidden.remove(&column) {
            self.hidden.insert(column);
        }
    }

    pub fn resize(&mut self, column: Column, width: f32, limit: f32) {
        let limit = limit.floor().min(MAX_WIDTH);
        if column != Column::Name && limit >= MIN_WIDTH {
            self.widths
                .insert(column, width.round().clamp(MIN_WIDTH, limit));
        }
    }

    /// Moves `column` to just before `before`, or to the end for `None`.
    /// Name stays first.
    pub fn place(&mut self, column: Column, before: Option<Column>) {
        if column == Column::Name || before == Some(column) {
            return;
        }
        self.order.retain(|&c| c != column);
        let at = before
            .and_then(|b| self.order.iter().position(|&c| c == b))
            .unwrap_or(self.order.len());
        self.order.insert(at, column);
    }

    /// The shown columns after Name that fit in `room` pixels with Name at
    /// least `NAME_MIN` wide, dropping from the right. Path counts only
    /// where items come from many folders.
    pub fn fit(&self, room: f32, many_folders: bool) -> Vec<(Column, f32)> {
        let mut fitted: Vec<(Column, f32)> = self
            .order
            .iter()
            .filter(|&&c| self.shown(c) && (c != Column::Path || many_folders))
            .map(|&c| (c, self.width(c)))
            .collect();
        while !fitted.is_empty() && NAME_MIN + fitted.iter().map(|&(_, w)| w).sum::<f32>() > room {
            fitted.pop();
        }
        fitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(fitted: &[(Column, f32)]) -> Vec<Column> {
        fitted.iter().map(|&(c, _)| c).collect()
    }

    #[test]
    fn drag_width_that_rounds_up_still_fits() {
        let mut layout = ColumnLayout::default();
        let room = 525.8;
        let width = room - NAME_MIN - layout.width(Column::Kind) - layout.width(Column::Size);
        layout.resize(Column::Modified, width, width);
        assert!(layout
            .fit(room, false)
            .iter()
            .any(|&(column, _)| column == Column::Modified));
    }

    #[test]
    fn name_keeps_its_minimum_and_columns_drop_from_the_right() {
        let layout = ColumnLayout::default();
        let all = [Column::Kind, Column::Size, Column::Modified];
        assert_eq!(keys(&layout.fit(900., false)), all);
        // Name 160 + Kind 150 + Size 90 + Modified 125 = 525.
        assert_eq!(keys(&layout.fit(525., false)), all);
        assert_eq!(keys(&layout.fit(524., false)), [Column::Kind, Column::Size]);
        assert_eq!(keys(&layout.fit(309., false)), [] as [Column; 0]);
        assert_eq!(keys(&layout.fit(2000., true)).last(), Some(&Column::Path));
    }

    #[test]
    fn resizing_reordering_and_hiding() {
        let mut layout = ColumnLayout::default();
        layout.resize(Column::Size, 20., MAX_WIDTH);
        layout.resize(Column::Kind, 201.4, MAX_WIDTH);
        layout.resize(Column::Name, 500., MAX_WIDTH);
        assert_eq!(layout.width(Column::Size), MIN_WIDTH);
        assert_eq!(layout.width(Column::Kind), 201.);
        assert_eq!(layout.width(Column::Name), NAME_MIN);

        layout.place(Column::Modified, Some(Column::Kind));
        layout.place(Column::Name, None);
        layout.toggle(Column::Owner);
        layout.toggle(Column::Size);
        layout.toggle(Column::Name);
        let shown: Vec<_> = layout
            .columns()
            .filter(|&(_, on)| on)
            .map(|(c, _)| c)
            .collect();
        assert_eq!(
            shown,
            [
                Column::Name,
                Column::Modified,
                Column::Kind,
                Column::Owner,
                Column::Path
            ]
        );
        layout.place(Column::Modified, None);
        assert_eq!(layout.columns().last().unwrap().0, Column::Modified);
    }

    #[test]
    fn saved_layouts_are_repaired() {
        let saved = r#"{"order":["size","name","size","kind"],"hidden":["name"],"widths":{"size":9999,"name":40}}"#;
        let layout: ColumnLayout = serde_json::from_str::<ColumnLayout>(saved)
            .unwrap()
            .normalized();
        let order: Vec<_> = layout.columns().map(|(c, _)| c).collect();
        assert_eq!(&order[..3], [Column::Name, Column::Size, Column::Kind]);
        assert_eq!(order.len(), Column::ALL.len());
        assert!(layout.shown(Column::Name) && !layout.shown(Column::Modified));
        assert_eq!(layout.width(Column::Size), MAX_WIDTH);
        let json = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<ColumnLayout>(&json).unwrap(), layout);
    }
}
