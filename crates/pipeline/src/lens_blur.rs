//! Lens Blur: a shallow depth of field added after the fact.
//!
//! Without a depth map, the scene has two depths: what is in focus (the photo's subject, or the
//! selection of the mask [`LensBlur::focus_mask`](lightcraft_develop::LensBlur) names) and
//! everything else. A pixel's circle of confusion is `R · (1 − focus)`, `R` set by Blur Amount
//! relative to the long edge, so previews and exports match.
//!
//! The blur is gathered from [`LEVELS`] disc blurs of growing radius, blended per pixel by its
//! circle of confusion. Each disc blur runs on a grid coarse enough that the disc spans about
//! [`DISC_CELLS`] cells (its cost doesn't grow with the radius) and is a normalized convolution
//! weighted by how far out of focus each pixel is, so the sharp subject doesn't bleed into the
//! blurred background around it (no halo). Boost brightens highlights before they are spread, so
//! they turn into bright discs (bokeh), as a lens does with scene-linear light.
//!
//! Brush Refinement paints the focus by hand: Focus brush strokes stay sharp, Blur brush strokes
//! are blurred whatever the focus says.
//!
//! A mask can blur too (Lens Blur among its local adjustments): there the mask's strength is the
//! circle of confusion, so what it fully selects gets the whole blur, its feathered edge less, and
//! what it leaves out stays sharp and doesn't bleed into the blur.
//!
//! Amount is capped at 3.5% of the output's long edge. The disc convolution runs on a grid whose
//! disc radius is at most [`DISC_CELLS`] cells and whose size is capped by [`MAX_CELLS`] per level,
//! so increasing the output resolution or blur radius does not make the convolution kernel grow.
//! The full-resolution passes remain linear in the output pixel count.
//!
//! It runs on the scene-linear image (white-balanced and denoised, before exposure: a blur is
//! linear, so exposure commutes with it). Both renderers share CPU circle-of-confusion preparation.

use lightcraft_develop::{Bokeh, BrushStroke, DevelopSettings, LensBlur, Mask, MaskShape};
use lightcraft_raster::{Plane, Rgb32f};

use crate::geometry::Frame;
use crate::masks::{self, Mattes};

/// The largest circle of confusion (Blur Amount 100), as a fraction of the long edge.
pub const MAX_RADIUS: f64 = 0.035;
/// The smallest blur radius that emits a pass, in output pixels.
const MIN_RADIUS: f32 = 0.5;
/// How far from the focus the blur reaches its full size at Transition 100, as a fraction of the
/// long edge (a stand-in for depth: what is near the subject in the picture is usually near it in
/// the scene too, as a lens renders a floor or a wall running away from it).
pub const MAX_TRANSITION: f64 = 0.15;
/// The blur right at the focus's edge, as a share of the full blur (with a transition): the
/// background around a subject is a little soft at once, not cut out sharp.
const EDGE_BLUR: f32 = 0.1;
/// The feather (0..100) of a fixed focus shape's edge ([`lightcraft_develop::FocusShape`]).
const SHAPE_FEATHER: f64 = 40.0;
/// Most cells along the long edge of the grid the distance to the focus is measured on.
const DISTANCE_CELLS: usize = 384;
/// Disc blurs the per-pixel circle of confusion is interpolated between.
pub const LEVELS: usize = 4;
/// Radius, in grid cells, a level's disc blur works at.
const DISC_CELLS: f32 = 16.0;
/// Most cells a level's grid holds (bounds the memory of a full-size export).
const MAX_CELLS: usize = 3_000_000;
/// Weight of in-focus pixels in the blurred levels: enough to keep a level defined where only
/// in-focus pixels are near, too little to bleed them into the background.
pub const FOCUS_WEIGHT: f32 = 1e-4;
/// LightCraft Classic: the depth map's blur is fitted to the photo's own edges ([`fit_to_photo`]) from the depth
/// cells this many cells around each pixel, those whose brightness is within about this many stops of the pixel's
/// counting most.
const EDGE_CELLS: usize = 2;
const EDGE_STOPS: f32 = 0.5;

/// Whether `s` renders a lens blur (switched on, with some amount, and its section's eye open).
pub fn active(s: &DevelopSettings) -> bool {
    let b = &s.lens_blur;
    b.enabled && b.amount.is_finite() && b.amount > 0.0 && s.section_enabled("lensBlur")
}

/// Whether the global blur or a mask within [`masks::max_masks`] needs the blur pass.
pub fn renders(s: &DevelopSettings, limit: usize) -> bool {
    active(s) || blurring_masks(s, limit).next().is_some()
}

/// The largest circle of confusion (radius in output pixels) at `px_per_long` output pixels per
/// long edge; 0 when [`active`] is false.
pub fn radius_px(s: &DevelopSettings, px_per_long: f64) -> f32 {
    if !active(s) {
        return 0.0;
    }
    let r = s.lens_blur.amount.clamp(0.0, 100.0) / 100.0 * MAX_RADIUS * px_per_long;
    if r.is_finite() { r.max(0.0) as f32 } else { 0.0 }
}

/// The masks that blur what they select, or what they leave out (the Lens Blur block among a
/// mask's local adjustments): shown, with components, the block on and some blur.
fn blurring_masks(s: &DevelopSettings, limit: usize) -> impl Iterator<Item = &Mask> {
    // A mask without blur still consumes a slot in the local adjustment budget.
    masks::evaluated_up_to(&s.masks, limit).filter(|m| !m.adjust.lens_blur_off && m.adjust.lens_blur.is_finite() && m.adjust.lens_blur > 0.0)
}

/// The circle of confusion (radius in output pixels) where mask `m` fully selects.
fn mask_radius_px(m: &Mask, px_per_long: f64) -> f32 {
    let r = m.adjust.lens_blur.clamp(0.0, 100.0) / 100.0 * MAX_RADIUS * px_per_long;
    if r.is_finite() { r.max(0.0) as f32 } else { 0.0 }
}

fn mask_passes(s: &DevelopSettings, limit: usize, px_per_long: f64) -> impl Iterator<Item = (&Mask, f32)> {
    blurring_masks(s, limit).map(move |m| (m, mask_radius_px(m, px_per_long))).filter(|&(_, r)| r >= MIN_RADIUS)
}

/// The distance from the focus (output pixels) at which the blur is full; 0: a sharp cut.
pub fn transition_px(s: &DevelopSettings, px_per_long: f64) -> f32 {
    if !active(s) {
        return 0.0;
    }
    transition_of(s.lens_blur.transition, px_per_long)
}

/// [`transition_px`] for a Transition slider value `t` (0..100).
fn transition_of(t: f64, px_per_long: f64) -> f32 {
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    let d = t.min(100.0) / 100.0 * MAX_TRANSITION * px_per_long;
    if d.is_finite() { d.max(0.0) as f32 } else { 0.0 }
}

/// A Boost slider value (0..100) as 0..1.
fn boost_of(b: f64) -> f32 {
    if b.is_finite() { (b.clamp(0.0, 100.0) / 100.0) as f32 } else { 0.0 }
}

/// The farthest any lens blur of `s` reads (output pixels): the global one's (its blur, and how far
/// it looks for the focus) or a mask's within [`masks::max_masks`].
pub fn reach_px(s: &DevelopSettings, limit: usize, px_per_long: f64) -> f32 {
    let global = radius_px(s, px_per_long) + transition_px(s, px_per_long);
    blurring_masks(s, limit)
        .map(|m| mask_radius_px(m, px_per_long) + transition_of(m.adjust.lens_blur_transition, px_per_long))
        .fold(global, f32::max)
}

/// `win` (a window of the `full_w × full_h` output) grown by the blur's reach, so a zoomed view
/// blurs its edges with the pixels around them, as the whole render does (the render is cut back
/// to `win`, see [`crate::Plan::keep`]).
pub fn window_for_reads(
    s: &DevelopSettings,
    limit: usize,
    full_w: usize,
    full_h: usize,
    px_per_long: f64,
    win: crate::PixelWindow,
) -> crate::PixelWindow {
    let r = reach_px(s, limit, px_per_long);
    if r <= 0.0 {
        return win;
    }
    let m = (r * 1.25).ceil() as usize + 2;
    let (x0, y0) = (win.x.saturating_sub(m), win.y.saturating_sub(m));
    let x1 = win.x.saturating_add(win.w).saturating_add(m).min(full_w.max(1));
    let y1 = win.y.saturating_add(win.h).saturating_add(m).min(full_h.max(1));
    crate::PixelWindow { x: x0, y: y0, w: x1.saturating_sub(x0).max(1), h: y1.saturating_sub(y0).max(1) }
}

/// What [`apply`] reads from `s`, given [`masks::max_masks`], for render cache keys (empty when no lens blur renders).
pub fn key(s: &DevelopSettings, limit: usize) -> String {
    let mut k = String::new();
    if active(s) {
        k = format!("{:?}", s.lens_blur);
    }
    let mut masked = false;
    for m in focus_mask(s).filter(|_| active(s)).into_iter().chain(blurring_masks(s, limit)) {
        k.push_str(&format!("|{m:?}"));
        masked = true;
    }
    // a mask's luminance / colour ranges select on the exposed image; nothing else here reads the exposure, so
    // without a mask an exposure drag keeps the blurred image (#5346)
    if masked {
        k.push_str(&format!("|{}", s.light.exposure.to_bits()));
    }
    k
}

/// The mask that says what is in focus, if the settings name one that exists and selects something.
/// An AI mask whose selection is still being computed (Find Subject on a slow machine) doesn't
/// count yet: until it is, the subject estimate stays in focus rather than nothing.
fn focus_mask(s: &DevelopSettings) -> Option<&Mask> {
    let id = s.lens_blur.focus_mask?;
    s.masks.iter().find(|m| m.id == id && !m.components.is_empty() && !awaiting_ai(m))
}

/// Whether every component of `m` is an AI selection (Object / Describe) not computed yet.
pub fn awaiting_ai(m: &Mask) -> bool {
    m.components.iter().all(|c| match &c.shape {
        MaskShape::Object { seg, detail, .. } | MaskShape::Prompt { seg, detail, .. } => seg.is_none() && detail.is_empty(),
        _ => false,
    })
}

/// Smoothstep: 0 below `e0`, 1 above `e1`, a smooth S-curve between.
#[inline]
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What is in focus, 0..1 per pixel of `img` (scene-linear, before exposure, output resolution).
pub fn focus(img: &Rgb32f, s: &DevelopSettings, frame: &Frame, mattes: Option<&Mattes>) -> Plane {
    let (w, h) = (img.width, img.height);
    focus_with((w, h), Some(img), s, frame, mattes, None).unwrap_or_else(|| Plane::new(w, h))
}

/// [`focus`], taking the automatic subject estimate from `subject` (made from the whole photo,
/// see [`subject_estimate`]) when there is one, so a window of the output gets the same focus as
/// the whole render.
fn focus_with(
    (w, h): (usize, usize),
    img: Option<&Rgb32f>,
    s: &DevelopSettings,
    frame: &Frame,
    mattes: Option<&Mattes>,
    subject: Option<&SubjectEstimate>,
) -> Option<Plane> {
    let log_l = img.map(|img| img.map(crate::local::log_lum));
    let guide = img.zip(log_l.as_ref());
    let mut a = match (focus_mask(s), s.lens_blur.focus_area(s.crop_center())) {
        (Some(m), _) => masks::evaluate_one_with(m, frame, w, h, guide, s.light.exposure as f32, mattes)?,
        // a fixed shape: where it was moved to, else the middle of the crop (in photo
        // coordinates, so it stays put in a zoomed view)
        (None, Some(area)) => {
            let shape = MaskShape::Radial { center: area.center, rx: area.rx, ry: area.ry, angle: 0.0, feather: SHAPE_FEATHER, invert: false };
            masks::shape_alpha_with(&shape, frame, w, h, guide, 0.0, mattes)?
        }
        (None, None) if let Some(est) = subject.filter(|e| e.estimated) => est.sample(frame, w, h),
        (None, None) => {
            let mut a = masks::shape_alpha_with(&MaskShape::Subject, frame, w, h, guide, 0.0, mattes)?;
            // the saliency heuristic gives a flat centre about 0.5: in focus too (person mattes
            // are 0 or 1 and stay so)
            a.data.iter_mut().for_each(|v| *v = smooth(0.25, 0.55, *v));
            a
        }
    };
    // Brush Refinement: the Focus brush adds focus, the Blur brush takes it away (last word)
    let b = &s.lens_blur;
    let brush = |strokes: &[BrushStroke]| -> Option<Plane> {
        let mut alpha = Plane::new(w, h);
        masks::rasterize_brush(strokes, frame, guide, &mut alpha)?;
        Some(alpha)
    };
    if !b.focus_strokes.is_empty() {
        let f = brush(&b.focus_strokes)?;
        a.data.iter_mut().zip(&f.data).for_each(|(v, f)| *v = v.max(*f));
    }
    if !b.blur_strokes.is_empty() {
        let bl = brush(&b.blur_strokes)?;
        a.data.iter_mut().zip(&bl.data).for_each(|(v, b)| *v *= 1.0 - b.clamp(0.0, 1.0));
    }
    a.data.iter_mut().for_each(|v| *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
    Some(a)
}

/// Long edge of the small render [`subject_point`] looks at.
const SUBJECT_EDGE: usize = 256;

/// Long edge of the small render [`subject_estimate`] makes of the whole photo.
const ESTIMATE_EDGE: usize = 384;

/// The automatic subject estimate (the saliency heuristic, for a photo without a person matte)
/// made once from the whole, uncropped photo at [`ESTIMATE_EDGE`]: every render of the photo,
/// whole or a window of it, samples the same estimate, so a zoomed view keeps the focus the
/// whole render has (the heuristic reads its neighbourhood, which a window cuts off).
#[derive(Debug)]
pub struct SubjectEstimate {
    plane: Plane,
    frame: Frame,
    /// Whether `plane` is the saliency estimate renders sample (false: only [`SubjectEstimate::depth_focus`] is used).
    estimated: bool,
    /// LightCraft Classic, with a depth map ([`lightcraft_develop::LensBlur::depth`]): the focal range the blur grows
    /// away from, on Lightroom Classic's depth scale.
    depth_focus: Option<DepthFocus>,
}

/// LightCraft Classic: a depth map's own scale, Lightroom Classic's 0 (nearest) .. 100 (farthest): a depth's share of
/// the photo that is nearer than it (the map's rank, not its value). Lightroom's Focal Range and Subject Range read
/// on this scale: on 121 Lightroom Classic photos the subject's range came out 3.3 units off at its near end this way
/// against 8.7 on the map's linear scale, and unbiased at its far end (Dec 2026).
#[derive(Clone, Debug, PartialEq)]
pub struct DepthScale {
    /// `near[i]`: the share of the map whose value (0 far .. 1 near) lies in bin `i` or above, `RANK_BINS + 1` of them.
    near: Vec<f32>,
}

/// Bins of [`DepthScale`]'s histogram.
const RANK_BINS: usize = 1024;

impl DepthScale {
    /// The scale of `depth` (0 far .. 1 near).
    pub fn of(depth: &[f32]) -> DepthScale {
        let mut count = vec![0u32; RANK_BINS];
        let mut n = 0u32;
        for d in depth.iter().filter(|d| d.is_finite()) {
            count[((d.clamp(0.0, 1.0) * RANK_BINS as f32) as usize).min(RANK_BINS - 1)] += 1;
            n += 1;
        }
        let mut near = vec![0f32; RANK_BINS + 1];
        let mut acc = 0u32;
        for i in (0..RANK_BINS).rev() {
            acc += count[i];
            near[i] = acc as f32 / n.max(1) as f32;
        }
        DepthScale { near }
    }

    /// Depth value `d` (0 far .. 1 near) on the 0 (nearest) .. 100 (farthest) scale.
    pub fn u(&self, d: f32) -> f32 {
        if !d.is_finite() || self.near.len() != RANK_BINS + 1 {
            return 50.0;
        }
        let i = ((d.clamp(0.0, 1.0) * RANK_BINS as f32) as usize).min(RANK_BINS - 1);
        // the bins above, and half of this one (the map's values come in steps: equal depths share their middle rank)
        let above = self.near[i + 1] + (self.near[i] - self.near[i + 1]) * 0.5;
        (above * 100.0).clamp(0.0, 100.0)
    }

    /// The depth value (0 far .. 1 near) at `u` on the 0 .. 100 scale ([`DepthScale::u`]'s inverse).
    pub fn d(&self, u: f32) -> f32 {
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let mid = (lo + hi) * 0.5;
            // u falls as d grows
            if self.u(mid) > u { lo = mid } else { hi = mid }
        }
        (lo + hi) * 0.5
    }
}

