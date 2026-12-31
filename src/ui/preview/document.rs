//! Interactive preview of PDFs and office documents: every page, with page
//! navigation, zoom and scrolling. PDFs are painted a page at a time by
//! `pdftoppm`, only near the view and at the resolution the zoom needs.
//! DOCX files try WordCraft before LibreOffice. Other office files use
//! LibreOffice. A DOCX can still show its text if the conversion fails.
//!
//! What the preview makes lives in a private temporary folder that goes with
//! the view, and dropping the view stops any helper still running.

mod convert;
mod docx;
mod layout;
mod toolbar;
use layout::{fit_scale, paint_dpi, Layout};
use toolbar::{floating, pill};

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui::{
    canvas, div, img, list, point, prelude::*, px, rgb, AnyElement, BoxShadow, Context, Entity,
    FontWeight, ListAlignment, ListState, ObjectFit, Pixels, Resource, RetainAllImageCache,
    ScrollHandle, ScrollWheelEvent, SharedString, Size, Window,
};
use tempfile::TempDir;

use self::convert::NO_OFFICE;
use crate::ui::scroll;
use crate::ui::theme::Theme;
use crate::ui::widgets::body_text;

const OFFICE_EXTS: &[&str] = &[
    "doc", "docx", "odt", "ods", "odp", "ppt", "pptx", "xls", "xlsx", "rtf",
];

/// Space around the pages, and between them.
const PAD: f32 = 24.;
const GAP: f32 = 16.;
/// Room under the last page so the toolbar never covers it.
const BOTTOM: f32 = 76.;
/// Logical pixels per point at 100%.
const ACTUAL: f32 = 96. / 72.;
const ZOOM_STEPS: &[f32] = &[
    0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1., 1.25, 1.5, 1.75, 2., 2.5, 3., 4.,
];
const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 4.;
/// Painted pages kept on each side of those in view.
const KEEP: usize = 2;
/// Pages painted at once.
const PAINTERS: usize = 4;
/// Longest side, in device pixels, of a painted page.
const MAX_PAGE_PX: f32 = 4096.;
/// Used until the first layout reports the real size.
const FALLBACK_VIEW: (f32, f32) = (900., 500.);

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) struct Document {
    pub(super) theme: Theme,
    state: State,
    work: Option<Arc<Work>>,
    /// Set on drop, so running helpers are killed.
    cancel: Arc<AtomicBool>,
    scroll: ScrollHandle,
    zoom: Zoom,
    /// The view's size at the last paint.
    view: Rc<Cell<Size<Pixels>>>,
    images: Entity<RetainAllImageCache>,
}

