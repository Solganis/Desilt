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
pub fn for_window(window: &impl HasWindowHandle) -> (Option<Put>, bool) {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)) => (Some(put), false),
        Ok(RawWindowHandle::Wayland(_)) => (Some(put_wayland), true),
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

fn put(relay: Relay, keys: &str) -> Result<InTray, Box<dyn Error>> {
    let mut sign = register(relay.clone(), false)?;
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed {
            relay.pass(Wake::Summon);
        }
    }));
    let held = (!keys.is_empty()).then(|| hold(keys)).transpose();
    let no_keys = held.as_ref().err().map(ToString::to_string);
    sign.keys = held.unwrap_or_default();
    Ok(InTray {
        sign: Box::new(sign),
        no_keys,
    })
}