/// LightCraft Classic: the photo's depth map, decoded, with its [`DepthScale`] (what the Focus Range slider, Visualize
/// Depth and the focus picker read).
#[derive(Clone, Debug)]
pub struct DepthView {
    /// `side × side` over the whole, uncropped photo, 0 far .. 1 near.
    pub side: usize,
    pub depth: Vec<f32>,
    pub scale: DepthScale,
}

impl DepthView {
    /// The view of `s`'s depth map, when it has a usable one.
    pub fn of(s: &DevelopSettings) -> Option<DepthView> {
        let (side, depth) = depth_of(s)?;
        let scale = DepthScale::of(&depth);
        Some(DepthView { side, depth, scale })
    }

    /// The depth value (0 far .. 1 near) at normalized photo coordinates (bilinear).
    pub fn at(&self, x: f64, y: f64) -> f32 {
        let side = self.side;
        let (fx, fy) = ((x * side as f64 - 0.5).clamp(0.0, (side - 1) as f64), (y * side as f64 - 0.5).clamp(0.0, (side - 1) as f64));
        if !(fx.is_finite() && fy.is_finite()) {
            return 0.0;
        }
        let at = |x: usize, y: usize| self.depth[y.min(side - 1) * side + x.min(side - 1)];
        let (x0, y0) = (fx as usize, fy as usize);
        let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
        let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * tx;
        let bot = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * tx;
        top + (bot - top) * ty
    }
}

/// LightCraft Classic, with a depth map: the focal range and the scale it is on.
#[derive(Clone, Debug)]
struct DepthFocus {
    range: [f32; 4],
    scale: DepthScale,
}

/// LightCraft Classic: the blur where the depth is a full ramp beyond the focal range, at Blur Amount 100, as a share
/// of [`MAX_RADIUS`] (2.6 % of the long edge), and the curve it grows by along the ramp (`coc^DEPTH_GAMMA`: steep
/// right past the subject). Fitted to Lightroom Classic's Lens Blur at Amount 63 on 24 portraits (disc radius by
/// depth band, Dec 2026): 0 / 7 / 8 px at 756 px inside the focus / 5..25 units past it / farther, against
/// Lightroom's 5 (its floor) / 10 / 8.
const DEPTH_GAIN: f32 = 0.026 / 0.035;
const DEPTH_GAMMA: f32 = 0.4;
/// The subject's range: these percentiles of its depths on the [`DepthScale`] (Lightroom's own range was predicted
/// best by them), its near end snapped to 0 (nothing in front of the subject blurs) when it comes out below
/// [`SNAP_NEAR`].
const SUBJECT_PCT: (f32, f32) = (0.02, 0.95);
const SNAP_NEAR: f32 = 8.0;

/// LightCraft Classic: the length (depth units) over which the blur grows to full beyond the focal range, for a
/// Transition slider value (0..100): Lightroom's own ramp, 80 units, at the default 50.
pub fn ramp_of(transition: f64) -> f64 {
    let t = if transition.is_finite() { transition.clamp(0.0, 100.0) } else { LensBlur::DEFAULT_TRANSITION };
    20.0 + 1.2 * t
}

/// LightCraft Classic: the subject's range (`[near, far]`, [`DepthScale`] units) of the depths `us` of its pixels.
pub fn subject_range_of(mut us: Vec<f32>) -> Option<[f64; 2]> {
    us.retain(|u| u.is_finite());
    if us.is_empty() {
        return None;
    }
    us.sort_by(f32::total_cmp);
    let at = |p: f32| us[((us.len() - 1) as f32 * p).round() as usize];
    let (mut lo, hi) = (at(SUBJECT_PCT.0), at(SUBJECT_PCT.1));
    if lo < SNAP_NEAR {
        lo = 0.0;
    }
    Some([f64::from(lo), f64::from(hi.max(lo))])
}

/// LightCraft Classic: the subject's range in `depth` (`side` square, 0 far .. 1 near, over the whole photo) by the
/// saliency estimate's core on `img` (the photo, linear), for a photo where Vision finds no subject.
pub fn estimated_subject_range(img: &Rgb32f, depth: &[f32], side: usize) -> Option<[f64; 2]> {
    if img.width == 0 || img.height == 0 || img.data.len() != img.width * img.height || side < 2 || depth.len() != side * side {
        return None;
    }
    let s = DevelopSettings::default();
    let frame = Frame::new(img.width, img.height, &s, false);
    let (w, h) = frame.fit(ESTIMATE_EDGE, ESTIMATE_EDGE);
    if w == 0 || h == 0 {
        return None;
    }
    let small = frame.sample(img, w, h);
    let log_l = small.map(crate::local::log_lum);
    let a = masks::shape_alpha(&MaskShape::Subject, &frame, w, h, &small, &log_l, 0.0, None);
    let scale = DepthScale::of(depth);
    let zs = sample_depth(depth, side, &frame, w, h);
    let us: Vec<f32> = a.data.iter().zip(&zs).filter(|(f, _)| **f > 0.8).map(|(_, d)| scale.u(*d)).collect();
    if us.len() * 2000 <= w * h {
        return None;
    }
    subject_range_of(us)
}

/// LightCraft Classic: the focal range `s` renders with (`[near end of the blur, near end of the focus, far end of
/// the focus, far end of the blur]`, [`DepthScale`] units): set by hand, else the subject's with the Transition's
/// ramp; `None` when neither is known yet.
pub fn focal_range(s: &DevelopSettings) -> Option<[f64; 4]> {
    let b = &s.lens_blur;
    if let Some(r) = b.focus_range.filter(|r| r.iter().all(|v| v.is_finite())) {
        return Some(sane_range(r));
    }
    let [lo, hi] = b.subject_range.filter(|r| r.iter().all(|v| v.is_finite()))?;
    Some(trapezoid(lo, hi, ramp_of(b.transition)))
}

/// The trapezoid around the focus `lo..hi` with ramps of `ramp` units.
fn trapezoid(lo: f64, hi: f64, ramp: f64) -> [f64; 4] {
    sane_range([lo - ramp, lo, hi, hi + ramp])
}

/// `r` in order, within -200..300.
fn sane_range(r: [f64; 4]) -> [f64; 4] {
    let mut o = r.map(|v| v.clamp(-200.0, 300.0));
    for i in 1..4 {
        o[i] = o[i].max(o[i - 1]);
    }
    o
}

/// How far out of focus (0..1, before [`DEPTH_GAIN`] and [`DEPTH_GAMMA`]) depth `u` is for the focal range `r`.
fn range_coc(r: &[f32; 4], u: f32) -> f32 {
    if u < r[1] {
        ((r[1] - u) / (r[1] - r[0]).max(1.0)).clamp(0.0, 1.0)
    } else if u > r[2] {
        ((u - r[2]) / (r[3] - r[2]).max(1.0)).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// `depth` (`side × side` over the whole photo) at each pixel of a `w × h` output of `frame` (bilinear).
fn sample_depth(depth: &[f32], side: usize, frame: &Frame, w: usize, h: usize) -> Vec<f32> {
    let to_norm = frame.out_to_norm(w, h);
    let at = |x: usize, y: usize| depth[y.min(side - 1) * side + x.min(side - 1)];
    let mut out = vec![0f32; w * h];
    crate::for_rows(&mut out, w.max(1), |y, row| {
        for (x, v) in row.iter_mut().enumerate() {
            let n = to_norm.apply(lightcraft_geom::Point::new(x as f64 + 0.5, y as f64 + 0.5));
            let (fx, fy) = ((n.x * side as f64 - 0.5).clamp(0.0, (side - 1) as f64), (n.y * side as f64 - 0.5).clamp(0.0, (side - 1) as f64));
            if !(fx.is_finite() && fy.is_finite()) {
                continue;
            }
            let (x0, y0) = (fx as usize, fy as usize);
            let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
            let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * tx;
            let bot = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * tx;
            *v = top + (bot - top) * ty;
        }
    });
    out
}

/// The photo's stored depth map, when it is usable.
fn depth_of(s: &DevelopSettings) -> Option<(usize, Vec<f32>)> {
    let d = s.lens_blur.depth.as_ref()?;
    let side = d.side as usize;
    let z = d.depth()?;
    (side > 1 && z.len() == side * side).then_some((side, z))
}

/// How far out of focus each pixel of a `w × h` output of `frame` is by its depth, for the focus `f`: 0..[`DEPTH_GAIN`].
fn depth_coc(s: &DevelopSettings, frame: &Frame, w: usize, h: usize, f: &DepthFocus) -> Option<Vec<f32>> {
    let (side, z) = depth_of(s)?;
    // through a table, one entry per bin of the scale
    let lut: Vec<f32> = (0..RANK_BINS)
        .map(|i| DEPTH_GAIN * range_coc(&f.range, f.scale.u((i as f32 + 0.5) / RANK_BINS as f32)).powf(DEPTH_GAMMA))
        .collect();
    Some(
        sample_depth(&z, side, frame, w, h)
            .into_iter()
            .map(|d| lut[((d.clamp(0.0, 1.0) * RANK_BINS as f32) as usize).min(RANK_BINS - 1)])
            .collect(),
    )
}

impl SubjectEstimate {
    /// The estimate at each pixel of a `w × h` output of `frame` (bilinear).
    fn sample(&self, frame: &Frame, w: usize, h: usize) -> Plane {
        let (pw, ph) = (self.plane.width, self.plane.height);
        let mut out = Plane::new(w, h);
        if pw == 0 || ph == 0 || self.plane.data.len() != pw * ph {
            return out;
        }
        let to_norm = frame.out_to_norm(w, h);
        let to_proxy = self.frame.norm_to_out(pw, ph);
        let at = |x: usize, y: usize| self.plane.data.get(y.min(ph - 1) * pw + x.min(pw - 1)).copied().unwrap_or(0.0);
        for (i, v) in out.data.iter_mut().enumerate() {
            let n = to_norm.apply(lightcraft_geom::Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5));
            let p = to_proxy.apply(n);
            let (fx, fy) = ((p.x - 0.5).clamp(0.0, (pw - 1) as f64), (p.y - 0.5).clamp(0.0, (ph - 1) as f64));
            if !(fx.is_finite() && fy.is_finite()) {
                continue;
            }
            let (x0, y0) = (fx as usize, fy as usize);
            let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
            let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * tx;
            let bot = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * tx;
            *v = top + (bot - top) * ty;
        }
        out
    }
}

/// The [`SubjectEstimate`] the lens blur of `s` focuses on, when it focuses on the automatic
/// subject estimate (switched on, no focus mask, no fixed shape) of a photo without a person
/// matte, or has a depth map; `None` otherwise (the focus then needs no whole-photo data).
pub fn subject_estimate(src: &Rgb32f, s: &DevelopSettings, mattes: Option<&Mattes>) -> Option<SubjectEstimate> {
    if !active(s) {
        return None;
    }
    let chosen = focus_mask(s).is_some() || s.lens_blur.focus_area(s.crop_center()).is_some();
    let person = mattes.is_some_and(Mattes::selects_subject);
    let depth = depth_of(s);
    let estimated = !chosen && !person;
    if !estimated && depth.is_none() {
        return None;
    }
    if src.width == 0 || src.height == 0 || src.data.len() != src.width.saturating_mul(src.height) {
        return None;
    }
    let frame = Frame::new(src.width, src.height, s, false);
    let (w, h) = frame.fit(ESTIMATE_EDGE, ESTIMATE_EDGE);
    #[cfg(test)]
    tests::ESTIMATES.with(|n| n.set(n.get() + 1));
    if w == 0 || h == 0 {
        return None;
    }
    // LightCraft Classic: with a depth map the focal range set by hand, or the subject's stored range, needs nothing
    // from the photo
    let stored = depth.as_ref().and_then(|_| {
        let b = &s.lens_blur;
        if b.focus_range.is_some() || !chosen { focal_range(s) } else { None }
    });
    // (with a stored range the photo itself isn't needed)
    let img = if depth.is_none() || stored.is_none() {
        let mut img = frame.sample(src, w, h);
        // the subject of a negative is the positive's
        crate::negative::apply_in(&mut img, s, Some(&frame));
        img
    } else {
        Rgb32f::new(0, 0)
    };
    let mut plane = Plane::new(0, 0);
    if estimated && depth.is_none() {
        let log_l = img.map(crate::local::log_lum);
        plane = masks::shape_alpha(&MaskShape::Subject, &frame, w, h, &img, &log_l, 0.0, None);
        // the saliency heuristic gives a flat centre about 0.5: in focus too
        plane.data.iter_mut().for_each(|v| *v = smooth(0.25, 0.55, *v));
    }
    let mut est = SubjectEstimate { plane, frame, estimated: estimated && depth.is_none(), depth_focus: None };
    if let Some((side, z)) = depth {
        let scale = DepthScale::of(&z);
        let range = match stored {
            Some(r) => Some(r),
            None => {
                // what is in focus: the chosen mask or shape, the person matte, else the saliency estimate's core
                // only (its soft blob covers much of the background)
                let inside: Plane = if chosen || person {
                    focus_with((w, h), Some(&img), s, &est.frame, mattes, None).unwrap_or_else(|| Plane::new(w, h))
                } else {
                    let log_l = img.map(crate::local::log_lum);
                    let mut a = masks::shape_alpha(&MaskShape::Subject, &est.frame, w, h, &img, &log_l, 0.0, None);
                    a.data.iter_mut().for_each(|v| *v = if *v > 0.8 { 1.0 } else { 0.0 });
                    a
                };
                let zs = sample_depth(&z, side, &est.frame, w, h);
                let us: Vec<f32> = inside.data.iter().zip(&zs).filter(|(f, _)| **f > 0.5).map(|(_, d)| scale.u(*d)).collect();
                (us.len() * 2000 > w * h)
                    .then(|| subject_range_of(us))
                    .flatten()
                    .map(|[lo, hi]| match s.lens_blur.focus_range {
                        Some(r) => sane_range(r),
                        None => trapezoid(lo, hi, ramp_of(s.lens_blur.transition)),
                    })
            }
        };
        est.depth_focus = range.map(|r| DepthFocus { range: r.map(|v| v as f32), scale });
    }
    (est.estimated || est.depth_focus.is_some()).then_some(est)
}

/// Where the photo's subject most likely is, for a photo whose camera recorded no focus point: the
/// peak of the subject estimate (person mattes, else the saliency heuristic) over the whole,
/// uncropped photo, in normalized mask coordinates. `None` for an empty source.
pub fn subject_point(src: &Rgb32f, s: &DevelopSettings, mattes: Option<&Mattes>) -> Option<lightcraft_geom::Point> {
    if src.width == 0 || src.height == 0 || src.data.len() != src.width.saturating_mul(src.height) {
        return None;
    }
    let frame = Frame::new(src.width, src.height, s, false);
    let (w, h) = frame.fit(SUBJECT_EDGE, SUBJECT_EDGE);
    if w == 0 || h == 0 {
        return None;
    }
    let mut img = frame.sample(src, w, h);
    // the subject of a negative is the positive's
    crate::negative::apply_in(&mut img, s, Some(&frame));
    let log_l = img.map(crate::local::log_lum);
    let a = masks::shape_alpha(&MaskShape::Subject, &frame, w, h, &img, &log_l, 0.0, mattes);
    let (i, _) = a.data.iter().enumerate().filter(|(_, v)| v.is_finite()).max_by(|x, y| x.1.total_cmp(y.1))?;
    let n = frame.out_to_norm(w, h).apply(lightcraft_geom::Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5));
    (n.x.is_finite() && n.y.is_finite()).then(|| lightcraft_geom::Point::new(n.x.clamp(0.0, 1.0), n.y.clamp(0.0, 1.0)))
}

