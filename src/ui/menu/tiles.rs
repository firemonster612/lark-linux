use super::*;

pub(super) fn tile(
    icon: &'static str,
    label: impl AsRef<str>,
    keys: &'static str,
    enabled: bool,
    f: impl Fn(&mut Browser, &mut Window, &mut Context<Browser>) + 'static,
) -> Stop {
    let keys = crate::ui::keymap::shown(keys);
    let label = label.as_ref();
    let tooltip = if keys.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({keys})")
    };
    Stop {
        look: Look::Tile {
            icon: assets::icon(icon),
            tooltip,
        },
        enabled,
        keep_open: false,
        run: Rc::new(f),
    }
}

pub(super) fn tiles(rows: &mut Vec<Row>, tiles: Vec<Stop>) {
    if !tiles.is_empty() {
        rows.extend([Row::Tiles(tiles), Row::Separator]);
    }
}

pub(super) fn tile_range(rows: &[Row]) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for row in rows {
        let end = start + row.stops().len();
        if matches!(row, Row::Tiles(_)) {
            return Some(start..end);
        }
        start = end;
    }
    None
}
