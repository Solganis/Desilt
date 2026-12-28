//! A dialog over the window. What is behind it is dimmed and takes no press, the bar stays in use.

use eframe::egui::epaint::Shadow;
use eframe::egui::{
    Align2, Area, Color32, Context, CornerRadius, Frame, Id, Margin, Memory, Order, Rect, Sense,
    Stroke, Ui, Vec2,
};

use crate::theme::Palette;

pub const MARGIN: i8 = 20;

/// Shows a card `width` wide in the middle of `behind`, the part of the window under the bar.
/// A dialog that `is_new` is measured in a pass nobody sees, so that it is whole in its first frame.
pub fn show<R>(
    ctx: &Context,
    behind: Rect,
    width: f32,
    is_new: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let palette = Palette::of(ctx.theme());
    if is_new {
        ctx.request_discard("a dialog opened");
    }
    let dim = Area::new(Id::unique("scrim")).order(Order::Middle);
    // An area that can be pressed takes every press over it, so none reaches what is behind.
    let dim = dim.fixed_pos(behind.min).movable(false).fade_in(false);
    dim.interactable(true).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(behind.size(), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, palette.scrim);
    });
    let card = Area::new(Id::unique("dialog")).order(Order::Foreground);
    let card = card.pivot(Align2::CENTER_CENTER).fixed_pos(behind.center());
    let card = card.movable(false).fade_in(false).sizing_pass(is_new);
    // The pass that measures would take egui's 600 by 400 as all the room there is.
    let card = card.default_size(Vec2::new(width, behind.height()));
    let shown = card.show(ctx, |ui| {
        let shadow = Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(56),
        };
        let frame = Frame::new()
            .fill(palette.background)
            .stroke(Stroke::new(1.0, palette.line))
            .corner_radius(8)
            .shadow(shadow)
            .inner_margin(Margin::same(MARGIN));
        let shown = frame.show(ui, |ui| {
            // The line around the card is a point of its width on each side.
            ui.set_width(width - 2.0 * f32::from(MARGIN) - 2.0);
            add(ui)
        });
        shown.inner
    });
    shown.inner
}

/// Gives the keyboard to `first` when nothing has it, as after the press that opened the dialog,
/// and when it has gone to something behind the dialog.
pub fn keep_focus(ctx: &Context, behind: Rect, first: Id) {
    let focused = ctx.memory(Memory::focused);
    let has_none = focused.is_none();
    let focused = focused.and_then(|id| ctx.read_response(id));
    let is_behind = |order: Order, top: f32| order == Order::Background && top >= behind.top();
    let strayed = focused.is_some_and(|at| is_behind(at.layer_id.order, at.rect.top()));
    if has_none || strayed {
        ctx.memory_mut(|memory| memory.request_focus(first));
    }
    if strayed {
        ctx.request_discard("the keyboard left the dialog");
    }
}
