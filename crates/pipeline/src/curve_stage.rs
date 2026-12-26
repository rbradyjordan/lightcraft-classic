//! Process V18's tone-curve stage ([`lightcraft_develop::Process::V18`]): Whites, the parametric curve and the point
//! curves. `docs/curve-stage.md` records how the model was measured and fitted.
//!
//! - Whites, the parametric curve, the master point curve, Contrast and Blacks act hue-preserving on linear ProPhoto
//!   RGB: the curve maps the largest and the smallest channel (on sRGB-encoded values), and the middle channel keeps
//!   its relative position between them in linear light.
//! - The red, green and blue curves act per channel on sRGB-encoded linear ProPhoto RGB, after the master curve.
//! - Whites reaches into the midtones, and each parametric region is broad and overlapping; the regions add.
//! - Whites and the four regions come from a fitted model (`curve_stage_model`, written by `tools/lr_tone_charts.py
//!   fit`): per slider direction, two smooth bumps whose gain, position and width change with the amount
//!   ([`response`]).
//!
//! The stage runs after the tone map, Process V4's calibrated Contrast and Blacks and V18's colour mixer
//! ([`crate::mixer_stage`]), before the colour stage. It
//! replaces the curves of V17 and earlier on encoded output values; the tone map leaves Whites to it.

use lightcraft_color::spline::{Lut1, MonotoneCurve};
use lightcraft_color::transfer::{linear_to_srgb, srgb_to_linear};
use lightcraft_develop::{DevelopSettings, Process, ToneCurve};
use lightcraft_geom::Point;

use crate::curve::ParametricCurve;
use crate::curve_stage_model as m;
use crate::light_v3::PRO_Y;

/// Entries per table (as the shipping curve tables).
pub const N: usize = 1024;

/// The least a region must be able to move the drawn parametric curve for a drag to move its slider: half an 8-bit level.
const REACH_MIN: f64 = 0.5 / 255.0;

/// The default parametric splits (25, 50, 75): the fitted regions hold for them only.
const DEFAULT_SPLITS: [f64; 3] = [25.0, 50.0, 75.0];

/// The stage's tables: `base` (Whites, then the parametric curve, then the master point curve) acts hue-preserving,
/// `chan` (red, green, blue point curves) per channel. All on sRGB-encoded linear ProPhoto values.
#[derive(Clone, Debug)]
pub struct CurveStage {
    pub chan: [Lut1; 3],
    pub base: Lut1,
    /// Refine Saturation, 0..1, on what the curves did (1 when only Whites is set).
    pub refine: f32,
    /// Whites alone, when Refine Saturation is below 1: the saturation it restores is the colour's after Whites, as
    /// Lightroom's Refine Saturation belongs to the tone curve and Whites comes before it.
    pub whites: Option<Lut1>,
    /// Whites + as a step of its own ahead of `base`, per channel in Rec.709 primaries: Camera Raw lifts each channel
    /// by the Whites curve, so a bright colour's low channel moves as a grey of its own value would and the colour stays
    /// saturated as it reaches white (hue-preserving, as the curves are, it washed out by up to 30 chroma; measured on
    /// Camera Raw renders, Dec 20 2026).
    pub first: Option<Lut1>,
}

/// Linear Rec.2020 to linear Rec.709 and back (ITU-R BT.2087; `finish.wgsl` reads the same).
pub const TO_709: [[f32; 3]; 3] = [[1.660_491, -0.587_641, -0.072_850], [-0.124_550, 1.132_900, -0.008_349], [-0.018_151, -0.100_579, 1.118_730]];
pub const FROM_709: [[f32; 3]; 3] = [[0.627_404, 0.329_283, 0.043_313], [0.069_097, 0.919_540, 0.011_362], [0.016_391, 0.088_013, 0.895_595]];

/// `table` on each channel of linear ProPhoto `pc` (in [0, 1]) in Rec.709 primaries, sRGB-encoded; what a channel has
/// outside [0, 1] there (a colour beyond Rec.709) passes through. Linear ProPhoto out, in [0, 1].
fn per_channel_709(table: &Lut1, pc: [f32; 3]) -> [f32; 3] {
    let (to, from) = matrices();
    let s = mul3(&TO_709, mul3(from, pc));
    let t: [f32; 3] = std::array::from_fn(|j| {
        let v = s[j].clamp(0.0, 1.0);
        srgb_to_linear(table.eval(linear_to_srgb(v))) + (s[j] - v)
    });
    mul3(to, mul3(&FROM_709, t)).map(|v| v.clamp(0.0, 1.0))
}

/// A bump of peak 1 at `p / (p + q)`, near 0 at black and white. `x` and `1 − x` are held at 1e-12 and above, as in
/// the fit (`tools/lr_tone_charts.py`, `bump`), so the model's ends are the fitted ones.
fn bump(x: f64, p: f64, q: f64) -> f64 {
    let peak = p / (p + q);
    let (u, v) = (x.clamp(1e-12, 1.0), (1.0 - x).clamp(1e-12, 1.0));
    (p * (u / peak).ln() + q * (v / (1.0 - peak)).ln()).exp()
}

