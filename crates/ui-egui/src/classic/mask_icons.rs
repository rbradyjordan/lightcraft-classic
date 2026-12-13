//! LightCraft Classic: the glyphs of Lightroom Classic's Create New Mask menu, its mask rows, the Add / Subtract buttons
//! and the Select Objects modes. All of them are vector shapes painted here (no Adobe artwork is used or bundled), drawn
//! on a 16-unit square to read like Lightroom's: a selection is a grey shape inside "marching ants" (a dark line with
//! light dashes), a tool is a solid shape.

use egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

/// A glyph of the Masks panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, craft::ui::contract::MemoProps)]
pub enum MaskIcon {
    Subject,
    Sky,
    Background,
    People,
    Landscape,
    Objects,
    Brush,
    Linear,
    Radial,
    ColorRange,
    LuminanceRange,
    DepthRange,
    /// Select Text (LightCraft Classic's own).
    Text,
    /// Describe… (LightCraft Classic's own).
    Describe,
    /// A face part (Select People's parts).
    FacePart,
    /// The Add button: a frame with a plus in a circle.
    Add,
    /// The Subtract button: a frame with a minus in a circle.
    Subtract,
    /// The Intersect button: two overlapping circles.
    Intersect,
    /// Select Objects' brush mode: a brush with a dotted lasso.
    ObjectBrush,
    /// Select Objects' rectangle mode: a dotted box round a shape.
    ObjectRect,
}

/// The glyph of a Create New Mask kind (`maskNew:<kind>`), by the kind's name.
pub fn of_kind(kind: &str) -> MaskIcon {
    match kind {
        "subject" => MaskIcon::Subject,
        "sky" => MaskIcon::Sky,
        "background" => MaskIcon::Background,
        "people" => MaskIcon::People,
        "object" => MaskIcon::Objects,
        "brush" => MaskIcon::Brush,
        "linear" => MaskIcon::Linear,
        "radial" => MaskIcon::Radial,
        "colorRange" => MaskIcon::ColorRange,
        "luminanceRange" => MaskIcon::LuminanceRange,
        "depthRange" => MaskIcon::DepthRange,
        "text" => MaskIcon::Text,
        "prompt" => MaskIcon::Describe,
        k if k.starts_with("land:") || k == "landscape" => MaskIcon::Landscape,
        k if k.starts_with("part:") => MaskIcon::FacePart,
        _ => MaskIcon::Subject,
    }
}

/// [`MaskIcon`] as the glyph of a framework menu row or button.
#[derive(craft::ui::contract::MemoProps)]
pub struct Glyph(pub MaskIcon);

impl craft::ui::primitives::Glyph for Glyph {
    fn paint(&self, painter: &Painter, _: &craft::ui::style::UiTokens, rect: Rect, color: Color32, _: bool) {
        // Lightroom's menu glyphs are a little larger than the text they stand by
        let side = rect.width().min(rect.height()).max(16.0) + 2.0;
        paint(painter, Rect::from_center_size(rect.center(), vec2(side, side)), self.0, color);
    }
}

/// A 16-unit square laid over `rect` (centred, its shorter side).
#[derive(Clone, Copy)]
struct U {
    o: Pos2,
    s: f32,
}

impl U {
    fn new(rect: Rect) -> U {
        let side = rect.width().min(rect.height());
        U { o: rect.center() - vec2(side, side) / 2.0, s: side / 16.0 }
    }
    fn p(self, x: f32, y: f32) -> Pos2 {
        pos2(self.o.x + x * self.s, self.o.y + y * self.s)
    }
    fn l(self, v: f32) -> f32 {
        v * self.s
    }
    fn pts(self, xy: &[(f32, f32)]) -> Vec<Pos2> {
        xy.iter().map(|&(x, y)| self.p(x, y)).collect()
    }
}

/// A region of a selection's silhouette: filled, and outlined where no other region covers its outline.
enum Region {
    Circle(Pos2, f32),
    /// A convex polygon.
    Poly(Vec<Pos2>),
}

