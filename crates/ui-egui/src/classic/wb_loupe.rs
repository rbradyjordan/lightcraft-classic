//! Lightroom's White Balance Selector options: "Auto Dismiss" and "Show Loupe" on the toolbar while it is in the
//! hand (both on at first, kept between launches), and the loupe: a magnified 5×5 grid of the pixels round its tip,
//! the centre pixel framed, with its red, green and blue in percent under it.

use egui::{Color32, CornerRadius, Rect, Stroke, StrokeKind, pos2, vec2};

use super::{hidden, rgb, set_hidden};
use crate::LightcraftApp;
use crate::theme::Tokens;

/// The persisted keys (stored as the opposite of the option, so both start on).
const KEEP: &str = "wb-keep-after-pick";
const NO_LOUPE: &str = "wb-no-loupe";

pub(super) fn auto_dismiss(ctx: &egui::Context) -> bool {
    !hidden(ctx, KEEP)
}

pub(super) fn set_auto_dismiss(ctx: &egui::Context, on: bool) {
    set_hidden(ctx, KEEP, !on);
}

pub(super) fn show_loupe(ctx: &egui::Context) -> bool {
    !hidden(ctx, NO_LOUPE)
}

pub(super) fn set_show_loupe(ctx: &egui::Context, on: bool) {
    set_hidden(ctx, NO_LOUPE, !on);
}

/// Whether the selector stays in the hand after a pick: the Classic shell with Auto Dismiss off.
pub fn wb_keep_after_pick(ctx: &egui::Context, app: &LightcraftApp) -> bool {
    crate::classic::layout::on(app) && !auto_dismiss(ctx)
}

/// What the loupe last read, and where.
#[derive(Clone)]
struct Read {
    at: (u64, i32, i32, i32, i32, u64),
    probe: Option<lightcraft_engine::classic_probe::Probe>,
}

/// The loupe at the pointer `at` over the photo drawn in `img` (screen points), on `painter`.
pub(super) fn loupe(app: &mut LightcraftApp, ctx: &egui::Context, painter: &egui::Painter, at: egui::Pos2) {
    if !show_loupe(ctx) {
        return;
    }
    let (Some(img), Some(id)) = (app.image_rect, app.session.active()) else { return };
    let canvas = app.canvas_rect.unwrap_or(img);
    if !img.contains(at) || !canvas.contains(at) || img.width() < 2.0 || img.height() < 2.0 {
        return;
    }
    let (fx, fy) = (((at.x - img.left()) / img.width()) as f64, ((at.y - img.top()) / img.height()) as f64);
    // looked up again only when the pointer reaches another pixel of the photo as drawn (or the photo changes), not
    // every frame; a read is a 5×5 block from the kept render (or the kept source), never a copy of the image
    let ppp = ctx.pixels_per_point();
    let (px, py) = (((at.x - img.left()) * ppp).floor() as i32, ((at.y - img.top()) * ppp).floor() as i32);
    let (iw, ih) = ((img.width() * ppp) as i32, (img.height() * ppp) as i32);
    let key = (id.0, px, py, iw, ih, app.session.catalog.revision);
    let memo = egui::Id::unique("classic-wb-loupe-read");
    let read = match ctx.data(|d| d.get_temp::<Read>(memo)).filter(|r| r.at == key) {
        Some(r) => r,
        None => {
            let r = Read { at: key, probe: app.session.classic_probe(id, fx, fy, 5, false) };
            ctx.data_mut(|d| d.insert_temp(memo, r.clone()));
            r
        }
    };
    let Some(probe) = read.probe else { return };
    let t = Tokens::get(ctx);
    // the box: down and right of the tip, turned back inside the window near its edges
    let (cell, pad, text_h) = (16.0_f32, 5.0_f32, 18.0_f32);
    let grid = cell * probe.n as f32;
    let [rr, gg, bb] = probe.pct;
    let text = format!("R {rr:.1}  G {gg:.1}  B {bb:.1} %{}", if probe.approximate { " ≈" } else { "" });
    let galley = painter.layout_no_wrap(text, t.font(10.0), rgb(0xd8d8d8));
    let size = vec2((grid + pad * 2.0).max(galley.size().x + 14.0), grid + pad * 2.0 + text_h);
    let screen = ctx.content_rect();
    let mut min = at + vec2(26.0, 26.0);
    if min.x + size.x > screen.right() - 4.0 {
        min.x = at.x - 26.0 - size.x;
    }
    if min.y + size.y > screen.bottom() - 4.0 {
        min.y = at.y - 26.0 - size.y;
    }
    let r = Rect::from_min_size(min, size);
    painter.rect_filled(r.translate(vec2(2.0, 3.0)), CornerRadius::same(5), Color32::from_black_alpha(90));
    painter.rect(r, CornerRadius::same(5), rgb(0x2a2a2a), Stroke::new(1.0, rgb(0x8a8a8a)), StrokeKind::Inside);
    let g0 = pos2(r.center().x - grid / 2.0, r.top() + pad);
    for (i, c) in probe.rgb.iter().enumerate() {
        let (x, y) = ((i % probe.n) as f32, (i / probe.n) as f32);
        let cr = Rect::from_min_size(g0 + vec2(x * cell, y * cell), vec2(cell, cell));
        painter.rect_filled(cr, 0.0, Color32::from_rgb(c[0], c[1], c[2]));
    }
    // the pixel read: framed black inside white
    let mid = (probe.n / 2) as f32;
    let cr = Rect::from_min_size(g0 + vec2(mid * cell, mid * cell), vec2(cell, cell));
    painter.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Outside);
    painter.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Inside);
    let at_text = pos2(r.center().x - galley.size().x / 2.0, r.bottom() - text_h / 2.0 - 1.0 - galley.size().y / 2.0);
    painter.galley(at_text, galley, rgb(0xd8d8d8));
}