/// The fitted response of a slider at `amount` (−100 to 100, clamped) for input `x`: output minus input on
/// sRGB-encoded values. Per direction, two bumps with gain `a1 t + a2 t² + a3 t³` (t = |amount| / 100) and shape
/// exponents `e^(p0 + p1 t)`, `e^(q0 + q1 t)`.
fn response(fit: &[m::Response; 2], amount: f32, x: f32) -> f32 {
    if amount == 0.0 || !amount.is_finite() {
        return 0.0;
    }
    let [negative, positive] = fit;
    let side = if amount < 0.0 { negative } else { positive };
    let (t, x) = ((f64::from(amount) / 100.0).abs().min(1.0), f64::from(x));
    let r: f64 = side
        .iter()
        .map(|[a1, a2, a3, p0, p1, q0, q1]| (a1 * t + a2 * t * t + a3 * t * t * t) * bump(x, (p0 + p1 * t).exp(), (q0 + q1 * t).exp()))
        .sum();
    r as f32
}

/// Whether `c` holds the default splits, the ones the regions are fitted for.
fn default_splits(c: &ToneCurve) -> bool {
    [c.split_shadows, c.split_mid, c.split_highlights].iter().zip(DEFAULT_SPLITS).all(|(s, d)| (s - d).abs() <= 1e-6)
}

/// The fitted regions at `x`, before the curve is kept monotone: the four responses added to the diagonal.
fn regions_at(amounts: [f32; 4], x: f32) -> f32 {
    (x + regions_delta(amounts, x)).clamp(0.0, 1.0)
}

/// The sum of the four fitted region responses at `x`.
fn regions_delta(amounts: [f32; 4], x: f32) -> f32 {
    amounts.iter().zip(m::REGIONS.iter()).map(|(a, r)| response(r, *a, x)).sum()
}

/// The fitted parametric curve at the default splits.
fn fitted_parametric(amounts: [f32; 4]) -> Lut1 {
    let mut lut = Lut1::from_fn(N, |x| regions_at(amounts, x));
    monotone(&mut lut);
    lut
}

/// The parametric curve: the fitted regions at the default splits, else the analytic model of earlier processes.
fn parametric(c: &ToneCurve) -> Lut1 {
    if !default_splits(c) {
        return ParametricCurve::new(c).to_lut();
    }
    fitted_parametric([c.shadows, c.darks, c.lights, c.highlights].map(|v| v as f32))
}

/// The parametric curve as `s`'s process renders it, for the Edit panel's graph and its drag: the fitted regions
/// under V18 at the default splits, else the analytic [`ParametricCurve`] (earlier processes, and V18 with moved
/// splits). Whites is left out of the graph.
#[derive(Clone, Debug)]
pub struct ParametricGraph {
    model: ParametricCurve,
    /// The fitted curve, when it is the one rendered.
    fitted: Option<Lut1>,
}

impl ParametricGraph {
    /// The graph for `s`: the fitted curve when `s`'s process is V18 or later and the splits are the defaults.
    pub fn new(s: &DevelopSettings) -> ParametricGraph {
        let model = ParametricCurve::new(&s.curve);
        let fitted = (s.process.process() >= Process::V18 && default_splits(&s.curve)).then(|| fitted_parametric(model.amounts.map(|a| a as f32)));
        ParametricGraph { model, fitted }
    }

    /// Whether the graph is the fitted curve (else the analytic one).
    pub fn is_fitted(&self) -> bool {
        self.fitted.is_some()
    }

    /// The curve at `x` (0 = black, 1 = white).
    pub fn at(&self, x: f64) -> f64 {
        match &self.fitted {
            Some(lut) => lut.eval(if x.is_nan() { 0.0 } else { x as f32 }) as f64,
            None => self.model.at(x),
        }
    }

    /// The region that owns graph position `x` (the splits tile the graph: [`ParametricCurve::region_at`]).
    pub fn region_at(&self, x: f64) -> usize {
        self.model.region_at(x)
    }

    /// Region `region`'s slider amount.
    pub fn amount(&self, region: usize) -> f64 {
        self.model.amounts.get(region).copied().unwrap_or(0.0)
    }

