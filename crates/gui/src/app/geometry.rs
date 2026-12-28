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
