//! Colour tools in OkLCh on display-linear Rec.2020 values: vibrance, saturation, the 8-band colour
//! mixer, B&W mix, and 3-way colour grading; plus the camera-calibration matrix (scene linear).

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use craft_color::srgb_to_linear;
use craft_color_transform::oklab::{OkLab, lab_to_lch, lch_to_lab};
use craft_color_transform::{Mat3, PROPHOTO, REC2020, SRGB};
use craft_develop_model::{Calibration, DevelopSettings, MAX_POINT_COLORS, MIXER_HUES, PointColor, Treatment, Wheel};

fn oklab_2020() -> &'static OkLab {
    static M: OnceLock<OkLab> = OnceLock::new();
    M.get_or_init(|| OkLab::for_space(&REC2020))
}

#[inline]
fn oklab_from_2020(rgb: [f32; 3]) -> [f32; 3] {
    oklab_2020().from_rgb(rgb)
}

#[inline]
fn oklab_to_2020(lab: [f32; 3]) -> [f32; 3] {
    oklab_2020().to_rgb(lab)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// Whether `s` renders in black and white (B&W treatment or monochrome profile).
#[inline]
pub fn is_bw(s: &DevelopSettings) -> bool {
    s.treatment == Treatment::Bw || s.profile.id == "lc.mono" || s.profile.id.starts_with("lc.bw.")
}

/// Linear Rec.2020 luminance.
#[inline]
pub fn luminance_2020(c: [f32; 3]) -> f32 {
    c[0] * 0.2627 + c[1] * 0.6780 + c[2] * 0.0593
}

/// OkLCh hue angle (radians) of a pure sRGB colour with HSV hue `deg`.
pub fn oklch_hue_of_srgb_hue(deg: f64) -> f32 {
    let c = hsv_to_rgb(deg as f32, 1.0, 1.0);
    let lin = c.map(srgb_to_linear);
    // Match LightCraft's matrix precision: round only after the full transform.
    let rec = SRGB.to_space(&REC2020).apply(lin.map(f64::from)).map(|v| v as f32);
    lab_to_lch(oklab_from_2020(rec))[2]
}

/// LightCraft Classic: the colour tools' constants. [0..8] band centre offsets (degrees of OkLCh hue), [8] hue
/// shift at 100 (radians), [9] / [10] saturation scale for + / −, [11] luminance at 100, [12] chroma where the
/// mixer's hue and luminance reach full weight, [13] / [14] vibrance strength + / −, [15] vibrance chroma reach.
/// Fitted to Camera Raw renders of four photos (HSL ±, Vibrance ±50).
pub fn classic() -> &'static [f32; 16] {
    &[-10.33, -7.47, -0.71, 2.63, -16.23, -28.46, 37.92, 0.76, 0.559, 0.45, 0.948, 0.335, 0.161, 0.4715, 1.236, 0.806]
}

/// Base colour-mixer offsets of a raw, in slider units: 8 hue, 8 saturation, 8 luminance.
pub fn base_mix() -> &'static [f64; 24] {
    // fitted against Camera Raw's Adobe Color on six Canon raws (mean base error 4.38 -> 3.94 codes)
    &[
        -12.25, 13.77, 1.36, -1.88, -0.61, 8.22, -0.16, -0.5, // hue
        6.37, 13.06, 2.63, 0.59, -1.94, -8.55, -0.48, 1.24, // saturation
        17.0, -2.73, -4.8, 2.18, -3.23, 1.58, -1.97, -1.41, // luminance
    ]
}

/// LightCraft Classic: Camera Raw's colour mixer, as measured. A synthetic raw chart (every hue, saturation
/// and value) was rendered through Camera Raw with one slider at ±50 / ±100; its tone curve was read from a
/// grey ramp and undone. In scene-linear ProPhoto HSV the response is the same at every saturation and value:
/// eight bands at fixed hues with raised-cosine weights between neighbours; Hue turns the hue by a fixed
/// angle per band and direction; Saturation − blends towards (max + min) / 2, + lowers the smallest channel;
/// Luminance is an exposure change that grows with saturation and value.
pub const MIX_CENTRES: [f32; 8] = [0.0, 30.0, 55.0, 95.0, 160.0, 230.0, 275.0, 330.0];
/// Degrees of ProPhoto hue at +100 and at −100, per band.
pub const MIX_HUE: [[f32; 8]; 2] = [[29.36, 30.62, 37.68, 59.13, 63.31, 41.94, 49.57, 31.72], [28.96, 24.41, 30.86, 36.64, 57.73, 62.27, 38.50, 49.07]];
/// Saturation +: the smallest channel times `1 − S·(a·t + b·t²) / (1 + c·S·t)`.
pub const MIX_SAT: [f32; 3] = [0.7458, 0.4735, 0.2498];
/// Luminance: stops = `t · k · S^q · V^r` with (k, q, r) for + and for −; the saturation follows by
/// `1 + t · c · V^e` with [6] c for +, [7] c for −, [8] e.
pub const MIX_LUM: [f32; 9] = [4.365, 0.7597, 0.5825, 7.9024, 0.8736, 0.7179, -0.2702, -0.347, 0.7516];
/// Camera Raw's default tone curve, log2(out) at log2(in) = −8, −7.75 … 0: the mixer sees the picture after
/// the tone stage here, so it works on the scene values this curve gives back.
pub const MIX_CURVE: [f32; 33] = [
    -8.4937, -8.2437, -7.9937, -7.7437, -7.5204, -7.1953, -6.9284, -6.5859, -6.2303, -5.908, -5.5121, -5.1386, -4.7756, -4.4012, -4.0408, -3.6904, -3.3637,
    -2.9934, -2.648, -2.3202, -1.9885, -1.688, -1.4076, -1.1738, -0.9598, -0.7635, -0.5841, -0.4451, -0.3127, -0.1987, -0.1109, -0.0382, 0.0,
];

