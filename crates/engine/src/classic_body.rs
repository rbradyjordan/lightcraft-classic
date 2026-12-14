//! LightCraft Classic: Body Skin and Clothes, the two People parts Lightroom offers that are not on the face.
//!
//! The helper's `body` mode (`packaging/macos/vision/lcc-vision.swift`) gives four planes in one run: the face skin,
//! the face outlines (with the eyes, brows, mouth and teeth inside them), the hair, and Vision's person segmentation.
//! The rest is worked out here, over a person's own coverage ([`crate::classic_people`]):
//!
//! - **Body Skin**: the person where the picture has the colour of their own face skin, outside the face, the hair and
//!   the head round the face ([`head_zone`]: what is skin-coloured there is an ear or hair, not the body).
//! - **Clothes**: the rest of the person: not skin, not the face, not the hair. Hair is the helper's where it is sure of
//!   it (its weaker part lies on the shoulders, which are clothes) and all of the head round the face.
//!
//! So the two never overlap and stay inside the person, off the face.
//!
//! In shadow the skin test follows the face skin's shadow fixes ([`Gate::SHADOW`]): a dark pixel's colour is noisy, so
//! its colour may drift further from the lit skin's the darker it is, and the darkness cut is lower than the lit test's.
//! It stays above the face's (a fifth of the lit skin, not a twelfth): on the body, unlike inside the face outline, the
//! dark next to skin is usually black clothes lit by the same warm light, which has the skin's colour. A person seen
//! from behind, with no face of their own, takes the skin tone of the other faces of the photo, else a broad tone.

use rayon::prelude::*;

/// The helper's `body` planes, each `side × side` over the picture stretched to a square, 0..1.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BodyPlanes {
    pub side: usize,
    pub face_skin: Vec<f32>,
    /// the face outlines, the eyes, brows, mouth and teeth inside them
    pub face: Vec<f32>,
    pub hair: Vec<f32>,
    /// Vision's person segmentation
    pub person: Vec<f32>,
}

impl BodyPlanes {
    /// The helper's answer: four `side × side` planes one after the other.
    pub(crate) fn parse(b: &[u8], side: usize) -> Option<BodyPlanes> {
        let n = side * side;
        if n == 0 || b.len() != 4 * n {
            return None;
        }
        let plane = |k: usize| b[k * n..(k + 1) * n].iter().map(|&v| f32::from(v) / 255.0).collect::<Vec<f32>>();
        Some(BodyPlanes { side, face_skin: plane(0), face: plane(1), hair: plane(2), person: plane(3) })
    }
}

/// How like skin a pixel must be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Gate {
    /// how far (in r/(r+g+b), g/(r+g+b)) a pixel's colour may be from the skin tone's and still be skin, before the
    /// tone's own spread is allowed for
    pub tol: f32,
    /// what the darkness of a pixel adds to that: `shade / (r + g + b + 1)` (a dark pixel's colour is noisy)
    pub shade: f32,
    /// a pixel under `dark_lo` of the lit skin's brightness is too dark to be skin; it is surely skin from
    /// `dark_lo + dark_span` of it on
    pub dark_lo: f32,
    pub dark_span: f32,
}

impl Gate {
    /// The body's test in shadow: more colour drift in the dark, under a fifth of the lit skin too dark. (Measured on
    /// 18 portraits against the face skin's own `1.5 / 0.08 / 0.12`, which put a quarter of the black clothes in Body
    /// Skin, and the strict test below; see the Body Skin / Clothes notes in `lightcraft-work/mask-tests`.)
    pub const SHADOW: Gate = Gate { tol: 0.035, shade: 1.0, dark_lo: 0.2, dark_span: 0.15 };
    /// The face skin's test before the shadow fixes (lit skin only): kept to measure the shadow test against.
    #[cfg(test)]
    pub const STRICT: Gate = Gate { tol: 0.035, shade: 0.0, dark_lo: 0.3, dark_span: 0.25 };
}

