//! Colour tools in OkLCh on display-linear Rec.2020 values: vibrance, saturation, the 8-band colour
//! mixer, B&W mix, and 3-way colour grading; plus the camera-calibration matrix (scene linear).

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use craft_color::srgb_to_linear;
use craft_color_transform::oklab::{OkLab, lab_to_lch, lch_to_lab};
use craft_color_transform::{Mat3, REC2020, SRGB};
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
            hue: std::array::from_fn(|i| ((bands[i].hue + base[i]) / 100.0) as f32 * classic()[8]),
            sat: std::array::from_fn(|i| {
                let v = bands[i].sat + base[8 + i];
                (v / 100.0) as f32 * if v >= 0.0 { classic()[9] } else { classic()[10] }
            }),
            lum: std::array::from_fn(|i| ((bands[i].lum + base[16 + i]) / 100.0) as f32 * classic()[11]),
            mixer: !s.mixer.is_neutral() || raw,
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
        self.vibrance == 0.0 && self.saturation == 0.0 && !self.mixer && self.points.is_empty() && self.bw.is_none() && self.grading.is_none()
    }

    /// `local_sat` (−1..1) and `local_hue` (radians) come from masks.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3], local_sat: f32, local_hue: f32) -> [f32; 3] {
        if self.is_identity() && local_sat == 0.0 && local_hue == 0.0 {
            return rgb;
        }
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

/// LightCraft Classic: what each Calibration slider does at 60, measured from Camera Raw renders of four
/// photos — the change to a linear Rec.2020 colour (row-major, added to the identity; every row sums to
/// zero so neutral stays neutral). Order: hue + R G B, hue − R G B, saturation + R G B, saturation − R G B.
pub const CALIB_D: [[[f32; 3]; 3]; 12] = [
    [[-0.0100, 0.0808, -0.0708], [0.1522, -0.1353, -0.0169], [-0.0376, -0.1328, 0.1704]],
    [[0.1411, -0.2241, 0.0830], [-0.0014, -0.0319, 0.0333], [-0.0042, 0.1323, -0.1281]],
    [[-0.2240, 0.0626, 0.1614], [-0.0116, 0.3410, -0.3294], [0.0169, -0.0251, 0.0082]],
    [[-0.0080, -0.0400, 0.0480], [-0.0695, 0.0461, 0.0234], [0.0924, 0.0186, -0.1110]],
    [[-0.1697, 0.2663, -0.0966], [0.0085, 0.0319, -0.0404], [0.0153, -0.1597, 0.1444]],
    [[0.1790, 0.0735, -0.2525], [0.0223, -0.3061, 0.2838], [0.0028, -0.0289, 0.0261]],
    [[0.0817, -0.0144, -0.0673], [-0.1079, 0.1477, -0.0398], [-0.0394, -0.1704, 0.2098]],
    [[0.1975, -0.1709, -0.0266], [-0.0105, 0.0381, -0.0276], [0.0111, -0.1892, 0.1781]],
    [[0.2024, 0.0005, -0.2029], [-0.0122, 0.1979, -0.1857], [-0.0023, -0.0673, 0.0696]],
    [[-0.0962, 0.0428, 0.0534], [0.1313, -0.1799, 0.0486], [0.1117, 0.0706, -0.1823]],
    [[-0.2102, 0.1806, 0.0296], [0.0280, -0.0607, 0.0327], [0.0239, 0.1695, -0.1934]],
    [[-0.2213, 0.0383, 0.1830], [0.0190, -0.1986, 0.1796], [0.0133, 0.0619, -0.0752]],
];

/// The calibration panel's primaries as a white-preserving 3×3 matrix on linear Rec.2020 (row-major):
/// the sliders' measured changes ([`CALIB_D`]), each in proportion to its slider, applied one after
/// another (hues first). `None` when neutral.
pub fn calibration_matrix(c: &Calibration) -> Option<[[f32; 3]; 3]> {
    let prim = c.primaries();
    if prim.iter().all(|(h, s)| *h == 0.0 && *s == 0.0) {
        return None;
    }
    let mut m = Mat3::IDENTITY;
    for sat in [false, true] {
        for (i, (hue, s)) in prim.iter().enumerate() {
            let v = (if sat { *s } else { *hue }).clamp(-100.0, 100.0);
            if v == 0.0 {
                continue;
            }
            let ix = usize::from(sat) * 6 + usize::from(v < 0.0) * 3 + i;
            let w = v.abs() / 60.0;
            let step = Mat3(std::array::from_fn(|r| std::array::from_fn(|col| f64::from(u8::from(r == col)) + w * f64::from(CALIB_D[ix][r][col]))));
            m = step.mul(&m);
        }
    }
    // the rows are renormalised so that rounding never tints neutral
    Some(std::array::from_fn(|r| {
        let sum: f64 = m.0[r].iter().sum();
        std::array::from_fn(|col| (m.0[r][col] / if sum.abs() > 1e-9 { sum } else { 1.0 }) as f32)
    }))
}

/// Shadows tint, as Camera Raw's behaves (fitted to its renders at ±60): towards magenta (+) green is lowered,
/// towards green (−) red and blue are, each channel by `K · amount / (1 + value / C)` of itself — a fixed share
/// in the shadows that fades as the channel gets brighter; brightness is not put back. `[K+, C+, K−, C−]`.
pub const SHADOW_TINT: [f32; 4] = [0.388, 0.0306, 0.511, 0.0164];

/// Calibration in scene-linear light (before tone mapping): the primaries matrix, then the shadows
/// tint ([`SHADOW_TINT`]). Channels at or below zero are left alone.
#[inline]
pub fn calibrate(c: [f32; 3], m: Option<&[[f32; 3]; 3]>, shadow_tint: f32) -> [f32; 3] {
    let mut c = c;
    if let Some(m) = m {
        c = std::array::from_fn(|r| (m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]).max(0.0));
    }
    if shadow_tint != 0.0 {
        let k = SHADOW_TINT;
        let a = shadow_tint.abs().min(1.0);
        let dim = |v: f32, k: f32, c0: f32| if v > 0.0 { v * (1.0 - k * a / (1.0 + v / c0)).max(0.0) } else { v };
        if shadow_tint > 0.0 {
            c[1] = dim(c[1], k[0], k[1]);
        } else {
            c[0] = dim(c[0], k[2], k[3]);
            c[2] = dim(c[2], k[2], k[3]);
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