/// [`MIX_CURVE`] forwards: scene → display (identity from 1 up, a straight line below the table).
#[inline]
pub fn mix_curve(x: f32) -> f32 {
    if x >= 1.0 {
        return x;
    }
    let lx = x.max(1e-9).log2();
    if lx <= -8.0 {
        return (lx + MIX_CURVE[0] + 8.0).exp2();
    }
    let t = (lx + 8.0) * 4.0;
    let i = (t as usize).min(31);
    let f = t - i as f32;
    (MIX_CURVE[i] + (MIX_CURVE[i + 1] - MIX_CURVE[i]) * f).exp2()
}

/// [`MIX_CURVE`] backwards: display → scene.
#[inline]
pub fn mix_uncurve(y: f32) -> f32 {
    if y >= 1.0 {
        return y;
    }
    let ly = y.max(1e-9).log2();
    if ly <= MIX_CURVE[0] {
        return (ly - MIX_CURVE[0] - 8.0).exp2();
    }
    let (mut lo, mut hi) = (0usize, 32usize);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if MIX_CURVE[mid] <= ly {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let f = (ly - MIX_CURVE[lo]) / (MIX_CURVE[hi] - MIX_CURVE[lo]).max(1e-6);
    ((lo as f32 + f) * 0.25 - 8.0).exp2()
}

/// Raised-cosine weights of ProPhoto hue `h` (degrees, 0..360) over [`MIX_CENTRES`].
#[inline]
pub fn mix_weights(h: f32) -> [f32; 8] {
    let mut w = [0.0f32; 8];
    for i in 0..8 {
        let a = MIX_CENTRES[i];
        let span = (MIX_CENTRES[(i + 1) % 8] - a).rem_euclid(360.0);
        let d = (h - a).rem_euclid(360.0);
        if d <= span {
            let s = 0.5 - 0.5 * (d / span * PI).cos();
            w[i] += 1.0 - s;
            w[(i + 1) % 8] += s;
            break;
        }
    }
    w
}

/// The colour mixer's sliders (−1..1: hue, saturation, luminance per band) on linear ProPhoto `p` after the
/// tone stage.
#[inline]
pub fn classic_mix(p: [f32; 3], m: &[[f32; 8]; 3]) -> [f32; 3] {
    let p = p.map(|v| v.max(0.0));
    let mx = p[0].max(p[1]).max(p[2]);
    let mn = p[0].min(p[1]).min(p[2]);
    let d = mx - mn;
    if mx <= 1e-7 || d <= 1e-7 * mx {
        return p;
    }
    let mut h = if mx == p[0] {
        ((p[1] - p[2]) / d).rem_euclid(6.0)
    } else if mx == p[1] {
        (p[2] - p[0]) / d + 2.0
    } else {
        (p[0] - p[1]) / d + 4.0
    } * 60.0;
    let w = mix_weights(h);
    let (mut th, mut ts, mut tl) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..8 {
        th += w[i] * m[0][i] * if m[0][i] >= 0.0 { MIX_HUE[0][i] } else { MIX_HUE[1][i] };
        ts += w[i] * m[1][i];
        tl += w[i] * m[2][i];
    }
    let (mut v, mut lo) = (mix_uncurve(mx), mix_uncurve(mn));
    if ts < 0.0 {
        let g = 0.5 * (v + lo);
        let k = (1.0 + ts).max(0.0);
        v = g + k * (v - g);
        lo = g + k * (lo - g);
    } else if ts > 0.0 {
        let s = 1.0 - lo / v;
        lo *= (1.0 - s * (MIX_SAT[0] * ts + MIX_SAT[1] * ts * ts) / (1.0 + MIX_SAT[2] * s * ts)).clamp(0.0, 1.0);
    }
    if tl != 0.0 {
        let s = (1.0 - lo / v.max(1e-9)).max(0.0);
        let k = if tl > 0.0 { 0 } else { 3 };
        let vb = v.min(1.0);
        let s2 = (s * (1.0 + tl * MIX_LUM[if tl > 0.0 { 6 } else { 7 }] * vb.powf(MIX_LUM[8]))).clamp(0.0, 1.0);
        v *= (tl * MIX_LUM[k] * s.powf(MIX_LUM[k + 1]) * vb.powf(MIX_LUM[k + 2])).exp2();
        lo = v * (1.0 - s2);
    }
    let (v, lo) = (mix_curve(v), mix_curve(lo).min(mix_curve(v)));
    h = (h + th).rem_euclid(360.0) / 60.0;
    let i = (h as usize).min(5);
    let f = h - i as f32;
    let up = lo + (v - lo) * f;
    let down = lo + (v - lo) * (1.0 - f);
    match i {
        0 => [v, up, lo],
        1 => [down, v, lo],
        2 => [lo, v, up],
        3 => [lo, down, v],
        4 => [up, lo, v],
        _ => [v, lo, down],
    }
}

/// OkLCh hue (radians) of each colour-mixer band centre.
pub fn band_hues() -> &'static [f32; 8] {
    static H: OnceLock<[f32; 8]> = OnceLock::new();
    H.get_or_init(|| {
        let k = classic();
        let mut h = MIXER_HUES.map(oklch_hue_of_srgb_hue);
        for (h, off) in h.iter_mut().zip(k.iter()) {
            *h = wrap(*h + off.to_radians());
        }
        h
    })
}

