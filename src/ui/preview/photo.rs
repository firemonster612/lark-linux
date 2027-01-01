//! A photo in the Space preview, with zoom, pan and markup. The original is
//! decoded off the GPUI thread within the bounds in `export` and shown from a
//! texture as large as the window. The first mark or a zoom past that texture
//! decodes it again, to keep its pixels for the magnifiers and saving and to
//! draw it at up to `atlas::TEXTURE_PX`. Marks live in source pixel
//! coordinates, so the saved copy is drawn at the original resolution
//! whatever the zoom was.
//!
//! Every mark stays editable: pressing on one with any tool selects it and
//! drags it, and the selected mark shows handles (`edit::grips`). A new mark
//! is selected as soon as it is drawn. Each gesture or key press is one undo
//! step.
//!
//! Click or F6 gives the photo the preview's focus handle. Escape ends
//! editing and hands the keyboard back to the folder.

mod atlas;
mod edit;
mod export;
mod labels;
mod marks;
mod markup;
mod pointer;
mod stage;
mod toolbar;
mod view;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    actions, div, prelude::*, BackgroundExecutor, Bounds, Context, FocusHandle, KeyBinding,
    NoAction, Pixels, Point, RenderImage, SharedString, Task, Window,
};
use image::RgbaImage;

use super::{Dismiss, MoveDown, MoveLeft, MoveRight, MoveUp, Open};
use crate::ui::text_field::TextField;
use crate::ui::theme::Theme;
use crate::ui::{ExtendDown, ExtendLeft, ExtendRight, ExtendUp};
use atlas::Atlas;
use edit::{Grip, History, Order};
use marks::{Label, Mark, Pt, Shape, Tool, COLORS, LENS_ZOOM};
use view::{resolve, View};

actions!(
    photo,
    [
        UndoMark,
        RedoMark,
        DeleteMark,
        DuplicateMark,
        BringForward,
        SendBackward,
        SaveCopy,
    ]
);

/// The label field handles text editing before the viewer, so these keys
/// do nothing in it and Escape leaves it. They follow the field, not the
/// user's shortcuts, so `keymap` binds them after its table.
pub(in crate::ui) fn guards() -> Vec<KeyBinding> {
    let typing = Some("Photo && TextInput");
    let mut keys: Vec<KeyBinding> = ["space", "enter", "left", "right", "up", "down"]
        .map(|k| KeyBinding::new(k, NoAction, typing))
        .into();
    keys.push(KeyBinding::new("escape", Dismiss, typing));
    keys
}

const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
const ZOOM_STEP: f32 = 1.25;
/// Shortest drag, in screen pixels, that makes a shape.
const MIN_DRAG: f32 = 6.;
/// How near, in screen pixels, the pointer must be to grab a mark or handle.
const GRAB_PX: f32 = 6.;
const GRIP_PX: f32 = 9.;
/// Radius on screen of a magnifier placed with a click.
const LENS_PX: f32 = 80.;
/// Screen pixels a duplicate is offset by.
const DUPLICATE_PX: f32 = 16.;
const MAX_TEXT_CHARS: usize = 200;
const LABEL_CACHE: usize = 128;
const MIN_TEXTURE_PX: u32 = 1024;

enum State {
    Loading,
    Ready(Picture),
    Failed(SharedString),
}

struct Picture {
    /// The original's width and height.
    size: (u32, u32),
    version: export::Version,
    texture: Arc<RenderImage>,
    original: Original,
}

/// The photo's own pixels.
enum Original {
    Dropped,
    Loading {
        _load: Task<()>,
    },
    Ready(Arc<RgbaImage>),
    /// The file changed or went away since it was shown.
    Lost,
}

