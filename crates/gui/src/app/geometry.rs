//! Window geometry reported by the compositor. Wayland owns absolute positioning.

use super::App;
use crate::settings::{Placement, Shown};
use eframe::{NativeOptions, egui};

impl App {
    pub(crate) fn restore_geometry(&self, mut options: NativeOptions) -> NativeOptions {
        if let Some(saved) = self.settings.window {
            let [left, top, right, bottom] = saved.edges();
            let width = right.saturating_sub(left).clamp(760, 8192);
            let height = bottom.saturating_sub(top).clamp(420, 8192);
            options.viewport = options
                .viewport
                .with_inner_size([
                    f32::from(u16::try_from(width).unwrap_or(1280)),
                    f32::from(u16::try_from(height).unwrap_or(720)),
                ])
                .with_maximized(saved.shown() == Shown::Maximized);
        }
        options
    }

    pub(super) fn capture_geometry(&mut self, ctx: &egui::Context) {
        let saved = self.settings.window;
        self.settings.window = ctx.input(|input| {
            let viewport = input.viewport();
            if viewport.minimized == Some(true) {
                return saved;
            }
            let size = input.content_rect().size();
            let maximized = viewport.maximized == Some(true);
            let shown = if maximized {
                Shown::Maximized
            } else {
                Shown::Normal
            };
            let edges = if maximized && let Some(saved) = saved {
                saved.edges()
            } else {
                [0, 0, pixels(size.x), pixels(size.y)]
            };
            Placement::new(edges, shown).or(saved)
        });
    }

    pub(super) fn keep_place(&mut self) {
        self.keep();
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "viewport sizes are rounded to whole logical pixels"
)]
fn pixels(size: f32) -> i32 {
    size.round() as i32
}

#[test]
fn maximizing_and_minimizing_preserve_the_normal_size_without_forcing_a_position() {
    use desilt_core::environment::Environment;
    use egui::{Context, Pos2, RawInput, Rect, Vec2, vec2};

    let mut app = App::new(Vec::new(), Environment::default(), None);
    let options = NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1024.0, 640.0]),
        ..Default::default()
    };
    let unsaved = app.restore_geometry(options).viewport;
    assert_eq!(unsaved.inner_size, Some(vec2(1024.0, 640.0)));
    assert_eq!(unsaved.maximized, None);
    let context = Context::default();
    let mut capture = |size: Vec2, maximized: bool, minimized: bool| {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..RawInput::default()
        };
        let viewport = input.viewports.entry(input.viewport_id).or_default();
        viewport.maximized = Some(maximized);
        viewport.minimized = Some(minimized);
        context
            .run_pass(input, |ctx| app.capture_geometry(ctx))
            .drop_without_applying_deltas();
        app.restore_geometry(NativeOptions::default()).viewport
    };
    let first = capture(vec2(1440.0, 960.0), true, false);
    assert_eq!(first.inner_size, Some(vec2(1440.0, 960.0)));
    assert_eq!(first.maximized, Some(true));
    let normal = capture(vec2(920.25, 609.75), false, false);
    assert_eq!(normal.inner_size, Some(vec2(920.0, 610.0)));
    assert_eq!(normal.maximized, Some(false));
    let full = capture(vec2(1920.0, 1080.0), true, false);
    let hidden = capture(Vec2::ZERO, false, true);
    for saved in [full, hidden] {
        assert_eq!(saved.inner_size, normal.inner_size);
        assert_eq!(saved.maximized, Some(true));
        assert_eq!(saved.position, None);
    }
    let clamped = capture(vec2(500.0, 9000.0), false, false);
    assert_eq!(clamped.inner_size, Some(vec2(760.0, 8192.0)));
}
