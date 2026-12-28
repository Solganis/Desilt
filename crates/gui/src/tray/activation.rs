//! Borrow eframe's live Wayland surface only for the duration of an activation.
#![expect(
    unsafe_code,
    reason = "Wayland imports the borrowed display and surface via FFI"
)]

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

struct Activation;
delegate_noop!(Activation: XdgActivationV1);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Activation {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

pub fn request(frame: &(impl HasDisplayHandle + HasWindowHandle), token: String) -> Option<()> {
    if token.is_empty() || token.contains('\0') {
        return None;
    }
    let display = frame.display_handle().ok()?;
    let window = frame.window_handle().ok()?;
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) =
        (display.as_raw(), window.as_raw())
    else {
        return None;
    };
    // SAFETY: The borrowed display outlives this guest connection and every proxy created here.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    // SAFETY: The frame owns this live wl_surface on the same display throughout this call.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), window.surface.as_ptr().cast()) }
        .ok()?;
    let surface = WlSurface::from_id(&connection, id).ok()?;
    let (globals, queue) = registry_queue_init::<Activation>(&connection).ok()?;
    let activation = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ());
    globals.destroy();
    let activation = activation.ok()?;
    activation.activate(token, &surface);
    activation.destroy();
    connection.flush().ok()
}