    /// The amount for region `region` after a drag that grabbed the curve at `x`, with the region at `from`, and moved
    /// it `delta` in output level (a fraction of the graph's height; up is positive). The other regions stay as they
    /// are, and the level is the drawn curve's (kept monotone). A level the region cannot reach saturates at ±100; no
    /// motion, or a region that cannot visibly move the line in that direction, keeps `from`.
    pub fn dragged_amount(&self, region: usize, x: f64, from: f64, delta: f64) -> f64 {
        if delta == 0.0 || !delta.is_finite() {
            return from;
        }
        if self.fitted.is_none() {
            let per_unit = self.model.level_per_unit(region, x);
            return if per_unit.abs() > f64::EPSILON { (from + delta / per_unit).clamp(-100.0, 100.0).round() } else { from };
        }
        // The fitted regions are not linear in the amount: search the amount that puts the drawn curve at the target,
        // on the side of `from` the drag goes to (so a flat stretch never makes the slider jump back). The drawn curve
        // is kept monotone, a running maximum, so its level at `x` reads the curve's entries up to `x`; the other
        // regions' share of them is the same for every amount tried.
        let Some(fit) = m::REGIONS.get(region) else { return from };
        let pos = x.clamp(0.0, 1.0) as f32 * (N - 1) as f32;
        let j = (pos as usize).min(N - 2);
        let f = pos - j as f32;
        let mut others = self.model.amounts.map(|v| v as f32);
        if let Some(v) = others.get_mut(region) {
            *v = 0.0;
        }
        let entries: Vec<(f32, f32)> = (0..=j + 1)
            .map(|i| {
                let g = i as f32 / (N - 1) as f32;
                (g, regions_delta(others, g))
            })
            .collect();
        let level = |a: f64| {
            let (mut m, mut at) = (f32::NEG_INFINITY, [0.0f32; 2]);
            for (i, (g, rest)) in entries.iter().enumerate() {
                m = m.max((g + rest + response(fit, a as f32, *g)).clamp(0.0, 1.0));
                if let Some(v) = i.checked_sub(j).and_then(|k| at.get_mut(k)) {
                    *v = m;
                }
            }
            (at[0] + (at[1] - at[0]) * f) as f64
        };
        let (start, end) = (level(from), if delta > 0.0 { 100.0 } else { -100.0 });
        let (target, reach) = (start + delta, level(end));
        // where the drawn line is held by a peak to its left, the region may hardly move it: then the slider stays
        if (reach - start).abs() < REACH_MIN {
            return from;
        }
        if (delta > 0.0 && reach < target) || (delta < 0.0 && reach > target) {
            return end;
        }
        let (mut lo, mut hi) = if delta > 0.0 { (from, 100.0) } else { (-100.0, from) };
        // 20 halvings of the 200-wide range are well inside the rounding to whole amounts
        for _ in 0..20 {
            let mid = (lo + hi) / 2.0;
            if level(mid) < target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let a = if delta > 0.0 { hi } else { lo };
        a.clamp(-100.0, 100.0).round()
    }
}

/// LightCraft Classic: how much of the fitted Whites lift a raw gets. Camera Raw's Whites follows the picture's
/// white point, so it reaches further once Exposure or Highlights have pulled the bright end down and less once
/// Exposure has pushed it up. Measured on four raws against Camera Raw 18 (Dec 12 2026; Exposure -2 to +0.7,
/// Whites +30 to +100, Highlights 0 and -100): the lift at mid grey is 0.66 of the fitted one at Exposure 0,
/// doubles per stop of Exposure taken away, and is about twice as large again under Highlights -100.
///
/// It also follows the frame: `stats` is its `[log2 mean luminance, median]` before Exposure
/// ([`crate::local::frame_tone_stats`]), and a frame brighter than a typical one gets less of the lift
/// ([`WHITES_ADAPT`]: gain at Exposure 0, per stop of Exposure, under Highlights -100, per stop of frame mean, most).
fn whites_gain(s: &DevelopSettings, stats: Option<[f32; 2]>) -> f32 {
    if s.wb.scale != lightcraft_develop::WbScale::Kelvin || s.light.whites <= 0.0 {
        return 1.0;
    }
    let k = whites_adapt();
    let cut = (-s.light.highlights / 100.0).clamp(0.0, 1.0);
    let mean = f64::from(stats.map_or(crate::finish::TONE_STATS_TYPICAL[0], |t| t[0]) - crate::finish::TONE_STATS_TYPICAL[0]);
    // (Camera Raw's lift grows faster than the fitted curve's towards +100, and much faster under Highlights −100:
    // `amount` relative to +50, raised to k[5], and k[6] more of the Highlights growth per that)
    let amount = (s.light.whites / 50.0).clamp(0.0, 2.0);
    let under_highlights = 1.0 + k[2] * cut * amount.powf(k[6]);
    (k[0] * 2f64.powf(-k[1] * s.light.exposure - k[3] * mean) * under_highlights * amount.powf(k[5])).clamp(0.3, k[4]) as f32
}

// refitted on twelve raws with the frame's mean as an input (Dec 12 2026); refitted on fifteen (Canon and Sony) at
// Whites +30 / +60 / +100, alone and under Highlights −100 (Dec 19 2026): the error in the change Whites makes fell
// from 13.3 to 9.2 codes (Whites +100 under Highlights −100: 45 codes short of Camera Raw's lift to 14), and in a
// two-fold check from 12.8 / 13.7 to 9.5 / 11.5 on the half left out. Dark frames get most of the lift (Brady's
// presets pair Whites +60 with Highlights −100 on night scenes).
const WHITES_ADAPT: [f64; 7] = [1.4037, 1.0, 0.7781, 0.8117, 8.0, 0.0, 2.0491];

/// [`WHITES_ADAPT`], or the five or seven numbers of `LIGHTCRAFT_WH_FIT` (a fitting aid).
fn whites_adapt() -> &'static [f64; 7] {
    static FIT: std::sync::OnceLock<[f64; 7]> = std::sync::OnceLock::new();
    FIT.get_or_init(|| {
        let mut k = WHITES_ADAPT;
        if let Ok(v) = std::env::var("LIGHTCRAFT_WH_FIT") {
            let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if n.len() == 5 || n.len() == 7 {
                k[..n.len()].copy_from_slice(&n);
            }
        }
        k
    })
}

/// The fitted Whites curve at `amount` with `gain` of its lift, or `None` at 0.
fn whites(amount: f64, gain: f32) -> Option<Lut1> {
    if amount == 0.0 {
        return None;
    }
    let mut lut = Lut1::from_fn(N, |x| (x + gain * response(&m::WHITES, amount as f32, x)).clamp(0.0, 1.0));
    monotone(&mut lut);
    Some(lut)
}

/// Keeps a table non-decreasing (tone order never reverses).
fn monotone(lut: &mut Lut1) {
    let mut m = f32::NEG_INFINITY;
    for v in &mut lut.v {
        m = m.max(*v);
        *v = m;
    }
}

/// The Classic base tone correction (sRGB-encoded in, out).
const CLASSIC_BASE: [(f64, f64); 10] = [
    (0.0, 0.0),
    (0.03, 0.0238),
    (0.08, 0.0553),
    (0.16, 0.1304),
    (0.28, 0.2658),
    (0.42, 0.4215),
    (0.58, 0.6023),
    (0.74, 0.7753),
    (0.88, 0.9165),
    (1.0, 1.0),
];