/// Blur what is out of focus in `img` (scene-linear, before exposure, at output resolution;
/// `frame` and `px_per_long` describe that output), then what each mask with a Lens Blur
/// adjustment selects (in mask order). Does nothing when no lens blur renders.
pub fn apply(img: &mut Rgb32f, s: &DevelopSettings, frame: &Frame, px_per_long: f64, mattes: Option<&Mattes>) {
    apply_with(img, s, frame, px_per_long, mattes, None);
}

/// [`apply`] with the photo's [`SubjectEstimate`] (renders pass [`subject_estimate`]'s).
pub fn apply_with(
    img: &mut Rgb32f,
    s: &DevelopSettings,
    frame: &Frame,
    px_per_long: f64,
    mattes: Option<&Mattes>,
    subject: Option<&SubjectEstimate>,
) {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 || img.data.len() != w.saturating_mul(h) {
        return;
    }
    // Boost picks the highlights of the photo as exposed
    let ev = if s.light.exposure.is_finite() { s.light.exposure as f32 } else { 0.0 };
    BlurPasses { s, frame, px_per_long, mattes, subject }.run(w, h, Some(img), |img, coc, r, boost, origin, shape| {
        let Some(img) = img else { return false };
        blur(img, coc, r, boost, ev, origin, shape);
        true
    });
}

/// LightCraft Classic: whether a pass of the plan uses what only the CPU blur renders: a depth map's focus (its edges
/// fitted to the photo's), a Bokeh or Cat Eye kernel, or Boost (Classic's highlight curve, expanded before the blur
/// and compressed back after). The device blur then is not used ([`needs_image`] is `true`, [`for_each_blur`]
/// `false`), so its renders match the CPU's.
fn classic_cpu_only(plan: &crate::Plan<'_>, subject: Option<&SubjectEstimate>) -> bool {
    let s = &*plan.settings;
    if radius_px(s, plan.px_per_long) >= MIN_RADIUS
        && (subject.is_some_and(|e| e.depth_focus.is_some())
            || !BokehShape::of(s, &plan.frame, plan.w, plan.h).plain()
            || boost_of(s.lens_blur.boost) > 0.0)
    {
        return true;
    }
    mask_passes(s, masks::max_masks(&plan.frame, plan.w, plan.h), plan.px_per_long).any(|(m, _)| boost_of(m.adjust.lens_blur_boost) > 0.0)
}

/// Whether the plan can emit multiple blur passes. An in-place GPU caller needs the original
/// image for CPU fallback if a later pass fails after an earlier one changes the image.
pub fn multiple_passes(plan: &crate::Plan<'_>) -> bool {
    if plan.w.checked_mul(plan.h).is_none_or(|pixels| pixels == 0) {
        return false;
    }
    let s = &plan.settings;
    let limit = masks::max_masks(&plan.frame, plan.w, plan.h);
    let mut local = mask_passes(s, limit, plan.px_per_long);
    local.next().is_some() && (radius_px(s, plan.px_per_long) >= MIN_RADIUS || local.next().is_some())
}

/// Whether preparing any pass of the plan needs the rendered image: the global focus (a mask, a
/// subject without an estimate or matte, an Auto Mask brush) or a blurring mask (a range, sky or
/// saliency shape without a matte, an Auto Mask stroke, Refine Edges, a coarse segmentation).
/// A caller that blurs in place checks this before the first pass, so it never runs passes that a
/// later one forces it to discard ([`for_each_blur`] would return `false`).
/// `subject` is the photo's [`subject_estimate`].
pub fn needs_image(plan: &crate::Plan<'_>, subject: Option<&SubjectEstimate>) -> bool {
    if classic_cpu_only(plan, subject) {
        return true;
    }
    let (s, frame, mattes) = (&*plan.settings, &plan.frame, plan.mattes.as_deref());
    let w = plan.w;
    if radius_px(s, plan.px_per_long) >= MIN_RADIUS {
        let b = &s.lens_blur;
        let focus = match (focus_mask(s), b.focus_area(s.crop_center())) {
            (Some(m), _) => masks::mask_needs_image(m, frame, w, mattes),
            (None, Some(_)) => false,
            (None, None) => subject.is_none() && masks::shape_needs_image(&MaskShape::Subject, frame, w, mattes),
        };
        if focus || b.focus_strokes.iter().chain(&b.blur_strokes).any(|stroke| stroke.auto_mask) {
            return true;
        }
    }
    mask_passes(s, masks::max_masks(frame, w, plan.h), plan.px_per_long).any(|(m, _)| masks::mask_needs_image(m, frame, w, mattes))
}

/// Stream the global blur, then the ordered mask blurs, without reading the rendered image.
///
/// Each pass receives a row-major plane of normalized circles of confusion, the maximum radius
/// in output pixels, the normalized highlight boost, and the output window's pixel origin.
/// A radius below half a pixel emits no pass. Returns `false` if preparation needs the rendered
/// image or the callback fails. Some passes may already have run, so the caller must discard
/// their results and replay [`apply_with`] from the original image.
/// `subject` is the photo's [`subject_estimate`].
pub fn for_each_blur(
    plan: &crate::Plan<'_>,
    subject: Option<&SubjectEstimate>,
    mut pass: impl FnMut(&[f32], f32, f32, (usize, usize)) -> bool,
) -> bool {
    if classic_cpu_only(plan, subject) {
        return false;
    }
    let passes = BlurPasses { s: &plan.settings, frame: &plan.frame, px_per_long: plan.px_per_long, mattes: plan.mattes.as_deref(), subject };
    passes.run(plan.w, plan.h, None, |_, coc, r, boost, origin, _| pass(coc, r, boost, origin))
}

struct BlurPasses<'a> {
    s: &'a DevelopSettings,
    frame: &'a Frame,
    px_per_long: f64,
    mattes: Option<&'a Mattes>,
    subject: Option<&'a SubjectEstimate>,
}

impl BlurPasses<'_> {
    fn run(
        &self,
        w: usize,
        h: usize,
        mut img: Option<&mut Rgb32f>,
        mut pass: impl FnMut(Option<&mut Rgb32f>, &[f32], f32, f32, (usize, usize), &BokehShape) -> bool,
    ) -> bool {
        let Self { s, frame, px_per_long, mattes, subject } = *self;
        let Some(pixels) = w.checked_mul(h) else { return false };
        if pixels == 0 {
            return true;
        }
        // A zoomed view's coarse grids line up with the whole render's.
        let at = |v: f64| if v.is_finite() && v > 0.0 { v.round() as usize } else { 0 };
        let origin = frame.view.map_or((0, 0), |v| (at(v.x), at(v.y)));
        let r = radius_px(s, px_per_long);
        if r >= MIN_RADIUS {
            let shape = BokehShape::of(s, frame, w, h);
            // LightCraft Classic: with a depth map the blur grows with the distance in depth from the focal range
            let by_depth = subject
                .and_then(|e| e.depth_focus.as_ref())
                .and_then(|f| crate::timed("lens blur depth", || depth_coc(s, frame, w, h, f)))
                .filter(|c| c.len() == pixels);
            if let Some(mut coc) = by_depth {
                // the depth's edges, the chosen focus and the brushes are read from the photo
                let Some(photo) = img.as_deref() else { return false };
                // the depth map is coarse (one cell spans several output pixels): its edges are fitted to the photo's
                if let Some((side, _)) = depth_of(s) {
                    crate::timed("lens blur edges", || fit_to_photo(&mut coc, photo, px_per_long / side as f64, origin));
                }
                let b = &s.lens_blur;
                let chosen = focus_mask(s).is_some() || b.focus_area(s.crop_center()).is_some();
                if chosen || !b.focus_strokes.is_empty() || !b.blur_strokes.is_empty() {
                    let log_l = photo.map(crate::local::log_lum);
                    // a mask or shape chosen to stay in focus stays sharp whatever its depth
                    if chosen {
                        let keep = focus_with((w, h), Some(photo), &without_brushes(s), frame, mattes, None).unwrap_or_else(|| Plane::new(w, h));
                        coc.iter_mut().zip(&keep.data).for_each(|(c, k)| *c *= 1.0 - k.clamp(0.0, 1.0));
                    }
                    // the Focus brush keeps what it paints sharp, the Blur brush blurs it (last word)
                    if let Some(f) = brush_alpha(&b.focus_strokes, frame, photo, &log_l, mattes) {
                        coc.iter_mut().zip(&f.data).for_each(|(c, f)| *c *= 1.0 - f.clamp(0.0, 1.0));
                    }
                    if let Some(bl) = brush_alpha(&b.blur_strokes, frame, photo, &log_l, mattes) {
                        coc.iter_mut().zip(&bl.data).for_each(|(c, b)| *c = c.max(b.clamp(0.0, 1.0) * DEPTH_GAIN));
                    }
                }
                coc.iter_mut().for_each(|c| *c = if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 });
                if !pass(img.as_deref_mut(), &coc, r, boost_of(s.lens_blur.boost), origin, &shape) {
                    return false;
                }
            } else {
                let Some(mut focus) = crate::timed("lens blur focus", || focus_with((w, h), img.as_deref(), s, frame, mattes, subject)) else {
                    return false;
                };
                // The blur grows with the distance from what is in focus, as with depth.
                let ramp = crate::timed("lens blur transition", || transition_ramp(&focus, transition_px(s, px_per_long), px_per_long, origin));
                apply_ramp(&mut focus, ramp.as_ref(), |f| 1.0 - f);
                if !pass(img.as_deref_mut(), &focus.data, r, boost_of(s.lens_blur.boost), origin, &shape) {
                    return false;
                }
            }
        }
        let ev = s.light.exposure as f32;
        for (m, r) in mask_passes(s, masks::max_masks(frame, w, h), px_per_long) {
            let coc = {
                let input = img.as_deref();
                let log_l = input.map(|img| img.map(crate::local::log_lum));
                crate::timed("lens blur mask", || masks::evaluate_one_with(m, frame, w, h, input.zip(log_l.as_ref()), ev, mattes))
            };
            let Some(mut coc) = coc else {
                return false;
            };
            // The mask's strength, including Amount, controls the blur. Outside the mask the
            // blur is proportional to how far the strength is below Amount.
            let a = &m.adjust;
            let top = if a.amount.is_finite() { (a.amount / 100.0).clamp(0.0, 1.0) as f32 } else { 0.0 };
            coc.map_in_place(|c| {
                let v = if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 };
                if a.lens_blur_outside { (top - v).max(0.0) } else { v }
            });
            let distance = transition_of(a.lens_blur_transition, px_per_long);
            if distance > 0.5 {
                let sharp = coc.map(|c| 1.0 - c);
                if let Some(ramp) = transition_ramp(&sharp, distance, px_per_long, origin) {
                    apply_ramp(&mut coc, Some(&ramp), |c| c);
                }
            }
            if !pass(img.as_deref_mut(), &coc.data, r, boost_of(a.lens_blur_boost), origin, &BokehShape::CIRCLE) {
                return false;
            }
        }
        true
    }
}

/// Fit a circle of confusion taken from the coarse depth map (`cell_px` output pixels a cell) to the photo's own
/// edges, by joint bilateral upsampling: each pixel takes the blur of the depth cells around it (out to
/// [`EDGE_CELLS`] cells), weighted by how near they are and by how close their brightness is to its own (the
/// photo's log luminance, within about [`EDGE_STOPS`] stops). Without it the subject's outline follows the depth
/// map's cells, stair-stepped, and flips by a pixel between renders whose pixels differ a little. The result stays
/// within the blur the depth map has close by (a dark speck in a far background is not taken for the subject).
/// `origin`: where the window's pixel (0, 0) sits in the whole output, so a zoomed view's cells are the whole
/// render's.
fn fit_to_photo(coc: &mut [f32], img: &Rgb32f, cell_px: f64, origin: (usize, usize)) {
    let (w, h) = (img.width, img.height);
    if !(cell_px.is_finite() && cell_px >= 1.5) || w < 2 || h < 2 || coc.len() != w * h || img.data.len() != w * h {
        return;
    }
    let k = (cell_px.round() as usize).clamp(2, 64);
    let shift = (origin.0 % k, origin.1 % k);
    let (gw, gh) = ((w + shift.0).div_ceil(k), (h + shift.1).div_ceil(k));
    let lum = |p: [f32; 3]| {
        let l = crate::local::log_lum(p);
        if l.is_finite() { l } else { 0.0 }
    };
    // each cell's mean brightness and blur, and its least and greatest blur
    let (mut li, mut lp, mut cnt) = (vec![0f32; gw * gh], vec![0f32; gw * gh], vec![0f32; gw * gh]);
    let (mut clo, mut chi) = (vec![f32::INFINITY; gw * gh], vec![f32::NEG_INFINITY; gw * gh]);
    for y in 0..h {
        let cy = (y + shift.1) / k;
        for x in 0..w {
            let c = cy * gw + (x + shift.0) / k;
            let p = coc[y * w + x];
            let p = if p.is_finite() { p } else { 0.0 };
            li[c] += lum(img.data[y * w + x]);
            lp[c] += p;
            cnt[c] += 1.0;
            clo[c] = clo[c].min(p);
            chi[c] = chi[c].max(p);
        }
    }
    for c in 0..gw * gh {
        let d = cnt[c].max(1.0);
        li[c] /= d;
        lp[c] /= d;
    }
    let reach = EDGE_CELLS as isize;
    // the least and greatest blur of the cells a pixel's own cell takes from
    let near = |v: &[f32], pick: fn(f32, f32) -> f32, from: f32| -> Vec<f32> {
        let rows: Vec<f32> = (0..gw * gh)
            .map(|c| {
                let (y, x) = ((c / gw) as isize, (c % gw) as isize);
                ((x - reach).max(0)..=(x + reach).min(gw as isize - 1)).fold(from, |a, xx| pick(a, v[y as usize * gw + xx as usize]))
            })
            .collect();
        (0..gw * gh)
            .map(|c| {
                let (y, x) = ((c / gw) as isize, c % gw);
                ((y - reach).max(0)..=(y + reach).min(gh as isize - 1)).fold(from, |a, yy| pick(a, rows[yy as usize * gw + x]))
            })
            .collect()
    };
    let (lo, hi) = (near(&clo, f32::min, f32::INFINITY), near(&chi, f32::max, f32::NEG_INFINITY));
    let kf = k as f32;
    let inv_stops = 1.0 / (EDGE_STOPS * EDGE_STOPS);
    crate::for_rows(coc, w, |y, row| {
        let py = (y + shift.1) as f32 + 0.5;
        let cy = ((y + shift.1) / k) as isize;
        let wy: Vec<(usize, f32)> = (cy - reach..=cy + reach)
            .filter(|j| (0..gh as isize).contains(j))
            .map(|j| {
                let d = ((j as f32 + 0.5) * kf - py) / kf;
                (j as usize, 1.0 / ((1.0 + d * d) * (1.0 + d * d)))
            })
            .collect();
        for (x, v) in row.iter_mut().enumerate() {
            let px = (x + shift.0) as f32 + 0.5;
            let cx = ((x + shift.0) / k) as isize;
            let i = lum(img.data[y * w + x]);
            let (mut sum, mut wsum) = (0f32, 0f32);
            for &(j, wyj) in &wy {
                for c in (cx - reach).max(0)..=(cx + reach).min(gw as isize - 1) {
                    let d = ((c as f32 + 0.5) * kf - px) / kf;
                    let dl = (i - li[j * gw + c as usize]) * (i - li[j * gw + c as usize]) * inv_stops;
                    let wt = wyj / ((1.0 + d * d) * (1.0 + d * d)) / (1.0 + dl * dl);
                    sum += wt * lp[j * gw + c as usize];
                    wsum += wt;
                }
            }
            let (lo, hi) = (lo[cy as usize * gw + cx as usize], hi[cy as usize * gw + cx as usize]);
            let q = if wsum > 1e-20 { sum / wsum } else { *v };
            *v = if q.is_finite() { q.clamp(lo, hi).clamp(0.0, DEPTH_GAIN) } else { lo.clamp(0.0, DEPTH_GAIN) };
        }
    });
}

