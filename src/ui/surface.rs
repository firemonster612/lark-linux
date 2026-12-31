use gpui::{point, px, rgba, BoxShadow, Hsla};

use super::theme::Theme;

pub(super) fn sheet(theme: &Theme) -> Vec<BoxShadow> {
    if theme.dark {
        edged(
            theme,
            vec![
                shadow(1., 1., 0., 0x00000088),
                shadow(2., 5., -2., 0x00000099),
            ],
        )
    } else {
        vec![
            shadow(1., 1., 0., 0x1c1d1f17),
            shadow(2., 4., -2., 0x1c1d1f24),
        ]
    }
}

pub(super) fn raise(theme: &Theme) -> Vec<BoxShadow> {
    if theme.dark {
        edged(
            theme,
            vec![
                shadow(1., 1., 0., 0x00000099),
                shadow(4., 8., -3., 0x00000099),
                shadow(14., 26., -12., 0x000000dd),
            ],
        )
    } else {
        vec![
            shadow(1., 1., 0., 0x1c1d1f14),
            shadow(4., 7., -3., 0x1c1d1f24),
            shadow(14., 24., -12., 0x1c1d1f4d),
        ]
    }
}

pub(super) fn float(theme: &Theme) -> Vec<BoxShadow> {
    if theme.dark {
        edged(
            theme,
            vec![
                shadow(1., 2., 0., 0x00000099),
                shadow(16., 32., -12., 0x000000ee),
            ],
        )
    } else {
        vec![
            shadow(1., 2., 0., 0x1c1d1f24),
            shadow(16., 32., -12., 0x1c1d1f5c),
        ]
    }
}

pub(super) fn print(theme: &Theme) -> Vec<BoxShadow> {
    if theme.dark {
        vec![
            shadow(1., 2., 0., 0x00000099),
            shadow(24., 36., -18., 0x000000ff),
        ]
    } else {
        vec![
            shadow(1., 2., 0., 0x00000030),
            shadow(22., 34., -18., 0x00000085),
        ]
    }
}

/// Adds the theme's hairline, drawn last so it sits over the dark shadows.
fn edged(theme: &Theme, mut layers: Vec<BoxShadow>) -> Vec<BoxShadow> {
    layers.push(ring(theme.edge, 1.));
    layers
}

/// A solid outline `width` pixels wide: hairlines and focus rings.
pub(super) fn ring(color: Hsla, width: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(width),
    }
}

fn shadow(y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow {
        color: rgba(color).into(),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
    }
}
