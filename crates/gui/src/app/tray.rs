//! The window in the tray: hidden there instead of closed, and shown again from there.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{Context, ViewportCommand};

use super::{App, State, TITLE};
use crate::prefs::InTheTray;
use crate::settings::Settings;
use crate::tray::{self, InTray, Put, Relay, Rest, Wake};

/// What puts the program in the tray, and how the tray reaches the window.
#[derive(Debug)]
struct Outside {
    put: Option<Put>,
    rest: Rest,
    relay: Relay,
    woken: Receiver<Wake>,
}

#[derive(Debug, Default)]
pub(super) struct Presence {
    /// Without it the window cannot go to the tray.
    outside: Option<Outside>,
    /// The program in the tray, or why it is not there, while the settings ask for it.
    in_tray: Option<Result<InTray, String>>,
    wayland: Option<Wayland>,
    pub(super) is_hidden: bool,
    /// Counts every hide and every show, for what releases the memory a moment after a hide.
    moves: Arc<AtomicU64>,
    /// The memory was asked to be released since the window last hid.
    is_rested: bool,
    is_quitting: bool,
    /// What the sign in the tray was last told to say.
    said: &'static str,
}

#[derive(Debug, Default)]
struct Wayland {
    #[cfg(target_os = "linux")]
    shortcut: Option<tray::portal::Shortcut>,
    #[cfg(target_os = "linux")]
    activation: Option<String>,
}

impl Presence {
    fn key_status(&self) -> Option<&str> {
        #[cfg(target_os = "linux")]
        if let Some(wayland) = &self.wayland {
            return Some(&wayland.shortcut.as_ref()?.status);
        }
        self.in_tray.as_ref()?.as_ref().ok()?.no_keys.as_deref()
    }
}

fn keys(settings: &Settings) -> &str {
    settings.tray_keys.as_deref().unwrap_or(tray::KEYS)
}

/// What the settings show of the tray, when the window can go there.
pub(super) fn shown<'app>(
    settings: &'app Settings,
    presence: &'app Presence,
) -> Option<InTheTray<'app>> {
    let in_tray = presence.in_tray.as_ref();
    presence.outside.as_ref()?.put.map(|_| InTheTray {
        wayland: presence.wayland.is_some(),
        is_on: settings.tray,
        keys: keys(settings),
        refused: in_tray.and_then(|put| put.as_ref().err().map(String::as_str)),
        no_keys: presence.key_status(),
    })
}

/// What a smoke run says of the tray, when the settings ask for it.
pub(super) fn told(settings: &Settings, presence: &Presence) -> Option<String> {
    if presence.wayland.is_some() {
        let mut status = match presence.in_tray.as_ref()? {
            Err(why) => format!("not in the tray: {why}"),
            Ok(_) => "in the tray".to_owned(),
        };
        if let Some(keys) = presence.key_status() {
            status.push_str(", ");
            status.push_str(keys);
        }
        return Some(status);
    }
    let said = match presence.in_tray.as_ref()? {
        Err(why) => format!("not in the tray: {why}"),
        Ok(in_tray) => match &in_tray.no_keys {
            Some(why) => format!("in the tray, without its keys: {why}"),
            None if keys(settings).is_empty() => "in the tray".to_owned(),
            None => format!("in the tray, holding {}", keys(settings)),
        },
    };
    Some(said)
}

impl App {
    #[cfg(target_os = "linux")]
    pub fn with_wayland(mut self, enabled: bool) -> Self {
        self.presence.wayland = enabled.then(Wayland::default);
        self
    }