#[inline]
fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

/// Partition-of-unity weights of hue `h` over the 8 bands (raised cosine between neighbours).
#[inline]
pub fn band_weights(h: f32) -> [f32; 8] {
    let hues = band_hues();
    let mut w = [0.0f32; 8];
    for i in 0..8 {
        let a = hues[i];
        let b = hues[(i + 1) % 8];
        let span = wrap(b - a).rem_euclid(TAU);
        let d = wrap(h - a).rem_euclid(TAU);
        if d <= span {
            let t = d / span;
            let s = 0.5 - 0.5 * (t * PI).cos();
            w[i] += 1.0 - s;
            w[(i + 1) % 8] += s;
            break;
        }
    }
    w
}

/// A colour-grading wheel as an OkLab offset (a, b) and a lightness shift.
#[derive(Clone, Copy, Debug)]
pub struct WheelK {
    pub a: f32,
    pub b: f32,
    pub lum: f32,
}

/// Number of `f32`s per Point Color sample in [`PointK::words`] (the GPU parameter layout).
pub const POINT_WORDS: usize = 10;

/// A Point Color sample resolved for the per-pixel stage: the sample (OkLab lightness, chroma, hue
/// in radians), the adjustment (hue rotation in radians, chroma scale − 1, lightness shift,
/// variance factor − 1) and the half-widths of the range box (hue radians, chroma, lightness).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointK {
    pub l: f32,
    pub c: f32,
    pub h: f32,
    pub dh: f32,
    pub sat: f32,
    pub dl: f32,
    pub var: f32,
    pub wh: f32,
    pub wc: f32,
    pub wl: f32,
}

impl PointK {
    pub fn new(p: &PointColor) -> PointK {
        let k = (p.range.clamp(0.0, 100.0) / 50.0).max(0.05) as f32;
        let f = |v: f64| (v.clamp(0.0, 100.0) / 100.0) as f32;
        PointK {
            l: p.lum as f32,
            c: p.chroma.max(0.0) as f32,
            h: (p.hue as f32).to_radians(),
            dh: (p.hue_shift.clamp(-100.0, 100.0) / 100.0) as f32 * 0.5,
            sat: (p.sat_shift.clamp(-100.0, 100.0) / 100.0) as f32,
            dl: (p.lum_shift.clamp(-100.0, 100.0) / 100.0) as f32 * 0.2,
            var: (p.variance.clamp(-100.0, 100.0) / 100.0) as f32 * 0.8,
            wh: (0.1 + 0.6 * f(p.hue_range)) * k,
            wc: (0.02 + 0.12 * f(p.sat_range)) * k,
            wl: (0.05 + 0.4 * f(p.lum_range)) * k,
        }
    }

    pub fn words(&self) -> [f32; POINT_WORDS] {
        [self.l, self.c, self.h, self.dh, self.sat, self.dl, self.var, self.wh, self.wc, self.wl]
    }

    /// How much an OkLCh colour belongs to this sample's range (0..1, soft edges).
    #[inline]
    pub fn weight(&self, l: f32, c: f32, h: f32) -> f32 {
        // hue is meaningless for near-neutral colours: a chromatic sample ignores them, a
        // near-neutral sample selects by chroma and lightness only
        let wh = if self.c < 0.02 { 1.0 } else { (1.0 - smooth(0.5 * self.wh, self.wh, wrap(h - self.h).abs())) * smooth(0.005, 0.025, c) };
        if wh <= 0.0 {
            return 0.0;
        }
        let wc = 1.0 - smooth(0.5 * self.wc, self.wc, (c - self.c).abs());
        let wl = 1.0 - smooth(0.5 * self.wl, self.wl, (l - self.l).abs());
        wh * wc * wl
    }

    /// Apply this sample's adjustment to an OkLCh colour.
    #[inline]
    pub fn apply(&self, lch: [f32; 3]) -> [f32; 3] {
        let [mut l, mut c, mut h] = lch;
        let w = self.weight(l, c, h);
        if w <= 0.0 {
            return lch;
        }
        h += w * (self.var * wrap(h - self.h) + self.dh);
        c += w * self.var * (c - self.c);
        c = (c * (1.0 + w * self.sat)).max(0.0);
        l += w * (self.var * (l - self.l) + self.dl);
        [l, c, h]
    }
}

/// The colour tools' parameters, resolved once per render (fields are read by the GPU kernel).
#[derive(Clone, Debug)]
pub struct ColorOps {
    pub vibrance: f32,
    pub saturation: f32,
    pub hue: [f32; 8],
    pub sat: [f32; 8],
    pub lum: [f32; 8],
    pub mixer: bool,
    /// LightCraft Classic: the mixer's own sliders (−1..1: hue, saturation, luminance), applied by
    /// [`classic_mix`] ahead of everything else; `hue` / `sat` / `lum` above carry the raw base only.
    pub user_mix: Option<[[f32; 8]; 3]>,
    /// Linear Rec.2020 ↔ linear ProPhoto.
    pub pro: ([[f32; 3]; 3], [[f32; 3]; 3]),
    /// Point Color samples that change something (applied after the mixer).
    pub points: Vec<PointK>,
    pub bw: Option<[f32; 8]>,
    /// Wheels (shadows, midtones, highlights, global), blending, balance.
    pub grading: Option<([WheelK; 4], f32, f32)>,
    /// OkLCh hue of skin tones (protected by vibrance).
    pub skin: f32,
}

