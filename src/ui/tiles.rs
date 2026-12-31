//! Geometry and motion of one tab's board. Coordinates are local to the board.
use std::collections::HashMap;

use gpui::{App, Window};

use super::PaneId;
#[path = "tiles/page.rs"]
pub(super) mod page;
#[path = "tiles/switch.rs"]
pub(super) mod switch;
use crate::ui::motion::{Presence, Rect, SpringRect};

pub(in crate::ui) const GAP: f32 = 8.;
/// Two folders, details and the queue.
const LIMIT: usize = 4;
const COLUMNS: (f32, f32) = (0.295, 0.705);
const ROWS: (f32, f32) = (0.39, 0.61);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Tile {
    Folder(PaneId),
    Details,
    Queue,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Divider {
    Columns,
    Row(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Part {
    Tile(Tile),
    Divider(Divider),
}

fn layout(
    tiles: &[Tile],
    split: f32,
    rows: [f32; 2],
    width: f32,
    height: f32,
) -> Vec<(Part, Rect)> {
    let count = tiles.len();
    assert!((1..=LIMIT).contains(&count));
    let left = if count == 1 {
        width
    } else {
        ((width - GAP) * split.clamp(COLUMNS.0, COLUMNS.1)).round()
    };
    let mut parts = Vec::with_capacity(2 * count - 1);
    for (slot, &tile) in tiles.iter().enumerate() {
        let column = if count == 3 && slot == 2 { 1 } else { slot % 2 };
        let (x, w) = if column == 0 {
            (0., left)
        } else {
            (left + GAP, width - left - GAP)
        };
        let stacked = count == 4 || (count == 3 && column == 1);
        let top = if stacked {
            ((height - GAP) * rows[column].clamp(ROWS.0, ROWS.1)).round()
        } else {
            height
        };
        let (y, h) = if slot < 2 {
            (0., top)
        } else {
            (top + GAP, height - top - GAP)
        };
        parts.push((
            Part::Tile(tile),
            Rect {
                x,
                y,
                width: w,
                height: h,
            },
        ));
        if slot >= 2 {
            parts.push((
                Part::Divider(Divider::Row(column)),
                Rect {
                    x,
                    y: top,
                    width: w,
                    height: GAP,
                },
            ));
        }
    }
    if count > 1 {
        parts.push((
            Part::Divider(Divider::Columns),
            Rect {
                x: left,
                y: 0.,
                width: GAP,
                height,
            },
        ));
    }
    parts
}

struct Moving {
    rect: SpringRect,
    target: Rect,
    presence: Presence,
}

fn folded(r: Rect) -> Rect {
    Rect {
        x: r.x + r.width,
        width: 0.,
        ..r
    }
}

pub(super) struct Board {
    split: f32,
    rows: [f32; 2],
    /// Keeps `split` for the first frame of a restored desk, which would
    /// otherwise take the default for its tiles.
    keep_split: bool,
    size: Option<(f32, f32)>,
    moving: HashMap<Part, Moving>,
    resized: bool,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            split: 0.55,
            rows: [0.5; 2],
            keep_split: false,
            size: None,
            moving: HashMap::new(),
            resized: false,
        }
    }
}

pub(super) struct Frame {
    pub part: Part,
    pub rect: Rect,
    pub opacity: f32,
    pub closing: bool,
}

impl Board {
    /// A board with the divider ratios of a desk saved before a restart.
    pub fn restored(split: f32, rows: [f32; 2]) -> Self {
        Board {
            split: split.clamp(COLUMNS.0, COLUMNS.1),
            rows: rows.map(|r| r.clamp(ROWS.0, ROWS.1)),
            keep_split: true,
            ..Board::default()
        }
    }

    /// The column split and each column's row split, as saved for a restart.
    pub fn ratios(&self) -> (f32, [f32; 2]) {
        (self.split, self.rows)
    }

    pub fn drag(&mut self, divider: Divider, x: f32, y: f32) {
        let Some((w, h)) = self.size else { return };
        match divider {
            Divider::Columns => {
                self.split = ((x - GAP / 2.) / (w - GAP)).clamp(COLUMNS.0, COLUMNS.1)
            }
            Divider::Row(i) => self.rows[i] = ((y - GAP / 2.) / (h - GAP)).clamp(ROWS.0, ROWS.1),
        }
        self.resized = true;
    }

    /// Keep a closing tile's springs if its folder is immediately reopened.
    pub fn reopen(&mut self, old: PaneId, new: PaneId) {
        if let Some(motion) = self.moving.remove(&Part::Tile(Tile::Folder(old))) {
            self.moving.insert(Part::Tile(Tile::Folder(new)), motion);
        }
    }

    pub fn frames(
        &mut self,
        tiles: &[Tile],
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &App,
    ) -> Vec<Frame> {
        let snap = self.size != Some((width, height)) || self.resized;
        self.resized = false;
        self.size = Some((width, height));
        let keep = std::mem::take(&mut self.keep_split);
        if tiles.len() == 2 && !keep && !self.moving.contains_key(&Part::Divider(Divider::Columns))
        {
            self.split = match tiles[1] {
                Tile::Folder(_) => 0.54,
                Tile::Details | Tile::Queue => 0.64,
            };
        }
        let targets = layout(tiles, self.split, self.rows, width, height);
        let mut frames = Vec::new();
        self.moving.retain(|part, motion| {
            if targets.iter().any(|(key, _)| key == part) {
                return true;
            }
            if snap || matches!(part, Part::Divider(_)) {
                return false;
            }
            motion.presence.hide();
            motion.rect.set(folded(motion.target));
            let Some(opacity) = motion.presence.tick(window, cx) else {
                return false;
            };
            frames.push(Frame {
                part: *part,
                rect: motion.rect.tick(window, cx),
                opacity,
                closing: true,
            });
            true
        });
        for (part, target) in targets {
            let motion = self.moving.entry(part).or_insert_with(|| {
                let start = match part {
                    Part::Tile(_) => folded(target),
                    Part::Divider(Divider::Columns) => Rect { x: width, ..target },
                    Part::Divider(Divider::Row(_)) => Rect {
                        y: height,
                        ..target
                    },
                };
                Moving {
                    rect: SpringRect::new(start),
                    target,
                    presence: if matches!(part, Part::Divider(_)) {
                        Presence::shown()
                    } else {
                        Presence::hidden()
                    },
                }
            });
            motion.target = target;
            if snap {
                motion.rect.jump(target);
                motion.presence = Presence::shown();
            } else {
                motion.rect.set(target);
                motion.presence.show();
            }
            frames.push(Frame {
                part,
                rect: motion.rect.tick(window, cx),
                opacity: motion.presence.tick(window, cx).unwrap_or_default(),
                closing: false,
            });
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Tile::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }
    fn boxes(tiles: &[Tile]) -> Vec<Rect> {
        layout(tiles, 0.54, [0.39, 0.61], 1050., 736.)
            .into_iter()
            .filter_map(|(part, r)| matches!(part, Part::Tile(_)).then_some(r))
            .collect()
    }
    #[test]
    fn one_tile_fills_the_board() {
        assert_eq!(boxes(&[Folder(0)]), [rect(0., 0., 1050., 736.)]);
    }
    #[test]
    fn two_tiles_share_a_column_divider() {
        assert_eq!(
            boxes(&[Folder(0), Folder(1)]),
            [rect(0., 0., 563., 736.), rect(571., 0., 479., 736.)]
        );
    }
    #[test]
    fn three_tiles_stack_on_the_right() {
        assert_eq!(
            boxes(&[Folder(0), Folder(1), Details]),
            [
                rect(0., 0., 563., 736.),
                rect(571., 0., 479., 444.),
                rect(571., 452., 479., 284.)
            ]
        );
    }
    #[test]
    fn four_tiles_have_independent_rows() {
        assert_eq!(
            boxes(&[Folder(0), Folder(1), Details, Queue]),
            [
                rect(0., 0., 563., 284.),
                rect(571., 0., 479., 444.),
                rect(0., 292., 563., 444.),
                rect(571., 452., 479., 284.)
            ]
        );
    }
    #[test]
    fn divider_drags_clamp_on_both_axes() {
        let mut board = Board {
            size: Some((1008., 808.)),
            ..Board::default()
        };
        for (point, split, row) in [(-50., 0.295, 0.39), (1200., 0.705, 0.61), (404., 0.4, 0.5)] {
            board.drag(Divider::Columns, point, 0.);
            board.drag(Divider::Row(1), 0., point);
            assert_eq!(board.split, split);
            assert_eq!(board.rows, [0.5, row]);
        }
    }
}
