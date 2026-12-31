//! Small pieces shared by several regions: line icons, tooltips, the
//! artwork that stands for a file, and the parts the icons, list and columns
//! views share: names cut to fit, row frames and how a mark looks. Glyph
//! buttons come from `icon_button`, places and Settings sections from
//! `nav_row`. Dialogs open in `dialog`'s frame and build from `controls`.

use gpui::{
    div, img, point, prelude::*, px, svg, AnyElement, BoxShadow, Context, Div, ElementId,
    FontWeight, Hsla, ObjectFit, Pixels, SharedString, Stateful, Svg, TextRun, Window,
};

use crate::assets;
use crate::browse::kind::file_type;
use crate::browse::listing::Entry;
use crate::browse::places;

use super::browser::Browser;
use super::theme;

mod body_text;
pub(super) use body_text::body_text;
pub(super) mod controls;
pub(super) mod dialog;
pub(super) mod icon_button;
pub(super) mod nav_row;

/// The glyph size of window and tile controls, the size icon themes draw
/// their small action icons for.
pub const CONTROL_GLYPH: f32 = 16.;

pub fn line_icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(assets::icon(name))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// How an entry's artwork is drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum ArtStyle {
    /// Icons view: rounded photo thumbnails with a soft edge.
    Large,
    /// List and columns rows: plain, small.
    Small,
}

impl Browser {
    /// The thumbnail when one is ready, otherwise folder or page artwork,
    /// fitted in a `size` square.
    pub(super) fn entry_art(&self, e: &Entry, size: f32, style: ArtStyle) -> AnyElement {
        if let Some(thumb) = self.thumbs.get(&e.path, e.modified) {
            let (w, h, fit_mode) = match style {
                ArtStyle::Small => {
                    let (w, h) = fit(thumb.width, thumb.height, size);
                    (w, h, ObjectFit::Fill)
                }
                // Cropped to 3:2, or square when the picture nearly is, like
                // an album cover.
                ArtStyle::Large => {
                    let ratio = thumb.width as f32 / thumb.height.max(1) as f32;
                    let h = if (0.9..=1.1).contains(&ratio) {
                        size
                    } else {
                        (size * 2. / 3.).round()
                    };
                    (size, h, ObjectFit::Cover)
                }
            };
            let radius = if style == ArtStyle::Large { 10. } else { 0. };
            // Thumbnails go in the per-folder cache, freed on navigation.
            let picture = div().image_cache(self.image_cache.clone()).child(
                img(thumb.png.clone())
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(radius))
                    .object_fit(fit_mode),
            );
            if style == ArtStyle::Small {
                return picture.into_any_element();
            }
            let frame = div()
                .relative()
                .rounded(px(radius))
                .shadow(thumb_shadow())
                .child(picture)
                .when(lark::media::is_video(&e.path), |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(6.))
                            .bottom(px(6.))
                            .p(px(4.))
                            .rounded(px(6.))
                            .bg(gpui::hsla(0., 0., 0., 0.55))
                            .child(line_icon("play", 8., gpui::white())),
                    )
                });
            return frame.into_any_element();
        }
        img(self.art_source(e, size))
            .size(px(size))
            .flex_none()
            .into_any_element()
    }

    fn art_source(&self, e: &Entry, size: f32) -> SharedString {
        let px = theme::art_px(size);
        if e.is_dir {
            assets::folder_art(places::emblem(&e.path, &self.favorites), px)
        } else {
            assets::file_art(&file_type(&e.name), px)
        }
    }
}

/// Size of an item's name in every file view.
pub const NAME_SIZE: f32 = 13.5;
/// Size of an item's second line and of list metadata.
pub const FACT_SIZE: f32 = 12.;
/// Artwork box in list and column rows.
pub const ROW_ART_W: f32 = 30.;
pub const ROW_ART_H: f32 = 26.;
const ROW_R: f32 = 6.;
/// Tag dots before a name: their size and the gap between them.
const DOT: f32 = 8.;
const DOT_GAP: f32 = 3.;
/// Gap between the tag dots and the name.
const NAME_GAP: f32 = 6.;

/// How an item in a file view is marked.
#[derive(Clone, Copy, PartialEq)]
pub enum Mark {
    None,
    /// The keyboard lead while it is not selected.
    Focus,
    /// Selected in the active pane of the active window.
    Selected,
    /// Selected elsewhere, or on the way to the pane's folder: the same
    /// shape at lower contrast.
    Idle,
}

impl Mark {
    pub fn new(selected: bool, active: bool, focus: bool) -> Self {
        match (selected, active) {
            (true, true) => Mark::Selected,
            (true, false) => Mark::Idle,
            (false, _) if focus => Mark::Focus,
            (false, _) => Mark::None,
        }
    }

