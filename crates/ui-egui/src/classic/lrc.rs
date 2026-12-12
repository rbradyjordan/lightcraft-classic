//! LightCraft Classic, personal builds: Lightroom Classic's own control images.
//!
//! When the folder `packaging/macos/classic-lrc-icons.py` fills (from the PNG resources of the user's own copy of
//! Lightroom Classic) is on this Mac, the Classic shell paints its slider thumbs, disclosure triangles, check boxes,
//! stars, flags, buttons and scroll thumbs with those images, at the size Lightroom draws them. The images are
//! Adobe's and are never in this repository or in a packaged app: without the folder every caller falls back to
//! the shape it draws itself (each function says whether it painted).

use std::path::PathBuf;

use egui::{Color32, Rect, Vec2, pos2, vec2};

/// The folder of converted images: `LIGHTCRAFT_CLASSIC_ICONS` (`off` for none), else the user's Application Support.
fn dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(test) {
            return None;
        }
        let p = match std::env::var_os("LIGHTCRAFT_CLASSIC_ICONS") {
            Some(v) if v == "off" || v.is_empty() => return None,
            Some(v) => PathBuf::from(v),
            None => PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/LightCraft Classic/Lightroom Icons"),
        };
        p.is_dir().then_some(p)
    })
    .clone()
}

/// One image: its texture and its size in points.
#[derive(Clone)]
pub struct Img {
    tex: egui::TextureHandle,
    pub size: Vec2,
}

#[derive(Clone)]
struct Missing;

/// The image `name` (Lightroom's file name without `@2x.png`), loaded once.
pub fn get(ctx: &egui::Context, name: &str) -> Option<Img> {
    let dir = dir()?;
    let id = egui::Id::unique(("classic-lrc", name));
    if let Some(img) = ctx.data(|d| d.get_temp::<Img>(id)) {
        return Some(img);
    }
    if ctx.data(|d| d.get_temp::<Missing>(id)).is_some() {
        return None;
    }
    let loaded = std::fs::read(dir.join(format!("{name}.lrci"))).ok().and_then(|b| {
        let word = |i: usize| b.get(i..i + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize);
        let (w, h, scale) = (word(4)?, word(8)?, word(12)?.max(1));
        if b.get(..4)? != b"LRCI" || w == 0 || h == 0 || w > 1024 || h > 1024 || b.len() != 16 + w * h * 4 {
            return None;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &b[16..]);
        let tex = ctx.load_texture(format!("lrc:{name}"), image, egui::TextureOptions::LINEAR);
        Some(Img { tex, size: vec2(w as f32 / scale as f32, h as f32 / scale as f32) })
    });
    match loaded {
        Some(img) => {
            ctx.data_mut(|d| d.insert_temp(id, img.clone()));
            Some(img)
        }
        None => {
            ctx.data_mut(|d| d.insert_temp(id, Missing));
            None
        }
    }
}

/// Whether Lightroom's images are here at all.
pub fn present() -> bool {
    dir().is_some()
}

const UV: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1.0, 1.0) };

/// `name` centred on `centre` at `scale` times Lightroom's size, on whole pixels. Returns whether it was painted.
pub fn paint(p: &egui::Painter, name: &str, centre: egui::Pos2, scale: f32) -> bool {
    paint_tinted(p, name, centre, scale, Color32::WHITE)
}

pub fn paint_tinted(p: &egui::Painter, name: &str, centre: egui::Pos2, scale: f32, tint: Color32) -> bool {
    let Some(img) = get(p.ctx(), name) else { return false };
    let size = img.size * scale;
    let ppp = p.ctx().pixels_per_point();
    let min = pos2(((centre.x - size.x * 0.5) * ppp).round() / ppp, ((centre.y - size.y * 0.5) * ppp).round() / ppp);
    p.image(img.tex.id(), Rect::from_min_size(min, size), UV, tint);
    true
}

/// `name` stretched over `r` with its edges kept: `cap` is how many points of the image's left, top, right and
/// bottom stay unstretched (a button face, a popup, a scroll thumb).
pub fn paint_nine(p: &egui::Painter, name: &str, r: Rect, cap: [f32; 4]) -> bool {
    paint_nine_within(p, name, r, cap, [0.0; 4])
}

/// [`paint_nine`] of the part of the image inside `pad` points of empty margin (left, top, right, bottom): several
/// of Lightroom's faces sit in the middle of a larger transparent image.
pub fn paint_nine_within(p: &egui::Painter, name: &str, r: Rect, cap: [f32; 4], pad: [f32; 4]) -> bool {
    let Some(img) = get(p.ctx(), name) else { return false };
    let [l, t, rt, b] = cap;
    // where a side has less room than its two caps, they share it
    let fit = |a: f32, c: f32, room: f32| if a + c > room { (a * room / (a + c), c * room / (a + c)) } else { (a, c) };
    let ((dl, dr), (dt, db)) = (fit(l, rt, r.width()), fit(t, b, r.height()));
    let xs = [r.left(), r.left() + dl, r.right() - dr, r.right()];
    let ys = [r.top(), r.top() + dt, r.bottom() - db, r.bottom()];
    let us = [pad[0] / img.size.x, (pad[0] + l) / img.size.x, 1.0 - (pad[2] + rt) / img.size.x, 1.0 - pad[2] / img.size.x];
    let vs = [pad[1] / img.size.y, (pad[1] + t) / img.size.y, 1.0 - (pad[3] + b) / img.size.y, 1.0 - pad[3] / img.size.y];
    let mut mesh = egui::Mesh::with_texture(img.tex.id());
    for j in 0..3 {
        for i in 0..3 {
            if xs[i + 1] - xs[i] <= 0.0 || ys[j + 1] - ys[j] <= 0.0 {
                continue;
            }
            mesh.add_rect_with_uv(
                Rect::from_min_max(pos2(xs[i], ys[j]), pos2(xs[i + 1], ys[j + 1])),
                Rect::from_min_max(pos2(us[i], vs[j]), pos2(us[i + 1], vs[j + 1])),
                Color32::WHITE,
            );
        }
    }
    p.add(egui::Shape::mesh(mesh));
    true
}
