//! Short entrance for status text. Controls and the result rows keep their final coordinates.

use std::time::Duration;

use eframe::egui::{Context, Id, Ui};

const DURATION: Duration = Duration::from_millis(150);

#[cfg(windows)]
fn allowed() -> bool {
    crate::placement::client_animations()
}

#[cfg(target_os = "macos")]
fn allowed() -> bool {
    !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(target_os = "linux")]
mod desktop {
    use std::sync::atomic::{AtomicBool, Ordering};

    use zbus::{blocking::Connection, zvariant::OwnedValue};

    static ENABLED: AtomicBool = AtomicBool::new(false);

    pub(super) fn allowed() -> bool {
        ENABLED.load(Ordering::Relaxed)
    }

    pub(crate) fn initialize() {
        // A portal can be slow or absent. Never wait for it on the window thread.
        let _ = std::thread::Builder::new()
            .name("motion-preference".into())
            .spawn(|| {
                ENABLED.store(preference().unwrap_or(true), Ordering::Relaxed);
            });
    }

    fn preference() -> Option<bool> {
        let bus = Connection::session().ok()?;
        let read = |namespace: &str, key: &str| -> Option<OwnedValue> {
            bus.call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "ReadOne",
                &(namespace, key),
            )
            .ok()?
            .body()
            .deserialize()
            .ok()
        };
        animation_setting(read)
    }

    fn animation_setting(read: impl Fn(&str, &str) -> Option<OwnedValue>) -> Option<bool> {
        let reduced = read("org.freedesktop.appearance", "reduced-motion")
            .and_then(|value| u32::try_from(value).ok());
        if reduced == Some(1) {
            return Some(false);
        }
        if let Some(value) = read("org.gnome.desktop.interface", "enable-animations") {
            return bool::try_from(value).ok();
        }
        let factor = read("org.kde.kdeglobals.General", "AnimationDurationFactor")?;
        let scale = f64::try_from(&factor)
            .ok()
            .or_else(|| String::try_from(factor).ok()?.parse().ok())?;
        Some(scale > 0.0)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use zbus::zvariant::Value;

        #[test]
        fn reduced_motion_overrides_gnome_and_gnome_overrides_kde() {
            let enabled = |reduced: u32, gnome: Option<bool>, scale: Value<'static>| {
                animation_setting(|namespace, key| match (namespace, key) {
                    ("org.freedesktop.appearance", "reduced-motion") => Some(reduced.into()),
                    ("org.gnome.desktop.interface", "enable-animations") => gnome.map(Into::into),
                    pair => {
                        assert_eq!(
                            pair,
                            ("org.kde.kdeglobals.General", "AnimationDurationFactor")
                        );
                        Some(scale.try_to_owned().unwrap())
                    }
                })
            };
            assert_eq!(enabled(1, Some(true), 1.0.into()), Some(false));
            assert_eq!(enabled(0, Some(true), 0.0.into()), Some(true));
            assert_eq!(enabled(0, None, 0.0.into()), Some(false));
            assert_eq!(enabled(0, None, "0.5".into()), Some(true));
            assert_eq!(enabled(0, None, "unknown".into()), None);
            assert_eq!(animation_setting(|_, _| None), None);
        }
    }
}

#[cfg(target_os = "linux")]
use desktop::allowed;
#[cfg(target_os = "linux")]
pub(crate) use desktop::initialize;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn allowed() -> bool {
    false
}

fn id() -> Id {
    Id::unique("status entrance")
}

pub fn begin(ctx: &Context) {
    let animate = ctx.global_style().animation_time > 0.0 && allowed();
    begin_if(ctx, animate);
}

fn begin_if(ctx: &Context, animate: bool) {
    let now = ctx.input(|input| input.time);
    ctx.data_mut(|data| {
        if animate {
            data.insert_temp(id(), now);
        } else {
            data.remove::<f64>(id());
        }
    });
    ctx.request_repaint();
}

fn remaining(elapsed: f64) -> f32 {
    if elapsed >= DURATION.as_secs_f64() {
        return 0.0;
    }
    let seconds = Duration::from_secs_f64(elapsed.max(0.0)).as_secs_f32();
    (1.0 - seconds / DURATION.as_secs_f32()).powi(3)
}

