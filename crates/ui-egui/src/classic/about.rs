//! About LightCraft Classic: a splash-sized card over the window, the setup's colour field moving behind the
//! name, the version, and the way to LightCraft's own credits.

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::LightcraftApp;
use crate::theme::Tokens;

fn white(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(since) = app.ui.classic_about else { return };
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    let now = ctx.input(|i| i.time);
    // (a picture of it, taken headless, has no time to wait for the lines)
    let age = if since < 0.0 { 10.0 } else { (now - since) as f32 };
    let card = Rect::from_center_size(screen.center(), vec2(720.0_f32.min(screen.width() - 60.0), 430.0_f32.min(screen.height() - 60.0)));
    let (mut close, mut credits) = (false, false);
    egui::Area::new(egui::Id::unique("classic-about")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (all, back) = ui.allocate_exact_size(screen.size(), Sense::click());
        let p = ui.painter().clone();
        let a0 = ease(age / 0.35);
        p.rect_filled(all, 0.0, Color32::from_black_alpha((150.0 * a0) as u8));
        // the card: the field, in a black bezel that rounds its corners
        super::setup::field(&p.with_clip_rect(card), card, now);
        p.rect_filled(card, 0.0, Color32::from_black_alpha(((1.0 - a0) * 255.0) as u8 / 2 + 26));
        p.rect_stroke(card, CornerRadius::same(20), Stroke::new(9.0, Color32::from_gray(0x08)), StrokeKind::Outside);
        p.rect_stroke(card, CornerRadius::same(20), Stroke::new(1.0, white(0.16)), StrokeKind::Inside);
        let inside = ui.interact(card, egui::Id::unique("classic-about").with("card"), Sense::click());
        let _ = inside;
        let x = card.left() + 52.0;
        let line = |slot: usize| {
            let a = ease((age - 0.10 - 0.12 * slot as f32) / 0.6);
            (a, (1.0 - a) * 12.0)
        };
        // the mark
        let (a, rise) = line(0);
        let badge = Rect::from_min_size(pos2(x, card.top() + 50.0 + rise), vec2(46.0, 46.0));
        p.rect(badge, CornerRadius::same(10), Color32::from_black_alpha((90.0 * a) as u8), Stroke::new(1.5, white(a * 0.9)), StrokeKind::Inside);
        p.text(badge.center(), Align2::CENTER_CENTER, "LcC", t.semibold(17.0), white(a));
        let (a, rise) = line(1);
        p.text(pos2(x, card.top() + 128.0 + rise), Align2::LEFT_CENTER, "ABOUT", t.semibold(11.0), white(a * 0.66));
        let (a, rise) = line(2);
        p.text(pos2(x - 2.0, card.top() + 168.0 + rise), Align2::LEFT_CENTER, "LightCraft Classic", t.font(50.0), white(a));
        let (a, rise) = line(3);
        let version = match crate::channel::commit() {
            Some(c) => format!("Version {} · build {}", crate::channel::display_version(), &c[..c.len().min(9)]),
            None => format!("Version {}", crate::channel::display_version()),
        };
        p.text(pos2(x, card.top() + 214.0 + rise), Align2::LEFT_CENTER, version, t.font(14.0), white(a * 0.86));
        let (a, rise) = line(4);
        let about = "A darkroom for your photographs, laid out the way you already know.\nBuilt on LightCraft, the open raw developer and photo library, and the work of its contributors.";
        let g = p.layout(about.to_string(), t.font(13.0), white(a * 0.74), (card.width() - 104.0).min(520.0));
        p.galley(pos2(x, card.top() + 244.0 + rise), g, Color32::WHITE);
        // the foot: credits and the way out
        let (a, rise) = line(5);
        let mut left = x;
        let y = card.bottom() - 74.0 + rise;
        for (id, label, solid) in [("credits", "Credits and Licenses", false), ("close", "Close", true)] {
            let g = p.layout_no_wrap(label.to_string(), t.semibold(13.0), Color32::WHITE);
            let r = Rect::from_min_size(pos2(left, y), vec2(g.size().x + 34.0, 32.0));
            let resp = ui.interact(r, egui::Id::unique("classic-about").with(id), Sense::click());
            crate::widgets::register(ui, &format!("button:about.{id}"), r);
            let hot = resp.hovered();
            let (fill, ink) = if solid {
                (white(a * if hot { 1.0 } else { 0.92 }), Color32::from_rgba_unmultiplied(16, 16, 40, (a * 255.0) as u8))
            } else {
                (white(a * if hot { 0.24 } else { 0.13 }), white(a))
            };
            p.rect(r, CornerRadius::same(16), fill, Stroke::new(1.0, white(a * if solid { 0.0 } else { 0.38 })), StrokeKind::Inside);
            let g = p.layout_no_wrap(label.to_string(), t.semibold(13.0), ink);
            p.galley(pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, ink);
            if resp.clicked() {
                if id == "close" {
                    close = true;
                } else {
                    credits = true;
                }
            }
            left += r.width() + 10.0;
        }
        p.text(pos2(card.right() - 44.0, card.bottom() - 58.0 + rise), Align2::RIGHT_CENTER, "Made for photographers who never wanted to relearn their hands.", t.font(11.0), white(a * 0.5));
        if back.clicked() && !back.interact_pointer_pos().is_some_and(|q| card.contains(q)) {
            close = true;
        }
    });
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        close = true;
    }
    if credits {
        app.ui.classic_about = None;
        app.ui.classic_about_stock = true;
        app.ui.dialog = Some(crate::state::Dialog::About);
    } else if close {
        app.ui.classic_about = None;
    }
    ctx.request_repaint();
}
