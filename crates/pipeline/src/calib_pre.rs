//! LightCraft Classic: the Calibration primaries where Camera Raw applies them, on the camera's colour before the
//! profile's hue/saturation map and look tables (measured Dec 13 2026: on eight Canon raws a matrix there matched
//! Camera Raw's ±100 sliders to about 1.5 codes, against 2.2 for the best matrix after the tables).
//!
//! A raw developed as Camera Raw develops it has those tables baked in when it is decoded
//! (`lightcraft_engine::files::CameraColourModel`), and a slider must not decode it again. So the render applies
//! `T(C · T⁻¹(y))` to each decoded colour `y`, where `T` is the decode's tables and `C` the primaries' matrix
//! ([`crate::colorops::calibration_prophoto`]): a hue / saturation / value table over the decoded colour's HSV in
//! linear ProPhoto ([`CalibTable`]), rebuilt when the sliders change. `T⁻¹` at the table's nodes depends only on
//! the camera's tables, and is solved once for all the sources decoded with them ([`DecodeTables::shared`]).
//!
//! The CPU ([`CalibTable::apply`]) and the GPU (`finish.wgsl`, `calt_apply`) read the table the same way.

use std::sync::{Arc, Mutex, OnceLock};

use lightcraft_raw::profile::ProfileTables;

/// Hue nodes of a [`CalibTable`] (around the circle).
pub const CALT_H: usize = 90;
/// Saturation nodes (0..=1).
pub const CALT_S: usize = 64;
/// Value nodes (0..=1 in `sqrt(value)`; above 1 the top node is used).
pub const CALT_V: usize = 16;

/// The tables a raw's decode applied (`ProfileTables` with its exposure gain), carried with the source so the
/// render can apply the Calibration primaries ahead of them.
pub struct DecodeTables {
    tables: ProfileTables,
    dims: Dims,
    gain: f32,
    key: u64,
    /// `T⁻¹` at every node of a [`CalibTable`] (linear Rec.2020), with what it decodes to (the node itself, or the
    /// nearest the tables reach); `None` where the search failed.
    inverse: OnceLock<Vec<Option<([f32; 3], [f32; 3])>>>,
    /// The tables last built, with the matrix each was built for (most recent last).
    recent: Mutex<Vec<([[f32; 3]; 3], Arc<CalibTable>)>>,
}

/// How many built tables a [`DecodeTables`] keeps (photos of one camera edited with a few calibrations).
const RECENT: usize = 6;

impl std::fmt::Debug for DecodeTables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodeTables").field("gain", &self.gain).field("key", &self.key).finish_non_exhaustive()
    }
}

impl PartialEq for DecodeTables {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl DecodeTables {
    pub fn new(tables: ProfileTables, gain: f32) -> DecodeTables {
        Self::with_dims(tables, gain, Dims::DEFAULT)
    }

    /// The decode tables for `tables` and `gain`, shared by every source decoded with the same (a camera's photos):
    /// the inverse is solved and a table built once for all of them, and held once.
    pub fn shared(tables: ProfileTables, gain: f32) -> Arc<DecodeTables> {
        static ALL: Mutex<Vec<std::sync::Weak<DecodeTables>>> = Mutex::new(Vec::new());
        let new = DecodeTables::new(tables, gain);
        let Ok(mut all) = ALL.lock() else { return Arc::new(new) };
        all.retain(|w| w.strong_count() > 0);
        if let Some(t) = all.iter().filter_map(std::sync::Weak::upgrade).find(|t| t.key == new.key) {
            return t;
        }
        let t = Arc::new(new);
        all.push(Arc::downgrade(&t));
        t
    }

    /// [`Self::new`] with a table of other dimensions (tests; the GPU reads the default's).
    pub fn with_dims(tables: ProfileTables, gain: f32, dims: Dims) -> DecodeTables {
        let key = tables.fingerprint() ^ u64::from(gain.to_bits()).rotate_left(17);
        DecodeTables { tables, dims, gain, key, inverse: OnceLock::new(), recent: Mutex::new(Vec::new()) }
    }

    fn decode(&self, x: [f32; 3], pre: Option<&[[f32; 3]; 3]>) -> [f32; 3] {
        self.tables.apply_with(x, self.gain, pre)
    }