impl CurveStage {
    /// The stage for `s`: `None` before V18, or when Whites, the parametric curve and every point curve are neutral.
    pub fn new(s: &DevelopSettings) -> Option<CurveStage> {
        CurveStage::for_source(s, None, None)
    }

    /// [`CurveStage::new`] for a frame whose brightness was measured (`stats`, before Exposure): Whites follows it.
    pub fn for_frame(s: &DevelopSettings, stats: Option<[f32; 2]>) -> Option<CurveStage> {
        CurveStage::for_source(s, stats, None)
    }

    /// [`CurveStage::for_frame`] for a raw developed as Camera Raw develops it (`look`: its look's point curve,
    /// [`crate::proraw::ProRawTone::look_curve`]): that curve takes the place of the fitted Classic base.
    pub fn for_source(s: &DevelopSettings, stats: Option<[f32; 2]>, look: Option<&[[f32; 2]]>) -> Option<CurveStage> {
        if s.process.process() < Process::V18 {
            return None;
        }
        let c = &s.curve;
        let parametric_on = c.highlights != 0.0 || c.lights != 0.0 || c.darks != 0.0 || c.shadows != 0.0;
        let master = !ToneCurve::point_curve_is_identity(&c.master);
        let chans = [&c.red, &c.green, &c.blue].map(|p| !ToneCurve::point_curve_is_identity(p));
        let w = whites(s.light.whites, whites_gain(s, stats));
        // LightCraft Classic: a raw's base tone is brought to Adobe Color's (fitted on six photos against Camera Raw)
        let classic_base = s.wb.scale == lightcraft_develop::WbScale::Kelvin && look.is_none();
        let look = look.filter(|p| p.iter().any(|q| (q[0] - q[1]).abs() > 1e-6));
        if w.is_none() && !parametric_on && !master && !chans.iter().any(|b| *b) && !classic_base && look.is_none() {
            return None;
        }
        let to_pts = |p: &[Point]| p.iter().map(|q| (q.x, q.y)).collect::<Vec<_>>();
        let mut base = if parametric_on { parametric(c) } else { Lut1::identity(N) };
        // (Whites + per channel ahead of the rest; Whites − hue-preserving with it)
        let first = w.clone().filter(|_| s.light.whites > 0.0);
        if let Some(w) = w.as_ref().filter(|_| first.is_none()) {
            base = base.compose_len(w, N);
        }

        if master {
            base = MonotoneCurve::new(&to_pts(&c.master)).to_lut(N).compose_len(&base, N);
        }
        if classic_base {
            base = MonotoneCurve::new(&CLASSIC_BASE).to_lut(N).compose_len(&base, N);
        }
        if let Some(look) = look {
            let points: Vec<(f64, f64)> = look.iter().map(|q| (f64::from(q[0]), f64::from(q[1]))).collect();
            base = MonotoneCurve::new(&points).to_lut(N).compose_len(&base, N);
        }
        let per = [&c.red, &c.green, &c.blue];
        let chan = std::array::from_fn(|i| match per.get(i) {
            Some(p) if chans.get(i).copied().unwrap_or(false) => MonotoneCurve::new(&to_pts(p)).to_lut(N),
            _ => Lut1::identity(N),
        });
        let curves_on = parametric_on || master || chans.iter().any(|b| *b);
        let refine = if curves_on { (c.refine_saturation / 100.0).clamp(0.0, 1.0) as f32 } else { 1.0 };
        let whites = w.filter(|_| refine < 1.0 && first.is_none());
        Some(CurveStage { chan, base, refine, whites, first })
    }

    /// Linear Rec.2020 in and out (display referred, after the tone map).
    ///
    /// The curves are looked up on the colour clamped to [0, 1] in linear ProPhoto; whatever a channel had
    /// above white or below black is added back after them, so HDR input keeps slope 1 above white and is not
    /// clipped by an active curve (`hdr_values_keep_slope_one_above_white`), and a colour outside ProPhoto keeps its
    /// negative component (`negative_components_pass_through`).
    pub fn apply(&self, d: [f32; 3]) -> [f32; 3] {
        self.apply_with(d, &linear_to_srgb, &srgb_to_linear)
    }

    /// [`Self::apply`] for a preview: decoding from sRGB through an interpolated table ([`crate::finish::decode_srgb`])
    /// instead of `powf` (#5472). Encoding stays exact: the curves are looked up on the encoded value, so a steep curve
    /// would multiply the encoding table's error (about 2e-5 near black), while decoding comes after them and its table
    /// is within 1e-7.
    pub fn apply_preview(&self, d: [f32; 3]) -> [f32; 3] {
        let dec = crate::finish::srgb_decode_lut();
        self.apply_with(d, &linear_to_srgb, &|v| crate::finish::decode_srgb(dec, v))
    }

