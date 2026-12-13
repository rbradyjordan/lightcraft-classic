//! LightCraft Classic: Lightroom Classic's filmstrip. The cells, clicks, drags and menus are upstream's
//! (`panels::detail::filmstrip`); under the Classic layout it asks this file for the strip's geometry, a cell's
//! colour, number and bevel, the photo's frame and the scroll lane under the cells.
//!
//! Measured on Lightroom Classic 15 (Brady's capture 49.webp, 1 pt = 1.3228 px): inside the strip's frame line 2.3 pt
//! of black, then the cells (square, 88.9 pt at the default height), then a 12.9-pt black lane with the scroll thumb
//! (a light pill about 17 × 7 pt at its top). Cells #929292, the selected one #cbcbcb with a light inner edge, the
//! photos of an open stack #6a6a6a with no line between them; a dark line and a light one between cells. The cell's
//! number is large and bold at its top left, under the photo; the photo, about 79 × 68 pt at most, sits in the middle
//! with a black outline, and a selected one has a light mat round it.

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// Black between the strip's frame and the cells, on the top and the sides.
const INSET: f32 = 2.25;
/// The scroll lane under the cells.
const LANE_H: f32 = 12.85;

/// Where the cells go in the strip `strip` (the frame line is just outside it).
pub fn cells_rect(strip: Rect) -> Rect {
    Rect::from_min_max(pos2(strip.left() + INSET, strip.top() + INSET), pos2(strip.right() - INSET, (strip.bottom() - LANE_H).max(strip.top() + INSET + 24.0)))
}

fn goto_id() -> egui::Id {
    egui::Id::unique("classic-film-goto")
}

/// The strip's scroll area without egui's bar (the lane draws Lightroom's), taking up a jump asked for on the lane.
pub fn scroll_area(ctx: &egui::Context, area: egui::ScrollArea) -> egui::ScrollArea {
    let area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    match ctx.data_mut(|d| d.remove_temp::<f32>(goto_id())) {
        Some(x) => area.horizontal_scroll_offset(x),
        None => area,
    }
}

/// Whether `a` and `b` are photos of the same open stack (Lightroom draws no line between them).
fn same_open_stack(app: &LightcraftApp, a: PhotoId, b: PhotoId) -> bool {
    app.session.catalog.stack_of(a).is_some_and(|st| !st.collapsed && st.photos.len() > 1 && st.position(b).is_some())
}

/// A cell's ground: the selected one light, an open stack's photos dark, the others mid grey; a shade lighter under the pointer.
pub fn cell_base(app: &LightcraftApp, id: PhotoId, selected: bool, hovered: bool) -> Color32 {
    let open_stack = app.session.catalog.stack_of(id).is_some_and(|st| !st.collapsed && st.photos.len() > 1);
    Color32::from_gray(match (selected, open_stack, hovered) {
        (true, _, _) => 0xcb,
        (false, true, false) => 0x6a,
        (false, true, true) => 0x76,
        (false, false, false) => 0x92,
        (false, false, true) => 0x9e,
    })
}