    /// The table for the primaries' ProPhoto matrix `m`.
    pub fn table_for(&self, m: &[[f32; 3]; 3]) -> Arc<CalibTable> {
        if let Ok(mut recent) = self.recent.lock()
            && let Some(i) = recent.iter().position(|(key, _)| key == m)
        {
            let hit = recent.remove(i);
            let t = hit.1.clone();
            recent.push(hit);
            return t;
        }
        let inverse = self.inverse.get_or_init(|| self.solve_inverse());
        let (to, _) = pro();
        let node = |n: usize| -> Option<[f32; 3]> {
            let (x, reached) = inverse[n]?;
            // (the change from what `x` decodes to, so a node the tables can't quite reach still gets their change)
            let (h, s, v) = rgb_to_hsv(mul(to, reached));
            let (h2, s2, v2) = rgb_to_hsv(mul(to, self.decode(x, Some(m))));
            if !(v > 0.0 && v2 > 0.0 && v2.is_finite() && s2.is_finite()) {
                return None;
            }
            let dh = (h2 - h + 540.0).rem_euclid(360.0) - 180.0;
            Some(if s > 1e-4 { [dh, s2 / s, v2 / v] } else { [0.0, 1.0, v2 / v] })
        };
        let mut data = vec![[0.0f32, 1.0, 1.0]; self.dims.nodes()];
        // (in parallel: rebuilt while a slider is dragged)
        let chunk = data.len().div_ceil(threads());
        std::thread::scope(|scope| {
            for (k, part) in data.chunks_mut(chunk).enumerate() {
                let node = &node;
                scope.spawn(move || {
                    for (j, slot) in part.iter_mut().enumerate() {
                        if let Some(d) = node(k * chunk + j) {
                            *slot = d;
                        }
                    }
                });
            }
        });
        let t = Arc::new(CalibTable { dims: self.dims, data });
        if let Ok(mut recent) = self.recent.lock() {
            if recent.len() >= RECENT {
                recent.remove(0);
            }
            recent.push((*m, t.clone()));
        }
        t
    }

    /// `T⁻¹` at every node: Newton steps from the node itself with the decode's Jacobian there (a few dozen
    /// milliseconds once per source, spread over the cores).
    fn solve_inverse(&self) -> Vec<Option<([f32; 3], [f32; 3])>> {
        let n = self.dims.nodes();
        let mut out = vec![None; n];
        let chunk = n.div_ceil(threads());
        std::thread::scope(|scope| {
            for (k, part) in out.chunks_mut(chunk).enumerate() {
                scope.spawn(move || {
                    for (j, slot) in part.iter_mut().enumerate() {
                        *slot = self.invert_node(k * chunk + j);
                    }
                });
            }
        });
        out
    }

    fn invert_node(&self, n: usize) -> Option<([f32; 3], [f32; 3])> {
        let (h, s, v) = self.dims.node_hsv(n);
        let (_, from) = pro();
        let y = mul(from, hsv_to_rgb(h, s, v)).map(f64::from);
        let t = |x: [f64; 3]| self.decode(x.map(|v| v as f32), None).map(f64::from);
        let scale = y.iter().fold(0.0f64, |a, b| a.max(b.abs())).max(1e-6);
        let mut x = y;
        let mut best = (f64::INFINITY, x);
        for _ in 0..16 {
            let fx = t(x);
            let r: [f64; 3] = std::array::from_fn(|i| y[i] - fx[i]);
            let err = r.iter().fold(0.0f64, |a, b| a.max(b.abs())) / scale;
            if err < best.0 {
                best = (err, x);
            }
            if err < 1e-6 {
                break;
            }
            {
                let hstep = scale * 1e-3;
                let mut j = [[0.0f64; 3]; 3];
                for c in 0..3 {
                    let mut xp = x;
                    xp[c] += hstep;
                    let fp = t(xp);
                    for r in 0..3 {
                        j[r][c] = (fp[r] - fx[r]) / hstep;
                    }
                }
                let Some(inv) = inv3(j) else { break };
                for i in 0..3 {
                    x[i] += inv[i][0] * r[0] + inv[i][1] * r[1] + inv[i][2] * r[2];
                }
            }
            if x.iter().any(|v| !v.is_finite()) {
                break;
            }
        }
        let x = best.1.map(|v| v as f32);
        best.0.is_finite().then(|| (x, self.decode(x, None)))
    }
}

fn inv3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let c = |r0: usize, c0: usize, r1: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    Some([
        [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
        [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
    ])
}

/// A [`CalibTable`]'s nodes: hue (around the circle), saturation (0..=1) and value (0..=1 in `sqrt(value)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dims {
    pub h: usize,
    pub s: usize,
    pub v: usize,
}

impl Dims {
    pub const DEFAULT: Dims = Dims { h: CALT_H, s: CALT_S, v: CALT_V };

    pub fn nodes(self) -> usize {
        self.h * self.s * self.v
    }

