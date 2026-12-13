//! LightCraft Classic: the wheel over a Develop panel group scrolls the group, never a value in it. Lightroom
//! Classic's sliders, value fields, curve and colour wheels ignore the wheel and trackpad; only the panel moves.
//!
//! The framework splits the wheel among its takers before any panel code runs, so the events are taken out of the
//! raw input (`app/input.rs`, one hook) while the pointer is over a group's scrolling part, and the group's rail
//! applies the vertical motion itself (`shell::rail_scroll`). A list inside a group that scrolls on its own (the
//! Presets list) is registered with [`nested`] and keeps its wheel. Outside Classic nothing here runs.

use egui::{Event, Id, MouseWheelUnit, Order, Rect};

/// A rect recorded in the pass it was drawn in.
#[derive(Clone, Copy)]
struct Seen {
    rect: Rect,
    frame: u64,
}

fn view_id(side: &str) -> Id {
    Id::unique(("classic-wheel-view", side))
}

fn pending_id(side: &str) -> Id {
    Id::unique(("classic-wheel", side))
}

fn nested_id() -> Id {
    Id::unique("classic-wheel-nested")
}

/// A group's scrolling part that takes the wheel over itself this frame.
pub(crate) fn view(ctx: &egui::Context, side: &str, rect: Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(view_id(side), Seen { rect, frame }));
}

/// A list inside a group that scrolls on its own and keeps its wheel.
pub(crate) fn nested(ctx: &egui::Context, rect: Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        let mut all: Vec<Seen> = d.get_temp(nested_id()).unwrap_or_default();
        all.retain(|s| s.frame + 1 >= frame);
        all.push(Seen { rect, frame });
        d.insert_temp(nested_id(), all);
    });
}

/// The vertical wheel motion (points, egui's sign: positive moves the content down) waiting for `side`'s rail.
pub(crate) fn take(ctx: &egui::Context, side: &str) -> Option<f32> {
    ctx.data_mut(|d| d.remove_temp::<f32>(pending_id(side))).filter(|dy| *dy != 0.0)
}

/// Whether a rect seen at `frame` is still the current layout before the pass that follows frame `now`.
fn fresh(frame: u64, now: u64) -> bool {
    now.saturating_sub(frame) <= 2
}

/// Takes the wheel events out of `raw` while the pointer is over a Develop group's scrolling part and queues their
/// vertical motion for that group's rail. Over a popup or window above the group, over a registered inner list, or
/// anywhere else, the events go on as before.
pub(crate) fn route(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if !raw.events.iter().any(|e| matches!(e, Event::MouseWheel { .. })) {
        return;
    }
    let pos = raw.events.iter().rev().find_map(|e| match e {
        Event::PointerMoved(p) => Some(*p),
        _ => None,
    });
    let Some(pos) = pos.or_else(|| ctx.input(|i| i.pointer.latest_pos())) else { return };
    let now = ctx.cumulative_frame_nr();
    let found = ["right", "left"].into_iter().find_map(|side| {
        let seen = ctx.data(|d| d.get_temp::<Seen>(view_id(side)))?;
        (fresh(seen.frame, now) && seen.rect.contains(pos)).then_some((side, seen.rect))
    });
    let Some((side, rect)) = found else { return };
    // a popup, menu or floating window over the group reads its own wheel
    if ctx.layer_id_at(pos).is_some_and(|layer| layer.order != Order::Background) {
        return;
    }
    let inner: Vec<Seen> = ctx.data(|d| d.get_temp(nested_id())).unwrap_or_default();
    if inner.iter().any(|s| fresh(s.frame, now) && s.rect.contains(pos)) {
        return;
    }
    // a press in progress (a slider or the rail being dragged): the wheel does nothing until it ends
    let pressed = ctx.input(|i| i.pointer.any_down());
    // one wheel line: the app's line speed (`theme::WHEEL_LINE_POINTS`), as everywhere else
    let line = ctx.options(|o| o.input_options.line_scroll_speed);
    let mut dy = 0.0;
    raw.events.retain(|e| match e {
        Event::MouseWheel { unit, delta, modifiers, .. } => {
            if !pressed && !modifiers.command && !modifiers.ctrl {
                dy += match unit {
                    MouseWheelUnit::Point => delta.y,
                    MouseWheelUnit::Line => delta.y * line,
                    MouseWheelUnit::Page => delta.y * rect.height(),
                };
            }
            false
        }
        _ => true,
    });
    if dy != 0.0 && dy.is_finite() {
        ctx.data_mut(|d| {
            let total = d.get_temp::<f32>(pending_id(side)).unwrap_or(0.0) + dy;
            d.insert_temp(pending_id(side), total);
        });
        ctx.request_repaint();
    }
}