    /// The fill of a selected row or name chip: a soft tint of the ink
    /// under ordinary text, fainter when idle.
    pub fn fill(self, t: &theme::Theme) -> Option<Hsla> {
        match self {
            Mark::Selected => Some(t.fg.opacity(0.16)),
            Mark::Idle => Some(t.fg.opacity(0.09)),
            Mark::None | Mark::Focus => None,
        }
    }

    /// The weight of a name: heavier while selected in the active pane.
    pub fn weight(self) -> FontWeight {
        if self == Mark::Selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        }
    }

    /// A selected thumbnail's outline: ink, or pencil when idle.
    pub fn ink(self, t: &theme::Theme) -> Option<Hsla> {
        match self {
            Mark::Selected => Some(t.fg),
            Mark::Idle => Some(t.fg2),
            Mark::None | Mark::Focus => None,
        }
    }
}

/// A list or column row `width` wide: a rounded fill, tinted when selected
/// and faint on hover, with the accent ring on the keyboard lead. `content`
/// sits in the fill, which leaves a pixel above and below, so rows stand
/// apart.
pub(super) fn item_row(
    id: impl Into<ElementId>,
    mark: Mark,
    width: f32,
    t: &theme::Theme,
    content: Div,
) -> Stateful<Div> {
    let hover = t.hover;
    let fill = content
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h_full()
        .rounded(px(ROW_R))
        .whitespace_nowrap()
        .text_color(t.fg)
        .map(|d| match mark.fill(t) {
            Some(fill) => d.bg(fill),
            None => d.group_hover("item", move |s| s.bg(hover)),
        })
        .when(mark == Mark::Focus, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(ROW_R))
                    .border_2()
                    .border_color(t.accent),
            )
        });
    div()
        .id(id)
        .group("item")
        .flex_none()
        .w(px(width))
        .h(theme::ROW_H)
        .py(px(1.))
        .child(fill)
}

impl Browser {
    /// An entry's artwork fitted to `max_w` by `max_h`, with the size of its
    /// box. A thumbnail is a print with a thin shadow and barely rounded
    /// corners. An icon fills a square box and casts no shadow.
    pub(super) fn item_art(&self, e: &Entry, max_w: f32, max_h: f32) -> (AnyElement, f32, f32) {
        let Some(thumb) = self.thumbs.get(&e.path, e.modified) else {
            let side = max_w.min(max_h).floor();
            let icon = img(self.art_source(e, side)).size(px(side)).flex_none();
            return (icon.into_any_element(), side, side);
        };
        let ratio = thumb.width.max(1) as f32 / thumb.height.max(1) as f32;
        let w = max_w.min(max_h * ratio).round();
        let h = max_h.min(max_w / ratio).round();
        // Thumbnails go in the per-folder cache, freed on navigation.
        let print = div()
            .image_cache(self.image_cache.clone())
            .relative()
            .flex_none()
            .size_full()
            .rounded(px(2.))
            .shadow(thumb_shadow())
            .child(
                img(thumb.png.clone())
                    .size_full()
                    .rounded(px(2.))
                    .object_fit(ObjectFit::Cover),
            )
            .when(w >= 64. && lark::media::is_video(&e.path), |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(6.))
                        .bottom(px(6.))
                        .p(px(4.))
                        .rounded(px(6.))
                        .bg(gpui::hsla(0., 0., 0., 0.55))
                        .child(line_icon("play", 8., gpui::white())),
                )
            });
        (print.into_any_element(), w, h)
    }

    /// A list or column row's artwork, centered in its box.
    pub(super) fn row_art(&self, e: &Entry) -> Div {
        let (art, w, h) = self.item_art(e, ROW_ART_W, ROW_ART_H);
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(ROW_ART_W))
            .h(px(ROW_ART_H))
            .child(div().relative().flex_none().w(px(w)).h(px(h)).child(art))
    }

    /// An entry's tag dots, then its name at `weight` cut in the middle to
    /// fit `room` px, and whether the name was cut.
    pub(super) fn item_name(
        &self,
        window: &Window,
        e: &Entry,
        room: f32,
        weight: FontWeight,
    ) -> (Div, bool) {
        let tags = self.saved.settings.tags(&e.path).count() as f32;
        let dots_w = if tags > 0. {
            tags * (DOT + DOT_GAP) - DOT_GAP + NAME_GAP
        } else {
            0.
        };
        let name = fit_name(window, &e.name, e.is_dir, room - dots_w, weight);
        let cut = name.len() != e.name.len();
        let label = div()
            .flex()
            .items_center()
            .gap(px(NAME_GAP))
            .min_w_0()
            .whitespace_nowrap()
            .text_size(px(NAME_SIZE))
            .font_weight(weight)
            .line_height(px(20.))
            .children(self.tag_dots(&e.path))
            .child(name);
        (label, cut)
    }
}