    /// [`Self::apply`] with the sRGB transfer `encode` (linear to encoded) and `decode` (encoded to linear), both on [0, 1].
    fn apply_with(&self, d: [f32; 3], encode: &dyn Fn(f32) -> f32, decode: &dyn Fn(f32) -> f32) -> [f32; 3] {
        let (to, from) = matrices();
        let p = mul3(to, d);
        let mut pc = p.map(|v| v.clamp(0.0, 1.0));
        let mut e = pc.map(encode);
        let (mut hi, mut lo) = extremes(e);
        // LightCraft Classic: Camera Raw's first curve per channel in Rec.709 (`first`)
        if let Some(table) = &self.first {
            pc = per_channel_709(table, pc);
            e = pc.map(encode);
            (hi, lo) = extremes(e);
        }
        let base = hue_preserving(&self.base, e, pc, hi, lo, decode);
        let curved: [f32; 3] = std::array::from_fn(|k| self.chan[k].eval(encode(base[k])));
        let lin = |v: [f32; 3]| v.map(|x| decode(x.clamp(0.0, 1.0)));
        let mut q = lin(curved);
        if self.refine < 1.0 {
            // the saturation back towards the input's after Whites, at the curves' luminance
            // (with Whites as a step of its own, `e` is already the colour after it)
            let reference = match &self.whites {
                Some(w) => hue_preserving(w, e, pc, hi, lo, decode).map(encode),
                None => e,
            };
            let r = lin(crate::finish::refine_saturation(reference, curved, self.refine));
            let y = |v: [f32; 3]| PRO_Y[0] * v[0] + PRO_Y[1] * v[1] + PRO_Y[2] * v[2];
            let (yq, yr) = (y(q), y(r));
            q = if yr > 1e-6 { r.map(|v| v * yq / yr) } else { r };
        }
        for (k, v) in q.iter_mut().enumerate() {
            if let Some(x) = p.get(k) {
                *v += (x - 1.0).max(0.0) + x.min(0.0);
            }
        }
        mul3(from, q)
    }
}

/// The largest and the smallest channel of `e`.
fn extremes(e: [f32; 3]) -> (usize, usize) {
    let (mut hi, mut lo) = (0usize, 0usize);
    for k in 1..3 {
        if e[k] > e[hi] {
            hi = k;
        }
        if e[k] < e[lo] {
            lo = k;
        }
    }
    (hi, lo)
}

/// `table` on the largest and smallest channel of the encoded colour `e` (`pc` in linear light, `hi` and `lo` its
/// largest and smallest channel); the middle one keeps its place between them in linear light. Linear, in [0, 1].
/// `decode`: the sRGB transfer from encoded to linear.
fn hue_preserving(table: &Lut1, e: [f32; 3], pc: [f32; 3], hi: usize, lo: usize, decode: &dyn Fn(f32) -> f32) -> [f32; 3] {
    let (la, lb) = (decode(table.eval(e[hi])), decode(table.eval(e[lo])));
    let (pa, pb) = (pc[hi], pc[lo]);
    std::array::from_fn(|k| {
        let t = if pa > pb { (pc[k] - pb) / (pa - pb) } else { 1.0 };
        (lb + (la - lb) * t).clamp(0.0, 1.0)
    })
}

/// Linear Rec.2020 to linear ProPhoto and back, built once.
fn matrices() -> &'static ([[f32; 3]; 3], [[f32; 3]; 3]) {
    static M: std::sync::OnceLock<([[f32; 3]; 3], [[f32; 3]; 3])> = std::sync::OnceLock::new();
    M.get_or_init(crate::light_v3::prophoto_matrices)
}