fn wheel(w: &Wheel) -> WheelK {
    let h = oklch_hue_of_srgb_hue(w.hue);
    let s = (w.sat / 100.0) as f32 * 0.09;
    WheelK { a: s * h.cos(), b: s * h.sin(), lum: (w.lum / 100.0) as f32 * 0.12 }
}

impl ColorOps {
    /// Drops the fixed base band offsets (LightCraft Classic), keeping the user's mixer.
    pub fn clear_base(&mut self) {
        self.hue = [0.0; 8];
        self.sat = [0.0; 8];
        self.lum = [0.0; 8];
    }

    pub fn new(s: &DevelopSettings) -> ColorOps {
        let bands = s.mixer.bands();
        // LightCraft Classic: a raw's base colour is brought towards Adobe Color's with fixed band offsets
        // (from process V18, as the base tone of `curve_stage`: photos on older processes keep their colour)
        let raw = s.wb.scale == craft_develop_model::WbScale::Kelvin && !is_bw(s) && s.process.0 >= 18;
        let base = if raw { *base_mix() } else { [0.0; 24] };
        let g = &s.grading;
        ColorOps {
            vibrance: (s.color.vibrance / 100.0) as f32,
            saturation: (s.color.saturation / 100.0) as f32,
            hue: std::array::from_fn(|i| (base[i] / 100.0) as f32 * classic()[8]),
            sat: std::array::from_fn(|i| {
                let v = base[8 + i];
                (v / 100.0) as f32 * if v >= 0.0 { classic()[9] } else { classic()[10] }
            }),
            lum: std::array::from_fn(|i| (base[16 + i] / 100.0) as f32 * classic()[11]),
            mixer: raw,
            user_mix: (!s.mixer.is_neutral() && !is_bw(s))
                .then(|| [bands.map(|b| (b.hue / 100.0) as f32), bands.map(|b| (b.sat / 100.0) as f32), bands.map(|b| (b.lum / 100.0) as f32)]),
            pro: crate::light_v3::prophoto_matrices(),
            points: if is_bw(s) {
                Vec::new()
            } else {
                s.point_colors.iter().take(MAX_POINT_COLORS).filter(|p| !p.is_neutral()).map(PointK::new).collect()
            },
            bw: is_bw(s).then(|| s.bw_mix.bands().map(|v| (v / 100.0) as f32)),
            grading: (!g.is_neutral()).then(|| {
                (
                    [wheel(&g.shadows), wheel(&g.midtones), wheel(&g.highlights), wheel(&g.global)],
                    (g.blending / 100.0) as f32,
                    (g.balance / 100.0) as f32,
                )
            }),
            skin: oklch_hue_of_srgb_hue(25.0),
        }
    }

    pub fn is_identity(&self) -> bool {
        self.vibrance == 0.0 && self.saturation == 0.0 && !self.mixer && self.user_mix.is_none() && self.points.is_empty() && self.bw.is_none() && self.grading.is_none()
    }