/// Convert focus or mask coverage to blur strength and apply the distance falloff in one pass.
fn apply_ramp(plane: &mut Plane, ramp: Option<&Ramp>, strength: impl Fn(f32) -> f32 + Sync + Send) {
    crate::for_rows(&mut plane.data, plane.width, |y, row| {
        for (x, value) in row.iter_mut().enumerate() {
            let c = strength(*value);
            *value = if c == 0.0 { 0.0 } else { c * ramp.map_or(1.0, |r| r.at(x, y)) };
        }
    });
}

/// `s` without the Lens Blur brushes (the focus of the chosen mask or shape alone).
fn without_brushes(s: &DevelopSettings) -> DevelopSettings {
    let mut o = s.clone();
    o.lens_blur.focus_strokes.clear();
    o.lens_blur.blur_strokes.clear();
    o
}

/// Brush Refinement's coverage, 0..1, on a `w × h` grid over the whole photo in the strokes' normalized coordinates
/// (pixel `(x, y)` is the point `((x + 0.5) / w, (y + 0.5) / h)`; `w × h` in the photo's proportions): the Focus
/// brush's and the Blur brush's, each `None` without strokes. For pictures of the refinement (Visualize Depth), with
/// no photo to look at: an Auto Mask stroke covers what a plain one would.
pub fn brush_coverage(s: &DevelopSettings, w: usize, h: usize) -> (Option<Plane>, Option<Plane>) {
    let b = &s.lens_blur;
    if w == 0 || h == 0 || (b.focus_strokes.is_empty() && b.blur_strokes.is_empty()) {
        return (None, None);
    }
    // a frame of the photo with no orientation, warp, crop or flip: its pixels are the normalized coordinates
    let mut frame = Frame::new(w, h, &DevelopSettings::default(), false);
    frame.brush_flow_per_radius = masks::flow_per_radius(s);
    frame.brush_stroke_feather = masks::stroke_feather(s);
    let plain = |strokes: &[BrushStroke]| strokes.iter().map(|k| BrushStroke { auto_mask: false, ..k.clone() }).collect::<Vec<_>>();
    let img = Rgb32f::filled(w, h, [0.18; 3]);
    let log_l = img.map(crate::local::log_lum);
    (brush_alpha(&plain(&b.focus_strokes), &frame, &img, &log_l, None), brush_alpha(&plain(&b.blur_strokes), &frame, &img, &log_l, None))
}

/// The coverage of Brush Refinement `strokes` over `img` (`None` without strokes).
fn brush_alpha(strokes: &[BrushStroke], frame: &Frame, img: &Rgb32f, log_l: &Plane, mattes: Option<&Mattes>) -> Option<Plane> {
    (!strokes.is_empty()).then(|| masks::shape_alpha(&MaskShape::Brush { strokes: strokes.to_vec() }, frame, img.width, img.height, img, log_l, 0.0, mattes))
}

/// How much of the full blur each pixel gets for its distance from the focus: [`EDGE_BLUR`] at
/// the focus's edge, growing smoothly to all of it `d` pixels away.
struct Ramp {
    /// Distance from the focus, in grid cells.
    dist: Plane,
    /// Pixels per cell.
    g: usize,
    d: f32,
    /// Where pixel (0, 0) sits in the grid (the grid follows the whole output's cells).
    shift: (usize, usize),
}

impl Ramp {
    /// The share of the full blur pixel `(x, y)` in the window gets.
    fn at(&self, x: usize, y: usize) -> f32 {
        let (x, y) = (x + self.shift.0, y + self.shift.1);
        let g = self.g as f32;
        // bilinear in the grid, cell centres at +0.5
        let (fx, fy) = (((x as f32 + 0.5) / g - 0.5).max(0.0), ((y as f32 + 0.5) / g - 0.5).max(0.0));
        let (gw, gh) = (self.dist.width, self.dist.height);
        let (x0, y0) = ((fx as usize).min(gw - 1), (fy as usize).min(gh - 1));
        let (x1, y1) = ((x0 + 1).min(gw - 1), (y0 + 1).min(gh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let v = |x: usize, y: usize| self.dist.data.get(y * gw + x).copied().unwrap_or(f32::MAX);
        let top = v(x0, y0) + (v(x1, y0) - v(x0, y0)) * tx;
        let bot = v(x0, y1) + (v(x1, y1) - v(x0, y1)) * tx;
        let px = (top + (bot - top) * ty) * g;
        EDGE_BLUR + (1.0 - EDGE_BLUR) * smooth(0.0, self.d, px)
    }
}

/// The [`Ramp`] for `focus` over `d` pixels; `None` for a sharp cut (`d` 0) or nothing in focus.
/// Distances are chamfer distances (steps of 1 and √2 cells) on a grid of about
/// [`DISTANCE_CELLS`] along the photo's long edge (`px_per_long`: the cell size follows the
/// photo's scale, not the rendered window's, and its cells are the whole output's: `origin` is
/// where a window's pixel (0, 0) sits in it, so a zoomed view measures as the whole render does):
/// what is in focus are the cells mostly in focus.
fn transition_ramp(focus: &Plane, d: f32, px_per_long: f64, origin: (usize, usize)) -> Option<Ramp> {
    let (w, h) = (focus.width, focus.height);
    // (a NaN distance is no transition)
    if d.is_nan() || d <= 0.5 || w == 0 || h == 0 || focus.data.len() != w * h {
        return None;
    }
    let per_cell = px_per_long / DISTANCE_CELLS as f64;
    let g = if per_cell.is_finite() { (per_cell.ceil() as usize).clamp(1, w.max(h)) } else { 1 };
    let shift = (origin.0 % g, origin.1 % g);
    // the grid covers the window shifted into the whole output's cells
    let (gw, gh) = ((w + shift.0).div_ceil(g), (h + shift.1).div_ceil(g));
    let mut dist = Plane::new(gw, gh);
    // Each grid cell averages a disjoint patch. Keep the row-major accumulation
    // order within each cell so threshold decisions agree across thread counts.
    crate::for_rows(&mut dist.data, gw, |cy, row| {
        let y0 = (cy * g).saturating_sub(shift.1);
        let y1 = ((cy + 1) * g - shift.1).min(h);
        for (cx, cell) in row.iter_mut().enumerate() {
            let x0 = (cx * g).saturating_sub(shift.0);
            let x1 = ((cx + 1) * g - shift.0).min(w);
            let mut sum = 0.0f32;
            for y in y0..y1 {
                if let Some(values) = focus.data.get(y * w + x0..y * w + x1) {
                    for value in values {
                        sum += value;
                    }
                }
            }
            let count = (x1 - x0) * (y1 - y0);
            *cell = if sum / count as f32 > 0.5 { 0.0 } else { f32::MAX };
        }
    });
    if !dist.data.contains(&0.0) {
        return None;
    }
    let diag = std::f32::consts::SQRT_2;
    let at = |d: &Plane, x: isize, y: isize| {
        if x < 0 || y < 0 || x >= gw as isize || y >= gh as isize {
            f32::MAX
        } else {
            d.data.get(y as usize * gw + x as usize).copied().unwrap_or(f32::MAX)
        }
    };
    // forward then backward chamfer passes
    for y in 0..gh as isize {
        for x in 0..gw as isize {
            let c = at(&dist, x, y)
                .min(at(&dist, x - 1, y) + 1.0)
                .min(at(&dist, x, y - 1) + 1.0)
                .min(at(&dist, x - 1, y - 1) + diag)
                .min(at(&dist, x + 1, y - 1) + diag);
            if let Some(v) = dist.data.get_mut(y as usize * gw + x as usize) {
                *v = c;
            }
        }
    }
    for y in (0..gh as isize).rev() {
        for x in (0..gw as isize).rev() {
            let c = at(&dist, x, y)
                .min(at(&dist, x + 1, y) + 1.0)
                .min(at(&dist, x, y + 1) + 1.0)
                .min(at(&dist, x + 1, y + 1) + diag)
                .min(at(&dist, x - 1, y + 1) + diag);
            if let Some(v) = dist.data.get_mut(y as usize * gw + x as usize) {
                *v = c;
            }
        }
    }
    Some(Ramp { dist, g, d, shift })
}

/// Blur `img` by a circle of confusion `coc · r` pixels per pixel (`coc` 0..1, one per pixel), highlights expanded by
/// `boost` (0..1, [`Highlights`], picked on the photo exposed by `ev` stops) before they are spread and compressed
/// back after. `origin`: where `img`'s pixel (0, 0) sits in the whole output (a zoomed view's window), so the coarse
/// grids line up with the whole render's.
fn blur(img: &mut Rgb32f, coc: &[f32], r: f32, boost: f32, ev: f32, origin: (usize, usize), shape: &BokehShape) {
    let w = img.width;
    // highlights expanded before they are spread (the bokeh), compressed back after
    let hl = Highlights::new(boost, ev);
    let gain = |c: [f32; 3]| hl.as_ref().map_or(1.0, |hl| hl.gain(c));
    let levels = levels(img, coc, r, &gain, origin, shape);
    // each pixel between the two levels around its circle of confusion (level 0: the image)
    crate::for_rows(&mut img.data, w, |y, row| {
        for (x, px) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let c = coc.get(i).copied().unwrap_or(0.0);
            // in focus: untouched
            if !(c > 0.0) {
                continue;
            }
            let cur = *px;
            let sharp = match &hl {
                Some(hl) => cur.map(|v| v * hl.gain(cur)),
                None => cur,
            };
            let t = c * LEVELS as f32;
            let k = (t.floor().max(0.0) as usize).min(LEVELS - 1);
            let fr = (t - k as f32).clamp(0.0, 1.0);
            let at = |k: usize| match k {
                0 => sharp,
                k => levels.get(k - 1).map_or(sharp, |l| l.sample(x, y)),
            };
            let (a, b) = (at(k), at(k + 1));
            let v: [f32; 3] = std::array::from_fn(|ch| a[ch] + (b[ch] - a[ch]) * fr);
            *px = match &hl {
                Some(hl) => hl.compress(v),
                None => v,
            };
        }
    });
}

/// Boost: how much brighter the brightest highlights are made before they are spread, at Boost 100 (and compressed
/// back after, by the same curve: an even bright area keeps its brightness, a small light spread into a disc keeps
/// much of its own). (The device blur, which spreads upstream's plain gain, is used only at Boost 0: see
/// `classic_cpu_only`.)
pub const BOOST_GAIN: f32 = 40.0;
/// The exposed luminance at which Boost starts to expand highlights, and where it reaches [`BOOST_GAIN`].
const BOOST_FROM: f32 = 0.8;
const BOOST_FULL: f32 = 1.0;
/// Entries of [`Highlights`]' inverse table.
const BOOST_STEPS: usize = 4096;

/// Boost's highlight curve: a pixel of exposed luminance `x` is multiplied by `g(x) = 1 + a · smooth(x)` before the
/// blur, and the blurred value of exposed luminance `y` is brought back by the inverse of `F(x) = x · g(x)`. A lens
/// spreads a light's real energy, which a clipped (or nearly) highlight understates: this restores some of it, so
/// out-of-focus lights become bright discs, while an even area comes back as it was.
struct Highlights {
    a: f32,
    /// 2^exposure: the exposed photo's luminance over the scene-linear one.
    scale: f32,
    /// `inv[j]`: x with `F(x) = j / BOOST_STEPS · F(1)`.
    inv: Vec<f32>,
}

impl Highlights {
    /// The curve for Boost `boost` (0..1) on a photo at exposure `ev`; `None` at Boost 0 (nothing to do).
    fn new(boost: f32, ev: f32) -> Option<Highlights> {
        if !(boost.is_finite() && boost > 0.0) {
            return None;
        }
        let a = BOOST_GAIN * boost.min(1.0);
        let scale = if ev.is_finite() { 2f32.powf(ev.clamp(-10.0, 10.0)) } else { 1.0 };
        let f = |x: f32| x * (1.0 + a * smooth(BOOST_FROM, BOOST_FULL, x));
        let top = f(1.0);
        let inv = (0..=BOOST_STEPS)
            .map(|j| {
                let y = j as f32 / BOOST_STEPS as f32 * top;
                let (mut lo, mut hi) = (0f32, 1f32);
                for _ in 0..30 {
                    let mid = 0.5 * (lo + hi);
                    if f(mid) < y { lo = mid } else { hi = mid }
                }
                0.5 * (lo + hi)
            })
            .collect();
        Some(Highlights { a, scale, inv })
    }

    /// The multiplier of a pixel `c` (scene-linear) before the blur.
    fn gain(&self, c: [f32; 3]) -> f32 {
        let x = lightcraft_color::luminance_2020(c) * self.scale;
        if x.is_finite() { 1.0 + self.a * smooth(BOOST_FROM, BOOST_FULL, x) } else { 1.0 }
    }