/// A person's skin tone: its colour (r and g of r+g+b), brightness (0..255) and how much its colour varies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SkinTone {
    pub r: f32,
    pub g: f32,
    pub lum: f32,
    pub spread: f32,
    /// not their own: the broad tone [`SkinTone::broad`]
    pub broad: bool,
}

/// Fewer sure face-skin cells than this and a face's tone is not trusted.
const TONE_MIN: usize = 48;

fn lum(p: [f32; 3]) -> f32 {
    0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]
}

fn chroma(p: [f32; 3]) -> (f32, f32) {
    let s = p[0] + p[1] + p[2] + 1.0;
    (p[0] / s, p[1] / s)
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, f32::total_cmp).1
}

impl SkinTone {
    /// The tone of the face skin that `person` (0..1 per cell) holds: from the cells surely face skin and surely theirs.
    /// `None` when they have too little face skin to tell (seen from behind, the face too small).
    pub(crate) fn of(grid: &[[f32; 3]], face_skin: &[f32], person: &[f32]) -> Option<SkinTone> {
        let cells: Vec<[f32; 3]> =
            grid.iter().zip(face_skin).zip(person).filter(|((_, f), p)| **f >= 0.6 && **p >= 0.5).map(|((c, _), _)| *c).collect();
        if cells.len() < TONE_MIN {
            return None;
        }
        let (rs, gs): (Vec<f32>, Vec<f32>) = cells.iter().map(|c| chroma(*c)).unzip();
        let (r, g) = (median(rs), median(gs));
        let spread = median(cells.iter().map(|c| chroma(*c)).map(|(cr, cg)| (cr - r).hypot(cg - g)).collect());
        Some(SkinTone { r, g, lum: median(cells.iter().map(|c| lum(*c)).collect()), spread, broad: false })
    }

    /// Skin of no one face, for a person whose face isn't seen: a broad warm tone, as bright as the person's middle.
    pub(crate) fn broad(grid: &[[f32; 3]], person: &[f32]) -> SkinTone {
        let l = median(grid.iter().zip(person).filter(|(_, p)| **p >= 0.5).map(|(c, _)| lum(*c)).collect());
        SkinTone { r: 0.44, g: 0.31, lum: l.max(24.0), spread: 0.03, broad: true }
    }

    /// How like this skin a pixel is, 0..1.
    pub(crate) fn like(&self, p: [f32; 3], gate: Gate) -> f32 {
        let s = p[0] + p[1] + p[2] + 1.0;
        let (cr, cg) = chroma(p);
        let dc = (cr - self.r).hypot(cg - self.g);
        let tol = gate.tol.max(1.5 * self.spread) + gate.shade / s;
        let colour = 1.0 - ((dc - tol) / tol).clamp(0.0, 1.0);
        let dark = ((lum(p) - self.lum * gate.dark_lo) / (self.lum * gate.dark_span + 1.0)).clamp(0.0, 1.0);
        colour * dark * if self.broad { 0.85 } else { 1.0 }
    }
}

/// `rgb` (`width × height`, 8-bit) on the `side × side` grid of the planes (the picture stretched to a square), each
/// cell the average of the 3 × 3 cells around it (a dark pixel's colour is noisy).
pub(crate) fn grid_rgb(rgb: &[u8], width: usize, height: usize, side: usize) -> Vec<[f32; 3]> {
    if width == 0 || height == 0 || rgb.len() != width * height * 3 || side == 0 {
        return vec![[0.0; 3]; side * side];
    }
    let mut g = vec![[0.0f32; 3]; side * side];
    g.par_chunks_mut(side).enumerate().for_each(|(y, row)| {
        let py = (((y as f32 + 0.5) / side as f32 * height as f32) as usize).min(height - 1);
        for (x, c) in row.iter_mut().enumerate() {
            let px = (((x as f32 + 0.5) / side as f32 * width as f32) as usize).min(width - 1);
            let q = (py * width + px) * 3;
            *c = [f32::from(rgb[q]), f32::from(rgb[q + 1]), f32::from(rgb[q + 2])];
        }
    });
    // 3 × 3 box, rows then columns
    let mut t = g.clone();
    t.par_chunks_mut(side).enumerate().for_each(|(y, row)| {
        for (x, c) in row.iter_mut().enumerate() {
            let (a, b) = (x.saturating_sub(1), (x + 1).min(side - 1));
            let n = (b - a + 1) as f32;
            *c = [0, 1, 2].map(|k| (a..=b).map(|xx| g[y * side + xx][k]).sum::<f32>() / n);
        }
    });
    g.par_chunks_mut(side).enumerate().for_each(|(y, row)| {
        let (a, b) = (y.saturating_sub(1), (y + 1).min(side - 1));
        let n = (b - a + 1) as f32;
        for (x, c) in row.iter_mut().enumerate() {
            *c = [0, 1, 2].map(|k| (a..=b).map(|yy| t[yy * side + x][k]).sum::<f32>() / n);
        }
    });
    g
}

