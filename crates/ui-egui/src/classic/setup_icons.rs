//! LightCraft Classic: the Setup Assistant's glyphs. Line drawings painted in code (no artwork is bundled): white
//! strokes over a soft white plate here and there, drawn on a unit square so one shape serves the 64-pt hero above a
//! page's title, the 36-pt glyph at a card's left and the 28-pt glyph over a column. `t` is the seconds the page has
//! been showing, for a little life: the iris opens, the lasso's ants march, the depth planes drift, the lens grid
//! straightens. `t` held at a large value (reduce motion, a still) draws each one at rest.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

/// What a glyph shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// The welcome: an aperture iris inside the app's rounded badge.
    Aperture,
    /// B.Y.O.M.: a laptop with a chip (and a keyhole) on its screen.
    Mac,
    /// Runs here: a shield with a tick.
    Shield,
    /// You pick the models: a stack of disks.
    Models,
    /// Bring your own LLM: a chat bubble and a plug.
    Chat,
    /// Object selection: a dotted lasso round a blob.
    Lasso,
    /// Sky and landscape: mountains under a sun.
    Scene,
    /// Depth: three planes receding.
    Depth,
    /// A Lightroom catalog: a drawer with a film frame.
    Catalog,
    /// Presets and profiles: three sliders.
    Presets,
    /// Photos: a framed landscape.
    Photos,
    /// Lens profiles: a lens over a grid that straightens.
    Lens,
    /// Camera data: a camera body.
    Camera,
    /// A memory card.
    Card,
    /// Backups: a clock inside a turning arrow.
    Backup,
    /// The connector: a plug with a spark.
    Plug,
    /// The shortcuts: four keycaps.
    Keys,
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// `ink` at `k` times its opacity.
fn fade(ink: Color32, k: f32) -> Color32 {
    let [r, g, b, a] = ink.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * k.clamp(0.0, 1.0)) as u8)
}

/// Points round an ellipse from `a0` to `a1` (radians, y down).
fn arc(c: Pos2, rx: f32, ry: f32, a0: f32, a1: f32, n: usize) -> Vec<Pos2> {
    (0..=n).map(|i| a0 + (a1 - a0) * i as f32 / n as f32).map(|a| pos2(c.x + rx * a.cos(), c.y + ry * a.sin())).collect()
}

