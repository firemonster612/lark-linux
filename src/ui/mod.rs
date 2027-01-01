//! The GPUI window. `browser` owns state and actions; the other modules render
//! one region each.

mod actions;
mod app_actions;
mod archive;
mod batch;
mod blur;
mod browser;
mod chrome;
mod cloud;
mod columns;
mod devices;
mod drag;
mod editing;
mod feedback;
mod field;
mod frame;
mod glyphs;
mod grid;
mod keymap;
mod list;
mod menu;
pub(crate) mod motion;
mod network;
mod panes;
mod preferences;
mod preview;
mod properties;
mod regions;
mod scroll;
mod search;
mod settings;
mod sidebar;
mod surface;
mod surprises;
#[cfg(test)]
mod test_window;
mod text_field;
mod theme;
mod thumbs;
mod tray;
mod watch;
mod widgets;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    actions, px, size, App, AppContext, Application, Bounds, PlatformDisplay, TitlebarOptions,
    WindowBounds, WindowOptions,
};

use crate::assets::Assets;
use crate::browse::pane::Pick;
use crate::browse::session::{self, Geometry, WindowState};
use browser::Browser;
use settings::Loaded;

actions!(
    lark,
    [
        GoBack,
        GoForward,
        GoUp,
        ViewIcons,
        ViewList,
        ViewColumns,
        ToggleHidden,
        Find,
        FindFiles,
        Reload,
        Quit,
        Open,
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        ExtendUp,
        ExtendDown,
        ExtendLeft,
        ExtendRight,
        MoveHome,
        MoveEnd,
        PageUp,
        PageDown,
        SelectAll,
        Dismiss,
        TogglePreview,
        ToggleInspector,
    ]
);

/// Opens the window on `dir`, selecting `pick`, and shows `error` if the
/// requested start location could not be used. With desks saved from last
/// time, reopens their windows instead, and a `named` start location opens
/// on a new desk beside them.
pub fn run(dir: PathBuf, pick: Pick, named: bool, error: Option<String>) {
    // First, so the icons are read while GPUI starts.
    let assets = Assets::system();
    let saved = std::thread::spawn(|| {
        let loaded = Loaded::read();
        let restored: Vec<WindowState> = session::file()
            .map(|f| {
                let reopen = loaded.settings.reopen_desks;
                session::claim(&f, std::process::id(), reopen, session::running)
            })
            .unwrap_or_default();
        (loaded, restored)
    });
    Application::new()
        .with_assets(assets)
        .run(move |cx: &mut App| {
            cx.spawn(async move |cx| {
                // Wayland delivers the output dimensions after startup enters the event loop.
                for _ in 0..80 {
                    if cx
                        .update(|cx| startup_display(cx).is_some())
                        .unwrap_or(true)
                    {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(2))
                        .await;
                }
                let (loaded, restored) = saved.join().expect("the settings thread finished");
                let _ = cx.update(move |cx| {
                    motion::init(cx);
                    scroll::set_settings(loaded.settings.scrolling, cx);
                    keymap::apply(loaded.settings.shortcuts(), cx);
                    cx.on_action(|_: &Quit, cx| cx.quit());
                    let extra = named.then(|| (dir.clone(), pick.clone()));
                    let mut windows: Vec<Option<WindowState>> =
                        restored.into_iter().map(Some).collect();
                    if windows.is_empty() {
                        windows.push(None);
                    }
                    let mut first = Some((extra, error));
                    for saved in windows {
                        let (extra, error) = first.take().unwrap_or_default();
                        let id = saved.as_ref().map_or_else(session::new_window_id, |w| w.id);
                        let (dir, pick, loaded) = (dir.clone(), pick.clone(), loaded.clone());
                        let opened = cx.open_window(
                            window_options(cx, saved.as_ref().and_then(|state| state.geometry)),
                            |window, cx| {
                                cx.new(|cx| {
                                    let mut browser =
                                        Browser::new(dir, pick, error, loaded, window, cx);
                                    browser.begin_session(id, saved, extra, window, cx);
                                    browser
                                })
                            },
                        );
                        if let Err(e) = opened {
                            eprintln!("lark: cannot open a window: {e:#}");
                            cx.quit();
                            return;
                        }
                    }
                    cx.on_window_closed(|cx| {
                        if cx.windows().is_empty() {
                            cx.quit();
                        }
                    })
                    .detach();
                    cx.activate(true);
                });
            })
            .detach();
        });
}

fn startup_display(cx: &App) -> Option<Rc<dyn PlatformDisplay>> {
    cx.primary_display()
        .or_else(|| cx.displays().into_iter().next())
}

fn window_options(cx: &App, geometry: Option<Geometry>) -> WindowOptions {
    let minimum = [520., 320.];
    let geometry = geometry.unwrap_or(Geometry {
        width: 1120.,
        height: 700.,
        maximized: false,
    });
    let display = startup_display(cx);
    let screen = display.as_ref().map(|display| display.bounds().size);
    let [width, height] = screen.map_or([geometry.width, geometry.height], |screen| {
        geometry.clamped([f32::from(screen.width), f32::from(screen.height)], minimum)
    });
    let display_id = display.map(|display| display.id());
    let bounds = Bounds::centered(display_id, size(px(width), px(height)), cx);
    let state = if geometry.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    WindowOptions {
        window_bounds: Some(state),
        display_id,
        window_background: gpui::WindowBackgroundAppearance::Blurred,
        window_decorations: Some(gpui::WindowDecorations::Client),
        titlebar: Some(TitlebarOptions {
            appears_transparent: true,
            title: Some("Lark".into()),
            ..Default::default()
        }),
        app_id: Some("lark".into()),
        window_min_size: Some(size(px(minimum[0].min(width)), px(minimum[1].min(height)))),
        ..Default::default()
    }
}