/// The head round each face of `face` (`side × side`): a rounded box from a face-height above the face down to just
/// above its chin, half a face-width to either side, 1 inside, fading to 0 over its outer fifth (a hard box left
/// straight cuts in Clothes at the shoulders).
pub(crate) fn head_zone(face: &[f32], side: usize) -> Vec<f32> {
    let mut zone = vec![0.0f32; face.len()];
    if face.len() != side * side {
        return zone;
    }
    let mut seen = vec![false; face.len()];
    let mut stack = Vec::new();
    for start in 0..face.len() {
        if seen[start] || face[start] < 0.5 {
            continue;
        }
        // one face: its bounding box
        let (mut x0, mut y0, mut x1, mut y1, mut cells) = (side, side, 0, 0, 0usize);
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % side, i / side);
            (x0, y0, x1, y1, cells) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1), cells + 1);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < side && ny < side {
                    let j = ny * side + nx;
                    if !seen[j] && face[j] >= 0.5 {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        // (a speck is not a face)
        if cells < 64 {
            continue;
        }
        let (fw, fh) = ((x1 - x0) as f32, (y1 - y0) as f32);
        let (top, bottom) = (y0 as f32 - fh, y1 as f32 - fh * 0.1);
        let (cx, cy, ax, ay) = ((x0 + x1) as f32 / 2.0, (top + bottom) / 2.0, fw, (bottom - top) / 2.0);
        let (zx0, zx1) = ((cx - ax).max(0.0) as usize, ((cx + ax).ceil() as usize).min(side));
        let (zy0, zy1) = ((cy - ay).max(0.0) as usize, ((cy + ay).ceil().max(0.0) as usize).min(side));
        for y in zy0..zy1 {
            for x in zx0..zx1 {
                // a superellipse (power 3): squarer than an ellipse, so the hair beside the jaw stays in
                let (dx, dy) = (((x as f32 + 0.5 - cx) / ax).abs(), ((y as f32 + 0.5 - cy) / ay).abs());
                let d = (dx.powi(3) + dy.powi(3)).cbrt();
                let v = ((1.0 - d) / 0.2).clamp(0.0, 1.0);
                let z = &mut zone[y * side + x];
                *z = z.max(v);
            }
        }
    }
    zone
}

/// Body Skin and Clothes of `person` (0..1 per cell; one person's coverage, or everyone's), each cell's skin tone the
/// one `tone_at` gives for it: `(body skin, clothes)`.
pub(crate) fn split_body(
    grid: &[[f32; 3]],
    planes: &BodyPlanes,
    person: &[f32],
    tone_at: &(dyn Fn(usize) -> SkinTone + Sync),
    gate: Gate,
) -> (Vec<f32>, Vec<f32>) {
    let n = planes.side * planes.side;
    let mut body = vec![0.0f32; n];
    let mut clothes = vec![0.0f32; n];
    if grid.len() != n || person.len() != n {
        return (body, clothes);
    }
    let head = head_zone(&planes.face, planes.side);
    body.par_iter_mut().zip(clothes.par_iter_mut()).enumerate().for_each(|(i, (b, c))| {
        let p = person[i];
        if p <= 0.0 {
            return;
        }
        let skin = tone_at(i).like(grid[i], gate);
        // Body Skin: never on the face, the hair or the head round the face
        *b = p * (1.0 - planes.face[i].max(planes.hair[i]).max(head[i])) * skin;
        // Clothes: not where the hair is sure (its faint edge spreads over the shoulders), nor in the head round the
        // face (the rest of the hair)
        let hair = ((planes.hair[i] - 0.6) / 0.3).clamp(0.0, 1.0).max(head[i]);
        *c = p * (1.0 - planes.face[i].max(hair)) * (1.0 - skin);
    });
    (body, clothes)
}