/// The width of `text` drawn in the window font at `size` and `weight`.
pub(super) fn text_width(window: &Window, text: &str, size: f32, weight: FontWeight) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: gpui::Font {
            weight,
            ..gpui::font(theme::FONT)
        },
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .layout_line(text, px(size), &[run], None)
        .width
}

/// `name` as it fits in `room` px at the name size and `weight`: whole, or
/// cut in the middle with the extension kept, as in
/// "Screenshot 2026-…10.42.png".
pub(super) fn fit_name(
    window: &Window,
    name: &str,
    is_dir: bool,
    room: f32,
    weight: FontWeight,
) -> SharedString {
    let width = |text: &str| text_width(window, text, NAME_SIZE, weight);
    let room = px(room.max(0.));
    if width(name) <= room {
        return name.to_string().into();
    }
    let (stem, tail) = split_extension(name, is_dir);
    let stem: Vec<char> = stem.chars().collect();
    let mut lo = 0;
    let mut hi = stem.len().saturating_sub(1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&middle_cut(&stem, tail, mid)) <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    middle_cut(&stem, tail, lo).into()
}

/// `name` split before an extension of up to 12 bytes. Folders keep their
/// name whole.
fn split_extension(name: &str, is_dir: bool) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 && name.len() - dot <= 12 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// `keep` characters of `stem`, 60% from its start and 40% from its end,
/// joined by an ellipsis and followed by `tail`.
fn middle_cut(stem: &[char], tail: &str, keep: usize) -> String {
    let head = (keep * 3).div_ceil(5).min(stem.len());
    let end = (keep * 2 / 5).min(stem.len() - head);
    let start: String = stem[..head].iter().collect();
    let finish: String = stem[stem.len() - end..].iter().collect();
    format!("{}…{}{tail}", start.trim_end(), finish.trim_start())
}

/// Size of a `w`x`h` picture scaled to fit a `bound` square.
fn fit(w: u32, h: u32, bound: f32) -> (f32, f32) {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let scale = bound / w.max(h);
    ((w * scale).round(), (h * scale).round())
}

/// A small label shown on hover or keyboard focus.
#[derive(Clone)]
pub(super) struct Tip {
    text: SharedString,
    bg: Hsla,
    fg: Hsla,
    /// Clear room above the label. GPUI opens a tooltip at the pointer.
    drop: Pixels,
}

impl Tip {
    pub(super) fn new(text: impl Into<SharedString>, t: &theme::Theme) -> Self {
        Tip {
            text: text.into(),
            bg: t.fg,
            fg: t.window_bg,
            drop: Pixels::ZERO,
        }
    }
}

pub(super) fn tip(
    label: impl Into<SharedString>,
    t: &theme::Theme,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let tip = Tip::new(label, t);
    move |_, cx| cx.new(|_| tip.clone()).into()
}

/// A tip that opens below `bottom`, a window y, wherever the pointer is
/// above it, so it leaves the hovered control in view.
pub(super) fn tip_below(
    label: impl Into<SharedString>,
    bottom: Pixels,
    t: &theme::Theme,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let tip = Tip::new(label, t);
    move |window, cx| {
        let drop = (bottom + px(4.) - window.mouse_position().y).max(Pixels::ZERO);
        cx.new(|_| Tip {
            drop,
            ..tip.clone()
        })
        .into()
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt(self.drop).child(
            div()
                .px(px(7.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(self.bg)
                .text_color(self.fg)
                .text_size(px(11.5))
                .child(self.text.clone()),
        )
    }
}

/// A thumbnail's edge on the sheet, the same in both themes.
fn thumb_shadow() -> Vec<BoxShadow> {
    let layer = |y: f32, blur: f32, spread: f32, alpha: f32| BoxShadow {
        color: gpui::hsla(0., 0., 0., alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
    };
    vec![layer(1., 1., 0., 0.12), layer(2., 4., -2., 0.24)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_cut_keeps_the_extension() {
        let (stem, tail) = split_extension("Screenshot 2026-12-09 at 10.42.png", false);
        assert_eq!(tail, ".png");
        let stem: Vec<char> = stem.chars().collect();
        assert_eq!(middle_cut(&stem, tail, 15), "Screensho…10.42.png");
        assert_eq!(middle_cut(&stem, tail, 0), "….png");
    }

    #[test]
    fn folders_and_long_suffixes_keep_the_whole_name() {
        assert_eq!(split_extension("photos.2026", true), ("photos.2026", ""));
        assert_eq!(
            split_extension("notes.a-very-long-suffix", false),
            ("notes.a-very-long-suffix", "")
        );
        assert_eq!(split_extension(".bashrc", false), (".bashrc", ""));
    }
}