    /// The colour a node stands for: hue (degrees), saturation and value in linear ProPhoto (its value never quite
    /// 0, so a black node still has a direction to scale).
    fn node_hsv(self, n: usize) -> (f32, f32, f32) {
        let si = n % self.s;
        let hi = (n / self.s) % self.h;
        let vi = n / (self.s * self.h);
        let h = hi as f32 * 360.0 / self.h as f32;
        let s = si as f32 / (self.s - 1) as f32;
        let ve = (vi as f32 / (self.v - 1) as f32).max(0.02);
        (h, s, ve * ve)
    }
}

#[inline]
fn mul(m: &[[f32; 3]; 3], c: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2])
}

/// HSV of a colour whose largest channel is positive (a negative smallest channel gives a saturation above 1).
#[inline]
fn rgb_to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let d = mx - mn;
    if !(mx > 0.0) || d <= 0.0 {
        return (0.0, 0.0, mx);
    }
    let h = if mx == c[0] {
        (c[1] - c[2]) / d
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    ((h * 60.0).rem_euclid(360.0), d / mx, mx)
}

#[inline]
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h.rem_euclid(360.0) / 60.0).min(5.999_999);
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as u32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// `T(C · T⁻¹(y))` sampled over the decoded colour's HSV in linear ProPhoto: per node `(hue shift °, saturation
/// scale, value scale)`, value-major, hue-middle, saturation-minor (as a DNG table is laid out).
#[derive(Clone, Debug, PartialEq)]
pub struct CalibTable {
    pub dims: Dims,
    pub data: Vec<[f32; 3]>,
}

impl CalibTable {
    /// The table's floats, node by node.
    pub fn floats(&self) -> impl Iterator<Item = f32> + '_ {
        self.data.iter().flatten().copied()
    }

    #[inline]
    fn at(&self, vi: usize, hi: usize, si: usize) -> [f32; 3] {
        self.data[(vi * self.dims.h + hi) * self.dims.s + si]
    }

    /// One decoded colour (linear Rec.2020) as it decodes with the primaries applied ahead of the tables.
    #[inline]
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let (to, from) = pro();
        let p = mul(to, c);
        let mx = p[0].max(p[1]).max(p[2]);
        if !(mx > 0.0) || !mx.is_finite() {
            return c;
        }
        let (h, s, v) = rgb_to_hsv(p);
        // trilinear, hue wrapping
        let Dims { h: nh, s: ns, v: nv } = self.dims;
        let hf = h / 360.0 * nh as f32;
        let h0 = (hf.floor() as usize).min(nh - 1);
        let th = (hf - h0 as f32).clamp(0.0, 1.0);
        let h1 = (h0 + 1) % nh;
        let sf = s.min(1.0) * (ns - 1) as f32;
        let s0 = (sf.floor() as usize).min(ns - 2);
        let ts = (sf - s0 as f32).clamp(0.0, 1.0);
        let vf = v.min(1.0).sqrt() * (nv - 1) as f32;
        let v0 = (vf.floor() as usize).min(nv - 2);
        let tv = (vf - v0 as f32).clamp(0.0, 1.0);
        let lerp = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t) };
        let plane = |vi: usize| {
            let lo = lerp(self.at(vi, h0, s0), self.at(vi, h0, s0 + 1), ts);
            let hi = lerp(self.at(vi, h1, s0), self.at(vi, h1, s0 + 1), ts);
            lerp(lo, hi, th)
        };
        let [dh, ss, vs] = lerp(plane(v0), plane(v0 + 1), tv);
        mul(from, hsv_to_rgb(h + dh, s * ss, v * vs))
    }
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |t| t.get()).clamp(1, 16)
}

