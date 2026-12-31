//! Keep the current desk selected through a close or a move.

/// The opener is an index before removal. An unrelated close never changes focus.
pub(super) fn active_after_close(
    active: usize,
    closed: usize,
    len: usize,
    opener: Option<usize>,
) -> usize {
    let after_removal = |ix: usize| ix - usize::from(ix > closed);
    if active == closed {
        opener.map_or_else(|| closed.min(len - 2), after_removal)
    } else {
        after_removal(active)
    }
}

/// Cross a neighboring desk's center to swap places. Only consider
/// centers on the dragged desk's side of the pin boundary.
pub(super) fn drag_target(
    from: usize,
    x: f32,
    centers: impl Iterator<Item = (usize, f32)>,
) -> usize {
    let mut to = from;
    for (i, middle) in centers {
        if i < from && x < middle {
            return i;
        }
        if i > from && x > middle {
            to = i;
        }
    }
    to
}

/// Moves `items[from]` to index `to` and returns where index `active` went.
pub(super) fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize, active: usize) -> usize {
    let item = items.remove(from);
    items.insert(to, item);
    if active == from {
        to
    } else if from < active && active <= to {
        active - 1
    } else if to <= active && active < from {
        active + 1
    } else {
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_returns_to_opener_or_falls_back_to_right_then_left() {
        assert_eq!(active_after_close(1, 1, 4, Some(0)), 0);
        assert_eq!(active_after_close(1, 1, 4, Some(3)), 2);
        assert_eq!(active_after_close(1, 1, 4, None), 1);
        assert_eq!(active_after_close(3, 3, 4, None), 2);
        assert_eq!(active_after_close(2, 0, 4, Some(3)), 1);
        assert_eq!(active_after_close(1, 3, 4, None), 1);
    }

    #[test]
    fn drag_crosses_centers_but_stops_at_the_pin_boundary() {
        let centers = || [(2, 150.), (3, 250.), (4, 350.)].into_iter();
        assert_eq!(drag_target(3, 151., centers()), 3);
        assert_eq!(drag_target(3, 0., centers()), 2);
        assert_eq!(drag_target(2, 360., centers()), 4);
    }

    #[test]
    fn moving_a_tab_keeps_track_of_the_active_one() {
        let mut tabs = vec!['a', 'b', 'c', 'd'];
        assert_eq!(move_item(&mut tabs, 0, 2, 0), 2);
        assert_eq!(tabs, ['b', 'c', 'a', 'd']);
        assert_eq!(move_item(&mut tabs, 3, 0, 1), 2);
        assert_eq!(tabs, ['d', 'b', 'c', 'a']);
        assert_eq!(move_item(&mut tabs, 1, 3, 2), 1);
        assert_eq!(tabs, ['d', 'c', 'a', 'b']);
        assert_eq!(move_item(&mut tabs, 2, 2, 0), 0);
        assert_eq!(tabs, ['d', 'c', 'a', 'b']);
    }
}