pub fn status<R>(ui: &mut Ui, draw: impl FnOnce(&mut Ui) -> R) -> R {
    let Some(start) = ui.data(|data| data.get_temp::<f64>(id())) else {
        return draw(ui);
    };
    let amount = ui.input(|input| remaining(input.time - start));
    if amount <= 0.0 || ui.input(|input| !input.keys_down.is_empty()) {
        ui.data_mut(|data| data.remove::<f64>(id()));
        return draw(ui);
    }
    let opacity = ui.opacity();
    let shift = 4.0 * amount;
    ui.add_space(shift);
    ui.multiply_opacity(1.0 - 0.6 * amount);
    let result = draw(ui);
    ui.set_opacity(opacity);
    ui.add_space(-shift);
    ui.ctx().request_repaint();
    result
}

#[cfg(test)]
mod tests {
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::rules::testing::{found, window};
    use crate::screen::{Mark, Screen};
    use crate::testing::{placed, themed};
    use crate::widgets::Kind;

    fn opacity<S>(view: &Harness<'_, S>, label: &str) -> f32 {
        f32::from(crate::testing::inked(view, label)[0].0.a()) / 255.0
    }

    #[test]
    fn summary_arrives_in_150_ms_without_moving_rows_or_actions() {
        let mut view = window(found(&[]), false);
        let label = "3.0 KiB selected";
        let at_rest = placed(&view, label)[0];
        let fixed = ["Scan again", "Clean 3.0 KiB", "Select all", "App Logs"];
        let locations = fixed.map(|text| placed(&view, text)[0]);
        let start = view.ctx.input(|input| input.time);
        begin_if(&view.ctx, true);
        for (elapsed, shift, alpha) in [(0.0, 4.0, 0.4), (0.05, 1.0, 0.822), (0.16, 0.0, 1.0)] {
            view.input_mut().time = Some(start + elapsed);
            view.step();
            let top = placed(&view, label)[0].top();
            assert!(
                (top - at_rest.top() - shift).abs() < 0.6,
                "{elapsed}: {top} {at_rest:?}"
            );
            assert!((opacity(&view, label) - alpha).abs() < 0.01);
            assert_eq!(fixed.map(|text| placed(&view, text)[0]), locations);
        }
        assert!(view.ctx.data(|data| data.get_temp::<f64>(id())).is_none());
    }

    #[test]
    fn rapid_changes_restart_the_entrance_and_reduced_motion_cancels_it() {
        let mut view = window(found(&[]), true);
        let now = view.ctx.input(|input| input.time);
        begin_if(&view.ctx, true);
        view.input_mut().time = Some(now + 0.05);
        view.step();
        begin_if(&view.ctx, true);
        view.input_mut().time = Some(now + 0.05);
        view.step();
        assert!((opacity(&view, "3.0 KiB selected") - 0.4).abs() < 0.01);
        begin_if(&view.ctx, false);
        view.input_mut().time = Some(now + 0.06);
        view.step();
        assert_eq!(opacity(&view, "3.0 KiB selected"), 1.0);
    }

    #[test]
    fn progress_is_visible_on_the_first_frame_and_stop_never_moves() {
        let screen = Screen::new(Mark::None, "Scanning")
            .counter("123".into(), "files found")
            .counter("4.5 GiB".into(), "so far")
            .progress(2, 5)
            .button(Kind::Secondary, "Stop");
        let draw = |ui: &mut egui::Ui, screen: &mut Screen<'static>| {
            screen.show(ui);
        };
        let mut view = Harness::builder()
            .with_size(egui::vec2(760.0, 420.0))
            .build_ui_state(themed(draw), screen);
        view.run();
        let stop = view.get_by_label("Stop").rect();
        let title = placed(&view, "Scanning")[0];
        let now = view.ctx.input(|input| input.time);
        begin_if(&view.ctx, true);
        view.input_mut().time = Some(now);
        view.step();
        assert_eq!(view.get_by_label("Stop").rect(), stop);
        assert!((placed(&view, "Scanning")[0].top() - title.top() - 4.0).abs() < 0.5);
        assert!((opacity(&view, "40%") - 0.4).abs() < 0.01);
        assert_eq!(opacity(&view, "Stop"), 1.0);
    }
}