/// The tone of every face of the photo together (on a person, else anywhere): `None` without a face.
pub(crate) fn everyone_tone(grid: &[[f32; 3]], planes: &BodyPlanes) -> Option<SkinTone> {
    SkinTone::of(grid, &planes.face_skin, &planes.person).or_else(|| SkinTone::of(grid, &planes.face_skin, &vec![1.0; planes.face_skin.len()]))
}

/// The skin tone of `person` (their coverage): their own face's, else `everyone`'s, else the broad one.
pub(crate) fn tone_for(grid: &[[f32; 3]], planes: &BodyPlanes, person: &[f32], everyone: Option<SkinTone>) -> SkinTone {
    SkinTone::of(grid, &planes.face_skin, person).or(everyone).unwrap_or_else(|| SkinTone::broad(grid, person))
}

/// The skin tones of `people` (each one's coverage), [`tone_for`] each.
#[cfg(test)]
pub(crate) fn tones(grid: &[[f32; 3]], planes: &BodyPlanes, people: &[&[f32]]) -> Vec<SkinTone> {
    let everyone = everyone_tone(grid, planes);
    people.iter().map(|p| tone_for(grid, planes, p, everyone)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: usize = 64;
    /// Where the side light's shadow starts: right of the face.
    const SHADED: usize = 42;

    /// A picture of one person on the planes' grid: a face (rows 4..16), hair above it (rows 0..4), a neck and two arms
    /// of skin `skin`, a shirt of `shirt`, background `bg`; `shade` darkens the right of the face (a side light).
    struct Scene {
        rgb: Vec<u8>,
        planes: BodyPlanes,
        /// the cells that are body skin, and those that are clothes
        skin: Vec<bool>,
        cloth: Vec<bool>,
    }

    fn scene(skin: [u8; 3], shirt: [u8; 3], bg: [u8; 3], shade: f32) -> Scene {
        let n = S * S;
        let (mut rgb, mut fs, mut face, mut hair, mut person) = (vec![0u8; n * 3], vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
        let (mut is_skin, mut is_cloth) = (vec![false; n], vec![false; n]);
        for y in 0..S {
            for x in 0..S {
                let i = y * S + x;
                let head = (24..40).contains(&x) && y < 16;
                let neck = (28..36).contains(&x) && (16..22).contains(&y);
                let torso = (18..46).contains(&x) && y >= 22;
                let arm = ((8..18).contains(&x) || (46..56).contains(&x)) && y >= 24;
                let c = if head && y < 4 {
                    hair[i] = 1.0;
                    [40, 30, 25]
                } else if head {
                    face[i] = 1.0;
                    fs[i] = 1.0;
                    skin
                } else if neck || arm {
                    is_skin[i] = true;
                    skin
                } else if torso {
                    is_cloth[i] = true;
                    shirt
                } else {
                    bg
                };
                if head || neck || torso || arm {
                    person[i] = 1.0;
                }
                let k = if x >= SHADED { shade } else { 1.0 };
                for (j, v) in c.iter().enumerate() {
                    rgb[i * 3 + j] = (f32::from(*v) * k).round() as u8;
                }
            }
        }
        Scene { rgb, planes: BodyPlanes { side: S, face_skin: fs, face, hair, person }, skin: is_skin, cloth: is_cloth }
    }

    fn mean(v: &[f32], m: &[bool]) -> f32 {
        let (s, k) = v.iter().zip(m).filter(|(_, m)| **m).fold((0.0, 0), |(s, k), (v, _)| (s + v, k + 1));
        s / k.max(1) as f32
    }

    fn run(s: &Scene, gate: Gate) -> (Vec<f32>, Vec<f32>) {
        let grid = grid_rgb(&s.rgb, S, S, S);
        let tone = tones(&grid, &s.planes, &[&s.planes.person])[0];
        split_body(&grid, &s.planes, &s.planes.person, &|_| tone, gate)
    }

    #[test]
    fn the_planes_come_back_whole() {
        let mut b = vec![0u8; 4 * 4];
        b[4] = 255;
        b[12..16].fill(128);
        let p = BodyPlanes::parse(&b, 2).unwrap();
        assert_eq!((p.face_skin[0], p.face[0], p.hair[0]), (0.0, 1.0, 0.0));
        assert!((p.person[3] - 128.0 / 255.0).abs() < 1e-6);
        // a short answer is no answer
        assert!(BodyPlanes::parse(&b[..15], 2).is_none());
        assert!(BodyPlanes::parse(&[], 0).is_none());
    }

    #[test]
    fn skin_is_told_from_clothes_by_the_face_s_colour() {
        let s = scene([200, 150, 120], [40, 60, 140], [90, 110, 90], 1.0);
        let (body, clothes) = run(&s, Gate::SHADOW);
        assert!(mean(&body, &s.skin) > 0.9, "the neck and arms: {}", mean(&body, &s.skin));
        assert!(mean(&body, &s.cloth) < 0.05, "the shirt is not skin: {}", mean(&body, &s.cloth));
        assert!(mean(&clothes, &s.cloth) > 0.9, "the shirt: {}", mean(&clothes, &s.cloth));
        assert!(mean(&clothes, &s.skin) < 0.1, "the arms are not clothes: {}", mean(&clothes, &s.skin));
        // neither is on the face, the hair or the background
        let other: Vec<bool> = (0..S * S).map(|i| !s.skin[i] && !s.cloth[i]).collect();
        assert!(mean(&body, &other) < 0.02 && mean(&clothes, &other) < 0.02, "{} {}", mean(&body, &other), mean(&clothes, &other));
    }

    #[test]
    fn body_skin_and_clothes_stay_in_the_person_off_the_face_and_never_overlap() {
        let s = scene([180, 130, 100], [150, 120, 100], [20, 20, 20], 0.5);
        let (body, clothes) = run(&s, Gate::SHADOW);
        let p = &s.planes;
        for i in 0..S * S {
            assert!(body[i] + clothes[i] <= p.person[i] + 1e-4, "cell {i}");
            assert!(p.face[i] < 1.0 || (body[i] == 0.0 && clothes[i] == 0.0), "cell {i} is face");
            assert!(p.hair[i] < 1.0 || (body[i] == 0.0 && clothes[i] == 0.0), "cell {i} is hair");
        }
    }

    #[test]
    fn the_hair_round_the_face_is_not_clothes_and_the_ears_are_not_body_skin() {
        // beside the face, in the head: a dark lock of hair the helper missed (left) and a skin-coloured ear (right)
        let mut s = scene([200, 150, 120], [40, 60, 140], [90, 110, 90], 1.0);
        let (lock, ear) = (8 * S + 21, 8 * S + 42);
        for (i, c) in [(lock, [45u8, 35, 30]), (ear, [200, 150, 120])] {
            s.planes.person[i] = 1.0;
            s.rgb[i * 3..i * 3 + 3].copy_from_slice(&c);
        }
        let (body, clothes) = run(&s, Gate::SHADOW);
        assert!(clothes[lock] < 0.01 && body[lock] < 0.01, "the lock: {} {}", clothes[lock], body[lock]);
        assert!(body[ear] < 0.01, "the ear: {}", body[ear]);
        // the zone is the head's: from a face-height over the face to above its chin, half a face-width each side,
        // fading at its edge
        let zone = head_zone(&s.planes.face, S);
        assert_eq!((zone[lock], zone[ear], zone[15 * S + 32], zone[30 * S + 32], zone[8 * S + 10]), (1.0, 1.0, 0.0, 0.0, 0.0));
        assert!(zone[13 * S + 32] > 0.4 && zone[13 * S + 32] < 1.0, "{}", zone[13 * S + 32]);
        // the faint edge of the helper's hair on a shoulder is still clothes
        s.planes.hair[40 * S + 30] = 0.5;
        let (_, clothes) = run(&s, Gate::SHADOW);
        assert!(clothes[40 * S + 30] > 0.9, "{}", clothes[40 * S + 30]);
    }

    #[test]
    fn a_shaded_arm_is_still_skin() {
        // right of the face at 0.35 of its values (3 stops down in linear light, as the side-lit test copies are): the
        // strict (lit) test loses most of the shaded arm, the shadow test keeps it, and the shaded shirt stays clothes
        let s = scene([210, 160, 130], [30, 40, 110], [100, 100, 100], 0.35);
        let right: Vec<bool> = (0..S * S).map(|i| i % S >= SHADED + 1).collect();
        let shaded = |m: &[bool]| -> Vec<bool> { m.iter().zip(&right).map(|(a, b)| *a && *b).collect() };
        let (body, clothes) = run(&s, Gate::SHADOW);
        let (strict, _) = run(&s, Gate::STRICT);
        assert!(mean(&strict, &shaded(&s.skin)) < 0.3, "strict: {}", mean(&strict, &shaded(&s.skin)));
        assert!(mean(&body, &shaded(&s.skin)) > 0.75, "shadow: {}", mean(&body, &shaded(&s.skin)));
        assert!(mean(&clothes, &shaded(&s.cloth)) > 0.8, "the shaded shirt: {}", mean(&clothes, &shaded(&s.cloth)));
        assert!(mean(&body, &shaded(&s.cloth)) < 0.2, "{}", mean(&body, &shaded(&s.cloth)));
    }

    #[test]
    fn someone_seen_from_behind_takes_the_others_tone() {
        // person B has no face skin of their own: their arm is told by A's face
        let s = scene([200, 150, 120], [40, 60, 140], [90, 110, 90], 1.0);
        let grid = grid_rgb(&s.rgb, S, S, S);
        let b: Vec<f32> = (0..S * S).map(|i| if i % S >= 46 && s.planes.person[i] > 0.0 { 1.0 } else { 0.0 }).collect();
        let a: Vec<f32> = s.planes.person.iter().zip(&b).map(|(p, b)| p - b).collect();
        let t = tones(&grid, &s.planes, &[&a, &b]);
        assert!(!t[1].broad && (t[1].r - t[0].r).abs() < 1e-6, "{t:?}");
        // with no face anywhere, the broad tone still finds warm skin and leaves a blue shirt
        let mut faceless = s.planes.clone();
        faceless.face_skin.fill(0.0);
        let t = tones(&grid, &faceless, &[&b]);
        assert!(t[0].broad);
        let (body, _) = split_body(&grid, &faceless, &b, &|_| t[0], Gate::SHADOW);
        let arm: Vec<bool> = (0..S * S).map(|i| s.skin[i] && i % S >= 46).collect();
        assert!(mean(&body, &arm) > 0.6, "{}", mean(&body, &arm));
        assert!(mean(&body, &s.cloth) < 0.05);
    }

    #[test]
    fn near_black_is_not_skin() {
        let tone = SkinTone { r: 0.42, g: 0.32, lum: 160.0, spread: 0.01, broad: false };
        assert!(tone.like([200.0, 150.0, 120.0], Gate::SHADOW) > 0.99);
        // a skin-coloured pixel at a twentieth of the lit skin is too dark to tell
        assert!(tone.like([10.0, 7.5, 6.0], Gate::SHADOW) < 0.01);
        // white and blue are not skin however lit
        assert!(tone.like([240.0, 240.0, 240.0], Gate::SHADOW) < 0.01);
        assert!(tone.like([60.0, 80.0, 160.0], Gate::SHADOW) < 0.01);
    }
}
