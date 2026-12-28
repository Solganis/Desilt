//! The tray of the system and the keys it gives a program everywhere.

use std::error::Error;
use std::sync::{Arc, OnceLock};

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{InTray, Relay, Sign, Wake, hold};
use crate::app::TITLE;
use crate::icon;
use crate::locale::tr;

const TOGGLE: &str = "toggle";
const QUIT: &str = "quit";

/// The system calls plain functions, which have nothing but this to reach the window by.
static RELAY: OnceLock<Relay> = OnceLock::new();

struct InSystem {
    icon: TrayIcon,
    toggle: MenuItem,
    quit: MenuItem,
    _keys: Option<GlobalHotKeyManager>,
}

impl Sign for InSystem {
    fn say(&self, tip: &str) {
        self.icon.set_tooltip(Some(tip)).ok();
        self.toggle.set_text(tr("Show / Hide"));
        self.quit.set_text(tr("Quit"));
    }
}

pub fn put(relay: Relay, keys: &str) -> Result<InTray, Box<dyn Error>> {
    RELAY.set(relay).ok();
    TrayIconEvent::set_event_handler(Some(on_sign));
    MenuEvent::set_event_handler(Some(Arc::new(on_menu)));
    GlobalHotKeyEvent::set_event_handler(Some(on_keys));
    let menu = Menu::new();
    let toggle = MenuItem::with_id(TOGGLE, tr("Show / Hide"), true, None);
    let quit = MenuItem::with_id(QUIT, tr("Quit"), true, None);
    menu.append_items(&[&toggle, &quit])?;
    let drawn = icon::tray_icon();
    let sign = Icon::from_rgba(drawn.rgba, drawn.width, drawn.height)?;
    let in_tray = TrayIconBuilder::new().with_menu(Box::new(menu));
    // A left click shows the window, so the menu is left to the right button.
    let in_tray = in_tray.with_menu_on_left_click(false);
    let icon = in_tray.with_tooltip(TITLE).with_icon(sign).build()?;
    let held = (!keys.is_empty()).then(|| hold(keys));
    let refused = held.as_ref().and_then(|held| held.as_ref().err());
    let no_keys = refused.map(ToString::to_string);
    let sign = InSystem {
        icon,
        toggle,
        quit,
        _keys: held.and_then(Result::ok),
    };
    Ok(InTray {
        sign: Box::new(sign),
        no_keys,
    })
}

fn pass(wake: Option<Wake>) {
    if let (Some(relay), Some(wake)) = (RELAY.get(), wake) {
        relay.pass(wake);
    }
}

/// A double click is two clicks to the system, so a click only shows and never hides.
fn of_sign(event: &TrayIconEvent) -> Option<Wake> {
    let released = (MouseButton::Left, MouseButtonState::Up);
    let is_a_click = matches!(
        event,
        TrayIconEvent::Click { button, button_state, .. } if (*button, *button_state) == released
    );
    is_a_click.then_some(Wake::Show)
}

fn of_menu(event: &MenuEvent) -> Option<Wake> {
    match event.id.0.as_str() {
        TOGGLE => Some(Wake::Toggle),
        QUIT => Some(Wake::Quit),
        _ => None,
    }
}

fn of_keys(event: GlobalHotKeyEvent) -> Option<Wake> {
    (event.state == HotKeyState::Pressed).then_some(Wake::Summon)
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the tray hands its events over by value"
)]
fn on_sign(event: TrayIconEvent) {
    pass(of_sign(&event));
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the tray hands its events over by value"
)]
fn on_menu(event: MenuEvent) {
    pass(of_menu(&event));
}

fn on_keys(event: GlobalHotKeyEvent) {
    pass(of_keys(event));
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use eframe::egui::Context;
    use tray_icon::menu::MenuId;
    use tray_icon::{Rect, TrayIconId, dpi};

    use super::*;

    /// Keys nobody is likely to hold. The test asks the system for the first of them that is free.
    #[cfg(windows)]
    const ODD_KEYS: [&str; 3] = [
        "Ctrl+Alt+Shift+F22",
        "Ctrl+Alt+Shift+F21",
        "Ctrl+Alt+Shift+F20",
    ];

    fn click(button: MouseButton, button_state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: TrayIconId::new("sign"),
            position: dpi::PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button,
            button_state,
            activation_token: None,
        }
    }

    fn key(state: HotKeyState) -> GlobalHotKeyEvent {
        GlobalHotKeyEvent { id: 7, state }
    }

    fn item(id: &str) -> MenuEvent {
        MenuEvent {
            id: MenuId::new(id),
        }
    }

    #[test]
    fn left_click_on_the_sign_shows_the_window_and_no_other_touch_does_a_thing() {
        let twice = TrayIconEvent::DoubleClick {
            id: TrayIconId::new("sign"),
            position: dpi::PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button: MouseButton::Left,
        };
        let others = [
            click(MouseButton::Left, MouseButtonState::Down),
            click(MouseButton::Right, MouseButtonState::Up),
            twice,
        ];

        let by_others: Vec<Option<Wake>> = others.iter().map(of_sign).collect();
        let by_a_click = of_sign(&click(MouseButton::Left, MouseButtonState::Up));

        assert_eq!(by_others, [None; 3]);
        assert_eq!(by_a_click, Some(Wake::Show));
    }

    #[test]
    fn menu_shows_or_hides_and_quits_and_the_keys_summon_once_a_press() {
        let of_items = [TOGGLE, QUIT, "of another menu"].map(|id| of_menu(&item(id)));
        let of_the_keys =
            [HotKeyState::Pressed, HotKeyState::Released].map(|state| of_keys(key(state)));

        assert_eq!(of_items, [Some(Wake::Toggle), Some(Wake::Quit), None]);
        assert_eq!(of_the_keys, [Some(Wake::Summon), None]);
    }

    #[test]
    fn handlers_pass_nothing_on_before_the_program_is_in_the_tray_and_their_wakes_after() {
        let (wakes, woken) = mpsc::channel();
        let touch_everything = || {
            on_sign(click(MouseButton::Left, MouseButtonState::Up));
            on_menu(item(QUIT));
            on_keys(key(HotKeyState::Pressed));
            on_keys(key(HotKeyState::Released));
        };

        touch_everything();
        let was_out_of_the_tray = RELAY.set(Relay::new(wakes, Context::default())).is_ok();
        touch_everything();

        assert!(was_out_of_the_tray);
        let asked: Vec<Wake> = woken.try_iter().collect();
        assert_eq!(asked, [Wake::Show, Wake::Quit, Wake::Summon]);
    }

    #[cfg(windows)]
    #[test]
    fn keys_are_held_until_dropped_and_what_is_wrong_with_them_is_said() {
        let unreadable = hold("Ctrl+Alt+NoSuchKey").err().map(|why| why.to_string());

        let free = ODD_KEYS
            .into_iter()
            .find_map(|keys| Some((keys, hold(keys).ok()?)));
        let (keys, first) = free.expect("another program holds every one of the odd keys");
        let second = hold(keys).err().map(|why| why.to_string());
        drop(first);
        let after_the_first_went = hold(keys).is_ok();

        assert_eq!(
            unreadable.as_deref(),
            Some("`Ctrl+Alt+NoSuchKey` names no keys")
        );
        let not_free = format!("{keys} is not free, another program may hold it");
        assert_eq!(second, Some(not_free));
        assert!(after_the_first_went);
    }
}
