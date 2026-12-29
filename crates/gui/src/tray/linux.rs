//! Register with a `StatusNotifier` host before allowing the window to hide.

use std::error::Error;

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::{InTray, Put, Relay, Sign, Wake, hold};
use crate::app::TITLE;
use crate::icon;
use crate::locale::tr;

pub const HOST: &str = "D-Bus StatusNotifierHost";

/// `DISPLAY` can point to `XWayland` even when the window is a native Wayland surface.
pub fn for_window(window: &dyn HasWindowHandle) -> (Option<Put>, bool) {
    for_handle(window.window_handle().ok().map(|handle| handle.as_raw()))
}

fn for_handle(handle: Option<RawWindowHandle>) -> (Option<Put>, bool) {
    match handle {
        Some(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)) => (Some(put), false),
        Some(RawWindowHandle::Wayland(_)) => (Some(put_wayland), true),
        _ => (None, false),
    }
}

struct Item {
    wayland: bool,
    relay: Relay,
    icon: ksni::Icon,
    tip: String,
    labels: [String; 2],
}

fn labels(wayland: bool) -> [String; 2] {
    let open = if wayland {
        "Show Desilt"
    } else {
        "Show / Hide"
    };
    [open, "Quit"].map(|label| tr(label).to_owned())
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "desilt".to_owned()
    }

    fn title(&self) -> String {
        TITLE.to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.tip.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32) {
        let wake = if self.wayland {
            ksni::current_xdg_activation_token().map_or(Wake::Show, Wake::Activate)
        } else {
            Wake::Show
        };
        self.relay.pass(wake);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        self.labels
            .iter()
            .zip([false, true])
            .map(|(label, quit)| {
                StandardItem {
                    label: label.clone(),
                    activate: Box::new(move |item: &mut Self| {
                        if quit {
                            item.relay.pass(Wake::Quit);
                        } else if item.wayland {
                            ksni::Tray::activate(item, 0, 0);
                        } else {
                            item.relay.pass(Wake::Toggle);
                        }
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect()
    }

    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.relay.pass(Wake::TrayLost);
        false
    }
}

struct Registered {
    wayland: bool,
    handle: Handle<Item>,
    keys: Option<GlobalHotKeyManager>,
}

impl Sign for Registered {
    fn say(&self, tip: &str) {
        let translated = labels(self.wayland);
        self.handle.update(|item| {
            tip.clone_into(&mut item.tip);
            item.labels = translated;
        });
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        self.handle.shutdown();
    }
}

fn register(relay: Relay, wayland: bool) -> Result<Registered, Box<dyn Error>> {
    let mut drawn = icon::tray_icon();
    for pixel in drawn.rgba.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    let item = Item {
        relay,
        wayland,
        icon: ksni::Icon {
            width: drawn.width.try_into()?,
            height: drawn.height.try_into()?,
            data: drawn.rgba,
        },
        tip: TITLE.to_owned(),
        labels: labels(wayland),
    };
    let handle = item.spawn().map_err(|_| HOST)?;
    Ok(Registered {
        handle,
        wayland,
        keys: None,
    })
}

fn put_wayland(relay: Relay, _: &str) -> Result<InTray, Box<dyn Error>> {
    Ok(InTray {
        sign: Box::new(register(relay, true)?),
        no_keys: None,
    })
}

fn on_keys(relay: Relay) -> impl Fn(GlobalHotKeyEvent) {
    move |event| {
        // X11 temporarily moves keyboard focus away from the window during the grab.
        if event.state == HotKeyState::Released {
            relay.pass(Wake::Summon);
        }
    }
}

fn put(relay: Relay, keys: &str) -> Result<InTray, Box<dyn Error>> {
    let mut sign = register(relay.clone(), false)?;
    GlobalHotKeyEvent::set_event_handler(Some(on_keys(relay)));
    let held = (!keys.is_empty()).then(|| hold(keys)).transpose();
    let no_keys = held.as_ref().err().map(ToString::to_string);
    sign.keys = held.unwrap_or_default();
    Ok(InTray {
        sign: Box::new(sign),
        no_keys,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use ksni::Tray;
    use zbus::blocking::{Connection, MessageIterator};
    use zbus::zvariant::Value;

    use super::*;
    use crate::tray::testing::{next_call, private_bus, private_session};

    #[test]
    fn x11_only_summons_after_the_keyboard_grab_ends() {
        let (send, received) = mpsc::channel();
        let handler = on_keys(Relay::new(send, eframe::egui::Context::default()));
        handler(GlobalHotKeyEvent {
            id: 1,
            state: HotKeyState::Pressed,
        });
        assert!(received.try_recv().is_err());
        handler(GlobalHotKeyEvent {
            id: 1,
            state: HotKeyState::Released,
        });
        assert_eq!(received.try_recv(), Ok(Wake::Summon));
        assert!(for_window(&eframe::Frame::_new_kittest()).0.is_none());
        let xlib = raw_window_handle::XlibWindowHandle::new(1);
        let xcb = raw_window_handle::XcbWindowHandle::new(std::num::NonZeroU32::MIN);
        for handle in [RawWindowHandle::Xlib(xlib), RawWindowHandle::Xcb(xcb)] {
            let (register, wayland) = for_handle(Some(handle));
            assert!(register.is_some() && !wayland);
        }
    }

    fn watch(registrations: usize) -> thread::JoinHandle<Connection> {
        let bus = Connection::session().unwrap();
        let mut messages = MessageIterator::from(&bus);
        let watcher = "org.kde.StatusNotifierWatcher";
        bus.request_name(watcher).unwrap();
        thread::spawn(move || {
            for _ in 0..registrations {
                let call = next_call(&mut messages, "RegisterStatusNotifierItem");
                let service: String = call.body().deserialize().unwrap();
                assert_ne!(service, "");
                bus.reply(&call.header(), &()).unwrap();
                let query = next_call(&mut messages, "Get");
                let body = query.body();
                let property: (&str, &str) = body.deserialize().unwrap();
                assert_eq!(property, (watcher, "IsStatusNotifierHostRegistered"));
                bus.reply(&query.header(), &Value::from(true)).unwrap();
            }
            bus
        })
    }

    #[test]
    fn a_registration_requires_a_host_and_x11_reports_an_exclusive_key_conflict() {
        private_session(true, || {
            assert!(std::env::var("DISPLAY").unwrap().starts_with(':'));
            assert!(std::path::Path::new(&std::env::var_os("XAUTHORITY").unwrap()).is_file());
            let (send, _received) = mpsc::channel();
            let relay = Relay::new(send, eframe::egui::Context::default());
            assert_eq!(put(relay.clone(), "").unwrap_err().to_string(), HOST);
            assert_eq!(
                put_wayland(relay.clone(), "").unwrap_err().to_string(),
                HOST
            );
            let watcher = watch(2);
            let keys = "Ctrl+Alt+Shift+F9";
            let wayland = put_wayland(relay.clone(), keys).unwrap();
            assert!(wayland.no_keys.is_none());
            let _held = hold(keys).unwrap();
            let x11 = put(relay, keys).unwrap();
            assert_eq!(
                x11.no_keys,
                Some(format!("{keys} is not free, another program may hold it"))
            );
            let _host = watcher.join().unwrap();
        });
    }

    #[test]
    fn desktop_menus_expose_argb_pixels_refresh_tips_and_report_host_loss() {
        private_bus(|| {
            let watcher = watch(2);
            for wayland in [false, true] {
                let (send, received) = mpsc::channel();
                let registered =
                    register(Relay::new(send, eframe::egui::Context::default()), wayland).unwrap();
                registered.say("Scanning");
                registered
                    .handle
                    .update(|item| {
                        assert_eq!(item.id(), "desilt");
                        assert_eq!(item.title(), TITLE);
                        assert_eq!(item.tool_tip().title, "Scanning");
                        let drawn = icon::tray_icon();
                        let icons = item.icon_pixmap();
                        assert_eq!(icons.len(), 1);
                        assert_eq!(icons[0].data.len(), drawn.rgba.len());
                        let pixels = icons[0].data.as_chunks::<4>().0;
                        for (pixel, rgba) in pixels.iter().zip(drawn.rgba.as_chunks::<4>().0) {
                            assert_eq!(*pixel, [rgba[3], rgba[0], rgba[1], rgba[2]]);
                        }
                        item.activate(0, 0);
                        let mut labels = Vec::new();
                        let mut actions = item.menu().into_iter();
                        assert_eq!(actions.len(), 2);
                        while let Some(ksni::MenuItem::Standard(action)) = actions.next() {
                            assert!(action.enabled && action.visible);
                            labels.push(action.label);
                            (action.activate)(item);
                        }
                        let open = if wayland {
                            "Show Desilt"
                        } else {
                            "Show / Hide"
                        };
                        assert_eq!(labels, [open, "Quit"]);
                        assert!(!item.watcher_offline(ksni::OfflineReason::No));
                    })
                    .unwrap();
                let open = if wayland { Wake::Show } else { Wake::Toggle };
                assert_eq!(
                    received.try_iter().collect::<Vec<_>>(),
                    [Wake::Show, open, Wake::Quit, Wake::TrayLost]
                );
            }
            let _host = watcher.join().unwrap();
        });
    }
}