/// The cell's number (its place in the strip, from 1) and its edges: a light line on the left and a dark one on the
/// right, none inside an open stack, and a light inner edge round a selected cell. Drawn before the photo, which hides
/// the number's lower part as Lightroom's does.
#[allow(clippy::too_many_arguments)]
pub fn cell_chrome(app: &LightcraftApp, p: &egui::Painter, t: &Tokens, cell: Rect, index: usize, id: PhotoId, around: (Option<PhotoId>, Option<PhotoId>), selected: bool) {
    let px = 1.0 / p.ctx().pixels_per_point();
    let (before, after) = around;
    let size = (cell.height() * 12.5 / 88.9).clamp(9.0, 22.0);
    let ink = Color32::from_gray(if selected { 0x8e } else { 0x4c });
    let font = t.semibold(size);
    let galley = p.layout_no_wrap((index + 1).to_string(), font, ink);
    // the digits' tops 2 pt under the cell's top (a row's height is about 1.2 times its size; digits stand 0.73 tall)
    let top = cell.top() + 2.0 - (galley.size().y - size * 0.73) * 0.62;
    // (Lightroom's number is bold; the app has no bold face, so the semibold one is drawn twice a hair apart)
    let clipped = p.with_clip_rect(cell.intersect(p.clip_rect()));
    clipped.galley(pos2(cell.left() + 7.6, top), galley.clone(), ink);
    clipped.galley(pos2(cell.left() + 7.6 + (0.45f32).max(px), top), galley, ink);
    if !before.is_some_and(|b| same_open_stack(app, b, id)) {
        p.rect_filled(Rect::from_min_max(cell.left_top(), pos2(cell.left() + px, cell.bottom())), 0.0, Color32::from_gray(if selected { 0xe4 } else { 0xb4 }));
    }
    if !after.is_some_and(|a| same_open_stack(app, id, a)) {
        p.rect_filled(Rect::from_min_max(pos2(cell.right() - px, cell.top()), cell.right_bottom()), 0.0, Color32::from_gray(0x56));
    }
    if selected {
        p.rect_stroke(Rect::from_min_max(pos2(cell.left() + px, cell.top()), pos2(cell.right() - px, cell.bottom())), 0.0, Stroke::new(px, Color32::from_gray(0xe2)), StrokeKind::Inside);
    }
}

/// Where the photo fits in a cell: about 79 × 68 pt in Lightroom's 88.9-pt cell, centred.
pub fn img_area(cell: Rect) -> Rect {
    cell.shrink2(vec2(cell.width() * 5.0 / 88.9, cell.height() * 10.5 / 88.9))
}

/// The photo's black outline, and the light mat round a selected one.
pub fn thumb_frame(p: &egui::Painter, photo: Rect, selected: bool) {
    let px = 1.0 / p.ctx().pixels_per_point();
    let line = (0.75f32).max(px);
    if selected {
        p.rect_stroke(photo.expand(line), 0.0, Stroke::new(2.3, Color32::from_gray(0xe6)), StrokeKind::Outside);
    }
    p.rect_stroke(photo, 0.0, Stroke::new(line, Color32::BLACK), StrokeKind::Outside);
}

/// Lightroom's scroll lane under the cells: black, with a light pill showing where the strip is; a click or a drag
/// on it moves the strip there. Only while the strip has more photos than it shows.
pub fn lane<R>(ui: &mut egui::Ui, strip: Rect, cells: Rect, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    let lane = Rect::from_min_max(pos2(cells.left(), cells.bottom()), pos2(cells.right(), strip.bottom()));
    let (view, content, offset) = (out.inner_rect.width(), out.content_size.x, out.state.clamped_offset().x);
    if content <= view + 1.0 || lane.height() < 4.0 {
        return;
    }
    let room = lane.width();
    let len = (room * view / content).clamp(17.0_f32.min(room), room);
    let max = content - view;
    let x = lane.left() + (room - len) * (offset / max).clamp(0.0, 1.0);
    let thumb = Rect::from_min_size(pos2(x, lane.top() + 0.75), vec2(len, 6.8));
    let resp = ui.interact(lane, egui::Id::unique("classic-film-lane"), Sense::click_and_drag());
    register(ui, "film:lane", thumb);
    crate::widgets::announce(&resp, crate::i18n::tr("Filmstrip scroll bar"));
    let hot = resp.hovered() || resp.dragged();
    let p = ui.painter();
    p.rect_filled(thumb, thumb.height() * 0.5, Color32::from_gray(if hot { 0x9c } else { 0x80 }));
    p.rect_filled(thumb.shrink2(vec2(1.2, 1.6)), (thumb.height() - 3.2) * 0.5, Color32::from_gray(if hot { 0xb8 } else { 0x9e }));
    if (resp.dragged() || resp.clicked())
        && let Some(at) = resp.interact_pointer_pos()
    {
        // (the scroll area takes it up on its next frame)
        let to = (max * ((at.x - lane.left() - len * 0.5) / (room - len).max(1.0))).clamp(0.0, max);
        ui.ctx().data_mut(|d| d.insert_temp(goto_id(), to));
        ui.ctx().request_repaint();
    }
}