impl Region {
    fn grown(&self, by: f32) -> Region {
        match self {
            Region::Circle(c, r) => Region::Circle(*c, r + by),
            Region::Poly(v) => {
                let n = v.len();
                let out = (0..n)
                    .map(|i| {
                        let (a, b, c) = (v[(i + n - 1) % n], v[i], v[(i + 1) % n]);
                        let normal = |d: egui::Vec2| vec2(d.y, -d.x).normalized();
                        // (a clockwise-on-screen outline: the outward normal is to the left of each edge)
                        let m = (normal(b - a) + normal(c - b)).normalized();
                        let m = if m.x.is_finite() { m } else { egui::Vec2::ZERO };
                        let k = ((normal(b - a)).dot(m)).max(0.35);
                        b + m * (by / k)
                    })
                    .collect();
                Region::Poly(out)
            }
        }
    }
    fn contains(&self, q: Pos2) -> bool {
        match self {
            Region::Circle(c, r) => c.distance(q) < *r - 0.01,
            Region::Poly(v) => {
                let n = v.len();
                let mut sign = 0.0f32;
                for i in 0..n {
                    let (a, b) = (v[i], v[(i + 1) % n]);
                    let cross = (b - a).x * (q - a).y - (b - a).y * (q - a).x;
                    if cross.abs() < 1e-4 {
                        return false;
                    }
                    if sign == 0.0 {
                        sign = cross.signum();
                    } else if cross.signum() != sign {
                        return false;
                    }
                }
                true
            }
        }
    }
    fn outline(&self) -> Vec<Pos2> {
        match self {
            Region::Circle(c, r) => arc(*c, *r, 0.0, std::f32::consts::TAU, ((r * 3.0) as usize).clamp(16, 64)),
            Region::Poly(v) => {
                // corners plus points along each edge, so the parts under another region can be left out
                let mut out = Vec::new();
                let n = v.len();
                for i in 0..n {
                    let (a, b) = (v[i], v[(i + 1) % n]);
                    let steps = ((a.distance(b) / 0.8) as usize).max(1);
                    for k in 0..steps {
                        out.push(a + (b - a) * (k as f32 / steps as f32));
                    }
                }
                out.push(v[0]);
                out
            }
        }
    }
    fn fill(&self, p: &Painter, color: Color32) {
        match self {
            Region::Circle(c, r) => {
                p.circle_filled(*c, *r, color);
            }
            Region::Poly(v) => {
                p.add(Shape::convex_polygon(v.clone(), color, Stroke::NONE));
            }
        }
    }
}

fn arc(c: Pos2, r: f32, a0: f32, a1: f32, n: usize) -> Vec<Pos2> {
    (0..=n).map(|i| a0 + (a1 - a0) * i as f32 / n as f32).map(|a| c + vec2(a.cos(), a.sin()) * r).collect()
}

/// The marching ants along `path`: a dark line under light dashes.
fn ants(p: &Painter, u: U, path: &[Pos2], color: Color32) {
    if path.len() < 2 {
        return;
    }
    let w = u.l(0.95).max(0.8);
    p.add(Shape::line(path.to_vec(), Stroke::new(w, Color32::from_black_alpha(120))));
    p.extend(Shape::dashed_line(path, Stroke::new(w, color), u.l(1.5).max(1.2), u.l(1.2).max(1.0)));
}

/// A selection silhouette: `regions` filled, with marching ants `margin` units outside their union.
fn silhouette(p: &Painter, u: U, regions: &[Region], color: Color32, margin: f32) {
    let fill = color.gamma_multiply(0.82);
    for r in regions {
        r.fill(p, fill);
    }
    let grown: Vec<Region> = regions.iter().map(|r| r.grown(u.l(margin))).collect();
    for (i, g) in grown.iter().enumerate() {
        let mut run: Vec<Pos2> = Vec::new();
        for q in g.outline() {
            let covered = grown.iter().enumerate().any(|(j, o)| j != i && o.contains(q));
            if covered {
                if run.len() > 1 {
                    ants(p, u, &run, color);
                }
                run.clear();
            } else {
                run.push(q);
            }
        }
        if run.len() > 1 {
            ants(p, u, &run, color);
        }
    }
}

