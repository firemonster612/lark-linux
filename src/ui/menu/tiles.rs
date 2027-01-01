use super::*;

/// A command as an icon over its short `name`. The tooltip gives the whole
/// `label` and the shortcut.
pub(super) fn tile(
    icon: &'static str,
    name: &'static str,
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
            name,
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
