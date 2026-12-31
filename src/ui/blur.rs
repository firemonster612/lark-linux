//! GPUI 0.2.2 handles KWin's legacy blur protocol. Recent Plasma versions
//! advertise ext-background-effect instead. Share GPUI's display and let its
//! event loop do all socket reads, including initial discovery.
use gpui::{Window, WindowBackgroundAppearance};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::{
    backend::{Backend, ObjectId},
    delegate_noop,
    protocol::{
        wl_callback, wl_compositor::WlCompositor, wl_region::WlRegion, wl_registry,
        wl_surface::WlSurface,
    },
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::{self as manager, ExtBackgroundEffectManagerV1 as Manager},
    ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1 as Effect,
};

#[derive(Default)]
struct Globals {
    compositor: Option<WlCompositor>,
    manager: Option<Manager>,
    ext_blur: Option<bool>,
    legacy_blur: bool,
    ready: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
        {
            if interface == Manager::interface().name {
                state.manager = Some(registry.bind(name, 1, qh, ()));
            } else if interface == WlCompositor::interface().name {
                state.compositor = Some(registry.bind(name, 1, qh, ()));
            } else if interface == "org_kde_kwin_blur_manager" {
                state.legacy_blur = true;
            }
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Globals {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.ready = true;
    }
}
impl Dispatch<Manager, ()> for Globals {
    fn event(
        state: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let manager::Event::Capabilities { flags } = event {
            state.ext_blur = Some(
                matches!(flags, WEnum::Value(flags) if flags.contains(manager::Capability::Blur)),
            );
        }
    }
}
delegate_noop!(Globals: ignore WlCompositor);
delegate_noop!(Globals: ignore WlRegion);
delegate_noop!(Globals: ignore Effect);

pub(super) struct Blur {
    conn: Connection,
    queue: EventQueue<Globals>,
    globals: Globals,
    effect: Option<Effect>,
    size: (i32, i32),
    appearance: WindowBackgroundAppearance,
}

impl Blur {
    pub fn new(window: &Window) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: GPUI owns the display for the application's lifetime.
        // This guest queue lives only in the window's root view.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        conn.display().sync(&queue.handle(), ());
        Some(Self {
            conn,
            queue,
            globals: Globals::default(),
            effect: None,
            size: (0, 0),
            appearance: WindowBackgroundAppearance::Blurred,
        })
    }

    pub fn supported(&self) -> bool {
        self.globals.legacy_blur || self.ext_supported()
    }

    fn ext_supported(&self) -> bool {
        self.globals.ext_blur == Some(true) && self.globals.compositor.is_some()
    }

    pub fn update(&mut self, window: &mut Window, enabled: bool) {
        if self.queue.dispatch_pending(&mut self.globals).is_err() {
            return;
        }
        if !self.globals.ready
            || (self.globals.manager.is_some() && self.globals.ext_blur.is_none())
        {
            window.request_animation_frame();
        }
        let enabled = enabled && self.supported();
        let ext_enabled = enabled && self.ext_supported();
        let appearance = if enabled && !ext_enabled {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Transparent
        };
        if self.appearance != appearance {
            window.set_background_appearance(appearance);
            self.appearance = appearance;
        }
        let size = if ext_enabled {
            let viewport = window.viewport_size();
            (
                f32::from(viewport.width).ceil() as i32,
                f32::from(viewport.height).ceil() as i32,
            )
        } else {
            (0, 0)
        };
        if self.size == size {
            return;
        }
        let (width, height) = size;
        if width == 0 || height == 0 {
            if let Some(effect) = &self.effect {
                effect.set_blur_region(None);
            }
        } else {
            let qh = self.queue.handle();
            let (Some(manager), Some(compositor)) =
                (&self.globals.manager, &self.globals.compositor)
            else {
                return;
            };
            if self.effect.is_none() {
                let Some(surface) = surface(window, &self.conn) else {
                    return;
                };
                self.effect = Some(manager.get_background_effect(&surface, &qh, ()));
            }
            let region = compositor.create_region(&qh, ());
            region.add(0, 0, width, height);
            self.effect.as_ref().unwrap().set_blur_region(Some(&region));
            region.destroy();
        }
        self.size = size;
    }
}

fn surface(window: &Window, conn: &Connection) -> Option<WlSurface> {
    let RawWindowHandle::Wayland(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    // SAFETY: the live window supplies the wl_surface on this same display.
    // The proxy is used only while rendering that window and never retained.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast()) }
        .ok()?;
    WlSurface::from_id(conn, id).ok()
}

impl Drop for Blur {
    fn drop(&mut self) {
        if let Some(effect) = &self.effect {
            effect.destroy();
        }
        if let Some(manager) = &self.globals.manager {
            manager.destroy();
        }
    }
}