    /// `local_sat` (−1..1) and `local_hue` (radians) come from masks.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3], local_sat: f32, local_hue: f32) -> [f32; 3] {
        if self.is_identity() && local_sat == 0.0 && local_hue == 0.0 {
            return rgb;
        }
        let rgb = match &self.user_mix {
            Some(m) => {
                let mul = |a: &[[f32; 3]; 3], c: [f32; 3]| a.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2]);
                mul(&self.pro.1, classic_mix(mul(&self.pro.0, rgb), m))
            }
            None => rgb,
        };
        let lab = oklab_from_2020(rgb);
        // only chroma changes (vibrance / saturation, maybe grading): scale a, b directly — the same
        // result as the OkLCh round trip without its sin / cos (and atan2 unless vibrance needs the hue)
        if !self.mixer && self.points.is_empty() && self.bw.is_none() && local_hue == 0.0 {
            let mut lab = lab;
            let c0 = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
            let mut c = c0;
            if self.vibrance != 0.0 {
                let low = 1.0 - (c / classic()[15]).clamp(0.0, 1.0);
                let skin = if self.vibrance > 0.0 { 1.0 - 0.6 * (-(wrap(lab[2].atan2(lab[1]) - self.skin) / 0.35).powi(2)).exp() } else { 1.0 };
                c *= (1.0 + self.vibrance * low * low * skin * if self.vibrance > 0.0 { classic()[13] } else { classic()[14] }).max(0.0);
            }
            if self.saturation != 0.0 || local_sat != 0.0 {
                c *= (1.0 + self.saturation + local_sat).max(0.0);
            }
            if c0 > 0.0 {
                let k = c / c0;
                lab[1] *= k;
                lab[2] *= k;
            }
            return self.grade(lab);
        }
        let [mut l, mut c, mut h] = lab_to_lch(lab);
        if self.mixer {
            let w = band_weights(h);
            let (mut dh, mut ds, mut dl) = (0.0, 0.0, 0.0);
            for i in 0..8 {
                dh += w[i] * self.hue[i];
                ds += w[i] * self.sat[i];
                dl += w[i] * self.lum[i];
            }
            let chroma_w = (c / classic()[12]).min(1.0);
            h += dh * chroma_w;
            c *= (1.0 + ds).max(0.0);
            l += dl * chroma_w * l.max(0.05).sqrt();
        }
        for p in &self.points {
            [l, c, h] = p.apply([l, c, h]);
        }
        if self.vibrance != 0.0 {
            let low = 1.0 - (c / classic()[15]).clamp(0.0, 1.0);
            let skin = if self.vibrance > 0.0 { 1.0 - 0.6 * (-(wrap(h - self.skin) / 0.35).powi(2)).exp() } else { 1.0 };
            c *= (1.0 + self.vibrance * low * low * skin * if self.vibrance > 0.0 { classic()[13] } else { classic()[14] }).max(0.0);
        }
        if self.saturation != 0.0 || local_sat != 0.0 {
            c *= (1.0 + self.saturation + local_sat).max(0.0);
        }
        h += local_hue;
        if let Some(bw) = &self.bw {
            let w = band_weights(h);
            let mix: f32 = (0..8).map(|i| w[i] * bw[i]).sum();
            l = (l + mix * (c / 0.2).min(1.0) * 0.25).max(0.0);
            c = 0.0;
        }
        self.grade(lch_to_lab([l, c, h]))
    }

    /// Colour grading on OkLab, then back to linear Rec.2020.
    #[inline]
    fn grade(&self, mut lab: [f32; 3]) -> [f32; 3] {
        if let Some((wheels, blending, balance)) = &self.grading {
            let m = 0.5 - balance * 0.25;
            let width = 0.15 + blending * 0.5;
            let ws = 1.0 - smooth(m - width, m + width * 0.25, lab[0]);
            let wh = smooth(m - width * 0.25, m + width, lab[0]);
            let wm = (1.0 - ws - wh).max(0.0);
            for (k, wt) in wheels.iter().zip([ws, wm, wh, 1.0]) {
                lab[1] += k.a * wt;
                lab[2] += k.b * wt;
                lab[0] += k.lum * wt;
            }
        }
        oklab_to_2020(lab)
    }
}

/// LightCraft Classic: Camera Raw's Calibration primaries, measured from its renders of eight Canon raws (Dec 13
/// 2026). Each slider moves its own primary: one column of a white-preserving matrix on linear ProPhoto RGB (D50),
/// which Camera Raw applies before the camera profile's hue/saturation map and look tables
/// (`lightcraft_pipeline::calib_pre`). The numbers are the offsets of the column's two other components (red: green,
/// blue; green: red, blue; blue: red, green) at 25, 60 and 100, linear in between and from 0. Order: hue red, green,
/// blue, saturation red, green, blue; then + and −.
pub const CALIB_COL: [[[[f32; 2]; 3]; 2]; 6] = CALIB_COL_FIT;

/// The fitted values of [`CALIB_COL`].
#[rustfmt::skip]
const CALIB_COL_FIT: [[[[f32; 2]; 3]; 2]; 6] = [
    [[[0.0729, -0.0796], [0.1787, -0.1991], [0.3297, -0.3414]], [[-0.0549, 0.0813], [-0.1317, 0.1952], [-0.2458, 0.3478]]], // rh
    [[[-0.0484, 0.0763], [-0.1226, 0.1973], [-0.2221, 0.3351]], [[0.0774, -0.0791], [0.1911, -0.1977], [0.3529, -0.3367]]], // gh
    [[[0.0881, -0.0732], [0.2114, -0.1757], [0.3523, -0.2928]], [[-0.0799, 0.0810], [-0.1918, 0.1944], [-0.3166, 0.3408]]], // bh
    [[[-0.0820, -0.0889], [-0.2687, -0.2415], [-0.3986, -0.3990]], [[0.1074, 0.1052], [0.2529, 0.2489], [0.4356, 0.4157]]], // rs
    [[[-0.0302, -0.0962], [-0.2056, -0.2402], [-0.4066, -0.4074]], [[0.0986, 0.1061], [0.2326, 0.2476], [0.4277, 0.4111]]], // gs
    [[[-0.0674, -0.0666], [-0.2320, -0.2373], [-0.3689, -0.3730]], [[0.0965, 0.0937], [0.2403, 0.2394], [0.4100, 0.4127]]], // bs
];

/// The column offset of one slider at `v` (−100..100): [`CALIB_COL`] interpolated in `|v|`.
fn calib_offset(slider: usize, v: f32) -> [f64; 2] {
    let knots = [0.0f32, 25.0, 60.0, 100.0];
    let table = &CALIB_COL[slider][usize::from(v < 0.0)];
    let a = v.abs().min(100.0);
    let k = (1..4).find(|&k| a <= knots[k]).unwrap_or(3);
    let at = |k: usize| if k == 0 { [0.0f32; 2] } else { table[k - 1] };
    let (lo, hi) = (at(k - 1), at(k));
    let t = (a - knots[k - 1]) / (knots[k] - knots[k - 1]);
    std::array::from_fn(|i| f64::from(lo[i] + (hi[i] - lo[i]) * t))
}