/// Multiplies a colour by a 3 × 3 matrix.
fn mul3(m: &[[f32; 3]; 3], d: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[r][0] * d[0] + m[r][1] * d[1] + m[r][2] * d[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Default settings on process V18.
    fn v18() -> DevelopSettings {
        DevelopSettings { process: Process::V18.version(), ..Default::default() }
    }

    /// On the diagonal, but from (0.2, 0.2) to (0.8, 0.8): held flat past both ends, as the curve is drawn.
    #[test]
    fn a_straight_point_curve_with_its_ends_moved_in_is_applied() {
        let mut s = v18();
        s.curve.master = vec![Point { x: 0.2, y: 0.2 }, Point { x: 0.8, y: 0.8 }];
        let stage = CurveStage::new(&s).expect("ends moved in change the picture");
        assert!((linear_to_srgb(stage.apply([0.0; 3])[1]) - 0.2).abs() < 0.01, "black is lifted to 0.2");
        assert!((linear_to_srgb(stage.apply([1.0; 3])[1]) - 0.8).abs() < 0.01, "white is held at 0.8");
        s.curve.master = vec![Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }];
        assert!(CurveStage::new(&s).is_none(), "from corner to corner is linear");
    }

    /// V18 settings with only Whites at `v`.
    fn with_whites(v: f64) -> DevelopSettings {
        let mut s = v18();
        s.light.whites = v;
        s
    }

    /// Display-linear grey whose sRGB encoding is `e`, through the stage, back to encoded.
    fn grey(stage: &CurveStage, e: f32) -> f32 {
        linear_to_srgb(stage.apply([srgb_to_linear(e); 3])[1])
    }

    #[test]
    fn earlier_processes_and_neutral_settings_have_no_stage() {
        assert!(CurveStage::new(&v18()).is_none(), "neutral settings are the identity");
        for p in Process::ALL.iter().filter(|p| **p < Process::V18) {
            let s = DevelopSettings { process: p.version(), ..with_whites(-50.0) };
            assert!(CurveStage::new(&s).is_none(), "{p:?}");
        }
    }

    #[test]
    fn a_raws_whites_follow_exposure_and_highlights() {
        let lift = |exposure: f64, highlights: f64| {
            let mut s = with_whites(60.0);
            s.wb.scale = lightcraft_develop::WbScale::Kelvin;
            s.light.exposure = exposure;
            s.light.highlights = highlights;
            let mut flat = s.clone();
            flat.light.whites = 0.0;
            let (with, without) = (CurveStage::new(&s).expect("Whites set"), CurveStage::new(&flat).expect("a raw's base curve"));
            grey(&with, 0.5) - grey(&without, 0.5)
        };
        let (at_zero, darker, brighter, cut) = (lift(0.0, 0.0), lift(-1.3, 0.0), lift(0.7, 0.0), lift(0.0, -100.0));
        assert!(at_zero > 0.0);
        assert!(darker > 1.8 * at_zero, "Exposure down strengthens Whites: {darker} vs {at_zero}");
        assert!(brighter < 0.8 * at_zero, "Exposure up weakens it: {brighter} vs {at_zero}");
        assert!(cut > 1.5 * at_zero, "Highlights down strengthens it: {cut} vs {at_zero}");
        // other photos keep the fitted curve as it was
        let plain = with_whites(60.0);
        let mut shifted = plain.clone();
        shifted.light.exposure = -1.3;
        let (a, b) = (CurveStage::new(&plain).expect("Whites set"), CurveStage::new(&shifted).expect("Whites set"));
        assert_eq!(grey(&a, 0.5), grey(&b, 0.5));
    }

    #[test]
    fn whites_reaches_into_the_midtones_as_measured() {
        let stage = CurveStage::new(&with_whites(-50.0)).expect("Whites set");
        let drop = (0.6 - grey(&stage, 0.6)) * 255.0;
        assert!((7.0..13.0).contains(&drop), "encoded 0.6 fell by {drop}/255");
        let dark = (0.05 - grey(&stage, 0.05)).abs() * 255.0;
        assert!(dark < 2.0, "the shadows hardly move: {dark}/255");
        let up = CurveStage::new(&with_whites(50.0)).expect("Whites set");
        assert!(grey(&up, 0.6) > 0.6);
    }

    #[test]
    fn regions_add_and_act_in_their_own_range() {
        let curve = |f: fn(&mut ToneCurve)| {
            let mut s = v18();
            f(&mut s.curve);
            CurveStage::new(&s).expect("a region set")
        };
        let shadows = curve(|c| c.shadows = 50.0);
        let highlights = curve(|c| c.highlights = 50.0);
        let both = curve(|c| {
            c.shadows = 50.0;
            c.highlights = 50.0;
        });
        assert!(grey(&shadows, 0.15) - 0.15 > 3.0 * (grey(&shadows, 0.85) - 0.85).abs(), "Shadows lifts the dark end");
        assert!(grey(&highlights, 0.85) - 0.85 > 3.0 * (grey(&highlights, 0.15) - 0.15).abs(), "Highlights lifts the bright end");
        for e in [0.15f32, 0.4, 0.6, 0.85] {
            let sum = e + (grey(&shadows, e) - e) + (grey(&highlights, e) - e);
            assert!((grey(&both, e) - sum).abs() < 1.5 / 255.0, "{e}");
        }
    }

    #[test]
    fn other_splits_fall_back_to_the_analytic_curve() {
        let mut s = v18();
        s.curve.highlights = 50.0;
        s.curve.split_mid = 40.0;
        let stage = CurveStage::new(&s).expect("a region set");
        assert_eq!(stage.base.v, crate::curve::ParametricCurve::new(&s.curve).to_lut().v);
    }

    /// Every fitted response grows with its slider in the slider's direction, never acts against it, and is 0 at black,
    /// at white and at amount 0; amounts beyond ±100 act as ±100.
    #[test]
    fn fitted_responses_grow_with_the_slider_and_stay_inside_black_and_white() {
        let fits = std::iter::once(&m::WHITES).chain(m::REGIONS.iter());
        for (i, fit) in fits.enumerate() {
            for sign in [-1.0f32, 1.0] {
                for k in 0..=64 {
                    let x = k as f32 / 64.0;
                    let mut prev = 0.0f32;
                    for a in (0..=20).map(|j| sign * 5.0 * j as f32) {
                        let r = sign * response(fit, a, x);
                        // steadily: never back by more than a twentieth of an 8-bit level
                        assert!(r >= -1e-6 && r + 0.05 / 255.0 >= prev, "fit {i} at {x}, amount {a}: {r} after {prev}");
                        prev = r;
                    }
                    assert_eq!(response(fit, sign * 150.0, x), response(fit, sign * 100.0, x));
                }
                // black and white stay in place (inside half an 8-bit level) once the stage clamps to 0..1
                for a in (0..=20).map(|j| sign * 5.0 * j as f32) {
                    for end in [0.0f32, 1.0] {
                        let out = (end + response(fit, a, end)).clamp(0.0, 1.0);
                        assert!((out - end).abs() < 0.5 / 255.0, "fit {i}, amount {a}: {end} → {out}");
                    }
                }
            }
            assert_eq!(response(fit, 0.0, 0.5), 0.0);
            assert_eq!(response(fit, f32::NAN, 0.5), 0.0);
        }
    }

    /// The four regions peak in tone order: Shadows lowest, then Darks, Lights, Highlights, each one's strongest lift
    /// above the one before's.
    #[test]
    fn the_regions_peak_in_tone_order() {
        let peak = |fit: &[m::Response; 2]| {
            (0..=256)
                .map(|k| k as f32 / 256.0)
                .fold((0.0f32, 0.0f32), |b, x| if response(fit, 50.0, x) > b.1 { (x, response(fit, 50.0, x)) } else { b })
                .0
        };
        let peaks = m::REGIONS.each_ref().map(peak);
        assert!(peaks.windows(2).all(|w| w[0] < w[1]), "{peaks:?}");
    }

    /// What the graph draws is the stage's base curve, and the analytic one where the stage uses that.
    #[test]
    fn the_graph_is_the_curve_the_stage_renders() {
        let mut s = v18();
        (s.curve.shadows, s.curve.darks, s.curve.lights, s.curve.highlights) = (40.0, -30.0, 25.0, -60.0);
        let graph = ParametricGraph::new(&s);
        assert!(graph.is_fitted());
        let stage = CurveStage::new(&s).expect("regions set");
        for i in 0..=64 {
            let x = i as f32 / 64.0;
            assert!((graph.at(x as f64) as f32 - stage.base.eval(x)).abs() < 1e-6, "{x}");
        }
        // moved splits and earlier processes draw the analytic curve, as they render it
        s.curve.split_mid = 40.0;
        let moved = ParametricGraph::new(&s);
        assert!(!moved.is_fitted());
        assert_eq!(moved.at(0.6), ParametricCurve::new(&s.curve).at(0.6));
        s.curve.split_mid = 50.0;
        let v17 = DevelopSettings { process: Process::V17.version(), ..s };
        assert!(!ParametricGraph::new(&v17).is_fitted());
    }

    /// Refine Saturation restores the colour after Whites, not before it: at 0, a curve on top of Whites leaves the
    /// saturation Whites gives a colour, as Whites alone does (review on #4099).
    #[test]
    fn refine_saturation_keeps_what_whites_did() {
        let sat = |d: [f32; 3]| {
            let p = mul3(&matrices().0, d);
            let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
            (hi - lo) / hi
        };
        let colour = mul3(&matrices().1, [0.9, 0.6, 0.3]);
        let mut s = v18();
        s.light.whites = 80.0;
        let alone = CurveStage::new(&s).expect("Whites").apply(colour);
        s.curve.master = vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.5, y: 0.56 }, Point { x: 1.0, y: 1.0 }];
        s.curve.refine_saturation = 0.0;
        let refined = CurveStage::new(&s).expect("Whites and a curve").apply(colour);
        let whites_did = (sat(alone) - sat(colour)).abs();
        assert!(whites_did > 0.05, "Whites changes the saturation: {} vs {}", sat(alone), sat(colour));
        // close to Whites alone, not pulled back towards the colour before Whites
        assert!((sat(refined) - sat(alone)).abs() < 0.3 * whites_did, "refined {} vs Whites alone {}", sat(refined), sat(alone));
    }

    /// In every region, the amount a drag picks moves the drawn curve by the drag's motion.
    #[test]
    fn a_graph_drag_puts_the_fitted_curve_where_the_hand_is() {
        let mut s = v18();
        s.curve.darks = 30.0;
        let graph = ParametricGraph::new(&s);
        for (region, x) in [(0usize, 0.15f64), (1, 0.375), (2, 0.625), (3, 0.85)] {
            for delta in [-0.04, 0.03] {
                let from = graph.amount(region);
                let a = graph.dragged_amount(region, x, from, delta);
                let mut after = s.clone();
                let c = &mut after.curve;
                *[&mut c.shadows, &mut c.darks, &mut c.lights, &mut c.highlights][region] = a;
                let got = ParametricGraph::new(&after).at(x) - graph.at(x);
                assert!((got - delta).abs() < 0.004, "region {region} at {x}: moved {got}, wanted {delta} (amount {from} → {a})");
            }
            assert_eq!(graph.dragged_amount(region, x, graph.amount(region), 0.0), graph.amount(region), "no motion, no change");
            assert_eq!(graph.dragged_amount(region, x, 0.0, 1.0), 100.0, "out of reach saturates high");
            assert_eq!(graph.dragged_amount(region, x, 0.0, -1.0), -100.0, "and low");
        }
    }

    /// Where opposite regions fold the fitted curve back, the drag follows the curve as drawn (held flat by the peak
    /// to its left): Lights +80 and Highlights −100 fold it above 0.75. A region that reaches the peak moves the held
    /// line with the hand; one that cannot reach it keeps its value instead of running to the end.
    #[test]
    fn a_graph_drag_follows_the_drawn_curve_where_it_is_flattened() {
        let mut s = v18();
        (s.curve.shadows, s.curve.darks, s.curve.lights, s.curve.highlights) = (-50.0, 100.0, 80.0, -100.0);
        let graph = ParametricGraph::new(&s);
        let x = 0.86;
        let raw = regions_at(graph.model.amounts.map(|v| v as f32), x as f32) as f64;
        assert!(graph.at(x) - raw > 0.05, "the stretch is flattened, or this proves nothing: {} vs {raw}", graph.at(x));
        let drawn = |region: usize, a: f64| {
            let mut after = s.clone();
            let c = &mut after.curve;
            *[&mut c.shadows, &mut c.darks, &mut c.lights, &mut c.highlights][region] = a;
            ParametricGraph::new(&after).at(x)
        };
        for (region, delta) in [(2usize, -0.03), (3, 0.03)] {
            let from = graph.amount(region);
            let a = graph.dragged_amount(region, x, from, delta);
            let moved = drawn(region, a) - graph.at(x);
            assert!((moved - delta).abs() < 0.004, "region {region}: {from} → {a} moved the line {moved}");
        }
        // Shadows does not reach the peak that holds the line, so its slider stays
        assert!((drawn(0, 100.0) - graph.at(x)).abs() < REACH_MIN, "Shadows cannot move the held line");
        assert_eq!(graph.dragged_amount(0, x, -50.0, 0.03), -50.0);
    }

    #[test]
    fn tone_order_never_reverses_and_every_table_fits_the_gpu() {
        for w in [-100.0, -50.0, 37.0, 100.0] {
            let mut s = with_whites(w);
            s.curve.shadows = -100.0;
            s.curve.lights = 100.0;
            let stage = CurveStage::new(&s).expect("set");
            assert!(stage.base.v.windows(2).all(|p| p[0] <= p[1]), "{w}");
            assert!(stage.chan.iter().chain([&stage.base]).all(|l| l.v.len() == N), "{w}");
        }
    }

    #[test]
    fn the_middle_channel_keeps_its_place_in_linear_prophoto() {
        let stage = CurveStage::new(&with_whites(-100.0)).expect("Whites set");
        let (to, from) = matrices();
        let input = [0.55f32, 0.27, 0.08];
        let out = mul3(to, stage.apply(mul3(from, input)));
        let at = |p: [f32; 3]| (p[1] - p[2]) / (p[0] - p[2]);
        assert!((at(out) - at(input)).abs() < 1e-3, "{out:?}");
    }

    #[test]
    fn colour_curves_act_per_channel_after_the_master() {
        let mut s = v18();
        s.curve.red = vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.5, y: 0.7 }, Point { x: 1.0, y: 1.0 }];
        let stage = CurveStage::new(&s).expect("a red curve");
        let (to, from) = matrices();
        let out = mul3(to, stage.apply(mul3(from, [srgb_to_linear(0.5); 3])));
        assert!((linear_to_srgb(out[0]) - 0.7).abs() < 2e-3, "{out:?}");
        assert!((linear_to_srgb(out[1]) - 0.5).abs() < 2e-3, "{out:?}");
    }

    #[test]
    fn hdr_values_keep_slope_one_above_white() {
        let stage = CurveStage::new(&with_whites(-50.0)).expect("Whites set");
        let (a, b) = (stage.apply([2.0; 3]), stage.apply([3.0; 3]));
        assert!((b[0] - a[0] - 1.0).abs() < 1e-3, "{a:?} {b:?}");
    }

    /// A component below 0 in linear ProPhoto (a colour outside its gamut, such as a deep LED blue) passes through
    /// the stage as a component above 1 does, so Whites at ±1 does not shift such a colour (review on #4076).
    #[test]
    fn negative_components_pass_through() {
        let (to, from) = matrices();
        let stage = CurveStage::new(&with_whites(1.0)).expect("Whites set");
        let pro = [0.02, 0.05, -0.08];
        let out = mul3(to, stage.apply(mul3(from, pro)));
        assert!((out[2] - pro[2]).abs() < 2e-3, "{pro:?} -> {out:?}");
        let (a, b) = (stage.apply(mul3(from, [0.0, 0.0, -0.1])), stage.apply(mul3(from, [0.0, 0.0, -0.2])));
        let (a, b) = (mul3(to, a), mul3(to, b));
        assert!((a[2] - b[2] - 0.1).abs() < 1e-3, "slope 1 below black: {a:?} {b:?}");
    }

    #[test]
    fn refine_saturation_at_zero_undoes_what_the_curves_added() {
        let mut s = v18();
        s.curve.master = vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.25, y: 0.15 }, Point { x: 0.75, y: 0.85 }, Point { x: 1.0, y: 1.0 }];
        let sat = |stage: &CurveStage| {
            let (to, from) = matrices();
            let p = mul3(to, stage.apply(mul3(from, [0.5, 0.25, 0.12]))).map(linear_to_srgb);
            (p[0] - p[2]) / (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
        };
        let full = sat(&CurveStage::new(&s).expect("a curve"));
        s.curve.refine_saturation = 0.0;
        let none = sat(&CurveStage::new(&s).expect("a curve"));
        assert!(none < full, "{none} {full}");
    }

    /// The preview's decoding table gives what the exact transfer gives, within a 10-bit step of the encoded output,
    /// with Whites, a parametric curve, a point curve, a channel curve and Refine Saturation all set, and on a steep
    /// shadow ramp (#5472).
    #[test]
    fn the_preview_matches_the_exact_stage_within_a_10_bit_step() {
        let mut s = with_whites(-40.0);
        s.curve.highlights = -30.0;
        s.curve.shadows = 20.0;
        s.curve.master = vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.25, y: 0.2 }, Point { x: 0.75, y: 0.8 }, Point { x: 1.0, y: 1.0 }];
        s.curve.red = vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.5, y: 0.6 }, Point { x: 1.0, y: 1.0 }];
        s.curve.refine_saturation = 50.0;
        // and a master curve with a steep ramp in the shadows (slope about 500, review on #5824)
        let mut steep = v18();
        steep.curve.master = vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.041, y: 0.0 }, Point { x: 0.043, y: 1.0 }, Point { x: 1.0, y: 1.0 }];
        let ramp: Vec<f32> = (0..=200).map(|i| srgb_to_linear(0.040 + 0.004 * i as f32 / 200.0)).collect();
        let steps = [0.0, 0.002, 0.01, 0.05, 0.18, 0.4, 0.7, 1.0, 1.3];
        let mut grid = Vec::new();
        for r in steps {
            for g in steps {
                for b in steps {
                    grid.push([r, g, b]);
                }
            }
        }
        let cases =
            [(CurveStage::new(&s).expect("curves set"), grid), (CurveStage::new(&steep).expect("a curve"), ramp.iter().map(|&v| [v; 3]).collect())];
        let mut worst = 0f32;
        for (stage, colours) in &cases {
            for &c in colours {
                let (exact, preview) = (stage.apply(c), stage.apply_preview(c));
                for k in 0..3 {
                    worst = worst.max((linear_to_srgb(exact[k].max(0.0)) - linear_to_srgb(preview[k].max(0.0))).abs());
                }
            }
        }
        assert!(worst < 1.0 / 1023.0, "the preview is {worst} from the exact stage");
    }
}