/// Paint `g` into `r` (a square works best) in `ink`.
pub fn glyph(p: &Painter, g: Glyph, r: Rect, ink: Color32, t: f32) {
    let w = r.width().min(r.height());
    let r = Rect::from_center_size(r.center(), vec2(w, w));
    let at = |x: f32, y: f32| pos2(r.left() + x * w, r.top() + y * w);
    let s = Stroke::new(1.0 + w / 80.0, ink);
    let thin = Stroke::new((1.0 + w / 80.0) * 0.7, fade(ink, 0.8));
    let plate = fade(ink, 0.11);
    let line = |a: Pos2, b: Pos2| p.line_segment([a, b], s);
    let poly = |pts: Vec<Pos2>, closed: bool, fill: Color32| {
        if closed {
            p.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
            p.add(Shape::closed_line(pts, s));
        } else {
            p.add(Shape::line(pts, s));
        }
    };
    let round = |a: Pos2, b: Pos2, k: f32, fill: Color32| {
        let rr = Rect::from_two_pos(a, b);
        p.rect(rr, k * w, fill, s, egui::StrokeKind::Middle);
    };
    match g {
        Glyph::Aperture => {
            round(at(0.04, 0.04), at(0.96, 0.96), 0.22, fade(ink, 0.06));
            let c = at(0.5, 0.5);
            let big = 0.33 * w;
            p.circle(c, big, plate, s);
            // the iris opens over 0.9 s
            let o = ease(t / 0.9);
            let small = (0.07 + 0.13 * o) * w;
            let turn = 0.9 * (1.0 - o) + 0.3;
            let v: Vec<Pos2> = (0..6).map(|i| turn + i as f32 * std::f32::consts::TAU / 6.0).map(|a| c + vec2(a.cos(), a.sin()) * small).collect();
            for i in 0..6 {
                let (a, b) = (v[i], v[(i + 1) % 6]);
                let d = (b - a).normalized();
                // where the blade's edge meets the rim: |a + s d - c| = big
                let q = a - c;
                let bq = q.dot(d);
                let k = -bq + (bq * bq - q.length_sq() + big * big).max(0.0).sqrt();
                line(a, a + d * k);
            }
        }
        Glyph::Mac => {
            round(at(0.14, 0.16), at(0.86, 0.66), 0.05, fade(ink, 0.06));
            poly(vec![at(0.10, 0.66), at(0.03, 0.78), at(0.97, 0.78), at(0.90, 0.66)], false, plate);
            line(at(0.03, 0.78), at(0.97, 0.78));
            // a chip with its pins, and a keyhole in it: on this Mac, and private
            round(at(0.39, 0.30), at(0.61, 0.52), 0.03, plate);
            for k in 0..3 {
                let f = 0.35 + 0.05 * k as f32 + 0.02;
                p.line_segment([at(f + 0.01, 0.24), at(f + 0.01, 0.30)], thin);
                p.line_segment([at(f + 0.01, 0.52), at(f + 0.01, 0.58)], thin);
                let y = 0.33 + 0.05 * k as f32 + 0.01;
                p.line_segment([at(0.33, y + 0.02), at(0.39, y + 0.02)], thin);
                p.line_segment([at(0.61, y + 0.02), at(0.67, y + 0.02)], thin);
            }
            p.circle_stroke(at(0.5, 0.385), 0.028 * w, s);
            line(at(0.5, 0.41), at(0.5, 0.46));
        }
        Glyph::Shield => {
            let pulse = 0.88 + 0.12 * (t * 2.2).sin();
            let mut pts = vec![at(0.5, 0.08), at(0.84, 0.20)];
            pts.extend((1..8).map(|i| {
                let u = i as f32 / 8.0;
                // the right side bows in to the point
                at(0.84 - 0.34 * u * u, 0.20 + 0.72 * u - 0.10 * u * (1.0 - u))
            }));
            pts.push(at(0.5, 0.92));
            let right: Vec<Pos2> = pts[1..pts.len() - 1].iter().rev().map(|q| pos2(r.left() + w - (q.x - r.left()), q.y)).collect();
            pts.extend(right);
            p.add(Shape::closed_line(pts, Stroke::new(s.width, fade(ink, pulse))));
            poly(vec![at(0.34, 0.50), at(0.46, 0.62), at(0.68, 0.38)], false, plate);
        }
        Glyph::Models => {
            let c = at(0.5, 0.24);
            let (rx, ry) = (0.30 * w, 0.09 * w);
            let top = arc(c, rx, ry, 0.0, std::f32::consts::TAU, 40);
            p.add(Shape::convex_polygon(top.clone(), plate, Stroke::NONE));
            p.add(Shape::closed_line(top, s));
            line(at(0.2, 0.24), at(0.2, 0.78));
            line(at(0.8, 0.24), at(0.8, 0.78));
            for (k, y) in [0.42, 0.60, 0.78].into_iter().enumerate() {
                let st = if k == 2 { s } else { thin };
                p.add(Shape::line(arc(at(0.5, y), rx, ry, 0.0, std::f32::consts::PI, 24), st));
            }
        }
        Glyph::Chat => {
            p.add(Shape::convex_polygon(vec![at(0.22, 0.54), at(0.40, 0.54), at(0.20, 0.70)], plate, Stroke::NONE));
            round(at(0.08, 0.10), at(0.78, 0.56), 0.12, plate);
            // the tail, over the bubble's edge
            p.line_segment([at(0.24, 0.56), at(0.20, 0.70)], s);
            p.line_segment([at(0.20, 0.70), at(0.38, 0.56)], s);
            for k in 0..3 {
                p.circle_filled(at(0.28 + 0.15 * k as f32, 0.33), 0.035 * w, fade(ink, 0.9));
            }
            line(at(0.72, 0.60), at(0.72, 0.68));
            line(at(0.84, 0.60), at(0.84, 0.68));
            round(at(0.66, 0.68), at(0.90, 0.82), 0.04, plate);
            line(at(0.78, 0.82), at(0.78, 0.95));
        }
        Glyph::Lasso => {
            p.circle(at(0.48, 0.50), 0.15 * w, plate, s);
            // marching ants round it
            let c = at(0.5, 0.48);
            let n = 22;
            let shift = (t * 0.25).fract();
            for i in 0..n {
                let a0 = (i as f32 + shift) / n as f32 * std::f32::consts::TAU;
                let a1 = a0 + 0.55 / n as f32 * std::f32::consts::TAU;
                p.add(Shape::line(arc(c, 0.38 * w, 0.30 * w, a0, a1, 4), s));
            }
            p.add(Shape::line(vec![at(0.70, 0.72), at(0.74, 0.84), at(0.84, 0.86), at(0.86, 0.94)], thin));
        }
        Glyph::Scene => {
            p.circle(at(0.70, 0.27), 0.08 * w, plate, s);
            let ridge = vec![at(0.06, 0.82), at(0.32, 0.44), at(0.46, 0.62), at(0.60, 0.38), at(0.94, 0.82)];
            p.add(Shape::line(ridge, s));
            line(at(0.04, 0.82), at(0.96, 0.82));
            p.add(Shape::line(vec![at(0.26, 0.53), at(0.32, 0.50), at(0.37, 0.53)], thin));
            p.add(Shape::line(vec![at(0.54, 0.47), at(0.60, 0.44), at(0.66, 0.48)], thin));
        }
        Glyph::Depth => {
            let drift = 0.02 * (t * 1.2).sin();
            for k in (0..3).rev() {
                let kf = k as f32;
                let cx = 0.40 + 0.11 * kf + drift * kf;
                let cy = 0.62 - 0.13 * kf;
                let (hw, hh) = (0.30 - 0.05 * kf, 0.20 - 0.03 * kf);
                let a = 0.55 + 0.45 * (1.0 - kf / 2.0);
                let rr = Rect::from_center_size(at(cx, cy), vec2(2.0 * hw * w, 2.0 * hh * w));
                p.rect(rr, 0.04 * w, fade(ink, 0.10 + 0.04 * (2.0 - kf)), Stroke::new(s.width, fade(ink, a)), egui::StrokeKind::Middle);
            }
        }
        Glyph::Catalog => {
            // a film frame standing in the open drawer
            round(at(0.26, 0.12), at(0.74, 0.46), 0.02, plate);
            for k in 0..5 {
                let x = 0.31 + 0.095 * k as f32;
                p.rect_filled(Rect::from_min_size(at(x, 0.15), vec2(0.04 * w, 0.035 * w)), 0.0, fade(ink, 0.8));
            }
            round(at(0.12, 0.42), at(0.88, 0.86), 0.06, Color32::TRANSPARENT);
            line(at(0.12, 0.54), at(0.88, 0.54));
            line(at(0.42, 0.68), at(0.58, 0.68));
        }
        Glyph::Presets => {
            let k = 0.06 * (t * 0.9).sin();
            for (i, (y, x)) in [(0.26, 0.34 + k), (0.50, 0.66 - k), (0.74, 0.46 + k * 0.6)].into_iter().enumerate() {
                p.line_segment([at(0.12, y), at(0.88, y)], if i == 1 { s } else { thin });
                p.circle(at(x, y), 0.07 * w, fade(ink, 0.25), s);
            }
        }
        Glyph::Photos => {
            round(at(0.08, 0.16), at(0.92, 0.84), 0.06, fade(ink, 0.06));
            p.circle(at(0.70, 0.36), 0.065 * w, plate, s);
            p.add(Shape::line(vec![at(0.14, 0.76), at(0.36, 0.48), at(0.52, 0.66), at(0.62, 0.56), at(0.86, 0.76)], s));
        }
        Glyph::Lens => {
            let c = at(0.5, 0.5);
            p.circle(c, 0.42 * w, fade(ink, 0.06), s);
            p.circle_stroke(c, 0.33 * w, thin);
            // a barrel-distorted grid that straightens and bends again
            let k = 0.22 * (0.5 + 0.5 * (t * 1.3).cos());
            let half = 0.19 * w;
            let bend = |q: egui::Vec2| {
                let n = q / half;
                c + q * (1.0 - k * 0.5 * n.length_sq())
            };
            for i in 0..4 {
                let f = -1.0 + 2.0 * i as f32 / 3.0;
                let v: Vec<Pos2> = (0..=10).map(|j| bend(vec2(f * half, (-1.0 + j as f32 / 5.0) * half))).collect();
                let h: Vec<Pos2> = (0..=10).map(|j| bend(vec2((-1.0 + j as f32 / 5.0) * half, f * half))).collect();
                p.add(Shape::line(v, thin));
                p.add(Shape::line(h, thin));
            }
        }
        Glyph::Camera => {
            poly(vec![at(0.30, 0.30), at(0.36, 0.20), at(0.56, 0.20), at(0.62, 0.30)], false, plate);
            round(at(0.08, 0.30), at(0.92, 0.80), 0.08, fade(ink, 0.06));
            p.circle(at(0.5, 0.55), 0.18 * w, plate, s);
            p.circle_stroke(at(0.5, 0.55), 0.09 * w, thin);
            p.rect_filled(Rect::from_min_size(at(0.74, 0.37), vec2(0.09 * w, 0.05 * w)), 0.01 * w, fade(ink, 0.8));
        }
        Glyph::Card => {
            poly(vec![at(0.24, 0.08), at(0.62, 0.08), at(0.76, 0.22), at(0.76, 0.92), at(0.24, 0.92)], true, plate);
            for k in 0..4 {
                let x = 0.33 + 0.09 * k as f32;
                p.line_segment([at(x, 0.15), at(x, 0.30)], thin);
            }
            p.line_segment([at(0.34, 0.66), at(0.66, 0.66)], thin);
            p.line_segment([at(0.34, 0.74), at(0.56, 0.74)], thin);
        }
        Glyph::Backup => {
            let c = at(0.5, 0.52);
            let rad = 0.36 * w;
            let a0 = -0.6_f32;
            let a1 = a0 + 5.3;
            p.circle_filled(c, 0.28 * w, plate);
            p.add(Shape::line(arc(c, rad, rad, a0, a1, 48), s));
            // the arrowhead, pointing on round the circle
            let tip = c + vec2(a1.cos(), a1.sin()) * rad;
            let along = vec2(-a1.sin(), a1.cos());
            let out = vec2(a1.cos(), a1.sin());
            let back = tip - along * 0.10 * w;
            p.add(Shape::line(vec![back + out * 0.07 * w, tip, back - out * 0.07 * w], s));
            line(c, at(0.5, 0.32));
            let m = 0.8 + t * 0.4;
            p.line_segment([c, c + vec2(m.cos(), m.sin()) * 0.14 * w], s);
        }
        Glyph::Plug => {
            line(at(0.40, 0.16), at(0.40, 0.34));
            line(at(0.60, 0.16), at(0.60, 0.34));
            round(at(0.28, 0.34), at(0.72, 0.62), 0.06, plate);
            p.add(Shape::line(vec![at(0.5, 0.62), at(0.5, 0.72), at(0.44, 0.82), at(0.5, 0.94)], s));
            // a spark
            let k = 0.75 + 0.25 * (t * 3.0).sin();
            let sc = at(0.82, 0.22);
            let (a, b) = (0.10 * w * k, 0.03 * w);
            p.add(Shape::convex_polygon(
                vec![sc + vec2(0.0, -a), sc + vec2(b, -b), sc + vec2(a, 0.0), sc + vec2(b, b), sc + vec2(0.0, a), sc + vec2(-b, b), sc + vec2(-a, 0.0), sc + vec2(-b, -b)],
                fade(ink, 0.9),
                Stroke::NONE,
            ));
        }
        Glyph::Keys => {
            let font = egui::FontId::proportional(0.2 * w);
            for (i, k) in ["G", "D", "R", "\\"].into_iter().enumerate() {
                let (cx, cy) = (0.28 + 0.44 * (i % 2) as f32, 0.28 + 0.44 * (i / 2) as f32);
                let kr = Rect::from_center_size(at(cx, cy), vec2(0.36 * w, 0.36 * w));
                p.rect(kr, 0.07 * w, plate, s, egui::StrokeKind::Middle);
                p.line_segment([kr.left_bottom() + vec2(0.06 * w, -0.06 * w), kr.right_bottom() + vec2(-0.06 * w, -0.06 * w)], Stroke::new(thin.width, fade(ink, 0.35)));
                p.text(kr.center() - vec2(0.0, 0.02 * w), egui::Align2::CENTER_CENTER, k, font.clone(), ink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const ALL: [Glyph; 17] = [
        Glyph::Aperture,
        Glyph::Mac,
        Glyph::Shield,
        Glyph::Models,
        Glyph::Chat,
        Glyph::Lasso,
        Glyph::Scene,
        Glyph::Depth,
        Glyph::Catalog,
        Glyph::Presets,
        Glyph::Photos,
        Glyph::Lens,
        Glyph::Camera,
        Glyph::Card,
        Glyph::Backup,
        Glyph::Plug,
        Glyph::Keys,
    ];

    /// Every glyph paints something, and all of it inside its square, at every size the setup uses, still and moving.
    #[test]
    fn every_glyph_paints_inside_its_square() {
        let ctx = egui::Context::default();
        for size in [28.0, 36.0, 64.0] {
            for t in [0.0, 0.45, 2.7, 1.0e6] {
                for g in ALL {
                    let r = Rect::from_min_size(pos2(100.0, 100.0), vec2(size, size));
                    let mut out = ctx.run_ui(Default::default(), |ui| glyph(ui.painter(), g, r, Color32::WHITE, t));
                    out.textures_delta.clear();
                    let mut bounds = Rect::NOTHING;
                    let mut n = 0;
                    for c in &out.shapes {
                        let b = c.shape.visual_bounding_rect();
                        if b.is_positive() {
                            bounds = bounds.union(b);
                            n += 1;
                        }
                    }
                    assert!(n >= 2, "{g:?} at {size} pt, t {t}: only {n} shapes");
                    assert!(r.expand(2.0).contains_rect(bounds), "{g:?} at {size} pt, t {t}: {bounds:?} leaves {r:?}");
                }
            }
        }
    }
}