/// The calibration panel's primaries as a white-preserving 3×3 matrix on linear ProPhoto RGB (D50, row-major), as
/// Camera Raw applies them ahead of the profile's tables. A primary's Hue and Saturation move its column
/// ([`CALIB_COL`], the two added) and every column is then scaled so that white stays white. Several sliders combine
/// as Camera Raw's renders do (measured on combined settings, Dec 13 2026): each primary with a Saturation is its own
/// matrix (red, then green, then blue), and the Hue of the primaries without one move together in one matrix after
/// them. `None` when neutral.
pub fn calibration_prophoto(c: &Calibration) -> Option<[[f32; 3]; 3]> {
    let prim = c.primaries();
    let live = |v: f64| v != 0.0 && v.is_finite();
    if !prim.iter().any(|(h, s)| live(*h) || live(*s)) {
        return None;
    }
    // one white-preserving matrix from the columns of `sliders` ((primary, slider, value))
    let matrix = |sliders: &[(usize, usize, f64)]| -> Option<Mat3> {
        let mut p = Mat3::IDENTITY;
        for &(i, slider, v) in sliders {
            let others = [[1usize, 2], [0, 2], [0, 1]][i];
            let d = calib_offset(slider, v.clamp(-100.0, 100.0) as f32);
            p.0[others[0]][i] += d[0];
            p.0[others[1]][i] += d[1];
        }
        // M = P · diag(P⁻¹ · 1): the primaries moved, white kept
        let g = p.inverse()?.apply([1.0; 3]);
        Some(p.mul(&Mat3::diag(g[0], g[1], g[2])))
    };
    let mut m = Mat3::IDENTITY;
    let mut hues = Vec::new();
    for (i, (hue, sat)) in prim.iter().enumerate() {
        let hue = live(*hue).then_some((i, i, *hue));
        if live(*sat) {
            let own: Vec<_> = hue.into_iter().chain([(i, 3 + i, *sat)]).collect();
            m = matrix(&own)?.mul(&m);
        } else {
            hues.extend(hue);
        }
    }
    if !hues.is_empty() {
        m = matrix(&hues)?.mul(&m);
    }
    Some(m.to_f32())
}

/// [`calibration_prophoto`] on linear Rec.2020 (D65), for a render whose colour has no profile tables to apply the
/// primaries ahead of: the same matrix, at the scene-linear colour step.
pub fn calibration_matrix(c: &Calibration) -> Option<[[f32; 3]; 3]> {
    let m = calibration_prophoto(c)?;
    let to = REC2020.to_space(&PROPHOTO);
    let from = to.inverse()?;
    let m = Mat3(m.map(|r| r.map(f64::from)));
    let out = from.mul(&m).mul(&to).0;
    // the rows are renormalised so that rounding never tints neutral
    Some(std::array::from_fn(|r| {
        let sum: f64 = out[r].iter().sum();
        std::array::from_fn(|col| (out[r][col] / if sum.abs() > 1e-9 { sum } else { 1.0 }) as f32)
    }))
}

/// Shadows tint, as Camera Raw's behaves (fitted to its renders): each channel is lowered by
/// `K · amount / (1 + value / C)` of itself, a fixed share in the shadows that fades as the channel gets brighter;
/// brightness is not put back. `[KR, KG, KB, C]` towards magenta (+), then towards green (−).
pub const SHADOW_TINT: [[f32; 4]; 2] = [[0.0, 0.388, 0.0, 0.0306], [0.511, 0.0, 0.511, 0.0164]];

/// Calibration in scene-linear light (before tone mapping): the primaries matrix, then the shadows
/// tint ([`SHADOW_TINT`]). Channels at or below zero are left alone.
#[inline]
pub fn calibrate(c: [f32; 3], m: Option<&[[f32; 3]; 3]>, shadow_tint: f32) -> [f32; 3] {
    calibrate_with(c, m, shadow_tint, &SHADOW_TINT)
}

/// [`calibrate`] with the shadows tint's numbers given (`st`, as [`SHADOW_TINT`]).
#[inline]
pub fn calibrate_with(c: [f32; 3], m: Option<&[[f32; 3]; 3]>, shadow_tint: f32, st: &[[f32; 4]; 2]) -> [f32; 3] {
    let mut c = c;
    if let Some(m) = m {
        c = std::array::from_fn(|r| (m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]).max(0.0));
    }
    if shadow_tint != 0.0 {
        let k = &st[usize::from(shadow_tint < 0.0)];
        let a = shadow_tint.abs().min(1.0);
        for (ch, v) in c.iter_mut().enumerate() {
            if *v > 0.0 && k[ch] != 0.0 {
                *v *= (1.0 - k[ch] * a / (1.0 + *v / k[3])).max(0.0);
            }
        }
    }
    c
}