/// A person's head and shoulders, `k` the size (1 = the Subject glyph), `at` the head's centre.
fn bust(u: U, at: (f32, f32), k: f32, base: f32) -> [Region; 2] {
    let (hx, hy) = at;
    let head = Region::Circle(u.p(hx, hy), u.l(2.5 * k));
    let (cx, rx, ry) = (hx, 5.0 * k, (base - (hy + 3.0 * k)).max(1.0));
    let n = 14;
    let mut v: Vec<Pos2> = (0..=n)
        .map(|i| std::f32::consts::PI + std::f32::consts::PI * i as f32 / n as f32)
        .map(|a| u.p(cx + rx * a.cos(), base + ry * a.sin()))
        .collect();
    v.dedup();
    [head, Region::Poly(v)]
}

/// A colour gradient over a quad (top-left, top-right, bottom-right, bottom-left), `top` → `bottom`.
fn gradient_quad(p: &Painter, q: [Pos2; 4], top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(q[0], top);
    m.colored_vertex(q[1], top);
    m.colored_vertex(q[2], bottom);
    m.colored_vertex(q[3], bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// A disc shaded from `centre` (its middle) to `rim`.
fn radial_disc(p: &Painter, c: Pos2, r: f32, centre: Color32, rim: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(c, centre);
    let n = 32;
    for i in 0..=n {
        let a = std::f32::consts::TAU * i as f32 / n as f32;
        m.colored_vertex(c + vec2(a.cos(), a.sin()) * r, rim);
    }
    for i in 1..=n as u32 {
        m.add_triangle(0, i, i + 1);
    }
    p.add(Shape::mesh(m));
}

/// Lightroom's eyedropper, its tip at `tip`, slanting up to the right.
fn dropper(p: &Painter, u: U, tip: (f32, f32), color: Color32) {
    let dir = vec2(1.0, -1.0).normalized();
    let t = u.p(tip.0, tip.1);
    let (a, b) = (t + dir * u.l(1.4), t + dir * u.l(8.6));
    let outline = Stroke::new(u.l(3.4), Color32::from_black_alpha(110));
    p.line_segment([t + dir * u.l(0.6), b], outline);
    // the glass tube, its tip and the bulb
    p.line_segment([a, b], Stroke::new(u.l(2.2), color));
    p.line_segment([t, a], Stroke::new(u.l(1.0), color));
    let side = vec2(-dir.y, dir.x);
    p.line_segment([b - side * u.l(2.2), b + side * u.l(2.2)], Stroke::new(u.l(1.4), color));
    let bulb = b + dir * u.l(2.1);
    p.circle_filled(bulb, u.l(1.9), Color32::from_black_alpha(110));
    p.circle_filled(bulb, u.l(1.5), color);
}

/// Paints `icon` into `rect` in `color`.
pub fn paint(p: &Painter, rect: Rect, icon: MaskIcon, color: Color32) {
    let u = U::new(rect);
    let fill = color.gamma_multiply(0.82);
    let dark = Color32::from_black_alpha(150);
    match icon {
        MaskIcon::Subject => silhouette(p, u, &bust(u, (8.0, 5.3), 1.0, 13.5), color, 1.3),
        MaskIcon::People => {
            let back = bust(u, (10.6, 4.9), 0.86, 13.5);
            let front = bust(u, (6.2, 6.2), 0.9, 13.5);
            for r in &back {
                r.fill(p, fill);
            }
            // the front person stands out from the one behind by a dark edge
            for r in &front {
                r.grown(u.l(0.7)).fill(p, dark);
            }
            let [h0, s0] = back;
            let [h1, s1] = front;
            silhouette(p, u, &[h1, s1, h0, s0], color, 1.3);
        }
        MaskIcon::Sky => {
            // the frame of sky, a mountain cut out of its foot and the sun
            let left = Region::Poly(u.pts(&[(2.0, 3.0), (5.8, 3.0), (5.8, 9.0), (2.0, 13.0)]));
            let right = Region::Poly(u.pts(&[(5.8, 3.0), (14.0, 3.0), (14.0, 13.0), (9.6, 13.0), (5.8, 9.0)]));
            left.fill(p, fill);
            right.fill(p, fill);
            p.circle_filled(u.p(11.0, 6.0), u.l(1.6), dark);
            p.circle_filled(u.p(11.0, 6.0), u.l(0.9), color);
            let path = u.pts(&[(1.0, 2.0), (15.0, 2.0), (15.0, 14.0), (9.2, 14.0), (5.8, 10.4), (2.4, 14.0), (1.0, 14.0), (1.0, 2.0)]);
            ants(p, u, &path, color);
        }
        MaskIcon::Background => {
            Region::Poly(u.pts(&[(2.0, 3.0), (14.0, 3.0), (14.0, 13.0), (2.0, 13.0)])).fill(p, fill);
            // the subject left out: dark, with its own ants
            let [head, body] = bust(u, (8.0, 7.0), 0.72, 13.0);
            head.fill(p, dark);
            body.fill(p, dark);
            let frame = u.pts(&[(1.0, 2.0), (15.0, 2.0), (15.0, 14.0), (1.0, 14.0), (1.0, 2.0)]);
            ants(p, u, &frame, color);
            let mut person = arc(u.p(8.0, 7.0), u.l(2.5 * 0.72), std::f32::consts::PI * 0.62, std::f32::consts::PI * 2.38, 20);
            person.insert(0, u.p(4.4, 13.0));
            person.push(u.p(11.6, 13.0));
            ants(p, u, &person, color);
        }
        MaskIcon::Landscape => {
            // a leafy crown (three lobes, so it reads as a tree and not a head), its thin trunk, the hill
            let lobes = [
                Region::Circle(u.p(5.4, 6.2), u.l(2.0)),
                Region::Circle(u.p(9.0, 6.0), u.l(2.1)),
                Region::Circle(u.p(7.2, 3.9), u.l(2.3)),
            ];
            let trunk = Region::Poly(u.pts(&[(6.8, 7.0), (7.6, 7.0), (7.6, 11.2), (6.8, 11.2)]));
            let hill = Region::Poly(u.pts(&[(1.4, 13.8), (4.0, 11.4), (8.0, 10.6), (12.0, 11.2), (14.6, 13.8)]));
            let [a, b, c] = lobes;
            silhouette(p, u, &[a, b, c, trunk, hill], color, 1.3);
        }
        MaskIcon::Objects => {
            let frame = u.pts(&[(1.5, 1.5), (12.5, 1.5), (12.5, 12.5), (1.5, 12.5), (1.5, 1.5)]);
            ants(p, u, &frame, color);
            p.rect_filled(Rect::from_min_max(u.p(4.2, 4.2), u.p(10.0, 10.0)), 0.0, fill);
            cursor(p, u, (9.0, 9.0), color);
        }
        MaskIcon::Brush => {
            // the handle, thin at its end, the ferrule and the tip
            p.add(Shape::convex_polygon(u.pts(&[(14.9, 1.0), (15.4, 1.6), (8.9, 9.2), (7.7, 8.2)]), color, Stroke::NONE));
            p.add(Shape::convex_polygon(
                u.pts(&[(7.0, 7.7), (9.5, 10.0), (8.4, 12.2), (6.0, 13.9), (3.6, 14.7), (1.2, 14.8), (2.5, 13.2), (3.5, 10.9), (5.0, 8.7)]),
                color,
                Stroke::NONE,
            ));
        }
        MaskIcon::Linear => {
            let r = Rect::from_min_max(u.p(2.0, 2.0), u.p(14.0, 14.0));
            gradient_quad(p, [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()], Color32::from_gray(0x2c), color.gamma_multiply(0.85));
            p.rect_stroke(r, 0.0, Stroke::new(u.l(1.2), color), egui::StrokeKind::Inside);
        }
        MaskIcon::Radial => {
            let c = u.p(8.0, 8.0);
            radial_disc(p, c, u.l(6.0), color, Color32::from_gray(0x30));
            p.circle_stroke(c, u.l(6.4), Stroke::new(u.l(1.2), color));
        }
        MaskIcon::ColorRange => {
            // a colour wheel in three greys, then the dropper over it
            let c = u.p(6.6, 9.4);
            let r = u.l(5.4);
            for (k, shade) in [(0, 1.0f32), (1, 0.62), (2, 0.4)] {
                let a0 = std::f32::consts::TAU * k as f32 / 3.0 - 0.4;
                let mut m = Mesh::default();
                let col = color.gamma_multiply(shade);
                m.colored_vertex(c, col);
                let n = 12;
                for i in 0..=n {
                    let a = a0 + std::f32::consts::TAU / 3.0 * i as f32 / n as f32;
                    m.colored_vertex(c + vec2(a.cos(), a.sin()) * r, col);
                }
                for i in 1..=n as u32 {
                    m.add_triangle(0, i, i + 1);
                }
                p.add(Shape::mesh(m));
            }
            p.circle_stroke(c, r, Stroke::new(u.l(1.0), color));
            dropper(p, u, (7.0, 9.0), color);
        }
        MaskIcon::LuminanceRange => {
            // the sun, its rays, and the dropper
            let c = u.p(6.0, 10.0);
            p.circle_filled(c, u.l(2.4), fill);
            for k in 0..8 {
                let a = std::f32::consts::TAU * k as f32 / 8.0 + 0.2;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([c + d * u.l(3.6), c + d * u.l(5.4)], Stroke::new(u.l(1.2), color));
            }
            dropper(p, u, (7.2, 8.8), color);
        }
        MaskIcon::DepthRange => {
            // a floor in perspective and the dropper
            let st = Stroke::new(u.l(0.9), color);
            let (bl, br, tr, tl) = (u.p(1.0, 15.0), u.p(11.0, 15.0), u.p(9.0, 9.5), u.p(3.4, 9.5));
            p.add(Shape::closed_line(vec![bl, br, tr, tl], st));
            for k in 1..3 {
                let t = k as f32 / 3.0;
                p.line_segment([bl.lerp(br, t), tl.lerp(tr, t)], st);
                let y = 9.5 + 5.5 * (t * t);
                p.line_segment([u.p(3.4 - 2.4 * (y - 9.5) / 5.5, y), u.p(9.0 + 2.0 * (y - 9.5) / 5.5, y)], st);
            }
            dropper(p, u, (7.6, 9.4), color);
        }
        MaskIcon::Text => {
            let frame = u.pts(&[(1.5, 1.5), (14.5, 1.5), (14.5, 14.5), (1.5, 14.5), (1.5, 1.5)]);
            ants(p, u, &frame, color);
            let st = Stroke::new(u.l(1.8), fill);
            p.line_segment([u.p(4.6, 4.8), u.p(11.4, 4.8)], st);
            p.line_segment([u.p(8.0, 4.8), u.p(8.0, 11.8)], st);
        }
        MaskIcon::Describe => {
            let frame = u.pts(&[(1.5, 1.5), (14.5, 1.5), (14.5, 14.5), (1.5, 14.5), (1.5, 1.5)]);
            ants(p, u, &frame, color);
            let st = Stroke::new(u.l(1.3), fill);
            for (y, x1) in [(6.0, 9.0), (8.8, 11.6), (11.6, 8.0)] {
                p.line_segment([u.p(4.2, y), u.p(x1, y)], st);
            }
            sparkle(p, u.p(11.6, 5.0), u.l(2.4), color);
        }
        MaskIcon::FacePart => {
            // a face's oval, its eyes and mouth, inside ants
            let face = Region::Poly(arc(u.p(8.0, 8.4), u.l(5.0), 0.0, std::f32::consts::TAU, 24).into_iter().map(|q| pos2(q.x, u.p(0.0, 8.4).y + (q.y - u.p(0.0, 8.4).y) * 1.12)).collect());
            silhouette(p, u, &[face], color, 1.2);
            for x in [6.0, 10.0] {
                p.circle_filled(u.p(x, 7.4), u.l(0.9), dark);
            }
            p.line_segment([u.p(6.2, 11.0), u.p(9.8, 11.0)], Stroke::new(u.l(1.0), dark));
        }
        MaskIcon::Add | MaskIcon::Subtract => {
            // a frame, and the round sign over its corner
            let st = Stroke::new(u.l(1.1), color);
            p.add(Shape::line(u.pts(&[(8.0, 10.2), (1.8, 10.2), (1.8, 1.8), (10.2, 1.8), (10.2, 7.6)]), st));
            let c = u.p(10.6, 10.6);
            p.circle_stroke(c, u.l(4.0), st);
            p.line_segment([c - vec2(u.l(2.2), 0.0), c + vec2(u.l(2.2), 0.0)], st);
            if icon == MaskIcon::Add {
                p.line_segment([c - vec2(0.0, u.l(2.2)), c + vec2(0.0, u.l(2.2))], st);
            }
        }
        MaskIcon::Intersect => {
            let st = Stroke::new(u.l(1.1), color);
            p.circle_stroke(u.p(6.0, 8.0), u.l(4.6), st);
            p.circle_stroke(u.p(10.0, 8.0), u.l(4.6), st);
        }
        MaskIcon::ObjectBrush => {
            // the dotted lasso the brush draws, and the brush
            let lasso = arc(u.p(6.0, 9.0), u.l(4.6), std::f32::consts::PI * 0.35, std::f32::consts::PI * 1.75, 18);
            ants(p, u, &lasso, color);
            p.add(Shape::convex_polygon(u.pts(&[(14.9, 1.4), (15.4, 2.0), (10.4, 8.1), (9.4, 7.3)]), color, Stroke::NONE));
            p.add(Shape::convex_polygon(u.pts(&[(8.9, 6.9), (10.9, 8.7), (9.8, 10.6), (7.6, 11.9), (6.0, 12.1), (7.0, 10.4), (7.6, 8.4)]), color, Stroke::NONE));
        }
        MaskIcon::ObjectRect => {
            let frame = u.pts(&[(1.5, 2.0), (14.5, 2.0), (14.5, 14.0), (1.5, 14.0), (1.5, 2.0)]);
            ants(p, u, &frame, color);
            p.add(Shape::convex_polygon(u.pts(&[(5.4, 5.0), (10.6, 5.0), (11.8, 11.2), (4.2, 11.2)]), fill, Stroke::NONE));
        }
    }
}

/// The arrow pointer of Select Objects, its tip at `tip`.
fn cursor(p: &Painter, u: U, tip: (f32, f32), color: Color32) {
    let (x, y) = tip;
    let a = u.pts(&[(x, y), (x + 6.2, y + 2.6), (x + 3.3, y + 3.3)]);
    let b = u.pts(&[(x, y), (x + 3.3, y + 3.3), (x + 2.6, y + 6.2)]);
    let outline = u.pts(&[(x, y), (x + 6.2, y + 2.6), (x + 3.3, y + 3.3), (x + 2.6, y + 6.2)]);
    p.add(Shape::closed_line(outline, Stroke::new(u.l(1.6), Color32::from_black_alpha(140))));
    p.add(Shape::convex_polygon(a, color, Stroke::NONE));
    p.add(Shape::convex_polygon(b, color, Stroke::NONE));
}

/// A four-pointed sparkle at `c`, `r` from its middle to a point.
fn sparkle(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let w = r * 0.28;
    for d in [vec2(1.0, 0.0), vec2(0.0, 1.0)] {
        let side = vec2(-d.y, d.x);
        p.add(Shape::convex_polygon(vec![c - d * r, c - side * w, c + d * r, c + side * w], color, Stroke::NONE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_create_new_mask_kind_has_its_glyph() {
        for (kind, icon) in [
            ("subject", MaskIcon::Subject),
            ("sky", MaskIcon::Sky),
            ("background", MaskIcon::Background),
            ("people", MaskIcon::People),
            ("land:water", MaskIcon::Landscape),
            ("object", MaskIcon::Objects),
            ("brush", MaskIcon::Brush),
            ("linear", MaskIcon::Linear),
            ("radial", MaskIcon::Radial),
            ("colorRange", MaskIcon::ColorRange),
            ("luminanceRange", MaskIcon::LuminanceRange),
            ("depthRange", MaskIcon::DepthRange),
            ("text", MaskIcon::Text),
            ("prompt", MaskIcon::Describe),
            ("part:teeth", MaskIcon::FacePart),
        ] {
            assert_eq!(of_kind(kind), icon, "{kind}");
        }
    }

    #[test]
    fn a_grown_region_holds_the_region() {
        let u = U::new(Rect::from_min_size(Pos2::ZERO, vec2(16.0, 16.0)));
        let [head, body] = bust(u, (8.0, 5.3), 1.0, 13.5);
        for r in [&head, &body] {
            let g = r.grown(1.0);
            for q in r.outline() {
                assert!(g.contains(q), "{q:?}");
            }
        }
    }
}