/// Decoding a photo takes up to a few hundred megabytes, so one is decoded at
/// a time. A photo that closes while it waits never starts. Reading takes no
/// turn, so a photo on a slow mount holds up no other.
async fn decode_in_turn<T: Send + 'static>(
    executor: &BackgroundExecutor,
    path: PathBuf,
    expected: Option<export::Version>,
    decode: impl FnOnce(export::Source) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    static DECODING: async_lock::Mutex<()> = async_lock::Mutex::new(());
    let source = executor
        .spawn(async move { export::read(&path, expected) })
        .await?;
    let turn = DECODING.lock().await;
    executor
        .spawn(async move {
            let _turn = turn;
            decode(source)
        })
        .await
}

impl Picture {
    /// Blocking: decodes `source` for a window `screen_px` device pixels long.
    fn open(source: export::Source, screen_px: u32) -> Result<Picture, String> {
        let image = export::decode(&source)?;
        let size = (image.width(), image.height());
        let px = screen_px.clamp(MIN_TEXTURE_PX, atlas::TEXTURE_PX);
        let image = if size.0.max(size.1) > px {
            image.thumbnail(px, px)
        } else {
            image
        };
        Ok(Picture {
            size,
            version: source.version,
            texture: atlas::texture(image.into_rgba8()).ok_or("The image is empty")?,
            original: Original::Dropped,
        })
    }

    fn dims(&self) -> (f32, f32) {
        (self.size.0 as f32, self.size.1 as f32)
    }

    fn pixels(&self) -> Option<&Arc<RgbaImage>> {
        match &self.original {
            Original::Ready(image) => Some(image),
            _ => None,
        }
    }

    /// Whether a larger texture would look sharper at `zoom` device pixels
    /// per source pixel.
    fn coarse_at(&self, zoom: f32) -> bool {
        let texture = self.texture.size(0);
        let drawn = texture.width.0.max(texture.height.0) as u32;
        let long = self.size.0.max(self.size.1);
        drawn < long.min(atlas::TEXTURE_PX) && long as f32 * zoom > drawn as f32 + 1.
    }
}

enum Drag {
    Pan {
        last: Point<Pixels>,
    },
    /// A new mark being drawn through these points.
    Draw(Vec<Pt>),
    /// A label press that may become an edit on release or a move on drag.
    Label {
        index: usize,
        start: Pt,
    },
    /// Mark `index` being moved, or reshaped by `grip`, from where the press
    /// found it.
    Shape {
        index: usize,
        grip: Option<Grip>,
        start: Pt,
        original: Mark,
        before: Vec<Mark>,
    },
}

/// What the pointer is over when no button is held.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hover {
    Grip(Grip),
    Mark(usize),
}

/// Text mark `index` being typed into.
struct Typing {
    index: usize,
    field: TextField,
    before: Vec<Mark>,
}

/// A picker unfolded from its single button in a narrow toolbar.
#[derive(Clone, Copy, PartialEq)]
enum Picker {
    Colors,
    Widths,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum TexKey {
    /// Center, radius and zoom bits, the texture's side, and its redactions.
    Lens([u32; 5], Vec<marks::Redaction>),
    Label(Label),
}

struct Notice {
    text: SharedString,
    error: bool,
}

pub(in crate::ui) struct Photo {
    path: PathBuf,
    pub(super) theme: Theme,
    state: State,
    /// `None` fits the picture to the stage and follows its size.
    view: Option<View>,
    tool: Tool,
    color: usize,
    width: usize,
    lens_zoom: f32,
    history: History,
    selected: Option<usize>,
    hover: Option<Hover>,
    drag: Option<Drag>,
    typing: Option<Typing>,
    unfolded: Option<Picker>,
    /// Stage bounds from the last paint, for mapping the mouse.
    stage: Rc<Cell<Bounds<Pixels>>>,
    textures: Atlas<TexKey>,
    /// Label bitmaps, which hit testing measures and the stage draws.
    labels: RefCell<HashMap<Label, Arc<RgbaImage>>>,
    focus: FocusHandle,
    notice: Option<Notice>,
    saving: bool,
    _load: Task<()>,
}

impl Photo {
    pub(in crate::ui) fn supports(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
    }