    /// A blurred pixel `c` (of gained values) brought back to scene-linear values.
    fn compress(&self, c: [f32; 3]) -> [f32; 3] {
        let y = lightcraft_color::luminance_2020(c) * self.scale;
        if !(y.is_finite() && y > 1e-12) {
            return c;
        }
        let top = 1.0 + self.a;
        let x = if y >= top {
            y / top
        } else {
            let t = y / top * BOOST_STEPS as f32;
            let j = (t as usize).min(BOOST_STEPS - 1);
            let fr = t - j as f32;
            self.inv[j] + (self.inv[j + 1] - self.inv[j]) * fr
        };
        let k = x / y;
        c.map(|v| v * k)
    }
}

/// One disc blur, on a grid `f` times coarser than the image.
struct Level {
    img: Rgb32f,
    f: usize,
    /// Where image pixel (0, 0) sits on the grid's pixels (the whole output's cells).
    shift: (usize, usize),
}

impl Level {
    /// The blurred value at image pixel `(x, y)`.
    fn sample(&self, x: usize, y: usize) -> [f32; 3] {
        let f = self.f as f32;
        self.img.sample_bilinear(((x + self.shift.0) as f32 + 0.5) / f, ((y + self.shift.1) as f32 + 0.5) / f)
    }
}

/// Rows of the image per band of the one-pass level fill (at least; a band is never shorter than
/// the coarsest level's cells).
const BAND_ROWS: usize = 64;

/// One level's grid: radius `radius` pixels, cells `f` pixels wide, `lw × lh` of them, taking the
/// pixels whose circle of confusion lies in `lo..hi`.
struct Grid {
    radius: f32,
    f: usize,
    shift: (usize, usize),
    lw: usize,
    lh: usize,
    lo: f32,
    hi: f32,
}

/// What a band of image rows adds to one level: the cell rows from `cy_lo` on it touches.
#[derive(Default)]
struct BandCells {
    cy_lo: usize,
    cells: Vec<[f32; 4]>,
}

/// The [`LEVELS`] levels (level `k`, from 1: radius `k / LEVELS · r` pixels, the disc blur of the
/// pixels at least that far out of focus), filled in one pass over `img`: each pixel is read and
/// its `gain` computed once, then added to every level's cells.
fn levels(img: &Rgb32f, coc: &[f32], r: f32, gain: &(impl Fn([f32; 3]) -> f32 + Sync), origin: (usize, usize), shape: &BokehShape) -> Vec<Level> {
    crate::timed("lens blur levels", || levels_banded(img, coc, r, gain, origin, BAND_ROWS, shape))
}

/// [`levels`] with bands of at least `min_band` rows. Bands are fixed by the rows (aligned to the
/// whole output's), not by the threads, so the sums come out the same on any machine.
#[allow(clippy::too_many_arguments)]
fn levels_banded(
    img: &Rgb32f,
    coc: &[f32],
    r: f32,
    gain: &(impl Fn([f32; 3]) -> f32 + Sync),
    origin: (usize, usize),
    min_band: usize,
    shape: &BokehShape,
) -> Vec<Level> {
    let (w, h) = (img.width, img.height);
    let grids: Vec<Grid> = (1..=LEVELS)
        .map(|k| {
            let radius = r * k as f32 / LEVELS as f32;
            let (f, shift, lw, lh) = level_grid(w, h, radius, origin);
            Grid { radius, f, shift, lw, lh, lo: (k - 1) as f32 / LEVELS as f32, hi: k as f32 / LEVELS as f32 }
        })
        .collect();
    let band = grids.iter().map(|g| g.f).max().unwrap_or(1).max(min_band).max(1);
    // where the first band's boundary falls above row 0 (the bands follow the whole output's rows)
    let above = origin.1 % band;
    let count = if h == 0 { 0 } else { (h - 1 + above) / band + 1 };
    let mut bands: Vec<Vec<BandCells>> = (0..count).map(|_| Vec::new()).collect();
    crate::for_rows(&mut bands, 1, |bi, slot| {
        let Some(slot) = slot.first_mut() else { return };
        let y0 = (bi * band).saturating_sub(above);
        let y1 = ((bi + 1) * band).saturating_sub(above).min(h);
        *slot = grids
            .iter()
            .map(|g| {
                let cy_lo = (y0 + g.shift.1) / g.f;
                let cy_hi = (y1.saturating_sub(1) + g.shift.1) / g.f;
                BandCells { cy_lo, cells: vec![[0f32; 4]; g.lw.saturating_mul(cy_hi.saturating_sub(cy_lo) + 1)] }
            })
            .collect();
        // each pixel's gain, once for all the levels (NaN: left out, a non-finite pixel would
        // spread over the whole disc)
        let mut gains = vec![f32::NAN; w];
        for y in y0..y1 {
            let Some(pixels) = img.data.get(y * w..(y + 1) * w) else { continue };
            let cocs = coc.get(y * w..).unwrap_or(&[]);
            for (g0, c) in gains.iter_mut().zip(pixels) {
                *g0 = if c.iter().all(|v| v.is_finite()) { gain(*c) } else { f32::NAN };
            }
            for (g, bc) in grids.iter().zip(slot.iter_mut()) {
                let Some(base) = ((y + g.shift.1) / g.f).checked_sub(bc.cy_lo).map(|r| r * g.lw) else { continue };
                let Some(row) = bc.cells.get_mut(base..base + g.lw) else { continue };
                let (mut cx, mut rem) = (g.shift.0 / g.f, g.shift.0 % g.f);
                for ((c, d), g0) in pixels.iter().zip(cocs).zip(&gains) {
                    if !g0.is_nan()
                        && let Some(cell) = row.get_mut(cx)
                    {
                        let wt = FOCUS_WEIGHT + smooth(g.lo, g.hi, *d);
                        let gw = g0 * wt;
                        *cell = [cell[0] + c[0] * gw, cell[1] + c[1] * gw, cell[2] + c[2] * gw, cell[3] + wt];
                    }
                    rem += 1;
                    if rem == g.f {
                        rem = 0;
                        cx += 1;
                    }
                }
            }
        }
    });
    // each level's band partials, in band order, moved out so a level's are freed once it is summed
    let mut parts: Vec<Vec<BandCells>> = (0..grids.len()).map(|_| Vec::with_capacity(bands.len())).collect();
    for band in bands {
        for (level, bc) in parts.iter_mut().zip(band) {
            level.push(bc);
        }
    }
    grids
        .iter()
        .zip(parts)
        .map(|(g, parts)| {
            let mut cells = vec![[0f32; 4]; g.lw * g.lh];
            // one past the last cell row a band's partial holds
            let end = |bc: &BandCells| bc.cy_lo + bc.cells.len().checked_div(g.lw).unwrap_or(0);
            // a cell row is the sum of what the bands (in order) added to it; the bands' cell rows
            // only grow, so the ones that reach row `cy` (one or two) are found by bisection
            crate::for_rows(&mut cells, g.lw, |cy, row| {
                let first = parts.partition_point(|bc| end(bc) <= cy);
                for bc in parts.get(first..).unwrap_or(&[]).iter().take_while(|bc| bc.cy_lo <= cy) {
                    let Some(part) = cy.checked_sub(bc.cy_lo).and_then(|r| bc.cells.get(r * g.lw..(r + 1) * g.lw)) else { continue };
                    for (cell, p) in row.iter_mut().zip(part) {
                        *cell = std::array::from_fn(|c| cell[c] + p[c]);
                    }
                }
            });
            drop(parts);
            let rho = g.radius / g.f as f32;
            let img = if shape.plain() { disc(&cells, g.lw, g.lh, rho) } else { shaped(&cells, g.lw, g.lh, rho, g.f, g.shift, origin, shape) };
            Level { img, f: g.f, shift: g.shift }
        })
        .collect()
}

/// LightCraft Classic: the shape of the global blur's kernel: its Bokeh and Cat Eye, and the whole output's size (Cat
/// Eye turns and grows with the distance from the frame's centre).
#[derive(Clone, Copy, Debug)]
struct BokehShape {
    bokeh: Bokeh,
    /// 0..1.
    cat_eye: f32,
    /// The whole output's size in pixels (a zoomed view's window sits in it at the blur's `origin`).
    full: (f32, f32),
}

impl BokehShape {
    /// The even disc (upstream's kernel).
    const CIRCLE: BokehShape = BokehShape { bokeh: Bokeh::Circle, cat_eye: 0.0, full: (1.0, 1.0) };

    /// The shape of `s`'s Lens Blur for a `w × h` output of `frame`.
    fn of(s: &DevelopSettings, frame: &Frame, w: usize, h: usize) -> BokehShape {
        let b = &s.lens_blur;
        let cat_eye = if b.cat_eye.is_finite() { (b.cat_eye / 100.0).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let full = frame.view.map_or((w as f32, h as f32), |v| (v.full_w as f32, v.full_h as f32));
        BokehShape { bokeh: b.bokeh, cat_eye, full }
    }

    /// Whether this is the even disc, which [`disc`] blurs.
    fn plain(&self) -> bool {
        self.bokeh == Bokeh::Circle && self.cat_eye <= 0.0
    }
}

/// [`BokehShape`]'s weight at `(x, y)` in units of the kernel's radius (0 outside it).
fn bokeh_weight(b: Bokeh, x: f32, y: f32) -> f32 {
    let r2 = x * x + y * y;
    match b {
        Bokeh::Circle => (r2 <= 1.0) as u8 as f32,
        // a soap bubble: the rim bright, as a lens with strong spherical aberration renders a light
        Bokeh::Bubble => {
            if r2 <= 1.0 { 1.0 + 2.5 * r2 * r2 * r2 } else { 0.0 }
        }
        // five straight blades: a pentagon (a corner up) of the disc's area
        Bokeh::Blade => {
            const R: f32 = 1.149;
            let apothem = R * (std::f32::consts::PI / 5.0).cos();
            let inside = (0..5).all(|k| {
                let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI / 5.0 + k as f32 * std::f32::consts::TAU / 5.0;
                x * a.cos() - y * a.sin() <= apothem
            });
            inside as u8 as f32
        }
        // a mirror lens: a ring, its hole 0.6 of it
        Bokeh::Ring => (r2 <= 1.0 && r2 >= 0.36) as u8 as f32,
        // an anamorphic lens: an upright oval
        Bokeh::Anamorphic => ((x / 0.62) * (x / 0.62) + y * y <= 1.0) as u8 as f32,
    }
}

/// One row piece of a kernel: on row `dy`, cells `x0..x1` (relative to the pixel), each weighted `w`.
#[derive(Clone, Copy, Debug)]
struct Run {
    dy: isize,
    x0: isize,
    x1: isize,
    w: f64,
}

/// The kernel of `b` at radius `rho` cells, cut by the disc around `cut` (in units of `rho`) when given (Cat Eye), as
/// runs of even weight; cells on the edge get the share of them inside.
fn kernel(b: Bokeh, rho: f32, cut: Option<(f32, f32)>) -> Vec<Run> {
    const SS: usize = 4;
    let rho = if rho.is_finite() { rho.max(0.25) } else { 0.25 };
    let n = rho.ceil() as isize + 1;
    let mut runs = Vec::new();
    for dy in -n..=n {
        let mut row: Vec<f64> = Vec::with_capacity((2 * n + 1) as usize);
        for dx in -n..=n {
            let mut acc = 0.0f32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let (px, py) = ((dx as f32 - 0.5 + (sx as f32 + 0.5) / SS as f32) / rho, (dy as f32 - 0.5 + (sy as f32 + 0.5) / SS as f32) / rho);
                    let kept = cut.is_none_or(|(cx, cy)| (px - cx) * (px - cx) + (py - cy) * (py - cy) <= 1.0);
                    if kept {
                        acc += bokeh_weight(b, px, py);
                    }
                }
            }
            row.push(f64::from(acc) / (SS * SS) as f64);
        }
        // runs of (nearly) the same weight
        let mut x = 0usize;
        while x < row.len() {
            let w = row[x];
            let mut e = x + 1;
            while e < row.len() && (row[e] - w).abs() <= 0.02 * w.max(1e-9) {
                e += 1;
            }
            if w > 1e-6 {
                let mean = row[x..e].iter().sum::<f64>() / (e - x) as f64;
                runs.push(Run { dy, x0: x as isize - n, x1: e as isize - n, w: mean });
            }
            x = e;
        }
    }
    runs
}

/// Cat Eye kernels: by direction ([`CAT_ANGLES`]) and distance from the centre ([`CAT_STEPS`]).
const CAT_ANGLES: usize = 16;
const CAT_STEPS: usize = 3;

/// [`disc`] for a [`BokehShape`] other than the plain disc. `f`, `shift` and `origin` place the grid's cells in the
/// whole output, for Cat Eye.
#[allow(clippy::too_many_arguments)]
fn shaped(cells: &[[f32; 4]], lw: usize, lh: usize, rho: f32, f: usize, shift: (usize, usize), origin: (usize, usize), shape: &BokehShape) -> Rgb32f {
    let stride = lw + 1;
    let mut pre = vec![[0f64; 4]; stride * lh];
    crate::for_rows(&mut pre, stride, |y, p| {
        let Some(row) = cells.get(y * lw..(y + 1) * lw) else { return };
        let mut acc = [0f64; 4];
        for (x, c) in row.iter().enumerate() {
            for ch in 0..4 {
                acc[ch] += c[ch] as f64;
            }
            if let Some(slot) = p.get_mut(x + 1) {
                *slot = acc;
            }
        }
    });
    let rho = if rho.is_finite() { rho.clamp(0.0, lw.max(lh) as f32 + 1.0) } else { 0.0 };
    // the kernels: the shape, then (Cat Eye) the shape cut by a disc moved out from the centre, more toward the corners
    let mut kernels = vec![kernel(shape.bokeh, rho, None)];
    if shape.cat_eye > 0.0 {
        for step in 1..=CAT_STEPS {
            for a in 0..CAT_ANGLES {
                let ang = a as f32 / CAT_ANGLES as f32 * std::f32::consts::TAU;
                let d = 1.1 * shape.cat_eye * step as f32 / CAT_STEPS as f32;
                kernels.push(kernel(shape.bokeh, rho, Some((d * ang.cos(), d * ang.sin()))));
            }
        }
    }
    let (fw, fh) = (shape.full.0.max(1.0), shape.full.1.max(1.0));
    let half_diag = (fw * fw + fh * fh).sqrt() * 0.5;
    let fz = f as f32;
    let which = |cx: usize, cy: usize| -> usize {
        if kernels.len() == 1 {
            return 0;
        }
        // the cell's centre in the whole output
        let px = (cx as f32 + 0.5) * fz - shift.0 as f32 + origin.0 as f32 - fw * 0.5;
        let py = (cy as f32 + 0.5) * fz - shift.1 as f32 + origin.1 as f32 - fh * 0.5;
        let m = ((px * px + py * py).sqrt() / half_diag).clamp(0.0, 1.0);
        let step = (m * CAT_STEPS as f32).round() as usize;
        if step == 0 {
            return 0;
        }
        let a = py.atan2(px).rem_euclid(std::f32::consts::TAU);
        let ai = ((a / std::f32::consts::TAU * CAT_ANGLES as f32).round() as usize) % CAT_ANGLES;
        1 + (step.min(CAT_STEPS) - 1) * CAT_ANGLES + ai
    };
    let mut out = Rgb32f::new(lw, lh);
    let (lwi, lhi) = (lw as isize, lh as isize);
    crate::for_rows(&mut out.data, lw, |y, row| {
        for (x, px) in row.iter_mut().enumerate() {
            let runs = &kernels[which(x, y)];
            let x = x as isize;
            let mut acc = [0f64; 4];
            for run in runs {
                let yy = y as isize + run.dy;
                if yy < 0 || yy >= lhi {
                    continue;
                }
                let base = yy as usize * stride;
                let (a, b) = ((x + run.x0).clamp(0, lwi), (x + run.x1).clamp(0, lwi));
                if a < b
                    && let (Some(pa), Some(pb)) = (pre.get(base + a as usize), pre.get(base + b as usize))
                {
                    for ch in 0..4 {
                        acc[ch] += run.w * (pb[ch] - pa[ch]);
                    }
                }
            }
            *px = if acc[3] > 0.0 { std::array::from_fn(|c| (acc[c] / acc[3]) as f32) } else { [0.0; 3] };
        }
    });
    out
}

/// Grid scale (pixels per cell), window shift within the grid, and grid width and height for
/// one disc level.
pub fn level_grid(w: usize, h: usize, radius: f32, origin: (usize, usize)) -> (usize, (usize, usize), usize, usize) {
    let at_least = ((w as f64 * h as f64) / MAX_CELLS as f64).sqrt().ceil() as usize;
    let max_edge = w.max(h).max(1);
    let mut f = ((radius / DISC_CELLS).ceil() as usize).max(at_least).clamp(1, max_edge);
    loop {
        let shift = (origin.0 % f, origin.1 % f);
        let (lw, lh) = (w.saturating_add(shift.0).div_ceil(f), h.saturating_add(shift.1).div_ceil(f));
        if lw.saturating_mul(lh) <= MAX_CELLS || f == max_edge {
            return (f, shift, lw, lh);
        }
        f = f.saturating_add(1);
    }
}