enum State {
    Loading(&'static str),
    Pages(Pages),
    Text {
        text: Arc<docx::Text>,
        list: ListState,
        note: &'static str,
    },
    Failed(&'static str),
}

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    /// Pages fill the width; landscape pages fit whole.
    Fit,
    /// 1.0 is actual size.
    Percent(f32),
}

struct Pages {
    pdf: PathBuf,
    /// Each page's size in points.
    sizes: Vec<(f32, f32)>,
    painted: HashMap<usize, Painted>,
    busy: HashSet<usize>,
    failed: HashSet<usize>,
    /// Pictures no page draws any more, to drop from the image cache.
    stale: Vec<PathBuf>,
}

struct Painted {
    dpi: u32,
    png: PathBuf,
    /// The coarser picture this one replaced, drawn beneath it so the page
    /// doesn't flash blank while the new one decodes.
    under: Option<PathBuf>,
}

enum Loaded {
    Pages(PathBuf, Vec<(f32, f32)>),
    Text(docx::Text, &'static str),
    Failed(&'static str),
}

/// The private folder for one preview. The last owner to let go removes it
/// on a worker thread.
struct Work(Option<TempDir>);

impl Work {
    fn new() -> Option<Arc<Work>> {
        let dir = tempfile::Builder::new()
            .prefix("lark-document-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .ok()?;
        Some(Arc::new(Work(Some(dir))))
    }

    fn path(&self) -> &Path {
        self.0.as_ref().expect("set until dropped").path()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            std::thread::spawn(move || drop(dir));
        }
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Blocking: measures a PDF, or converts an office file and measures that.
fn load(path: &Path, cancel: &AtomicBool) -> (Loaded, Option<Arc<Work>>) {
    let Some(work) = Work::new() else {
        return (Loaded::Failed("Can't prepare the preview"), None);
    };
    let ext = extension(path);
    let loaded = if ext == "pdf" {
        match convert::page_sizes(path, cancel) {
            Some(sizes) => Loaded::Pages(path.to_path_buf(), sizes),
            None => Loaded::Failed("Can't read this PDF"),
        }
    } else {
        match convert::office_pages(path, &ext, work.path(), cancel) {
            Ok((pdf, sizes)) => Loaded::Pages(pdf, sizes),
            Err(why) => fallback(path, why),
        }
    };
    (loaded, Some(work))
}

/// The DOCX text when the full layout isn't available.
fn fallback(path: &Path, why: &'static str) -> Loaded {
    if extension(path) == "docx" {
        if let Some(text) = docx::read(path) {
            let note = if why == NO_OFFICE {
                "Text only. Install LibreOffice for the full layout."
            } else {
                "Text only. LibreOffice couldn't lay out this document."
            };
            return Loaded::Text(text, note);
        }
    }
    Loaded::Failed(why)
}

impl Document {
    pub(super) fn supports(path: &Path) -> bool {
        let ext = extension(path);
        ext == "pdf" || OFFICE_EXTS.contains(&ext.as_str())
    }

    pub(super) fn new(path: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let loading = if extension(&path) == "pdf" {
            "Opening PDF…"
        } else {
            "Converting document…"
        };
        cx.spawn(async move |this, cx| {
            let (loaded, work) = cx
                .background_executor()
                .spawn(async move { load(&path, &flag) })
                .await;
            this.update(cx, |this, cx| this.loaded(loaded, work, cx))
                .ok();
        })
        .detach();
        Document {
            theme,
            state: State::Loading(loading),
            work: None,
            cancel,
            scroll: ScrollHandle::new(),
            zoom: Zoom::Fit,
            view: Rc::default(),
            images: RetainAllImageCache::new(cx),
        }
    }

    fn loaded(&mut self, loaded: Loaded, work: Option<Arc<Work>>, cx: &mut Context<Self>) {
        self.work = work;
        self.state = match loaded {
            Loaded::Pages(pdf, sizes) => State::Pages(Pages {
                pdf,
                sizes,
                painted: HashMap::new(),
                busy: HashSet::new(),
                failed: HashSet::new(),
                stale: Vec::new(),
            }),
            Loaded::Text(text, note) => State::Text {
                list: ListState::new(text.paragraphs.len() + 1, ListAlignment::Top, px(600.)),
                text: Arc::new(text),
                note,
            },
            Loaded::Failed(why) => State::Failed(why),
        };
        cx.notify();
    }

    fn view_size(&self) -> (f32, f32) {
        let size = self.view.get();
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        if w < 1. || h < 1. {
            FALLBACK_VIEW
        } else {
            (w, h)
        }
    }

    fn sizes(&self) -> &[(f32, f32)] {
        match &self.state {
            State::Pages(p) => &p.sizes,
            _ => &[],
        }
    }

    /// Logical pixels per point at `zoom`.
    fn scale_at(&self, zoom: Zoom) -> f32 {
        match zoom {
            Zoom::Fit => fit_scale(self.sizes(), self.view_size()),
            Zoom::Percent(p) => p * ACTUAL,
        }
    }

    fn scroll_pos(&self) -> (f32, f32) {
        let offset = self.scroll.offset();
        (-f32::from(offset.x), -f32::from(offset.y))
    }

    /// The page at the reading line, 40% down the view. At the very end it is
    /// the last page, however short.
    fn current_page(&self) -> usize {
        let sizes = self.sizes();
        let layout = Layout::new(sizes, self.scale_at(self.zoom));
        let (_, view_h) = self.view_size();
        let y = self.scroll_pos().1;
        if y >= layout.height - view_h - 1. && y > 0. {
            return sizes.len().saturating_sub(1);
        }
        layout.page_at(y + view_h * 0.4)
    }

    fn go_to(&mut self, page: usize, cx: &mut Context<Self>) {
        let layout = Layout::new(self.sizes(), self.scale_at(self.zoom));
        let Some(&top) = layout.tops.get(page) else {
            return;
        };
        let (_, view_h) = self.view_size();
        let y = (top - PAD).clamp(0., (layout.height - view_h).max(0.));
        let x = self.scroll.offset().x;
        self.scroll.set_offset(point(x, px(-y)));
        cx.notify();
    }

    pub(super) fn step_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.sizes().len();
        let page = self.current_page() as isize + delta;
        if count > 0 && (0..count as isize).contains(&page) {
            self.go_to(page as usize, cx);
        }
    }

    /// Changes the zoom, keeping the point at the middle of the view in place.
    fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        let (old, new) = (self.scale_at(self.zoom), self.scale_at(zoom));
        self.zoom = zoom;
        let sizes = self.sizes();
        if sizes.is_empty() || old == new {
            cx.notify();
            return;
        }
        let (view_w, view_h) = self.view_size();
        let (before, after) = (Layout::new(sizes, old), Layout::new(sizes, new));
        let (x, y) = self.scroll_pos();
        let mid = y + view_h / 2.;
        let page = before.page_at(mid);
        let into_page = (mid - before.tops[page]) / old;
        let y = after.tops[page] + into_page * new - view_h / 2.;
        let (w0, w1) = (before.width(view_w), after.width(view_w));
        let x = (x + view_w / 2.) / w0 * w1 - view_w / 2.;
        self.scroll.set_offset(point(
            px(-x.clamp(0., (w1 - view_w).max(0.))),
            px(-y.clamp(0., (after.height - view_h).max(0.))),
        ));
        cx.notify();
    }

    fn zoom_percent(&self) -> f32 {
        self.scale_at(self.zoom) / ACTUAL
    }

    /// One step along `ZOOM_STEPS`, up or down.
    fn zoom_step(&mut self, up: bool, cx: &mut Context<Self>) {
        let now = self.zoom_percent();
        let next = if up {
            ZOOM_STEPS.iter().find(|&&s| s > now * 1.01)
        } else {
            ZOOM_STEPS.iter().rev().find(|&&s| s < now * 0.99)
        };
        if let Some(&next) = next {
            self.set_zoom(Zoom::Percent(next), cx);
        }
    }

    /// Ctrl and the wheel zoom smoothly instead of scrolling.
    fn wheel_zoom(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let dy = f32::from(event.delta.pixel_delta(px(20.)).y);
        let next = (self.zoom_percent() * (dy / 250.).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
        self.set_zoom(Zoom::Percent(next), cx);
        cx.stop_propagation();
    }

    /// Starts painting pages in and near the view at the resolution the zoom
    /// needs, and lets go of pictures far from it.
    fn paint_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scale = self.scale_at(self.zoom);
        let (_, view_h) = self.view_size();
        let (_, y) = self.scroll_pos();
        let device = scale * window.scale_factor();
        let (Some(work), State::Pages(pages)) = (self.work.clone(), &mut self.state) else {
            return;
        };
        let layout = Layout::new(&pages.sizes, scale);
        let last_page = pages.sizes.len() - 1;
        let first = layout.page_at(y).saturating_sub(1);
        let last = (layout.page_at(y + view_h) + 1).min(last_page);

        let far: Vec<usize> = pages
            .painted
            .keys()
            .copied()
            .filter(|&ix| ix + KEEP < first || ix > last + KEEP)
            .collect();
        for ix in far {
            let painted = pages.painted.remove(&ix).expect("listed above");
            pages
                .stale
                .extend([Some(painted.png), painted.under].into_iter().flatten());
        }
        for png in pages.stale.drain(..) {
            let resource = Resource::Path(png.as_path().into());
            self.images
                .update(cx, |images, cx| images.remove(&resource, window, cx));
            cx.background_executor()
                .spawn(async move { std::fs::remove_file(png) })
                .detach();
        }

        for ix in first..=last {
            if pages.busy.len() >= PAINTERS {
                break;
            }
            let (w, h) = pages.sizes[ix];
            let dpi = paint_dpi(device, w.max(h));
            let sharp = pages.painted.get(&ix).is_some_and(|p| p.dpi >= dpi);
            if sharp || pages.busy.contains(&ix) || pages.failed.contains(&ix) {
                continue;
            }
            pages.busy.insert(ix);
            let pdf = pages.pdf.clone();
            let png = work.path().join(format!("page-{ix}-{dpi}.png"));
            let (cancel, work) = (self.cancel.clone(), work.clone());
            cx.spawn(async move |this, cx| {
                let job = png.clone();
                let ok = cx
                    .background_executor()
                    .spawn(async move {
                        let _work = work;
                        convert::render_page(&pdf, ix + 1, dpi, &job, &cancel)
                    })
                    .await;
                this.update(cx, |this, cx| this.painted(ix, dpi, ok.then_some(png), cx))
                    .ok();
            })
            .detach();
        }
    }

    fn painted(&mut self, ix: usize, dpi: u32, png: Option<PathBuf>, cx: &mut Context<Self>) {
        let State::Pages(pages) = &mut self.state else {
            return;
        };
        pages.busy.remove(&ix);
        match png {
            Some(png) => {
                let old = pages.painted.remove(&ix);
                let under = old.map(|old| {
                    pages.stale.extend(old.under);
                    old.png
                });
                pages.painted.insert(ix, Painted { dpi, png, under });
            }
            None => {
                pages.failed.insert(ix);
            }
        }
        cx.notify();
    }

    // ----- Rendering -----

    fn render_pages(&self, cx: &mut Context<Self>) -> AnyElement {
        let State::Pages(pages) = &self.state else {
            unreachable!("called for pages")
        };
        let t = &self.theme;
        let scale = self.scale_at(self.zoom);
        let layout = Layout::new(&pages.sizes, scale);
        let (view_w, _) = self.view_size();
        let sheets = pages.sizes.iter().enumerate().map(|(ix, &(w, h))| {
            let sheet = div()
                .relative()
                .flex_none()
                .w(px((w * scale).round()))
                .h(px((h * scale).round()))
                .bg(gpui::white())
                .shadow(page_shadow());
            let picture = |png: &PathBuf| {
                img(png.clone())
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Fill)
            };
            match pages.painted.get(&ix) {
                Some(p) => sheet
                    .children(p.under.as_ref().map(picture))
                    .child(picture(&p.png)),
                None => sheet.flex().items_center().justify_center().child(
                    div().text_size(px(12.)).text_color(rgb(0x9aa1ab)).child(
                        if pages.failed.contains(&ix) {
                            SharedString::from("Can't show this page")
                        } else {
                            format!("Page {}", ix + 1).into()
                        },
                    ),
                ),
            }
        });
        let content = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(GAP))
            .w(px(layout.width(view_w)))
            .pt(px(PAD))
            .pb(px(BOTTOM))
            .image_cache(self.images.clone())
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                if event.modifiers.control {
                    this.wheel_zoom(event, cx);
                }
            }))
            .children(sheets);
        div()
            .size_full()
            .child(scroll::vertical(
                div()
                    .id("document-pages")
                    .size_full()
                    .overflow_x_scroll()
                    .child(content),
                Some(&self.scroll),
                t.fg,
            ))
            .child(self.toolbar(cx))
            .into_any_element()
    }

    /// The floating page and zoom controls.
    fn render_text(&self) -> AnyElement {
        let State::Text {
            text,
            list: state,
            note,
        } = &self.state
        else {
            unreachable!("called for text")
        };
        let t = &self.theme;
        let (view_w, _) = self.view_size();
        let column = (view_w - 2. * PAD).clamp(200., 720.);
        let text = text.clone();
        let count = text.paragraphs.len();
        let theme = t.clone();
        let body = list(state.clone(), move |ix, _, _| {
            let sheet = div().w(px(column)).px(px(48.)).bg(gpui::white());
            let sheet = match text.paragraphs.get(ix) {
                Some(p) => sheet.child(paragraph(p, ix, &theme)),
                // The last row closes the sheet.
                None => sheet
                    .pb(px(40.))
                    .rounded_b(px(3.))
                    .when(text.truncated, |s| {
                        s.child(
                            div()
                                .pt(px(16.))
                                .text_size(px(12.))
                                .text_color(rgb(0x6b7280))
                                .child(body_text(
                                    "truncation",
                                    "The rest of this document isn't shown.",
                                    &theme,
                                )),
                        )
                    }),
            };
            div()
                .w_full()
                .flex()
                .justify_center()
                .when(ix == 0, |row| row.pt(px(PAD + 32.)))
                .when(ix == count, |row| row.pb(px(PAD)))
                .child(sheet.when(ix == 0, |s| s.pt(px(40.)).rounded_t(px(3.))))
                .into_any_element()
        })
        .size_full();
        div()
            .size_full()
            .child(body)
            .child(
                floating().top(px(12.)).child(
                    pill(t)
                        .px(px(12.))
                        .text_size(px(12.))
                        .text_color(t.fg2)
                        .child(body_text("document-note", *note, t)),
                ),
            )
            .into_any_element()
    }
}