    pub(super) fn new(
        path: PathBuf,
        theme: Theme,
        focus: FocusHandle,
        screen_px: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = path.clone();
        let load = cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let open = move |source| Picture::open(source, screen_px);
            let loaded = decode_in_turn(&executor, source, None, open).await;
            this.update(cx, |p, cx| {
                p.state = match loaded {
                    Ok(picture) => State::Ready(picture),
                    Err(e) => State::Failed(e.into()),
                };
                cx.notify();
            })
            .ok();
        });
        cx.on_release(|p: &mut Self, cx| {
            let texture = p.picture().map(|picture| picture.texture.clone());
            p.textures.release(texture, cx);
        })
        .detach();
        Photo {
            path,
            theme,
            state: State::Loading,
            view: None,
            tool: Tool::Arrow,
            color: 0,
            width: 1,
            lens_zoom: LENS_ZOOM,
            history: History::default(),
            selected: None,
            hover: None,
            drag: None,
            typing: None,
            unfolded: None,
            stage: Rc::default(),
            textures: Atlas::default(),
            labels: RefCell::default(),
            focus,
            notice: None,
            saving: false,
            _load: load,
        }
    }

    // ----- Geometry -----

    pub(super) fn has_marks(&self) -> bool {
        !self.history.marks.is_empty()
    }

    pub(super) fn loading(&self) -> bool {
        matches!(self.state, State::Loading)
    }

    fn picture(&self) -> Option<&Picture> {
        match &self.state {
            State::Ready(p) => Some(p),
            _ => None,
        }
    }

    pub(super) fn image_size(&self) -> Option<(u32, u32)> {
        self.picture().map(|p| p.size)
    }

    /// Brings back the original once a mark or the zoom needs it. `scale` is
    /// the window's.
    fn want_original(&mut self, scale: f32, cx: &mut Context<Self>) {
        let marking = self.has_marks() || matches!(self.drag, Some(Drag::Draw(_)));
        let zoom = self.current_view().map_or(0., |v| v.zoom * scale);
        let State::Ready(picture) = &mut self.state else {
            return;
        };
        let needed = marking || picture.coarse_at(zoom);
        if !needed || !matches!(picture.original, Original::Dropped) {
            return;
        }
        let (path, version) = (self.path.clone(), picture.version);
        let load = cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let loaded = decode_in_turn(&executor, path, Some(version), |source| {
                let image = export::decode(&source)?.into_rgba8();
                let texture = atlas::texture(atlas::screen_copy(&image));
                Ok((Arc::new(image), texture))
            })
            .await;
            this.update(cx, |p, cx| {
                p.original_loaded(loaded);
                cx.notify();
            })
            .ok();
        });
        picture.original = Original::Loading { _load: load };
    }

    fn original_loaded(
        &mut self,
        loaded: Result<(Arc<RgbaImage>, Option<Arc<RenderImage>>), String>,
    ) {
        let State::Ready(picture) = &mut self.state else {
            return;
        };
        match loaded {
            Ok((image, texture)) => {
                picture.original = Original::Ready(image);
                if let Some(texture) = texture {
                    let old = std::mem::replace(&mut picture.texture, texture);
                    self.textures.retire(old);
                }
            }
            Err(e) => {
                picture.original = Original::Lost;
                self.notice = Some(Notice {
                    text: e.into(),
                    error: true,
                });
            }
        }
    }

    fn stage_size(&self) -> (f32, f32) {
        let s = self.stage.get().size;
        (s.width.into(), s.height.into())
    }

    fn current_view(&self) -> Option<View> {
        let img = self.picture()?.dims();
        Some(resolve(self.view, img, self.stage_size()))
    }

    fn local(&self, pos: Point<Pixels>) -> (f32, f32) {
        let o = self.stage.get().origin;
        ((pos.x - o.x).into(), (pos.y - o.y).into())
    }

    fn zoom_by(&mut self, factor: f32, anchor: Option<(f32, f32)>) {
        let (Some(view), Some(p)) = (self.current_view(), self.picture()) else {
            return;
        };
        let stage = self.stage_size();
        let anchor = anchor.unwrap_or((stage.0 / 2., stage.1 / 2.));
        self.view = Some(view.zoomed(factor, anchor, p.dims(), stage));
    }

    fn label_bitmap(&self, label: &Label) -> Arc<RgbaImage> {
        if let Some(b) = self.labels.borrow().get(label) {
            return b.clone();
        }
        let bitmap = Arc::new(export::raster(label));
        let mut cache = self.labels.borrow_mut();
        if cache.len() >= LABEL_CACHE {
            cache.clear();
        }
        cache.insert(label.clone(), bitmap.clone());
        bitmap
    }

    /// A label's size in source pixels. Blank text gets a caret-sized box
    /// so it can still be found and typed into.
    fn measure(&self, label: &Label) -> (f32, f32) {
        let b = self.label_bitmap(label);
        if b.width() == 0 {
            (label.px as f32 * 0.5, label.px as f32 * 1.2)
        } else {
            (b.width() as f32, b.height() as f32)
        }
    }

    /// The handle or mark at source point `at`. Handles of the selected mark
    /// come first, then marks from the top. Outlined boxes count inside only
    /// with the select tool, so other tools can draw inside them.
    fn target_at(&self, at: Pt, zoom: f32) -> Option<Hover> {
        let measure = |l: &Label| self.measure(l);
        if let Some(m) = self.selected.and_then(|i| self.history.marks.get(i)) {
            let grip = edit::grips(m, &measure)
                .into_iter()
                .map(|(g, p)| (g, p.dist(at)))
                .filter(|&(_, d)| d <= GRIP_PX / zoom)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((g, _)) = grip {
                return Some(Hover::Grip(g));
            }
        }
        let inside = self.tool == Tool::Select;
        self.history
            .marks
            .iter()
            .rposition(|m| edit::hit(m, at, GRAB_PX / zoom, inside, &measure))
            .map(Hover::Mark)
    }

    /// The mark the current drag would make.
    fn draft(&self) -> Option<Mark> {
        let Some(Drag::Draw(points)) = &self.drag else {
            return None;
        };
        let (view, (w, h)) = (self.current_view()?, self.image_size()?);
        let color = COLORS[self.color].1;
        let width = marks::stroke_width(self.width, w, h);
        if self.tool == Tool::Lens {
            // A click places a lens of a set size, so it shows at once.
            let (center, end) = (points[0], points[points.len() - 1]);
            let dragged = center.dist(end) * view.zoom >= MIN_DRAG;
            let radius = if dragged {
                center.dist(end)
            } else {
                LENS_PX / view.zoom
            };
            return Some(Mark {
                shape: Shape::Lens {
                    center,
                    radius,
                    zoom: self.lens_zoom,
                },
                color,
                width,
            });
        }
        marks::build(self.tool, points, color, width, MIN_DRAG / view.zoom)
    }
}