/// The normalized disc blur of radius `rho` cells of weighted sums `cells` (`[r·w, g·w, b·w, w]`,
/// `lw × lh`): per row of the disc, a span read from that row's prefix sums, its two end cells
/// weighted by the fraction of them inside.
fn disc(cells: &[[f32; 4]], lw: usize, lh: usize, rho: f32) -> Rgb32f {
    let stride = lw + 1;
    let mut pre = vec![[0f64; 4]; stride * lh];
    crate::for_rows(&mut pre, stride, |y, p| {
        let Some(row) = cells.get(y * lw..(y + 1) * lw) else { return };
        let mut acc = [0f64; 4];
        for (x, c) in row.iter().enumerate() {
            for ch in 0..4 {
                acc[ch] += c[ch] as f64;
            }
            if let Some(slot) = p.get_mut(x + 1) {
                *slot = acc;
            }
        }
    });
    // (a disc past the grid reads nothing more)
    let rho = if rho.is_finite() { rho.clamp(0.0, lw.max(lh) as f32 + 1.0) } else { 0.0 };
    let n = rho.ceil() as isize;
    let spans: Vec<(isize, isize, f64)> = (-n..=n)
        .filter_map(|dy| {
            let q = rho * rho - (dy * dy) as f32;
            (q >= 0.0).then(|| {
                let hw = q.sqrt();
                (dy, hw.floor() as isize, (hw - hw.floor()) as f64)
            })
        })
        .collect();
    let mut out = Rgb32f::new(lw, lh);
    let (lwi, lhi) = (lw as isize, lh as isize);
    crate::for_rows(&mut out.data, lw, |y, row| {
        for (x, px) in row.iter_mut().enumerate() {
            let x = x as isize;
            let mut acc = [0f64; 4];
            for &(dy, hw, fr) in &spans {
                let yy = y as isize + dy;
                if yy < 0 || yy >= lhi {
                    continue;
                }
                let base = yy as usize * stride;
                let (a, b) = ((x - hw).max(0), (x + hw + 1).min(lwi));
                if a < b
                    && let (Some(pa), Some(pb)) = (pre.get(base + a as usize), pre.get(base + b as usize))
                {
                    for ch in 0..4 {
                        acc[ch] += pb[ch] - pa[ch];
                    }
                }
                if fr > 0.0 {
                    for xx in [x - hw - 1, x + hw + 1] {
                        if xx >= 0
                            && xx < lwi
                            && let Some(c) = cells.get(yy as usize * lw + xx as usize)
                        {
                            for ch in 0..4 {
                                acc[ch] += fr * c[ch] as f64;
                            }
                        }
                    }
                }
            }
            *px = if acc[3] > 0.0 { std::array::from_fn(|c| (acc[c] / acc[3]) as f32) } else { [0.0; 3] };
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::{MaskComponent, MaskOp};
    use lightcraft_geom::Point;

    thread_local! {
        /// How many subject estimates this thread has made.
        pub(super) static ESTIMATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Settings with the lens blur switched on at `amount`.
    fn on(amount: f64) -> DevelopSettings {
        let mut s = DevelopSettings::default();
        s.lens_blur.enabled = true;
        s.lens_blur.amount = amount;
        s
    }

    /// A frame for a `w × h` source rendered at its own size.
    fn frame(s: &DevelopSettings, w: usize, h: usize) -> Frame {
        Frame::new(w, h, s, true)
    }

    /// A radial mask around the centre (radius `r`, long-edge units).
    fn centre_mask(id: u32, r: f64) -> Mask {
        let mut m = Mask { id, ..Mask::default() };
        m.components.push(MaskComponent {
            name: None,
            op: MaskOp::Add,
            invert: false,
            shape: MaskShape::Radial { center: Point::new(0.5, 0.5), rx: r, ry: r, angle: 0.0, feather: 0.0, invert: false },
        });
        m
    }

    /// A black image with one bright point at `(px, py)` and white stripes in the left third.
    fn scene(w: usize, h: usize, px: usize, py: usize) -> Rgb32f {
        let mut img = Rgb32f::from_fn(w, h, |x, _| if x < w / 3 && x % 4 < 2 { [0.6; 3] } else { [0.02; 3] });
        img.set(px, py, [4.0; 3]);
        img
    }

    /// On a 60 MP export, the strongest global and per-mask settings keep a fixed-size disc kernel
    /// and every level's coarse grid within its cell budget, including an offset render window.
    #[test]
    fn large_image_blur_work_is_bounded() {
        let (w, h) = (9500, 6316);
        let long_edge = w.max(h) as f64;
        let s = on(100.0);
        let r = radius_px(&s, long_edge);
        assert!((r - (MAX_RADIUS * long_edge) as f32).abs() < 1e-3);

        let mut mask = Mask::default();
        mask.adjust.lens_blur = 100.0;
        assert!((mask_radius_px(&mask, long_edge) - r).abs() < 1e-3);

        let mut total_cells = 0usize;
        for k in 1..=LEVELS {
            let radius = r * k as f32 / LEVELS as f32;
            let (f, _, lw, lh) = level_grid(w, h, radius, (17, 29));
            let cells = lw.saturating_mul(lh);
            assert!(cells <= MAX_CELLS, "level {k}: {lw} × {lh} = {cells}");
            total_cells = total_cells.saturating_add(cells);
            assert!(radius / f as f32 <= DISC_CELLS);
        }
        assert!(total_cells <= LEVELS * MAX_CELLS);

        let (_, _, lw, lh) = level_grid(w, h, r, (w - 1, h - 1));
        assert!(lw.saturating_mul(lh) <= MAX_CELLS, "offset window: {lw} × {lh}");
    }

    /// Estimating the subject resamples the whole photo, so a drag of a slider that comes after the blur (its stage is
    /// cached) must not do it again (#5346); a change to the blur does.
    #[test]
    fn a_render_whose_blurred_stage_is_cached_makes_no_subject_estimate() {
        use crate::{RenderRequest, SourceInfo, StageCache, render, render_cached};
        let src = std::sync::Arc::new(Rgb32f::from_fn(96, 64, |x, y| if (32..64).contains(&x) && y > 16 { [0.6; 3] } else { [0.1; 3] }));
        let (info, req, cache) = (SourceInfo::default(), RenderRequest::fit(96, 64), StageCache::default());
        let made = |s: &DevelopSettings| {
            let before = ESTIMATES.with(std::cell::Cell::get);
            let image = render_cached(&src, &info, s, &req, &cache).image;
            let made = ESTIMATES.with(std::cell::Cell::get) - before;
            assert_eq!(image, render(&src, &info, s, &req).image);
            made
        };
        let mut s = on(60.0);
        assert_eq!(made(&s), 1);
        s.light.exposure = 1.0;
        assert_eq!(made(&s), 0, "exposure comes after the blur");
        s.lens_blur.amount = 30.0;
        assert_eq!(made(&s), 1, "another blur");
    }

    /// The exposure moves what a luminance range selects, so a blur that follows one is rendered again.
    #[test]
    fn a_cached_blur_follows_the_exposure_its_mask_selects_on() {
        use crate::{RenderRequest, SourceInfo, StageCache, render, render_cached};
        let src = std::sync::Arc::new(Rgb32f::from_fn(96, 64, |x, y| if (x / 4 + y / 4) % 2 == 0 { [0.6; 3] } else { [0.3; 3] }));
        let shape = MaskShape::LuminanceRange { lo: 0.5, hi: 1.0, lo_feather: 0.1, hi_feather: 0.1 };
        let range = Mask { id: 7, components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape }], ..Mask::default() };
        let mut focused = on(60.0);
        focused.lens_blur.focus_mask = Some(7);
        focused.lens_blur.transition = 0.0;
        focused.masks.push(range.clone());
        let mut blurring = DevelopSettings::default();
        blurring.masks.push(range);
        blurring.masks[0].adjust.lens_blur = 60.0;
        for (name, mut s) in [("focus mask", focused), ("blurring mask", blurring)] {
            let (info, req, cache) = (SourceInfo::default(), RenderRequest::fit(96, 64), StageCache::default());
            render_cached(&src, &info, &s, &req, &cache);
            // the range takes in both tones before, neither after
            s.light.exposure = -5.0;
            assert!(render_cached(&src, &info, &s, &req, &cache).image == render(&src, &info, &s, &req).image, "{name}");
        }
    }

    #[test]
    fn a_negatives_subject_is_estimated_on_the_positive() {
        use crate::negative::{positive, scan_of};
        // stripes on the scan that both convert to white: contrast everywhere on the scan, none
        // in the positive
        let (a, b) = (scan_of([1.0; 3]), scan_of([1.4; 3]));
        let scan = Rgb32f::from_fn(384, 256, |x, _| if x % 8 < 4 { a } else { b });
        let off = on(50.0);
        let mut converting = off.clone();
        converting.negative.enabled = true;
        let estimate = |img: &Rgb32f, s: &DevelopSettings| subject_estimate(img, s, None).unwrap().plane.data;
        let apart = |p: &[f32], q: &[f32]| p.iter().zip(q).map(|(p, q)| (p - q).abs()).fold(0.0f32, f32::max);
        let of_positive = estimate(&positive(&scan, &converting), &off);
        assert!(apart(&of_positive, &estimate(&scan, &off)) > 0.5, "the fixture tells the scan from the positive");
        assert!(apart(&estimate(&scan, &converting), &of_positive) < 0.05);
    }

    #[test]
    fn a_negatives_subject_point_is_found_on_the_positive() {
        use crate::negative::{positive, scan_of};
        // stripes on the scan that both convert to white, and one off-centre square that stays
        // grey: the positive's only contrast is the square
        let (a, b, square) = (scan_of([1.0; 3]), scan_of([1.4; 3]), scan_of([0.5; 3]));
        let scan = Rgb32f::from_fn(384, 256, |x, y| {
            if (276..346).contains(&x) && (141..205).contains(&y) {
                square
            } else if x % 8 < 4 {
                a
            } else {
                b
            }
        });
        let off = on(50.0);
        let mut converting = off.clone();
        converting.negative.enabled = true;
        let point = |img: &Rgb32f, s: &DevelopSettings| subject_point(img, s, None).unwrap();
        let apart = |p: Point, q: Point| (p.x - q.x).hypot(p.y - q.y);
        let of_positive = point(&positive(&scan, &converting), &off);
        assert!(apart(of_positive, point(&scan, &off)) > 0.1, "the fixture tells the scan from the positive");
        assert!(apart(point(&scan, &converting), of_positive) < 0.05);
    }

    /// Switched off, at Amount 0 or with the section's eye closed, the photo is untouched.
    #[test]
    fn off_amount_zero_or_section_hidden_changes_nothing() {
        let img = scene(64, 48, 50, 10);
        for s in [DevelopSettings::default(), on(0.0), {
            let mut s = on(80.0);
            s.set_section_enabled("lensBlur", false);
            s
        }] {
            let mut out = img.clone();
            apply(&mut out, &s, &frame(&s, 64, 48), 64.0, None);
            assert_eq!(out, img);
            assert_eq!(key(&s, 1), "");
        }
    }

    /// An out-of-focus point of light spreads into a disc of the expected radius and keeps its energy.
    #[test]
    fn out_of_focus_point_becomes_a_disc_and_keeps_its_energy() {
        let (w, h) = (200, 200);
        let mut s = on(100.0);
        // in focus: a small disc in the middle; the point sits far outside it
        s.masks.push(centre_mask(7, 0.05));
        s.lens_blur.focus_mask = Some(7);
        let mut img = Rgb32f::filled(w, h, [0.0; 3]);
        img.set(40, 40, [100.0; 3]);
        let before: f32 = img.data.iter().map(|c| c[1]).sum();
        apply(&mut img, &s, &frame(&s, w, h), w as f64, None);
        let r = radius_px(&s, w as f64);
        assert!((r - 7.0).abs() < 1e-3, "{r}");
        // spread over a disc: inside it lit, well outside it dark, the centre no longer a spike
        let at = |x: usize, y: usize| img.get(x, y)[1];
        assert!(at(40, 40) < 10.0, "{}", at(40, 40));
        for (x, y) in [(44, 40), (40, 36), (37, 43)] {
            assert!(at(x, y) > 0.2, "({x}, {y}) {}", at(x, y));
        }
        for (x, y) in [(52, 40), (40, 28), (50, 50)] {
            assert!(at(x, y) < 0.05, "({x}, {y}) {}", at(x, y));
        }
        let after: f32 = img.data.iter().map(|c| c[1]).sum();
        assert!((after - before).abs() / before < 0.15, "{before} → {after}");
    }

    /// What is in focus stays sharp, and its brightness doesn't bleed into the blurred background as a halo.
    #[test]
    fn the_focus_stays_sharp_and_does_not_bleed_into_the_background() {
        let (w, h) = (160, 160);
        let mut s = on(100.0);
        s.masks.push(centre_mask(3, 0.2));
        s.lens_blur.focus_mask = Some(3);
        // a bright subject filling the focus (a disc of 30 px; the focus is 32 px), grey stripes
        // around it
        let mut img = Rgb32f::from_fn(w, h, |x, y| {
            let d = ((x as f32 + 0.5 - 80.0).powi(2) + (y as f32 + 0.5 - 80.0).powi(2)).sqrt();
            if d < 30.0 {
                [2.0; 3]
            } else if x % 4 < 2 {
                [0.3; 3]
            } else {
                [0.1; 3]
            }
        });
        let src = img.clone();
        apply(&mut img, &s, &frame(&s, w, h), w as f64, None);
        // the subject is untouched
        assert_eq!(img.get(80, 80), src.get(80, 80));
        assert_eq!(img.get(60, 70), src.get(60, 70));
        // the background's stripes are smoothed out…
        let row: Vec<f32> = (4..40).map(|x| img.get(x, 10)[1]).collect();
        let (lo, hi) = row.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(hi - lo < 0.04, "{lo}..{hi}");
        // …to their mean, also 5 px from the bright subject (within the blur's reach): no halo
        let near = img.get(45, 80)[1];
        assert!((near - 0.2).abs() < 0.04, "{near}");
    }

    /// Boost brightens the blurred highlights only: a mid-grey background stays as it is.
    #[test]
    fn boost_brightens_bokeh_only() {
        let (w, h) = (120, 120);
        let mut s = on(60.0);
        s.masks.push(centre_mask(1, 0.05));
        s.lens_blur.focus_mask = Some(1);
        let mut img = Rgb32f::filled(w, h, [0.1; 3]);
        img.set(20, 20, [8.0; 3]);
        let (mut plain, mut boosted) = (img.clone(), img.clone());
        apply(&mut plain, &s, &frame(&s, w, h), w as f64, None);
        s.lens_blur.boost = 100.0;
        apply(&mut boosted, &s, &frame(&s, w, h), w as f64, None);
        assert!(boosted.get(22, 20)[0] > plain.get(22, 20)[0] * 2.0, "{} vs {}", boosted.get(22, 20)[0], plain.get(22, 20)[0]);
        // a mid-grey background stays as it is
        assert!((boosted.get(100, 100)[0] - plain.get(100, 100)[0]).abs() < 1e-4);
    }

    /// A point light spreads into a disc with a crisp rim (it was a soft blob: the coarse disc grid's cells smeared
    /// the rim over about a fifth of the radius).
    #[test]
    fn a_point_light_becomes_a_crisp_disc() {
        for (r, lr) in [(40.0, 3.0), (70.0, 4.0), (20.0, 2.0)] {
            let (width, flat, _, energy) = super::photos::disc_profile(400, r, lr, 1.0, 0.02, 0.0, 0.0);
            assert!(width < 0.17, "radius {r}: the rim spans {width:.3} of the radius");
            assert!(flat > 0.9, "radius {r}: the disc is even inside ({flat:.2})");
            assert!((energy - 1.0).abs() < 0.01, "radius {r}: the light keeps its energy ({energy:.3})");
        }
    }

    /// Boost turns a clipped light into a bright disc but leaves an even bright area as bright as it was (it used to
    /// multiply every highlight, so a bright wall came out more than twice as bright); it picks the highlights of the
    /// photo as exposed.
    #[test]
    fn boost_brightens_lights_and_keeps_bright_areas() {
        let disc = |boost: f32, v: f32, ev: f32| super::photos::disc_profile(300, 40.0, 3.0, v, 0.02, boost, ev).2;
        let (plain, half, full) = (disc(0.0, 1.0, 0.0), disc(0.5, 1.0, 0.0), disc(1.0, 1.0, 0.0));
        assert!(half > plain * 3.0 && full > half * 1.5, "a clipped light's disc: {plain:.3}, {half:.3}, {full:.3}");
        // a light that is clipped only once exposed (+2 stops) is boosted too; unexposed, it is not
        let (dim, dim_exposed) = (disc(1.0, 0.25, 0.0) / disc(0.0, 0.25, 0.0), disc(1.0, 0.25, 2.0) / disc(0.0, 0.25, 2.0));
        assert!(dim < 1.05 && dim_exposed > 3.0, "boost picks the exposed highlights: {dim:.2}, {dim_exposed:.2}");
        for boost in [0.5, 1.0] {
            let n = 200;
            let mut img = Rgb32f::from_fn(n, n, |x, _| if x < n / 2 { [0.9, 0.8, 0.5] } else { [0.05; 3] });
            blur(&mut img, &vec![1.0; n * n], 20.0, boost, 0.0, (0, 0), &BokehShape::CIRCLE);
            let p = img.get(40, 100);
            assert!((p[0] - 0.9).abs() < 0.01 && (p[2] - 0.5).abs() < 0.01, "boost {boost}: the wall stays as it was: {p:?}");
        }
    }

    /// A small preview and a full-size export blur alike (the radius is relative to the long edge).
    #[test]
    fn previews_and_exports_blur_alike() {
        // the same photo at two sizes: the blur scales with the long edge
        let s = on(100.0);
        let big = scene(240, 180, 200, 30);
        let small = Rgb32f::from_fn(120, 90, |x, y| {
            let p = |dx, dy| big.get(2 * x + dx, 2 * y + dy);
            let q = [p(0, 0), p(1, 0), p(0, 1), p(1, 1)];
            std::array::from_fn(|c| q.iter().map(|v| v[c]).sum::<f32>() / 4.0)
        });
        let (mut a, mut b) = (big.clone(), small.clone());
        apply(&mut a, &s, &frame(&s, 240, 180), 240.0, None);
        apply(&mut b, &s, &frame(&s, 120, 90), 120.0, None);
        let mut diff = 0.0;
        for y in 0..90 {
            for x in 0..120 {
                let d = a.get(2 * x, 2 * y)[1] - b.get(x, y)[1];
                diff += d.abs();
            }
        }
        let mean = diff / (120.0 * 90.0);
        assert!(mean < 0.02, "{mean}");
    }

    /// Brush Refinement: a Focus stroke keeps what it covers sharp, a Blur stroke blurs what it
    /// covers even inside the focus.
    #[test]
    fn focus_and_blur_brushes_refine_the_focus() {
        let (w, h) = (160, 120);
        let img = Rgb32f::from_fn(w, h, |x, _| if x % 4 < 2 { [0.3; 3] } else { [0.1; 3] });
        let mut s = on(100.0);
        // in focus: the middle
        s.masks.push(centre_mask(5, 0.15));
        s.lens_blur.focus_mask = Some(5);
        let dab = |x: f64, y: f64| BrushStroke { points: vec![Point::new(x, y)], size: 0.08, feather: 0.0, ..BrushStroke::default() };
        // Focus brush on the top-left corner (out of focus otherwise), Blur brush on the centre
        s.lens_blur.focus_strokes.push(dab(0.1, 0.12));
        s.lens_blur.blur_strokes.push(dab(0.5, 0.5));
        let mut out = img.clone();
        apply(&mut out, &s, &frame(&s, w, h), w as f64, None);
        let stripes = |o: &Rgb32f, cx: usize, cy: usize| {
            let v: Vec<f32> = (cx - 4..cx + 4).map(|x| o.get(x, cy)[1]).collect();
            v.iter().fold(f32::MIN, |a, b| a.max(*b)) - v.iter().fold(f32::MAX, |a, b| a.min(*b))
        };
        // the corner the Focus brush painted keeps its stripes; one it didn't is smooth
        assert!(stripes(&out, 16, 14) > 0.15, "{}", stripes(&out, 16, 14));
        assert!(stripes(&out, 140, 100) < 0.05, "{}", stripes(&out, 140, 100));
        // the centre is in focus, but the Blur brush wins
        assert!(stripes(&out, 80, 60) < 0.05, "{}", stripes(&out, 80, 60));
        // without the strokes, the centre stays sharp
        let mut plain = s.clone();
        plain.lens_blur.focus_strokes.clear();
        plain.lens_blur.blur_strokes.clear();
        let mut out = img.clone();
        apply(&mut out, &plain, &frame(&plain, w, h), w as f64, None);
        assert!(stripes(&out, 80, 60) > 0.15);
        assert_ne!(key(&plain, 1), key(&s, 1));
    }

    /// Without a focus mask, a fixed shape keeps a circle, a wide or a tall oval sharp in the
    /// middle: a wide one reaches farther sideways than up, a tall one the other way round.
    #[test]
    fn fixed_focus_shapes() {
        use lightcraft_develop::FocusShape;
        let (w, h) = (300, 300);
        let s0 = on(100.0);
        let fr = frame(&s0, w, h);
        let img = Rgb32f::filled(w, h, [0.2; 3]);
        let alpha = |shape: FocusShape| {
            let mut s = s0.clone();
            s.lens_blur.shape = shape;
            focus(&img, &s, &fr, None)
        };
        // sideways and upwards from the centre, 0.2 of the long edge away
        let side = |a: &Plane| a.get(150 + 60, 150);
        let up = |a: &Plane| a.get(150, 150 - 60);
        let (round, wide, tall) = (alpha(FocusShape::Round), alpha(FocusShape::Wide), alpha(FocusShape::Tall));
        for a in [&round, &wide, &tall] {
            assert!(a.get(150, 150) > 0.99, "the middle is in focus");
            assert!(a.get(5, 5) < 0.01, "a corner isn't");
        }
        assert!((side(&round) - up(&round)).abs() < 0.05);
        assert!(side(&wide) > 0.9 && up(&wide) < 0.1, "{} {}", side(&wide), up(&wide));
        assert!(up(&tall) > 0.9 && side(&tall) < 0.1, "{} {}", side(&tall), up(&tall));
        // moved and resized: the area follows; hostile values are tamed
        let mut s = s0.clone();
        s.lens_blur.shape = FocusShape::Round;
        s.lens_blur.area = Some(lightcraft_develop::FocusArea { center: Point::new(0.2, 0.2), rx: 0.1, ry: 0.1 });
        let a = focus(&img, &s, &fr, None);
        assert!(a.get(60, 60) > 0.99 && a.get(150, 150) < 0.01, "moved to the top left");
        s.lens_blur.area = Some(lightcraft_develop::FocusArea { center: Point::new(f64::NAN, 9e9), rx: f64::INFINITY, ry: -3.0 });
        let a = focus(&img, &s, &fr, None);
        assert!(a.data.iter().all(|v| v.is_finite()));
        // an unknown shape in the JSON reads as Auto (never an error)
        let b: lightcraft_develop::LensBlur = serde_json::from_value(serde_json::json!({"shape": "hexagon"})).unwrap();
        assert_eq!(b.shape, FocusShape::Auto);
    }

    /// With a Transition the blur grows with the distance from the focus, as a lens renders what
    /// is near the subject: soft right beside it, full far away. At 0 it is a sharp cut.
    #[test]
    fn the_blur_grows_away_from_the_focus() {
        let (w, h) = (400, 200);
        // wide stripes: how much of them a blur leaves says how large it is
        let img = Rgb32f::from_fn(w, h, |x, _| if (x / 12) % 2 == 0 { [0.3; 3] } else { [0.1; 3] });
        let mut s = on(100.0);
        // in focus: a disc left of centre
        let mut m = centre_mask(2, 0.08);
        if let MaskShape::Radial { center, .. } = &mut m.components[0].shape {
            *center = Point::new(0.2, 0.5);
        }
        s.masks.push(m);
        s.lens_blur.focus_mask = Some(2);
        // how much detail is left (stripe contrast) around x, on the middle row
        let detail = |o: &Rgb32f, x: usize| {
            let v: Vec<f32> = (x - 12..x + 12).map(|x| o.get(x, 100)[1]).collect();
            v.iter().fold(f32::MIN, |a, b| a.max(*b)) - v.iter().fold(f32::MAX, |a, b| a.min(*b))
        };
        let render = |t: f64| {
            let mut s = s.clone();
            s.lens_blur.transition = t;
            let mut o = img.clone();
            apply(&mut o, &s, &frame(&s, w, h), w as f64, None);
            o
        };
        let (soft, cut) = (render(100.0), render(0.0));
        // the focus disc ends at x ≈ 112 (the ramp is 60 px long): just past it, then farther
        let (near, mid, far) = (detail(&soft, 130), detail(&soft, 150), detail(&soft, 330));
        assert!(near > mid + 0.02 && mid > far + 0.02, "{near} > {mid} > {far}");
        // a sharp cut blurs right beside the focus as much as far away
        let cut_near = detail(&cut, 130);
        assert!((cut_near - detail(&cut, 330)).abs() < 0.02 && near > cut_near + 0.05, "{cut_near} vs {near}");
        // the focus itself stays sharp either way
        assert!(detail(&soft, 70) > 0.19 && detail(&cut, 70) > 0.19);
    }

    /// A focus mask whose AI selection isn't computed yet (Find Subject still running) leaves the
    /// subject estimate in focus: the photo is never blurred all over meanwhile.
    #[test]
    fn a_pending_ai_focus_mask_falls_back_to_the_subject_estimate() {
        let (w, h) = (160, 120);
        let img = Rgb32f::from_fn(w, h, |x, _| if x % 4 < 2 { [0.3; 3] } else { [0.1; 3] });
        let mut s = on(100.0);
        let mut m = Mask { id: 9, ..Mask::default() };
        let pending = MaskShape::Object { hint: vec![], exclude: vec![], seg: None, detail: vec![], edge: 0.0, rect: None, feather: 0.0 };
        m.components.push(MaskComponent { name: None, op: MaskOp::Add, invert: false, shape: pending });
        assert!(awaiting_ai(&m));
        s.masks.push(m);
        s.lens_blur.focus_mask = Some(9);
        let mut subject = s.clone();
        subject.lens_blur.focus_mask = None;
        let (mut a, mut b) = (img.clone(), img.clone());
        apply(&mut a, &s, &frame(&s, w, h), w as f64, None);
        apply(&mut b, &subject, &frame(&subject, w, h), w as f64, None);
        assert_eq!(a, b, "the same as no focus mask");
        // the middle (the estimate's subject) keeps its stripes
        let v: Vec<f32> = (76..84).map(|x| a.get(x, 60)[1]).collect();
        assert!(v.iter().fold(f32::MIN, |p, q| p.max(*q)) - v.iter().fold(f32::MAX, |p, q| p.min(*q)) > 0.1, "{v:?}");
    }

    #[test]
    fn lens_blur_shares_the_local_mask_budget() {
        // A small window at the centre of a full output with room for one mask.
        let (fw, fh) = (30_000, 20_000);
        let win = crate::PixelWindow { x: fw / 2 - 80, y: fh / 2 - 60, w: 160, h: 120 };
        let mut s = DevelopSettings::default();
        let frame = frame(&s, fw, fh).window(fw, fh, win);
        let limit = masks::max_masks(&frame, win.w, win.h);
        assert_eq!(limit, 1);
        let mut blur = centre_mask(3, 0.2);
        blur.adjust.lens_blur = 100.0;
        let mut hidden = centre_mask(1, 0.2);
        hidden.visible = false;
        s.masks = vec![hidden, Mask::default(), blur];
        let img = Rgb32f::from_fn(win.w, win.h, |x, _| if x % 4 < 2 { [0.3; 3] } else { [0.1; 3] });
        let render = |s: &DevelopSettings| {
            let mut out = img.clone();
            apply(&mut out, s, &frame, 160.0, None);
            out
        };
        assert!(renders(&s, limit) && !key(&s, limit).is_empty());
        assert!(render(&s) != img);
        assert_ne!(window_for_reads(&s, limit, fw, fh, 160.0, win), win);

        // A visible mask consumes the slot even when it only adjusts exposure.
        let mut first = centre_mask(2, 0.2);
        first.adjust.exposure = 1.0;
        s.masks.insert(2, first);
        assert!(!renders(&s, limit) && key(&s, limit).is_empty());
        assert!(render(&s) == img, "an over-budget mask blurred the image");
        assert_eq!(window_for_reads(&s, limit, fw, fh, 160.0, win), win);
    }

    /// A mask with Lens Blur blurs what it selects and nothing else; hidden, it blurs nothing.
    #[test]
    fn a_mask_blurs_only_what_it_selects() {
        let (w, h) = (160, 120);
        // vertical stripes everywhere
        let img = Rgb32f::from_fn(w, h, |x, _| if x % 4 < 2 { [0.3; 3] } else { [0.1; 3] });
        let mut s = DevelopSettings::default();
        // the left half (a linear gradient with a short ramp in the middle)
        let mut m = Mask { id: 2, ..Mask::default() };
        m.components.push(MaskComponent {
            name: None,
            op: MaskOp::Add,
            invert: false,
            shape: MaskShape::Linear { start: Point::new(0.45, 0.5), end: Point::new(0.55, 0.5) },
        });
        m.adjust.lens_blur = 100.0;
        s.masks.push(m);
        assert!(renders(&s, 1) && !active(&s) && !key(&s, 1).is_empty());
        let mut out = img.clone();
        apply(&mut out, &s, &frame(&s, w, h), w as f64, None);
        // left: the stripes are smoothed to their mean
        let left: Vec<f32> = (8..50).map(|x| out.get(x, 60)[1]).collect();
        let (lo, hi) = left.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(hi - lo < 0.05 && (lo + hi) / 2.0 > 0.15 && (lo + hi) / 2.0 < 0.25, "{lo}..{hi}");
        // right: untouched
        for x in 100..150 {
            assert_eq!(out.get(x, 60), img.get(x, 60), "x {x}");
        }
        // the window grows by the mask's blur
        let win = crate::PixelWindow { x: 60, y: 40, w: 20, h: 20 };
        assert!(window_for_reads(&s, 1, w, h, w as f64, win).w > 20);
        // hidden or at 0: nothing
        for change in [|m: &mut Mask| m.visible = false, |m: &mut Mask| m.adjust.lens_blur = 0.0, |m: &mut Mask| m.adjust.lens_blur_off = true] {
            let mut t = s.clone();
            change(&mut t.masks[0]);
            let mut out = img.clone();
            apply(&mut out, &t, &frame(&t, w, h), w as f64, None);
            assert_eq!(out, img);
            assert!(!renders(&t, 1) && key(&t, 1).is_empty());
        }
    }

    /// A mask's Lens Blur block can blur what the mask leaves out, and its Transition makes that
    /// blur grow away from what stays sharp.
    #[test]
    fn a_mask_blurs_its_outside_gradually() {
        let (w, h) = (320, 120);
        let img = Rgb32f::from_fn(w, h, |x, _| if x % 4 < 2 { [0.3; 3] } else { [0.1; 3] });
        let mut s = DevelopSettings::default();
        // the left third selected
        let mut m = Mask { id: 2, ..Mask::default() };
        m.components.push(MaskComponent {
            name: None,
            op: MaskOp::Add,
            invert: false,
            shape: MaskShape::Linear { start: Point::new(0.30, 0.5), end: Point::new(0.34, 0.5) },
        });
        m.adjust.lens_blur = 100.0;
        m.adjust.lens_blur_outside = true;
        s.masks.push(m);
        // how much of the stripes is left around column x
        let spread = |out: &Rgb32f, x: usize| {
            let v: Vec<f32> = (x..x + 8).map(|x| out.get(x, 60)[1]).collect();
            v.iter().fold(f32::MIN, |a, b| a.max(*b)) - v.iter().fold(f32::MAX, |a, b| a.min(*b))
        };
        let mut sharp_cut = img.clone();
        apply(&mut sharp_cut, &s, &frame(&s, w, h), w as f64, None);
        // the selection stays sharp, the rest is blurred
        for x in 8..80 {
            assert_eq!(sharp_cut.get(x, 60), img.get(x, 60), "x {x}");
        }
        assert!(spread(&sharp_cut, 150) < 0.05 && spread(&sharp_cut, 290) < 0.05);
        // with a Transition, near the selection keeps more of the stripes than far from it
        s.masks[0].adjust.lens_blur_transition = 100.0;
        s.masks[0].adjust.lens_blur_boost = 50.0;
        let mut gradual = img.clone();
        apply(&mut gradual, &s, &frame(&s, w, h), w as f64, None);
        assert!(spread(&gradual, 112) > spread(&sharp_cut, 112) + 0.02, "{} vs {}", spread(&gradual, 112), spread(&sharp_cut, 112));
        assert!(spread(&gradual, 112) > spread(&gradual, 290), "{} vs {}", spread(&gradual, 112), spread(&gradual, 290));
        // the window reads farther with the transition
        let win = crate::PixelWindow { x: 200, y: 40, w: 20, h: 20 };
        let mut no_t = s.clone();
        no_t.masks[0].adjust.lens_blur_transition = 0.0;
        assert!(window_for_reads(&s, 1, w, h, w as f64, win).w > window_for_reads(&no_t, 1, w, h, w as f64, win).w);
        // at Amount 0 the outside isn't blurred either
        s.masks[0].adjust.amount = 0.0;
        let mut out = img.clone();
        apply(&mut out, &s, &frame(&s, w, h), w as f64, None);
        assert_eq!(out, img);
        // hostile values
        s.masks[0].adjust.amount = f64::NAN;
        s.masks[0].adjust.lens_blur_transition = f64::INFINITY;
        s.masks[0].adjust.lens_blur_boost = f64::NAN;
        let mut out = img.clone();
        apply(&mut out, &s, &frame(&s, w, h), w as f64, None);
        assert!(out.data.iter().all(|p| p.iter().all(|v| v.is_finite())));
    }

    /// The subject point lands on a person matte when the photo carries one, and is always inside
    /// the photo; an empty source has none.
    #[test]
    fn subject_point_finds_the_person_matte() {
        use crate::masks::{MatteKind, Mattes};
        let s = DevelopSettings::default();
        let src = Rgb32f::filled(300, 200, [0.2; 3]);
        // a person in the top-right corner, far from the centre the heuristic favours
        let mut person = lightcraft_raster::Image::<u8>::new(300, 200);
        for y in 10..60 {
            for x in 220..290 {
                person.set(x, y, 255);
            }
        }
        let mut mattes = Mattes::default();
        mattes.push(MatteKind::Person, person);
        let p = subject_point(&src, &s, Some(&mattes)).unwrap();
        assert!(p.x > 0.72 && p.x < 0.97 && p.y > 0.04 && p.y < 0.3, "{p:?}");
        // without mattes: somewhere in the photo (the heuristic's centre-weighted peak)
        let p = subject_point(&src, &s, None).unwrap();
        assert!((0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y), "{p:?}");
        assert!(subject_point(&Rgb32f::new(0, 0), &s, None).is_none());
    }

    /// One level gathered cell by cell, as the one-pass fill replaced it: the reference for [`levels_banded`].
    fn level_reference(img: &Rgb32f, coc: &[f32], k: usize, r: f32, gain: &(impl Fn([f32; 3]) -> f32 + Sync), origin: (usize, usize)) -> Level {
        let (w, h) = (img.width, img.height);
        let radius = r * k as f32 / LEVELS as f32;
        let (f, shift, lw, lh) = level_grid(w, h, radius, origin);
        let (grid_w, grid_h) = (w.saturating_add(shift.0), h.saturating_add(shift.1));
        // a pixel counts in this level when its own circle of confusion reaches it
        let (lo, hi) = ((k - 1) as f32 / LEVELS as f32, k as f32 / LEVELS as f32);
        let mut cells = vec![[0f32; 4]; lw * lh];
        crate::for_rows(&mut cells, lw, |cy, row| {
            for (cx, cell) in row.iter_mut().enumerate() {
                let mut acc = [0f32; 4];
                for vy in cy * f..((cy + 1) * f).min(grid_h) {
                    for vx in cx * f..((cx + 1) * f).min(grid_w) {
                        let (Some(x), Some(y)) = (vx.checked_sub(shift.0), vy.checked_sub(shift.1)) else { continue };
                        let i = y * w + x;
                        let (Some(c), Some(d)) = (img.data.get(i), coc.get(i)) else { continue };
                        // (a non-finite pixel would spread over the whole disc: left out)
                        if !c.iter().all(|v| v.is_finite()) {
                            continue;
                        }
                        let wt = FOCUS_WEIGHT + smooth(lo, hi, *d);
                        let g = gain(*c) * wt;
                        acc = [acc[0] + c[0] * g, acc[1] + c[1] * g, acc[2] + c[2] * g, acc[3] + wt];
                    }
                }
                *cell = acc;
            }
        });
        Level { img: disc(&cells, lw, lh, radius / f as f32), f, shift }
    }

    /// The one-pass fill of all four levels matches gathering each level on its own: bands that
    /// cut cells, a window origin, a non-finite pixel and a varying circle of confusion included.
    #[test]
    fn one_pass_levels_match_gathering_each_level_alone() {
        let (w, h) = (300, 200);
        let mut img = scene(w, h, 150, 100);
        img.set(40, 30, [3.0, 2.0, 1.0]);
        img.set(251, 177, [6.0; 3]);
        img.set(120, 60, [f32::NAN, 0.5, 0.5]);
        let coc: Vec<f32> = (0..w * h).map(|i| ((i % w) as f32 / w as f32 + (i / w) as f32 / h as f32) / 2.0).collect();
        let (r, origin) = (200.0, (37, 53));
        let gain = |c: [f32; 3]| 1.0 + BOOST_GAIN * 0.7 * smooth(0.5, 1.0, lightcraft_color::luminance_2020(c));
        let merged = levels_banded(&img, &coc, r, &gain, origin, 7, &BokehShape::CIRCLE);
        assert_eq!(merged.len(), LEVELS);
        let mut scales = Vec::new();
        for (i, m) in merged.iter().enumerate() {
            let alone = level_reference(&img, &coc, i + 1, r, &gain, origin);
            assert_eq!((m.f, m.shift), (alone.f, alone.shift), "level {}", i + 1);
            assert_eq!(m.img.data.len(), alone.img.data.len());
            for (a, b) in m.img.data.iter().flatten().zip(alone.img.data.iter().flatten()) {
                assert!((a - b).abs() <= 1e-5 * a.abs().max(b.abs()) + 1e-6, "level {}: {a} vs {b}", i + 1);
            }
            scales.push(m.f);
        }
        assert!(scales.windows(2).all(|p| p[0] < p[1]), "the levels share a grid: {scales:?}");
    }

    /// Hostile settings and images: no panic, no NaN.
    #[test]
    fn hostile_input_never_panics() {
        for amount in [f64::NAN, f64::INFINITY, -5.0, 1e9] {
            let mut s = on(amount);
            s.lens_blur.boost = f64::NAN;
            s.lens_blur.focus_mask = Some(99);
            for (w, h) in [(1, 1), (1, 7), (9, 1), (33, 5)] {
                let mut img = Rgb32f::filled(w, h, [0.5, f32::NAN, f32::INFINITY]);
                apply(&mut img, &s, &frame(&s, w, h), 1e6, None);
                let mut img = Rgb32f::filled(w, h, [0.5; 3]);
                apply(&mut img, &s, &frame(&s, w, h), w.max(h) as f64, None);
                assert!(img.data.iter().flatten().all(|v| v.is_finite()), "{amount} {w}×{h}");
            }
        }
        // a mismatched buffer is left alone
        let s = on(50.0);
        let mut img = Rgb32f { width: 10, height: 10, data: vec![[0.5; 3]; 7] };
        apply(&mut img, &s, &frame(&s, 10, 10), 10.0, None);
        assert_eq!(img.data.len(), 7);
    }

    /// LightCraft Classic: settings with a depth map whose left half is near (the subject) and right half far.
    fn depth_scene(amount: f64) -> DevelopSettings {
        let mut s = on(amount);
        let side = 64;
        let depth: Vec<f32> = (0..side * side).map(|i| if i % side < side / 2 { 0.9 } else { 0.1 }).collect();
        s.lens_blur.depth = Some(lightcraft_develop::SegMask::from_depth(side, &depth));
        s
    }

    /// Stripe contrast around `(x, y)` (how much detail a blur left).
    fn detail_at(o: &Rgb32f, x: usize, y: usize) -> f32 {
        let v: Vec<f32> = (x - 8..x + 8).map(|x| o.get(x, y)[1]).collect();
        v.iter().fold(f32::MIN, |a, b| a.max(*b)) - v.iter().fold(f32::MAX, |a, b| a.min(*b))
    }

    /// The depth scale is the share of the photo nearer than a depth: 0 nearest .. 100 farthest, and its inverse
    /// gives the depth back.
    #[test]
    fn depth_scale_ranks_the_map() {
        let depth: Vec<f32> = (0..1000).map(|i| i as f32 / 999.0).collect();
        let sc = DepthScale::of(&depth);
        assert!(sc.u(1.0) < 1.0 && sc.u(0.0) > 99.0, "{} {}", sc.u(1.0), sc.u(0.0));
        assert!((sc.u(0.25) - 75.0).abs() < 1.0, "{}", sc.u(0.25));
        let mut last = 101.0;
        for i in 0..=100 {
            let u = sc.u(i as f32 / 100.0);
            assert!(u <= last + 1e-4, "falls as the depth comes nearer");
            last = u;
        }
        assert!((sc.d(40.0) - 0.6).abs() < 0.01, "{}", sc.d(40.0));
        // a flat map, and hostile values
        let flat = DepthScale::of(&[0.5; 16]);
        assert!(flat.u(0.9) <= 0.0 + 1e-3 && flat.u(0.1) >= 100.0 - 1e-3);
        assert!(DepthScale::of(&[]).u(f32::NAN).is_finite());
        assert_eq!(subject_range_of(vec![]), None);
        // the subject's near end snaps to 0: nothing in front of it blurs
        assert_eq!(subject_range_of((0..100).map(|i| 5.0 + i as f32 * 0.3).collect()), Some([0.0, f64::from(5.0 + 94.0 * 0.3f32)]));
        assert_eq!(ramp_of(50.0), 80.0);
        assert_eq!(ramp_of(f64::NAN), ramp_of(LensBlur::DEFAULT_TRANSITION));
    }

    /// With a depth map the subject's depth stays sharp and what lies far behind it blurs, by the stored Subject
    /// Range; a focal range set by hand moves the focus to the far side.
    #[test]
    fn a_depth_map_blurs_by_depth_from_the_subject() {
        let (w, h) = (240, 120);
        let img = Rgb32f::from_fn(w, h, |x, _| if (x / 4) % 2 == 0 { [0.3; 3] } else { [0.1; 3] });
        let mut s = depth_scene(100.0);
        // the near half is the nearest 50 % of the photo
        s.lens_blur.subject_range = Some([0.0, 45.0]);
        let render = |s: &DevelopSettings| {
            let f = frame(s, w, h);
            let est = subject_estimate(&img, s, None);
            assert!(est.as_ref().is_some_and(|e| e.depth_focus.is_some()), "depth focus");
            let mut o = img.clone();
            apply_with(&mut o, s, &f, w as f64, None, est.as_ref());
            o
        };
        let o = render(&s);
        assert!(detail_at(&o, 50, 60) > 0.19, "near: sharp {}", detail_at(&o, 50, 60));
        assert!(detail_at(&o, 200, 60) < 0.05, "far: blurred {}", detail_at(&o, 200, 60));
        // the focus on the far half
        let mut far = s.clone();
        far.lens_blur.focus_range = Some([40.0, 60.0, 100.0, 120.0]);
        let o = render(&far);
        assert!(detail_at(&o, 200, 60) > 0.19 && detail_at(&o, 50, 60) < 0.05, "{} {}", detail_at(&o, 200, 60), detail_at(&o, 50, 60));
        // the Focus brush keeps a far spot sharp
        let mut brushed = s.clone();
        brushed.lens_blur.focus_strokes = vec![BrushStroke {
            points: vec![Point::new(0.8, 0.5)],
            size: 0.1,
            ..BrushStroke::default()
        }];
        let o = render(&brushed);
        assert!(detail_at(&o, 192, 60) > 0.12, "brushed: {}", detail_at(&o, 192, 60));
        // without a stored range, the range comes from the subject estimate's core, and nothing is blurred all over
        let mut est = s.clone();
        est.lens_blur.subject_range = None;
        let f = frame(&est, w, h);
        let mut o = img.clone();
        apply_with(&mut o, &est, &f, w as f64, None, subject_estimate(&img, &est, None).as_ref());
        assert!(o.data.iter().all(|c| c.iter().all(|v| v.is_finite())));
    }

    /// Hostile focal ranges and depth maps never panic or leave non-finite pixels.
    #[test]
    fn hostile_depth_settings_never_panic() {
        let (w, h) = (64, 48);
        let img = Rgb32f::from_fn(w, h, |x, y| [(x % 3) as f32 * 0.2, (y % 5) as f32 * 0.1, 0.3]);
        for r in [[f64::NAN; 4], [300.0, 0.0, -5.0, 1e300], [50.0; 4], [-1e9, -1e9, 1e9, 1e9]] {
            for t in [f64::NAN, -10.0, 0.0, 1e9] {
                let mut s = depth_scene(100.0);
                s.lens_blur.focus_range = Some(r);
                s.lens_blur.subject_range = Some([f64::INFINITY, -3.0]);
                s.lens_blur.transition = t;
                s.lens_blur.cat_eye = 1e9;
                s.lens_blur.bokeh = Bokeh::Ring;
                let f = frame(&s, w, h);
                let mut o = img.clone();
                apply_with(&mut o, &s, &f, w as f64, None, subject_estimate(&img, &s, None).as_ref());
                assert!(o.data.iter().all(|c| c.iter().all(|v| v.is_finite())), "{r:?} {t}");
            }
        }
    }

    /// Each Bokeh shape spreads an out-of-focus light into its own shape, keeping its energy: a ring has a hole,
    /// the anamorphic oval is taller than wide, the bubble's rim is brighter than its middle.
    #[test]
    fn bokeh_shapes_spread_a_light_into_their_shape() {
        let (w, h) = (200, 200);
        let spread = |b: Bokeh| {
            let mut s = on(100.0);
            s.masks.push(centre_mask(7, 0.02));
            s.lens_blur.focus_mask = Some(7);
            s.lens_blur.bokeh = b;
            let mut img = Rgb32f::filled(w, h, [0.0; 3]);
            img.set(40, 40, [100.0; 3]);
            apply(&mut img, &s, &frame(&s, w, h), w as f64, None);
            img
        };
        let disc = spread(Bokeh::Circle);
        let total = |o: &Rgb32f| o.data.iter().map(|c| c[1]).sum::<f32>();
        for b in Bokeh::ALL {
            let o = spread(b);
            assert!((total(&o) - total(&disc)).abs() < 0.08 * total(&disc), "{b:?} keeps its energy: {} vs {}", total(&o), total(&disc));
        }
        // (the disc is 7 px across at this size)
        let ring = spread(Bokeh::Ring);
        assert!(ring.get(40, 40)[1] < 0.5 * ring.get(40, 34)[1].max(ring.get(46, 40)[1]), "ring: hole {} rim {}", ring.get(40, 40)[1], ring.get(40, 34)[1]);
        let oval = spread(Bokeh::Anamorphic);
        assert!(oval.get(40, 34)[1] > 2.0 * oval.get(34, 40)[1], "oval: tall {} wide {}", oval.get(40, 34)[1], oval.get(34, 40)[1]);
        let bubble = spread(Bokeh::Bubble);
        assert!(bubble.get(40, 35)[1] > 1.3 * bubble.get(40, 40)[1], "bubble rim {} middle {}", bubble.get(40, 35)[1], bubble.get(40, 40)[1]);
        let blade = spread(Bokeh::Blade);
        assert!(blade != disc, "the blades change the disc");
    }

    /// Cat Eye cuts the bokeh of a light near the corner into a cat's eye; in the middle the disc stays whole.
    #[test]
    fn cat_eye_cuts_the_bokeh_toward_the_corners() {
        let (w, h) = (300, 300);
        let spread = |cat: f64, px: usize, py: usize| {
            let mut s = on(100.0);
            s.masks.push(centre_mask(7, 0.01));
            s.lens_blur.focus_mask = Some(7);
            s.lens_blur.cat_eye = cat;
            s.lens_blur.focus_strokes.clear();
            let mut img = Rgb32f::filled(w, h, [0.0; 3]);
            img.set(px, py, [100.0; 3]);
            apply(&mut img, &s, &frame(&s, w, h), w as f64, None);
            img
        };
        let lit = |o: &Rgb32f| o.data.iter().filter(|c| c[1] > 0.01).count();
        let (whole, cut) = (spread(0.0, 30, 30), spread(100.0, 30, 30));
        assert!(lit(&cut) < lit(&whole) * 85 / 100, "the corner's disc is cut: {} vs {}", lit(&cut), lit(&whole));
        let (mid_whole, mid_cut) = (spread(0.0, 150, 150), spread(100.0, 150, 150));
        // (the middle is in focus here: no spread either way)
        assert_eq!(lit(&mid_whole), lit(&mid_cut));
    }
}

#[cfg(test)]
#[path = "lens_blur_photos.rs"]
mod photos;