impl Render for Document {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.paint_visible(window, cx);
        let t = &self.theme;
        let body = match &self.state {
            State::Loading(note) | State::Failed(note) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(t.fg2)
                .child(body_text("document-note", *note, t))
                .into_any_element(),
            State::Pages(_) => self.render_pages(cx),
            State::Text { .. } => self.render_text(),
        };
        let view = self.view.clone();
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(t.preview_body)
            .child(
                canvas(
                    move |bounds, window, _| {
                        if view.get() != bounds.size {
                            view.set(bounds.size);
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(body)
    }
}

fn paragraph(p: &docx::Paragraph, ix: usize, t: &Theme) -> impl IntoElement {
    let (size, weight, top) = match p.style {
        docx::Style::Heading(0) => (24., FontWeight::BOLD, 8.),
        docx::Style::Heading(1) => (19., FontWeight::BOLD, 18.),
        docx::Style::Heading(2) => (16., FontWeight::SEMIBOLD, 14.),
        docx::Style::Heading(_) => (14., FontWeight::SEMIBOLD, 12.),
        _ => (13.5, FontWeight::NORMAL, 0.),
    };
    let text = p.text.replace('\t', "    ");
    let text = if p.style == docx::Style::ListItem {
        format!("•  {text}")
    } else {
        text
    };
    div()
        .pt(px(top))
        .pb(px(8.))
        .text_size(px(size))
        .line_height(px(size * 1.5))
        .font_weight(weight)
        .text_color(rgb(0x1f2329))
        .when(p.style == docx::Style::ListItem, |d| d.pl(px(14.)))
        .child(body_text(
            ("paragraph", ix),
            if text.is_empty() { " ".into() } else { text },
            t,
        ))
}

fn page_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.18),
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
        },
        BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.12),
            offset: point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(-6.),
        },
    ]
}