/// Redraws after an action the editor `done`, and otherwise lets the action
/// reach the preview window.
fn handle(cx: &mut Context<Photo>, done: bool) {
    if done {
        cx.notify();
    } else {
        cx.propagate();
    }
}

impl Render for Photo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.textures.next_render() {
            window.drop_image(image).ok();
        }
        div()
            .id("photo")
            .track_focus(&self.focus)
            .key_context(if self.typing.is_some() {
                "Photo TextInput"
            } else {
                "Photo"
            })
            .on_key_down(cx.listener(|p, e, _, cx| p.key_down(e, cx)))
            .on_action(cx.listener(|p, _: &Dismiss, _, cx| {
                p.finish_typing();
                p.select(None);
                p.unfolded = None;
                cx.notify();
                cx.propagate();
            }))
            .on_action(cx.listener(|p, _: &MoveLeft, _, cx| handle(cx, p.nudge(-1., 0.))))
            .on_action(cx.listener(|p, _: &MoveRight, _, cx| handle(cx, p.nudge(1., 0.))))
            .on_action(cx.listener(|p, _: &MoveUp, _, cx| handle(cx, p.nudge(0., -1.))))
            .on_action(cx.listener(|p, _: &MoveDown, _, cx| handle(cx, p.nudge(0., 1.))))
            .on_action(cx.listener(|p, _: &ExtendLeft, _, cx| handle(cx, p.nudge(-10., 0.))))
            .on_action(cx.listener(|p, _: &ExtendRight, _, cx| handle(cx, p.nudge(10., 0.))))
            .on_action(cx.listener(|p, _: &ExtendUp, _, cx| handle(cx, p.nudge(0., -10.))))
            .on_action(cx.listener(|p, _: &ExtendDown, _, cx| handle(cx, p.nudge(0., 10.))))
            .on_action(cx.listener(|p, _: &Open, _, cx| {
                let text = p
                    .selected
                    .filter(|&i| matches!(p.history.marks[i].shape, Shape::Text { .. }));
                if let Some(i) = text {
                    p.start_typing(i);
                }
                handle(cx, text.is_some())
            }))
            .on_action(cx.listener(|p, _: &UndoMark, _, cx| handle(cx, p.step_history(true))))
            .on_action(cx.listener(|p, _: &RedoMark, _, cx| handle(cx, p.step_history(false))))
            .on_action(cx.listener(|p, _: &DeleteMark, _, cx| handle(cx, p.delete_selected())))
            .on_action(
                cx.listener(|p, _: &DuplicateMark, _, cx| handle(cx, p.duplicate_selected())),
            )
            .on_action(cx.listener(|p, _: &BringForward, _, cx| {
                handle(cx, p.arrange_selected(Order::Forward))
            }))
            .on_action(cx.listener(|p, _: &SendBackward, _, cx| {
                handle(cx, p.arrange_selected(Order::Backward))
            }))
            .on_action(cx.listener(|p, _: &SaveCopy, _, cx| p.save(cx)))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.stage(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_photo(test: impl FnOnce(&mut Photo) + 'static) {
        gpui::Application::headless().run(move |cx| {
            let photo = cx.new(|cx| {
                Photo::new(
                    PathBuf::new(),
                    crate::ui::theme::daylight(),
                    cx.focus_handle(),
                    0,
                    cx,
                )
            });
            photo.update(cx, |p, _| test(p));
            cx.spawn(async |cx| cx.update(|cx| cx.quit()).unwrap())
                .detach();
        });
    }

    #[test]
    fn lens_toolbar_zoom_tracks_the_dragged_knob() {
        with_photo(|p| {
            let center = Pt::new(100., 100.);
            p.history.marks.push(Mark {
                shape: Shape::Lens {
                    center,
                    radius: 40.,
                    zoom: LENS_ZOOM,
                },
                color: COLORS[0].1,
                width: 4.,
            });
            p.selected = Some(0);
            p.grab(0, Some(Grip::Zoom), center);
            p.move_shape(center.add(Pt::new(0., -20.)), 1.);
            p.finish_drag();
            let zoom = LENS_ZOOM * 2.;
            assert_eq!(p.lens_zoom(), zoom, "the toolbar shows the knob's zoom");
            p.step_lens_zoom(ZOOM_STEP);
            assert!(
                matches!(p.history.marks[0].shape, Shape::Lens { zoom: z, .. } if z == zoom * ZOOM_STEP)
            );
            p.step_lens_zoom(1. / ZOOM_STEP);
            assert_eq!(p.lens_zoom(), zoom);
        });
    }

    #[test]
    fn text_tool_moves_an_existing_label_on_drag_and_edits_on_click() {
        with_photo(|p| {
            p.tool = Tool::Text;
            let at = Pt::new(40., 20.);
            let press = at.add(Pt::new(16., 8.));
            p.history.marks.push(Mark {
                shape: Shape::Text {
                    at,
                    text: "A label".into(),
                    size: 20.,
                },
                color: COLORS[0].1,
                width: 4.,
            });
            let delta = Pt::new(35., 10.);
            p.press_mark(0, press, 1);
            assert!(p.move_shape(press.add(delta), 1.));
            p.finish_drag();
            assert!(p.typing.is_none());
            assert!(
                matches!(p.history.marks[0].shape, Shape::Text { at: pos, .. } if pos == at.add(delta))
            );

            p.press_mark(0, press.add(delta), 1);
            assert!(
                p.typing.is_none(),
                "wait for release before opening the editor"
            );
            p.move_shape(press.add(delta).add(Pt::new(1., 0.)), 1.);
            p.finish_drag();
            assert_eq!(p.typing.as_ref().map(|t| t.index), Some(0));
        });
    }

    /// A 3000 px wide photo in a small window, after its first mark.
    fn marked(edit: impl FnOnce(&Path) + 'static, check: impl FnOnce(&Path, &Photo) + 'static) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        RgbaImage::from_pixel(3000, 40, image::Rgba([9, 8, 7, 255]))
            .save(&path)
            .unwrap();
        gpui::Application::headless().run(move |cx| {
            let theme = crate::ui::theme::daylight();
            let focus = cx.focus_handle();
            let photo = cx.new(|cx| Photo::new(path.clone(), theme, focus, 0, cx));
            cx.spawn(async move |cx| {
                let wait = async |cx: &mut gpui::AsyncApp, done: fn(&Photo) -> bool| {
                    while !photo.read_with(cx, |p, _| done(p)).unwrap() {
                        let tick = std::time::Duration::from_millis(5);
                        cx.background_executor().timer(tick).await;
                    }
                };
                wait(cx, |p| !p.loading()).await;
                photo
                    .update(cx, |p, cx| {
                        let picture = p.picture().unwrap();
                        assert_eq!(picture.size, (3000, 40));
                        assert_eq!(picture.texture.size(0).width.0, 1024);
                        assert!(!picture.coarse_at(0.3) && picture.coarse_at(0.5));
                        p.want_original(1., cx);
                        let dropped = &p.picture().unwrap().original;
                        assert!(matches!(dropped, Original::Dropped));
                        edit(&path);
                        p.history.marks.push(Mark {
                            shape: Shape::Redact(Pt::new(0., 0.), Pt::new(10., 10.)),
                            color: COLORS[0].1,
                            width: 1.,
                        });
                        p.want_original(1., cx);
                        p.save(cx);
                    })
                    .unwrap();
                wait(cx, |p| {
                    let original = &p.picture().unwrap().original;
                    !p.saving && !matches!(original, Original::Loading { .. })
                })
                .await;
                photo.read_with(cx, |p, _| check(&path, p)).unwrap();
                cx.update(|cx| cx.quit()).unwrap();
            })
            .detach();
        });
    }

    #[test]
    fn a_mark_brings_back_the_original_to_draw_and_save() {
        marked(
            |_| {},
            |path, p| {
                let picture = p.picture().unwrap();
                assert_eq!(picture.pixels().unwrap().dimensions(), (3000, 40));
                assert_eq!(picture.texture.size(0).width.0, 3000);
                let copy = image::open(path.with_file_name("wide annotated.png")).unwrap();
                assert_eq!((copy.width(), copy.height()), (3000, 40));
            },
        );
    }

    #[test]
    fn a_photo_replaced_on_disk_is_not_drawn_or_saved_over() {
        marked(
            |path| RgbaImage::new(3000, 41).save(path).unwrap(),
            |path, p| {
                assert!(matches!(p.picture().unwrap().original, Original::Lost));
                assert!(p.notice.as_ref().is_some_and(|n| n.error));
                assert!(!path.with_file_name("wide annotated.png").exists());
            },
        );
    }

    #[test]
    fn supports_decodable_extensions_in_any_case() {
        assert!(Photo::supports(Path::new("/a/Shot.PNG")));
        assert!(Photo::supports(Path::new("b.jpeg")));
        assert!(!Photo::supports(Path::new("c.svg")));
        assert!(!Photo::supports(Path::new("noext")));
    }
}
