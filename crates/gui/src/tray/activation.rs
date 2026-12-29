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

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::ptr::NonNull;
    use std::thread;
    use std::time::Duration;

    use raw_window_handle::{
        DisplayHandle, HandleError, WaylandDisplayHandle, WaylandWindowHandle, WebWindowHandle,
        WindowHandle,
    };
    use wayland_client::protocol::wl_compositor::WlCompositor;

    use super::*;

    delegate_noop!(Activation: WlCompositor);
    delegate_noop!(Activation: ignore WlSurface);

    struct Frame<'window> {
        display: DisplayHandle<'window>,
        window: WindowHandle<'window>,
    }

    impl HasDisplayHandle for Frame<'_> {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(self.display)
        }
    }

    impl HasWindowHandle for Frame<'_> {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            Ok(self.window)
        }
    }

    #[test]
    fn invalid_tokens_and_non_wayland_handles_do_not_request_activation() {
        let frame = Frame {
            display: DisplayHandle::web(),
            // SAFETY: Web handles contain an integer identifier and borrow no pointers.
            window: unsafe { WindowHandle::borrow_raw(WebWindowHandle::new(1).into()) },
        };
        for token in ["", "bad\0token", "valid"] {
            assert_eq!(request(&frame, token.into()), None);
        }
    }

    // Wayland uses native-endian words and pads each NUL-terminated string to four bytes.
    fn string_words(text: &str) -> Vec<u32> {
        let mut bytes = text.as_bytes().to_vec();
        let length = bytes.len() + 1;
        bytes.resize(length.next_multiple_of(4), 0);
        let mut words = vec![u32::try_from(length).unwrap()];
        words.extend(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_ne_bytes),
        );
        words
    }

    struct Compositor(UnixStream);

    impl Compositor {
        fn read_word(&mut self) -> u32 {
            let mut bytes = [0; 4];
            self.0.read_exact(&mut bytes).unwrap();
            u32::from_ne_bytes(bytes)
        }

        fn receive(&mut self, object: u32, opcode: u32) -> Vec<u32> {
            assert_eq!(self.read_word(), object);
            let header = self.read_word();
            assert_eq!(header & 0xffff, opcode);
            (2..(header >> 16) / 4).map(|_| self.read_word()).collect()
        }

        fn send(&mut self, object: u32, opcode: u32, arguments: &[u32]) {
            let size = 8 + u32::try_from(arguments.len()).unwrap() * 4;
            let header = [object, (size << 16) | opcode];
            let bytes: Vec<_> = header
                .into_iter()
                .chain(arguments.iter().copied())
                .flat_map(u32::to_ne_bytes)
                .collect();
            self.0.write_all(&bytes).unwrap();
        }

        fn sync(&mut self) {
            let callback = self.receive(1, 0)[0];
            self.send(callback, 0, &[0]);
            self.send(1, 1, &[callback]);
        }

        fn advertise(&mut self, name: u32, interface: &str) -> (u32, u32) {
            let registry = self.receive(1, 1)[0];
            let mut global = vec![name];
            global.extend(string_words(interface));
            global.push(1);
            self.send(registry, 0, &global);
            self.sync();
            let mut bound = self.receive(registry, 0);
            let proxy = bound.pop().unwrap();
            assert_eq!(bound, global);
            (registry, proxy)
        }

        fn expect_activation(mut self) {
            let (registry, compositor) = self.advertise(1, "wl_compositor");
            let surface = self.receive(compositor, 0)[0];
            self.send(registry, 1, &[1]);
            self.sync();
            let (_, activation) = self.advertise(2, "xdg_activation_v1");
            let mut expected = string_words("granted");
            expected.push(surface);
            assert_eq!(self.receive(activation, 2), expected);
            assert_eq!(self.receive(activation, 0), Vec::<u32>::new());
        }
    }

    #[test]
    fn activation_uses_the_existing_surface_and_releases_the_protocol_object() {
        let (client, server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let compositor = thread::spawn(move || Compositor(server).expect_activation());
        let connection = Connection::from_socket(client).unwrap();
        let (globals, mut queue) = registry_queue_init::<Activation>(&connection).unwrap();
        let proxy = globals
            .bind::<WlCompositor, _, _>(&queue.handle(), 1..=1, ())
            .unwrap();
        let surface = proxy.create_surface(&queue.handle(), ());
        queue.roundtrip(&mut Activation).unwrap();
        assert_eq!(globals.contents().clone_list(), []);

        let display = NonNull::new(connection.backend().display_ptr().cast()).unwrap();
        let window = NonNull::new(surface.id().as_ptr().cast()).unwrap();
        let frame = Frame {
            // SAFETY: The connection owns the display until after the activation and server join.
            display: unsafe {
                DisplayHandle::borrow_raw(WaylandDisplayHandle::new(display).into())
            },
            // SAFETY: The surface remains alive on that connection throughout both calls.
            window: unsafe { WindowHandle::borrow_raw(WaylandWindowHandle::new(window).into()) },
        };
        let (put, wayland) = crate::tray::system::for_window(&frame);
        assert!(put.is_some() && wayland);
        assert_eq!(request(&frame, "granted".into()), Some(()));
        compositor.join().unwrap();
    }
}