fn pro() -> &'static ([[f32; 3]; 3], [[f32; 3]; 3]) {
    static P: OnceLock<([[f32; 3]; 3], [[f32; 3]; 3])> = OnceLock::new();
    P.get_or_init(crate::light_v3::prophoto_matrices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_raw::profile::{HsvTable, ProfileLook};

    /// Tables that twist hue and saturation by hue and value, like a real profile's.
    fn tables() -> ProfileTables {
        let (h, s, v) = (36, 8, 4);
        let mut data = Vec::new();
        for vi in 0..v {
            for hi in 0..h {
                for si in 0..s {
                    let hue = hi as f32 * 10.0;
                    data.push([6.0 * (hue.to_radians() * 2.0).sin(), 1.0 + 0.15 * (hue.to_radians()).cos() * si as f32 / 7.0, 1.0 - 0.03 * vi as f32 * si as f32 / 7.0]);
                }
            }
        }
        let look = HsvTable { hue_divisions: h, sat_divisions: s, val_divisions: v, data, srgb_value: false };
        let profile = ProfileLook { look_table: Some(look), ..Default::default() };
        ProfileTables::new(&profile, 0.5).expect("tables")
    }

    #[test]
    fn calibration_ahead_of_the_tables_matches_decoding_with_it() {
        let dt = DecodeTables::new(tables(), 1.2);
        let m = [[0.9, 0.05, 0.02], [0.08, 0.97, 0.03], [0.02, -0.02, 0.95]];
        let m = m.map(|r: [f32; 3]| {
            let s: f32 = r.iter().sum();
            r.map(|v| v / s)
        });
        let t = dt.table_for(&m);
        let mut worst = 0.0f32;
        for x in [[0.3f32, 0.1, 0.05], [0.05, 0.2, 0.4], [0.2, 0.25, 0.1], [0.6, 0.55, 0.5], [0.02, 0.01, 0.015], [0.15, 0.3, 0.3]] {
            let want = dt.decode(x, Some(&m));
            let got = t.apply(dt.decode(x, None));
            // (relative to the colour's brightest channel: a near-zero channel of a saturated colour is no measure)
            let top = want.iter().fold(0.0f32, |a, b| a.max(b.abs()));
            for i in 0..3 {
                worst = worst.max((got[i] - want[i]).abs() / top);
            }
        }
        assert!(worst < 0.02, "relative error {worst}");
        // neutral stays neutral
        let g = t.apply(dt.decode([0.2, 0.2, 0.2], None));
        assert!((g[0] - g[1]).abs() < 2e-3 && (g[1] - g[2]).abs() < 2e-3, "{g:?}");
        // the same matrix again is the same table
        assert!(Arc::ptr_eq(&t, &dt.table_for(&m)));
    }
}

#[cfg(test)]
mod real_tests {
    use super::*;

    /// Interpolation error of the table against applying the primaries at decode, on a real Adobe Standard profile
    /// (when installed): `cargo test --release -p lightcraft-pipeline real_profile -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_profile_accuracy() {
        let path = "/Library/Application Support/Adobe/CameraRaw/CameraProfiles/Adobe Standard/Canon EOS R5 Mark II Adobe Standard.dcp";
        let Ok(bytes) = std::fs::read(path) else { return };
        let dcp = lightcraft_raw::dcp::parse_dcp(&bytes).unwrap();
        let tables = ProfileTables::new(&dcp.color.profile, 0.5).unwrap();
        let enc = |v: f32| v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0;
        let dims_list: Vec<Dims> = std::env::var("CALT_DIMS")
            .ok()
            .map(|s| s.split(';').map(|d| { let v: Vec<usize> = d.split(',').map(|x| x.parse().unwrap()).collect(); Dims { h: v[0], s: v[1], v: v[2] } }).collect())
            .unwrap_or(vec![Dims::DEFAULT]);
        for dims in dims_list {
            let dt = DecodeTables::with_dims(tables.clone(), 1.6, dims);
            for (name, cal) in [("rh+100", lightcraft_develop::Calibration { red_hue: 100.0, ..Default::default() }), ("rs+100", lightcraft_develop::Calibration { red_sat: 100.0, ..Default::default() }), ("bh-60", lightcraft_develop::Calibration { blue_hue: -60.0, ..Default::default() })] {
                let Some(m) = crate::colorops::calibration_prophoto(&cal) else { continue };
                let t0 = std::time::Instant::now();
                let t = dt.table_for(&m);
                let ms = t0.elapsed().as_secs_f64() * 1e3;
                let (to, from) = pro();
                let mut errs = Vec::new();
                for hi in 0..120 {
                    for s in [0.05f32, 0.15, 0.3, 0.45, 0.6, 0.75] {
                        for v in [0.01f32, 0.03, 0.08, 0.15, 0.3, 0.6] {
                            let x = mul(from, hsv_to_rgb(hi as f32 * 3.0 + 0.7, s, v));
                            let _ = to;
                            let want = dt.decode(x, Some(&m));
                            let got = t.apply(dt.decode(x, None));
                            let e = (0..3).map(|i| (enc(got[i]) - enc(want[i])).abs()).fold(0.0f32, f32::max);
                            errs.push(e);
                        }
                    }
                }
                errs.sort_by(f32::total_cmp);
                let mean = errs.iter().sum::<f32>() / errs.len() as f32;
                eprintln!("{dims:?} {name}: mean {mean:.3} p90 {:.2} p99 {:.2} max {:.2} (8-bit, gamma 2.2), build {ms:.1} ms", errs[errs.len() * 9 / 10], errs[errs.len() * 99 / 100], errs[errs.len() - 1]);
            }
        }
    }
}