    #[cfg(target_os = "linux")]
    pub(super) fn activate_wayland(&mut self, frame: &eframe::Frame, context: &Context) {
        if let Some(token) = self
            .presence
            .wayland
            .as_mut()
            .and_then(|desktop| desktop.activation.take())
            && tray::activation::request(frame, token).is_none()
        {
            context.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                eframe::egui::UserAttentionType::Informational,
            ));
        }
    }

    /// A second launch needs the relay even on desktops without a tray.
    pub fn with_tray(mut self, put: Option<Put>, rest: Rest, context: &Context) -> Self {
        let (wakes, woken) = mpsc::channel();
        let relay = Relay::new(wakes, context.clone());
        let outside = Outside {
            put,
            rest,
            relay,
            woken,
        };
        self.presence.outside = Some(outside);
        crate::theme::select_language(context, self.settings.preferences.language, false);
        self.settle_in_tray();
        self
    }

    /// What takes a wake from outside to this window, once it can be reached.
    pub fn relay(&self) -> Option<Relay> {
        let outside = self.presence.outside.as_ref();
        outside.map(|outside| outside.relay.clone())
    }

    /// Puts the program in the tray or takes it out, as the settings have it.
    pub(super) fn settle_in_tray(&mut self) {
        // What was there goes first, so that its keys are free for what comes.
        (self.presence.in_tray, self.presence.said) = (None, "");
        #[cfg(target_os = "linux")]
        if let Some(desktop) = &mut self.presence.wayland {
            desktop.shortcut = None;
            desktop.activation = None;
        }
        if self.settings.tray
            && let Some(outside) = &self.presence.outside
            && let Some(put) = outside.put
        {
            let result = put(outside.relay.clone(), keys(&self.settings));
            #[cfg(target_os = "linux")]
            if let Some(desktop) = &mut self.presence.wayland
                && !keys(&self.settings).is_empty()
            {
                desktop.shortcut = Some(tray::portal::Shortcut::start(
                    outside.relay.clone(),
                    keys(&self.settings),
                ));
            }
            self.presence.in_tray = Some(result.map_err(|why| why.to_string()));
        }
    }

    /// The next status update also refreshes menu labels without releasing global hotkeys.
    pub(super) fn refresh_tray_language(&mut self) {
        self.presence.said = "";
        #[cfg(target_os = "linux")]
        if let Some(shortcut) = self
            .presence
            .wayland
            .as_mut()
            .and_then(|desktop| desktop.shortcut.as_mut())
        {
            shortcut.translate();
        }
    }

    /// Whether a window that is asked to close goes to the tray instead.
    pub(super) fn stays_in_tray(&self) -> bool {
        self.presence.wayland.is_none()
            && matches!(self.presence.in_tray, Some(Ok(_)))
            && !self.presence.is_quitting
    }

    /// Does what the tray and the keys asked for, and has the sign say what the window does.
    pub(super) fn hear_the_tray(&mut self, context: &Context) {
        #[cfg(target_os = "linux")]
        if let Some(shortcut) = self
            .presence
            .wayland
            .as_mut()
            .and_then(|desktop| desktop.shortcut.as_mut())
        {
            shortcut.poll();
        }
        let outside = self.presence.outside.iter();
        let woken: Vec<Wake> = outside
            .flat_map(|outside| outside.woken.try_iter())
            .collect();
        let (mut is_focused, mut is_minimized) =
            context.input(|input| (input.raw.focused, input.viewport().minimized == Some(true)));
        for wake in woken {
            // A wake that was on its way when the tray was turned off must not hide the window.
            let can_hide = !self.presence.is_hidden && self.stays_in_tray();
            let is_shown = can_hide && !is_minimized;
            let is_hidden = match wake {
                #[cfg(target_os = "linux")]
                Wake::Activate(token) => {
                    if let Some(desktop) = &mut self.presence.wayland {
                        desktop.activation = Some(token);
                    }
                    continue;
                }
                Wake::Show if self.presence.wayland.is_some() => {
                    context.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                        eframe::egui::UserAttentionType::Informational,
                    ));
                    continue;
                }
                Wake::Show => false,
                Wake::Toggle => is_shown,
                Wake::Summon => is_shown && is_focused,
                #[cfg(target_os = "linux")]
                Wake::TrayLost => {
                    self.presence.in_tray = Some(Err(tray::system::HOST.to_owned()));
                    if !self.presence.is_hidden {
                        continue;
                    }
                    false
                }
                Wake::Quit => {
                    self.quit(context);
                    continue;
                }
            };
            self.set_hidden(is_hidden, context);
            // What was asked of the window holds for the wakes that came with this one.
            (is_focused, is_minimized) = (!is_hidden, false);
        }
        let tip = match self.state {
            State::Scanning { .. } => crate::locale::tr("Desilt: scanning"),
            State::Cleaning { .. } => crate::locale::tr("Desilt: cleaning"),
            _ => TITLE,
        };
        if let Some(Ok(in_tray)) = &self.presence.in_tray
            && tip != self.presence.said
        {
            in_tray.sign.say(tip);
            self.presence.said = tip;
        }
    }

    pub(super) fn set_hidden(&mut self, is_hidden: bool, context: &Context) {
        if is_hidden {
            self.keep_place();
        }
        if self.presence.is_hidden != is_hidden {
            (self.presence.is_hidden, self.presence.is_rested) = (is_hidden, false);
            self.presence.moves.fetch_add(1, Ordering::Relaxed);
        }
        context.send_viewport_cmd(ViewportCommand::Visible(!is_hidden));
        if !is_hidden {
            context.send_viewport_cmd(ViewportCommand::Minimized(false));
            context.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// Releases the memory of a hidden window once, and not during a run, which would take it back.
    pub(super) fn rest_in_tray(&mut self) {
        let is_busy = matches!(self.state, State::Scanning { .. } | State::Cleaning { .. });
        let presence = &mut self.presence;
        let is_due = presence.is_hidden && !is_busy && !presence.is_rested;
        if let (true, Some(outside)) = (is_due, &presence.outside) {
            presence.is_rested = true;
            (outside.rest)(Arc::clone(&presence.moves));
            self.release_rules();
        }
    }

    /// Closes the window for good, also when it would go to the tray.
    pub(super) fn quit(&mut self, context: &Context) {
        self.presence.is_quitting = true;
        context.send_viewport_cmd(ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use desilt_core::environment::Environment;
    use eframe::egui::accesskit::Role;
    use eframe::egui::{Event, Key, Modifiers, ViewportEvent, ViewportId};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use tempfile::TempDir;

    use super::super::Outcome;
    use super::super::tests::{two_files, window};
    use super::*;
    use crate::settings;
    use crate::testing::{asked, run_until};
    use crate::tray::testing::{heard, put, put_without_keys, refuse, rest, rested, wake};

    const SHOWN: [ViewportCommand; 3] = [
        ViewportCommand::Visible(true),
        ViewportCommand::Minimized(false),
        ViewportCommand::Focus,
    ];
    const HIDDEN: [ViewportCommand; 1] = [ViewportCommand::Visible(false)];

    fn in_tray(settings: Settings, put: Put) -> (TempDir, Harness<'static, App>) {
        let (directory, rules) = two_files();
        let app = App::new(rules, Environment::default(), None);
        let kept = Some(directory.path().join("settings.txt"));
        let app = app.with_settings(settings, kept, settings::utc);
        let mut harness = window(app.with_tray(Some(put), rest, &Context::default()));
        harness.run();
        (directory, harness)
    }

    fn kept_in_tray() -> Settings {
        Settings {
            tray: true,
            ..Settings::default()
        }
    }

    fn ask_to_close(harness: &mut Harness<'static, App>) -> Vec<ViewportCommand> {
        let viewport = harness.input_mut().viewports.get_mut(&ViewportId::ROOT);
        viewport.unwrap().events.push(ViewportEvent::Close);
        harness.step();
        asked(harness)
    }

    fn after(harness: &mut Harness<'static, App>, asks: Wake) -> Vec<ViewportCommand> {
        wake(asks);
        harness.step();
        asked(harness)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_window_without_a_tray_keeps_its_launch_relay_without_hiding_on_close() {
        let context = Context::default();
        let app = App::new(Vec::new(), Environment::default(), None)
            .with_settings(kept_in_tray(), None, settings::utc)
            .with_tray(None, rest, &context);
        assert!(app.relay().is_some());
        assert!(!app.stays_in_tray());
        assert!(shown(&app.settings, &app.presence).is_none());
        assert_eq!(told(&app.settings, &app.presence), None);
    }

    #[test]
    fn wayland_tray_without_shortcut_requests_attention_and_never_intercepts_close() {
        let settings = Settings {
            tray_keys: Some(String::new()),
            ..kept_in_tray()
        };
        let mut app = App::new(Vec::new(), Environment::default(), None).with_settings(
            settings,
            None,
            settings::utc,
        );
        app.presence.wayland = Some(Wayland::default());
        let app = app.with_tray(Some(put), rest, &Context::default());
        assert!(shown(&app.settings, &app.presence).unwrap().wayland);
        assert_eq!(
            told(&app.settings, &app.presence).as_deref(),
            Some("in the tray")
        );
        assert!(!app.stays_in_tray());
        let mut harness = window(app);
        harness.run();
        assert_eq!(
            after(&mut harness, Wake::Show),
            [ViewportCommand::RequestUserAttention(
                eframe::egui::UserAttentionType::Informational
            )]
        );
        assert!(!ask_to_close(&mut harness).contains(&ViewportCommand::CancelClose));
    }

    #[test]
    fn wayland_status_reports_the_tray_and_shortcut_independently() {
        let mut app = App::new(Vec::new(), Environment::default(), None)
            .with_settings(kept_in_tray(), None, settings::utc)
            .with_tray(Some(put_without_keys), rest, &Context::default());
        app.presence.wayland = Some(Wayland::default());
        #[cfg(not(target_os = "linux"))]
        assert_eq!(
            told(&app.settings, &app.presence).as_deref(),
            Some("in the tray, Ctrl+Alt+D is not free, another program may hold it")
        );
        app.presence.in_tray = Some(Err("no host".into()));
        assert_eq!(
            told(&app.settings, &app.presence).as_deref(),
            Some("not in the tray: no host")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_falls_back_to_attention_and_survives_loss_of_host_and_portal() {
        crate::tray::testing::private_bus(|| {
            let mut app = App::new(Vec::new(), Environment::default(), None)
                .with_settings(kept_in_tray(), None, settings::utc)
                .with_wayland(true)
                .with_tray(Some(put), rest, &Context::default());
            app.refresh_tray_language();
            assert_eq!(
                told(&app.settings, &app.presence).as_deref(),
                Some("in the tray, Waiting for shortcut permission")
            );
            let mut harness = window(app);
            run_until(&mut harness, |app| {
                app.presence.key_status() == Some("Global shortcut unavailable")
            });
            assert_eq!(after(&mut harness, Wake::Activate("token".into())), []);
            let context = harness.ctx.clone();
            let frame = eframe::Frame::_new_kittest();
            harness.state_mut().activate_wayland(&frame, &context);
            harness.state_mut().activate_wayland(&frame, &context);
            harness.step();
            assert_eq!(
                asked(&harness),
                [ViewportCommand::RequestUserAttention(
                    eframe::egui::UserAttentionType::Informational
                )]
            );
            assert_eq!(after(&mut harness, Wake::TrayLost), []);
            let app = harness.state();
            assert_eq!(
                told(&app.settings, &app.presence).as_deref(),
                Some("not in the tray: D-Bus StatusNotifierHost, Global shortcut unavailable")
            );
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn losing_the_tray_brings_a_hidden_window_back_and_allows_it_to_close() {
        let (_directory, mut harness) = in_tray(kept_in_tray(), put);
        assert_eq!(after(&mut harness, Wake::Toggle), HIDDEN);
        assert_eq!(after(&mut harness, Wake::Activate("stale".into())), []);
        assert!(harness.state().presence.is_hidden);
        assert_eq!(after(&mut harness, Wake::TrayLost), SHOWN);
        assert!(!harness.state().stays_in_tray());
        assert!(!ask_to_close(&mut harness).contains(&ViewportCommand::CancelClose));
    }

    #[test]
    fn window_in_the_tray_hides_when_asked_to_close_and_comes_back_from_the_tray() {
        let (_directory, mut harness) = in_tray(kept_in_tray(), put);
        let at_first = heard();

        let closed = ask_to_close(&mut harness);
        let shown = after(&mut harness, Wake::Show);
        let shown_again = after(&mut harness, Wake::Show);
        let toggled = [Wake::Toggle, Wake::Toggle].map(|asks| after(&mut harness, asks));
        let summoned = [Wake::Summon, Wake::Summon].map(|asks| after(&mut harness, asks));
        harness.input_mut().focused = false;
        let behind_another = after(&mut harness, Wake::Summon);
        let by_the_menu = after(&mut harness, Wake::Toggle);

        assert_eq!(at_first, ["put with Ctrl+Alt+D", "says Desilt"]);
        let hidden = [&[ViewportCommand::CancelClose][..], &HIDDEN].concat();
        assert_eq!(closed, hidden);
        assert_eq!((shown, shown_again), (SHOWN.to_vec(), SHOWN.to_vec()));
        assert_eq!(toggled, [HIDDEN.to_vec(), SHOWN.to_vec()]);
        assert_eq!(summoned, [HIDDEN.to_vec(), SHOWN.to_vec()]);
        assert_eq!(behind_another, SHOWN);
        assert_eq!(
            by_the_menu, HIDDEN,
            "the menu has the keyboard when its item is pressed"
        );
        assert_eq!(heard(), [""; 0]);
    }

    #[test]
    fn minimized_window_draws_no_frame_and_still_hears_the_tray_and_a_close_request() {
        let (_directory, mut harness) = in_tray(kept_in_tray(), put);
        let context = Context::default();
        let minimized = |is_asked_to_close: bool| {
            let mut input = eframe::egui::RawInput::default();
            let window = input.viewports.entry(ViewportId::ROOT).or_default();
            window.minimized = Some(true);
            window
                .events
                .extend(is_asked_to_close.then_some(ViewportEvent::Close));
            input
        };
        let mut tick = |input: eframe::egui::RawInput| {
            let app = harness.state_mut();
            let asked = context.run_logic(&input, |context| app.tick(context));
            let of_the_window = asked.viewport_commands.get(&ViewportId::ROOT);
            of_the_window.cloned().unwrap_or_default()
        };

        wake(Wake::Summon);
        let summoned = tick(minimized(false));
        wake(Wake::Toggle);
        let toggled = tick(minimized(false));
        let closed = tick(minimized(true));
        wake(Wake::Toggle);
        let from_the_tray = tick(minimized(false));
        for asks in [Wake::Toggle, Wake::Toggle, Wake::Summon, Wake::Summon] {
            wake(asks);
        }
        let together = tick(minimized(false));

        assert_eq!((summoned, toggled), (SHOWN.to_vec(), SHOWN.to_vec()));
        let in_turn = [&SHOWN[..], &HIDDEN, &SHOWN, &HIDDEN].concat();
        assert_eq!(
            together, in_turn,
            "each wake goes by what the one before it asked"
        );
        let hidden = [&[ViewportCommand::CancelClose][..], &HIDDEN].concat();
        assert_eq!(closed, hidden);
        assert_eq!(from_the_tray, SHOWN);
    }

    #[test]
    fn window_that_is_not_in_the_tray_is_still_shown_when_a_later_start_asks() {
        let (_directory, rules) = two_files();
        let unreachable = App::new(rules, Environment::default(), None);
        let (_other, mut harness) = in_tray(Settings::default(), put);

        let relay = harness.state().relay().unwrap();
        relay.pass(Wake::Show);
        harness.step();

        assert!(unreachable.relay().is_none());
        assert_eq!(asked(&harness), SHOWN);
    }

    #[test]
    fn quit_of_the_tray_and_ctrl_q_close_a_window_that_would_hide() {
        let quits: [fn(&mut Harness<'static, App>); 2] = [
            |_| wake(Wake::Quit),
            |harness| {
                // Pressed within one frame, so that what it asked for is in the last frame.
                let ctrl_q = Event::Key {
                    key: Key::Q,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::CTRL.plus(Modifiers::COMMAND),
                };
                harness.input_mut().events.push(ctrl_q);
            },
        ];

        for quit in quits {
            let (_directory, mut harness) = in_tray(kept_in_tray(), put);
            let hides = ask_to_close(&mut harness).contains(&ViewportCommand::CancelClose);
            wake(Wake::Show);
            harness.run();

            quit(&mut harness);
            harness.step();
            let asked_to_close = asked(&harness);
            let when_the_system_asks = ask_to_close(&mut harness);

            assert!(hides);
            assert_eq!(asked_to_close, [ViewportCommand::Close]);
            assert_eq!(when_the_system_asks, []);
        }
    }

    #[test]
    fn window_closes_when_the_tray_is_off_or_refuses_and_the_settings_say_why() {
        let (_one, mut off) = in_tray(Settings::default(), put);
        let (_two, mut refused) = in_tray(kept_in_tray(), refuse);
        let nothing_put = heard();

        let closes = [&mut off, &mut refused].map(ask_to_close);
        for harness in [&mut off, &mut refused] {
            harness.get_by_label("Settings").click();
            harness.run();
        }

        assert_eq!(nothing_put, [""; 0]);
        assert_eq!(closes, [vec![], vec![]]);
        off.get_by_label("Closing the window ends Desilt");
        refused.get_by_label("Not in the tray: the system has no tray");
        let (_directory, rules) = two_files();
        let mut never = window(App::new(rules, Environment::default(), None));
        never.get_by_label("Settings").click();
        never.run();
        assert!(never.query_by_label("Tray").is_none());
    }

    #[test]
    fn switch_of_the_settings_puts_the_window_in_the_tray_and_takes_it_out() {
        let named = Settings {
            tray_keys: Some("Ctrl+Shift+F9".to_owned()),
            ..Settings::default()
        };
        let (directory, mut harness) = in_tray(named, put_without_keys);
        let kept = directory.path().join("settings.txt");
        let turn = |harness: &mut Harness<'static, App>| {
            let switch = harness.get_by_role_and_label(Role::CheckBox, "Keep in the tray");
            switch.click();
            harness.run();
            (heard(), fs::read_to_string(&kept).unwrap())
        };

        harness.get_by_label("Settings").click();
        harness.run();
        let (put_in, written) = turn(&mut harness);
        let said = harness.query_by_label("Ctrl+Shift+F9 is not free, another program may hold it");
        let says_why = said.is_some();
        let (taken_out, written_off) = turn(&mut harness);

        let late = [Wake::Toggle, Wake::Summon].map(|asks| after(&mut harness, asks));

        assert_eq!(put_in, ["put with Ctrl+Shift+F9", "says Desilt"]);
        assert!(written.contains("tray=On\n"), "{written}");
        assert!(says_why);
        assert_eq!(taken_out, ["taken out"]);
        assert_eq!(late, [SHOWN.to_vec(), SHOWN.to_vec()]);
        assert!(!written_off.contains("tray=On"), "{written_off}");
        assert!(
            written_off.contains("tray_keys=Ctrl+Shift+F9\n"),
            "{written_off}"
        );
    }

    #[test]
    fn smoke_run_says_whether_the_program_is_in_the_tray_and_holds_its_keys() {
        let told_of = |settings: Settings, how: Put| {
            let (_directory, harness) = in_tray(settings, how);
            told(&harness.state().settings, &harness.state().presence)
        };
        let without_keys = Settings {
            tray_keys: Some(String::new()),
            ..kept_in_tray()
        };

        let said = [
            told_of(Settings::default(), put),
            told_of(kept_in_tray(), put),
            told_of(without_keys, put),
            told_of(kept_in_tray(), put_without_keys),
            told_of(kept_in_tray(), refuse),
        ];

        let expected = [
            None,
            Some("in the tray, holding Ctrl+Alt+D"),
            Some("in the tray"),
            Some(
                "in the tray, without its keys: Ctrl+Alt+D is not free, another program may hold it",
            ),
            Some("not in the tray: the system has no tray"),
        ];
        assert_eq!(said.each_ref().map(Option::as_deref), expected);
    }

    #[test]
    fn tray_releases_large_rules_but_keeps_the_reviewed_scan_for_cleanup() {
        let (directory, loaded) = super::super::tests::two_files_of_a_base();
        let file = loaded.bases[0].file.clone().unwrap();
        let original = fs::read_to_string(&file).unwrap();
        fs::write(&file, original + "\n;" + &"x".repeat(128 * 1024)).unwrap();
        let wanted = crate::source::Wanted {
            base: desilt_core::base::Base::Winapp2,
            file: Some(file.clone()),
            is_on: true,
        };
        let loaded = crate::source::load([wanted], None);
        let app = App::new(loaded.rules, Environment::default(), None)
            .with_bases(loaded.bases)
            .with_settings(kept_in_tray(), None, settings::utc)
            .with_tray(Some(put), rest, &Context::default())
            .with_journals(Ok(directory.path().join("logs")), "unused");
        let mut harness = window(app);
        assert!(!harness.state().rules.is_expanded());
        harness.get_by_label("Scan").click();
        run_until(&mut harness, super::super::tests::is_done);
        assert!(harness.state().rules.is_expanded());
        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        ask_to_close(&mut harness);
        assert!(!harness.state().rules.is_expanded());
        fs::write(&file, "[Changed *]\n").unwrap();
        let cache = directory.path().join("Cache");
        fs::write(cache.join("new.tmp"), b"keep").unwrap();
        after(&mut harness, Wake::Show);
        harness.get_by_label("Delete permanently").click();
        run_until(&mut harness, |app| matches!(app.state, State::Cleaned(_)));
        assert!(!harness.state().rules.is_expanded());
        assert_eq!(fs::read(cache.join("new.tmp")).unwrap(), b"keep");
        assert!(!cache.join("a-small.tmp").exists());
        assert!(!cache.join("b-large.tmp").exists());
        assert!(directory.path().join("Cookies/c.db").is_file());
    }

    #[test]
    fn memory_of_a_hidden_window_is_released_once_a_hide_and_not_while_a_scan_runs() {
        let (_directory, mut harness) = in_tray(kept_in_tray(), put);
        let at_first = rested();

        ask_to_close(&mut harness);
        let once_hidden = rested();
        harness.run_steps(3);
        ask_to_close(&mut harness);
        let no_second_time = rested();
        after(&mut harness, Wake::Show);
        let once_shown = rested();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));
        harness
            .state_mut()
            .start(Context::default(), stop, move || {
                released.recv().ok();
                Outcome {
                    scanned: Vec::new(),
                    unexamined: Vec::new(),
                }
            });
        ask_to_close(&mut harness);
        harness.run_steps(3);
        let while_scanning = rested();
        release.send(()).unwrap();
        run_until(&mut harness, |app| {
            !matches!(app.state, State::Scanning { .. })
        });
        harness.step();
        let after_the_scan = rested();

        let none: Vec<u64> = Vec::new();
        assert_eq!((at_first, once_hidden), (none.clone(), vec![1]));
        assert_eq!((no_second_time, once_shown), (none.clone(), none.clone()));
        assert_eq!((while_scanning, after_the_scan), (none, vec![3]));
    }

    #[test]
    fn sign_says_that_a_scan_runs_and_says_each_thing_once() {
        let (_directory, mut harness) = in_tray(kept_in_tray(), put);
        heard();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));

        harness
            .state_mut()
            .start(Context::default(), stop, move || {
                released.recv().ok();
                Outcome {
                    scanned: Vec::new(),
                    unexamined: Vec::new(),
                }
            });
        harness.run_steps(3);
        let while_scanning = heard();
        release.send(()).unwrap();
        run_until(&mut harness, |app| {
            !matches!(app.state, State::Scanning { .. })
        });
        harness.run_steps(3);

        assert_eq!(while_scanning, ["says Desilt: scanning"]);
        assert_eq!(heard(), ["says Desilt"]);
    }
}