/// A full-width strip that centers what floats in it.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_pdf_and_office_files() {
        for name in ["a.PDF", "b.docx", "c.odt", "d.pptx", "e.xls", "f.rtf"] {
            assert!(Document::supports(Path::new(name)), "{name}");
        }
        for name in ["a.txt", "b.zip", "pdf", "c.docx.png"] {
            assert!(!Document::supports(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn loads_pdfs_and_reports_missing_office() {
        let dir = tempfile::tempdir().unwrap();
        let never = AtomicBool::new(false);
        let (loaded, work) = load(&dir.path().join("nothing.pdf"), &never);
        assert!(matches!(loaded, Loaded::Failed("Can't read this PDF")));
        let work_dir = work.as_ref().unwrap().path().to_path_buf();
        assert!(work_dir.is_dir());
        drop(work);
        for _ in 0..100 {
            if !work_dir.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!work_dir.exists());

        let pdf = dir.path().join("two.pdf");
        std::fs::write(&pdf, convert::tests::two_page_pdf()).unwrap();
        let Loaded::Pages(from, sizes) = load(&pdf, &never).0 else {
            panic!("expected pages");
        };
        assert_eq!((from, sizes.len()), (pdf, 2));

        if convert::office().is_none() {
            let docx = dir.path().join("a.docx");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&docx).unwrap());
            zip.start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            std::io::Write::write_all(
                &mut zip,
                b"<w:document><w:body><w:p><w:r><w:t>Hi</w:t></w:r></w:p></w:body></w:document>",
            )
            .unwrap();
            zip.finish().unwrap();
            let Loaded::Text(text, note) = fallback(&docx, NO_OFFICE) else {
                panic!("expected text");
            };
            assert_eq!(text.paragraphs[0].text, "Hi");
            assert!(note.contains("Install LibreOffice"));

            let odt = dir.path().join("a.odt");
            std::fs::write(&odt, b"not really").unwrap();
            assert!(matches!(load(&odt, &never).0, Loaded::Failed(NO_OFFICE)));
        }
    }
}