#[inline]
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_color_transform::oklab::lab_to_lch;

    #[test]
    fn weights_partition_unity() {
        for i in 0..360 {
            let h = (i as f32).to_radians() - PI;
            let w = band_weights(h);
            let s: f32 = w.iter().sum();
            assert!((s - 1.0).abs() < 1e-4, "{i}: {s}");
        }
        // at a band centre, that band dominates
        let w = band_weights(band_hues()[5]);
        assert!(w[5] > 0.99);
    }

    #[test]
    fn neutral_is_identity() {
        let ops = ColorOps::new(&DevelopSettings::default());
        assert!(ops.is_identity());
        assert_eq!(ops.apply([0.2, 0.3, 0.4], 0.0, 0.0), [0.2, 0.3, 0.4]);
    }

    #[test]
    fn saturation_and_bw() {
        let mut s = DevelopSettings::default();
        s.color.saturation = -100.0;
        let g = ColorOps::new(&s).apply([0.4, 0.1, 0.05], 0.0, 0.0);
        assert!((g[0] - g[1]).abs() < 1e-3 && (g[1] - g[2]).abs() < 1e-3, "{g:?}");
        let mut s = DevelopSettings { treatment: Treatment::Bw, ..Default::default() };
        let ops = ColorOps::new(&s);
        let b = ops.apply([0.05, 0.1, 0.5], 0.0, 0.0);
        assert!((b[0] - b[2]).abs() < 1e-3);
        // raising blue in the B&W mix brightens blue things
        s.bw_mix.blue = 80.0;
        let b2 = ColorOps::new(&s).apply([0.05, 0.1, 0.5], 0.0, 0.0);
        assert!(b2[1] > b[1]);
    }

    /// Issue #7141: a colour-mixer setting left over from colour mode does nothing to a B&W photo
    /// (B&W treatment or a monochrome profile), as Point Color already doesn't: the B&W Mix decides
    /// its greys, and the UI hides the mixer.
    #[test]
    fn bw_ignores_a_leftover_mixer() {
        for bw in [
            DevelopSettings { treatment: Treatment::Bw, ..Default::default() },
            DevelopSettings { profile: craft_develop_model::settings::Profile { id: "lc.mono".into(), ..Default::default() }, ..Default::default() },
        ] {
            let mut mixed = bw.clone();
            (mixed.mixer.blue.lum, mixed.mixer.red.sat, mixed.mixer.green.hue) = (-80.0, 60.0, 40.0);
            let ops = ColorOps::new(&mixed);
            assert!(!ops.mixer, "{:?}", bw.profile.id);
            for rgb in [[0.02, 0.05, 0.4], [0.4, 0.03, 0.02], [0.05, 0.3, 0.04]] {
                assert_eq!(ops.apply(rgb, 0.0, 0.0), ColorOps::new(&bw).apply(rgb, 0.0, 0.0), "{rgb:?}");
            }
        }
    }

    #[test]
    fn mixer_targets_its_band() {
        let mut s = DevelopSettings::default();
        s.mixer.blue.sat = -100.0;
        let ops = ColorOps::new(&s);
        let blue = [0.02, 0.05, 0.4];
        let red = [0.4, 0.03, 0.02];
        let cb = lab_to_lch(oklab_from_2020(ops.apply(blue, 0.0, 0.0)))[1];
        let cr0 = lab_to_lch(oklab_from_2020(red))[1];
        let cr = lab_to_lch(oklab_from_2020(ops.apply(red, 0.0, 0.0)))[1];
        // (LightCraft Classic: −100 leaves the trace of colour Camera Raw's does)
        assert!(cb < 0.035, "{cb}");
        assert!((cr - cr0).abs() < 0.01);
    }

    #[test]
    fn classic_mix_follows_camera_raw() {
        let mut m = [[0.0f32; 8]; 3];
        let red = [0.4f32, 0.1, 0.1];
        let grey = [0.3f32; 3];
        let blue = [0.1f32, 0.15, 0.5];
        // nothing set: the picture comes back (to the precision of the tone table)
        for c in [red, grey, blue] {
            let o = classic_mix(c, &m);
            assert!((0..3).all(|i| (o[i] - c[i]).abs() < 2e-4), "{o:?}");
        }
        // Red hue +100 turns red towards orange by its measured angle, and leaves grey and blue alone
        m[0][0] = 1.0;
        let o = classic_mix(red, &m);
        let hue = (o[1] - o[2]) / (o[0] - o[2]) * 60.0;
        assert!((hue - MIX_HUE[0][0]).abs() < 0.5, "{hue}");
        assert_eq!(classic_mix(grey, &m), grey);
        let o = classic_mix(blue, &m);
        assert!((0..3).all(|i| (o[i] - blue[i]).abs() < 2e-4));
        // Red saturation −100 leaves a grey; +100 lowers only the smallest channels
        m = [[0.0; 8]; 3];
        m[1][0] = -1.0;
        let o = classic_mix(red, &m);
        assert!((o[0] - o[1]).abs() < 1e-4 && o[0] > 0.1 && o[0] < 0.4, "{o:?}");
        m[1][0] = 1.0;
        let o = classic_mix(red, &m);
        assert!((o[0] - 0.4).abs() < 2e-4 && o[1] < 0.09, "{o:?}");
        // Red luminance: brighter up, darker down
        m = [[0.0; 8]; 3];
        m[2][0] = 1.0;
        assert!(classic_mix(red, &m)[0] > 0.45);
        m[2][0] = -1.0;
        assert!(classic_mix(red, &m)[0] < 0.35);
        // the curve and its inverse agree
        for x in [0.001f32, 0.02, 0.18, 0.6, 0.99, 1.5] {
            assert!((mix_uncurve(mix_curve(x)) / x - 1.0).abs() < 1e-3, "{x}");
        }
    }

    #[test]
    fn calibration_keeps_white_and_moves_primaries() {
        assert!(calibration_matrix(&Calibration::default()).is_none());
        let cal = Calibration { red_hue: 60.0, blue_sat: -50.0, ..Default::default() };
        let m = calibration_matrix(&cal).unwrap();
        let grey = calibrate([0.3, 0.3, 0.3], Some(&m), 0.0);
        assert!(grey.iter().all(|v| (v - 0.3).abs() < 1e-4), "{grey:?}");
        // red rotates in hue, blue loses chroma
        let red = [0.4, 0.05, 0.03];
        let h0 = lab_to_lch(oklab_from_2020(red))[2];
        let h1 = lab_to_lch(oklab_from_2020(calibrate(red, Some(&m), 0.0)))[2];
        assert!(h1 - h0 > 0.05, "{h0} -> {h1}");
        let blue = [0.03, 0.05, 0.4];
        let c0 = lab_to_lch(oklab_from_2020(blue))[1];
        let c1 = lab_to_lch(oklab_from_2020(calibrate(blue, Some(&m), 0.0)))[1];
        assert!(c1 < c0 * 0.97, "{c0} -> {c1}");
    }

    #[test]
    fn shadow_tint_targets_shadows() {
        // towards magenta green falls, most in the shadows; red and blue stay
        let dark = calibrate([0.01, 0.01, 0.01], None, 1.0);
        let bright = calibrate([0.8, 0.8, 0.8], None, 1.0);
        assert!(dark[1] < dark[0] * 0.85, "magenta shadows: {dark:?}");
        assert_eq!((dark[0], dark[2]), (0.01, 0.01));
        assert!(bright[1] > 0.8 * 0.95, "{bright:?}");
        // towards green red and blue fall, green stays
        let green = calibrate([0.01, 0.01, 0.01], None, -1.0);
        assert!(green[1] > green[0] && green[0] == green[2] && green[1] == 0.01, "{green:?}");
    }

    #[test]
    fn shadow_tint_leaves_nonpositive_channels_alone() {
        let negative = [-0.01; 3];
        assert_eq!(calibrate(negative, None, 1.0), negative);
        assert_eq!(calibrate(negative, None, -1.0), negative);
        let mixed = calibrate([-0.006, 0.003, 0.0], None, -1.0);
        assert_eq!(mixed, [-0.006, 0.003, 0.0]);
    }

    #[test]
    fn hue_anchors_match_f64_matrix_accumulation() {
        let matrix = SRGB.to_space(&REC2020).0;
        for deg in (0..360).map(f64::from).chain(MIXER_HUES) {
            let lin = hsv_to_rgb(deg as f32, 1.0, 1.0).map(srgb_to_linear).map(f64::from);
            let rec = matrix.map(|r| (r[0] * lin[0] + r[1] * lin[1] + r[2] * lin[2]) as f32);
            assert_eq!(oklch_hue_of_srgb_hue(deg), lab_to_lch(oklab_from_2020(rec))[2], "hue {deg}");
        }
    }

    #[test]
    fn point_color_targets_its_range() {
        let skin = [0.35, 0.16, 0.09];
        let [l, c, h] = lab_to_lch(oklab_from_2020(skin));
        let sample =
            PointColor { lum: l as f64, chroma: c as f64, hue: (h as f64).to_degrees(), hue_shift: 60.0, sat_shift: -50.0, ..Default::default() };
        let mut s = DevelopSettings::default();
        s.point_colors.push(sample);
        let ops = ColorOps::new(&s);
        let out = lab_to_lch(oklab_from_2020(ops.apply(skin, 0.0, 0.0)));
        assert!(out[1] < c * 0.7, "chroma {c} -> {}", out[1]);
        assert!(wrap(out[2] - h) > 0.2, "hue {h} -> {}", out[2]);
        // far colours are untouched
        for far in [[0.02, 0.05, 0.4], [0.05, 0.3, 0.05], [0.3, 0.3, 0.3]] {
            let o = ops.apply(far, 0.0, 0.0);
            assert!(far.iter().zip(&o).all(|(a, b)| (a - b).abs() < 1e-4), "{far:?} -> {o:?}");
        }
        // weight: 1 at the sample, falling to 0 outside the range; a wider range reaches further
        let k = PointK::new(&sample);
        assert!((k.weight(l, c, h) - 1.0).abs() < 1e-6);
        assert_eq!(k.weight(l, c, h + 1.0), 0.0);
        let wide = PointK::new(&PointColor { range: 100.0, ..sample });
        assert!(wide.weight(l, c, h + 0.45) > k.weight(l, c, h + 0.45));
    }

    #[test]
    fn point_color_variance_compresses_towards_the_sample() {
        let p = PointColor { lum: 0.6, chroma: 0.1, hue: 40.0, variance: -100.0, range: 100.0, ..Default::default() };
        let k = PointK::new(&p);
        let (h0, near) = (40f32.to_radians(), 40f32.to_radians() + 0.1);
        let o = k.apply([0.62, 0.11, near]);
        assert!((o[2] - h0).abs() < 0.1 && (o[1] - 0.1).abs() < 0.01 && (o[0] - 0.6).abs() < 0.02, "{o:?}");
        let k = PointK::new(&PointColor { variance: 100.0, ..p });
        let o = k.apply([0.62, 0.11, near]);
        assert!(o[2] - h0 > 0.1, "{o:?}");
    }

    #[test]
    fn grading_tints_shadows_only() {
        let mut s = DevelopSettings::default();
        s.grading.shadows = Wheel { hue: 220.0, sat: 60.0, lum: 0.0 };
        let ops = ColorOps::new(&s);
        let dark = ops.apply([0.01, 0.01, 0.01], 0.0, 0.0);
        let bright = ops.apply([0.8, 0.8, 0.8], 0.0, 0.0);
        assert!(dark[2] > dark[0]);
        assert!((bright[2] - bright[0]).abs() < 0.02);
    }
}
