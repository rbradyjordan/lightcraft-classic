//! Hot pixels on sensors that don't list their defects.
//!
//! A hot pixel is a single photosite that reads far too bright: a leaky or stuck cell, most visible
//! at high ISO and in dark areas. Demosaicing turns it into a small saturated dot of its colour
//! (red, green or blue), and colour noise reduction can only make that dot fainter, since the photosite
//! is too bright, not just the wrong colour. DNGs list such pixels in their opcodes and Panasonic marks
//! them in the data (both repaired elsewhere); other raws, such as Sony ARWs, carry no list.
//!
//! [`RawImage::suppress_hot_pixels`] finds them in the mosaic, before demosaicing:
//!
//! 1. **Noise model.** On a sparse sample of the image, each photosite is compared with the median of
//!    its same-colour neighbours. The spread of that difference, per brightness, gives the noise
//!    σ(level) as `σ² = a · level + b` (shot noise plus read noise), fitted to the image itself.
//! 2. **Candidates.** A photosite more than [`K_HOT`] σ above *every* same-colour neighbour (the
//!    nearest eight, two photosites away on a Bayer grid, the nearest greens for green).
//! 3. **Real light is kept.** A star, a spark or a specular point lights more than one photosite: its
//!    direct neighbours are raised too. A candidate with at least [`MIN_LIT`] neighbours more than
//!    [`K_SPOT`] σ above their own surroundings is left alone. Hot photosites also come in adjacent
//!    pairs, so a single lit neighbour doesn't count.
//! 4. The rest are replaced by the median of their same-colour neighbours.
//!
//! If more than a share of the photosites would be replaced (by default [`HOT_PIXEL_MAX_SHARE`]; the caller may
//! choose another), the image doesn't fit the model (a synthetic pattern, a star field shot through a pinhole) and
//! nothing is changed. Real light kept in step 3 doesn't count: a dense star field still has its hot pixels removed.

use crate::{RawData, RawImage};
use rayon::prelude::*;

/// A candidate stands more than this many σ above the brightest of its same-colour neighbours (pure noise
/// hardly reaches 4.5 σ above the brightest of eight; measured on two ILCE-7M4 files at ISO 3200 and 25600).
const K_HOT: f32 = 5.0;
/// A direct neighbour this many σ above its own surroundings means the light is real.
const K_SPOT: f32 = 4.0;
/// ...and it takes this many lit neighbours (a hot pair has one).
const MIN_LIT: usize = 2;
/// Every this many rows and columns are sampled for the noise model.
const SAMPLE_STEP: usize = 5;
/// Brightness bins of the noise model (on a square-root scale), and the samples a bin needs.
const BINS: usize = 32;
const MIN_BIN_SAMPLES: usize = 64;
/// Photosites this close to the active area's edge are left alone (their neighbourhood is cut).
const MARGIN: usize = 4;
/// More replaced than this share of the photosites and the result is discarded (unless the caller chooses another).
pub const HOT_PIXEL_MAX_SHARE: f64 = 2e-3;

/// For one position in the CFA pattern: the offsets of the nearest same-colour photosites (at most 8,
/// within two photosites) and of the 8 direct neighbours.
#[derive(Clone)]
struct Phase {
    same: Vec<(isize, isize)>,
    around: [(isize, isize); 8],
}

fn phases(cfa: &crate::Cfa) -> Vec<Phase> {
    let around = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];
    let (pw, ph) = (cfa.width, cfa.height);
    (0..ph)
        .flat_map(|j| (0..pw).map(move |i| (i, j)))
        .map(|(i, j)| {
            // anchored far enough from 0 that i + dx stays positive
            let (x0, y0) = (i + 2 * pw, j + 2 * ph);
            let c = cfa.color_at(x0, y0);
            let mut same: Vec<(isize, isize)> = (-2isize..=2)
                .flat_map(|dy| (-2isize..=2).map(move |dx| (dx, dy)))
                .filter(|&(dx, dy)| (dx, dy) != (0, 0) && cfa.color_at((x0 as isize + dx) as usize, (y0 as isize + dy) as usize) == c)
                .collect();
            same.sort_by_key(|&(dx, dy)| dx * dx + dy * dy);
            same.truncate(8);
            Phase { same, around }
        })
        .collect()
}

/// The noise σ at a brightness (in raw counts above black): `sqrt(a · level + b)`.
#[derive(Clone, Copy, Debug)]
struct Noise {
    a: f32,
    b: f32,
}

impl Noise {
    fn sigma(&self, level: f32) -> f32 {
        (self.a * level.max(0.0) + self.b).max(1.0).sqrt()
    }
}

/// The median of `v` (the mean of the middle two when their number is even). Reorders `v`.
fn median(v: &mut [f32]) -> f32 {
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    // (selecting the middle element gives the value a full sort would put there; for an even count, the one before it
    // is the largest of the lower part)
    let (lower, mid, _) = v.select_nth_unstable_by(n / 2, f32::total_cmp);
    let mid = *mid;
    if n % 2 == 1 { mid } else { 0.5 * (lower.iter().copied().max_by(f32::total_cmp).unwrap_or(mid) + mid) }
}

/// Deviations (twice them) below this are counted in a histogram; the few larger ones are kept as they are.
const HIST: usize = 1024;

/// The noise model's samples by brightness bin: the sum of their levels, their number and their deviations (twice
/// them: a histogram of the small ones, the rest listed).
struct Bins {
    sums: [f64; BINS],
    counts: [usize; BINS],
    hists: Vec<[u32; HIST]>,
    large: [Vec<u32>; BINS],
}

impl Default for Bins {
    fn default() -> Self {
        Bins { sums: [0.0; BINS], counts: [0; BINS], hists: vec![[0; HIST]; BINS], large: Default::default() }
    }
}

impl Bins {
    #[inline]
    fn add(&mut self, b: usize, level: f32, dev2: u32, sum: bool) {
        if sum {
            self.sums[b] += level as f64;
        }
        self.counts[b] += 1;
        match self.hists[b].get_mut(dev2 as usize) {
            Some(c) => *c += 1,
            None => self.large[b].push(dev2),
        }
    }
    fn merge(mut self, other: Self) -> Self {
        for b in 0..BINS {
            self.sums[b] += other.sums[b];
            self.counts[b] += other.counts[b];
            self.hists[b].iter_mut().zip(&other.hists[b]).for_each(|(a, o)| *a += o);
            self.large[b].extend_from_slice(&other.large[b]);
        }
        self
    }
    /// The median deviation of bin `b` ([`median`] of the deviations themselves).
    fn median(&mut self, b: usize) -> f32 {
        let (hist, large, n) = (&self.hists[b], &mut self.large[b], self.counts[b]);
        if n == 0 {
            return 0.0;
        }
        large.sort_unstable();
        // the k-th smallest (from 0)
        let kth = |k: usize| {
            let mut seen = 0;
            for (v, &c) in hist.iter().enumerate() {
                seen += c as usize;
                if seen > k {
                    return v as f32 * 0.5;
                }
            }
            large.get(k - seen).map_or(0.0, |&v| v as f32 * 0.5)
        };
        if n % 2 == 1 { kth(n / 2) } else { 0.5 * (kth(n / 2 - 1) + kth(n / 2)) }
    }
}

/// Sort 8 values with a fixed network of 19 compare-exchanges (no branches on the data).
#[inline]
fn sort8(v: &mut [u16; 8]) {
    const NET: [(usize, usize); 19] = [
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (2, 4),
        (3, 5),
        (1, 4),
        (3, 6),
        (1, 2),
        (3, 4),
        (5, 6),
    ];
    for (i, j) in NET {
        let (a, b) = (v[i], v[j]);
        v[i] = a.min(b);
        v[j] = a.max(b);
    }
}

/// For one position in the CFA pattern, in a mosaic of a given width: the flat offsets of its same-colour neighbours,
/// `n` of them, padded to 8 by repeating the first (which changes neither their maximum nor their minimum).
#[derive(Clone, Copy)]
struct Near {
    off: [isize; 8],
    n: usize,
}

/// The sample view the passes work on: the u16 mosaic, its width, the CFA pattern's size and, per position in it,
/// the same-colour neighbours and the direct ones.
struct View<'a> {
    d: &'a [u16],
    w: usize,
    pw: usize,
    ph: usize,
    near: Vec<Near>,
    around: Vec<[(isize, isize); 8]>,
}

impl<'a> View<'a> {
    fn new(d: &'a [u16], w: usize, cfa: &crate::Cfa, phases: &[Phase]) -> Self {
        let near = phases
            .iter()
            .map(|p| {
                let flat: Vec<isize> = p.same.iter().map(|&(dx, dy)| dy * w as isize + dx).collect();
                let mut off = [flat.first().copied().unwrap_or(0); 8];
                off[..flat.len()].copy_from_slice(&flat);
                Near { off, n: flat.len() }
            })
            .collect();
        View { d, w, pw: cfa.width, ph: cfa.height, near, around: phases.iter().map(|p| p.around).collect() }
    }

    /// Value at full-image `(x, y)`; callers keep `(x, y)` inside the image.
    #[inline]
    fn at(&self, x: isize, y: isize) -> f32 {
        self.d[y as usize * self.w + x as usize] as f32
    }
    #[inline]
    fn near(&self, x: usize, y: usize) -> &Near {
        &self.near[(y % self.ph) * self.pw + (x % self.pw)]
    }
    /// The same-colour neighbours of the photosite at flat index `i`, ascending, then `u16::MAX` past the `near.n` real ones.
    #[inline]
    fn sorted(&self, i: usize, near: &Near) -> [u16; 8] {
        let mut v = [u16::MAX; 8];
        for k in 0..near.n {
            v[k] = self.d[(i as isize + near.off[k]) as usize];
        }
        sort8(&mut v);
        v
    }
    /// The median of the same-colour neighbours of the photosite at flat index `i` (as [`median`] has it).
    #[inline]
    fn median_of(&self, i: usize, near: &Near) -> f32 {
        let v = self.sorted(i, near);
        let n = near.n;
        if n % 2 == 1 { v[n / 2] as f32 } else { 0.5 * (v[n / 2 - 1] as f32 + v[n / 2] as f32) }
    }
    /// The median of the same-colour neighbours of `(x, y)`.
    #[inline]
    fn median_at(&self, x: usize, y: usize) -> f32 {
        self.median_of(y * self.w + x, self.near(x, y))
    }
    /// The same-colour neighbours' values around `(x, y)` into `buf`, and their maximum.
    fn neighbours(&self, x: usize, y: usize, buf: &mut Vec<f32>) -> f32 {
        buf.clear();
        let i = y * self.w + x;
        let near = self.near(x, y);
        let mut max = f32::MIN;
        for &o in &near.off[..near.n] {
            let v = self.d[(i as isize + o) as usize] as f32;
            max = max.max(v);
            buf.push(v);
        }
        max
    }
}

impl RawImage {
    /// Replace isolated hot photosites by the median of their same-colour neighbours (see the module docs).
    /// Returns how many were replaced. Only single-plane integer CFA data is examined.
    pub fn suppress_hot_pixels(&mut self) -> usize {
        self.suppress_hot_pixels_with(HOT_PIXEL_MAX_SHARE)
    }

    /// [`Self::suppress_hot_pixels`], giving up when more than `max_share` of the photosites (0..1) would be replaced.
    pub fn suppress_hot_pixels_with(&mut self, max_share: f64) -> usize {
        let Some(cfa) = self.cfa.clone() else { return 0 };
        let (w, h, a) = (self.width, self.height, self.active_area);
        let black = self.black.mean();
        let RawData::U16(d) = &mut self.data else { return 0 };
        if self.cpp != 1
            || !crate::cfa_valid(&cfa)
            || w.checked_mul(h) != Some(d.len())
            || a.width < 4 * MARGIN
            || a.height < 4 * MARGIN
            || a.x + a.width > w
            || a.y + a.height > h
            || !black.is_finite()
        {
            return 0;
        }
        let phases = phases(&cfa);
        if phases.iter().any(|p| p.same.len() < 4) {
            return 0;
        }
        let (x0, x1, y0, y1) = (a.x + MARGIN, a.x + a.width - MARGIN, a.y + MARGIN, a.y + a.height - MARGIN);
        let range = (self.white.iter().copied().fold(0.0f32, f32::max) - black).max(1.0);
        let fixes = {
            let v = View::new(d.as_slice(), w, &cfa, &phases);
            let Some(noise) = noise_model(&v, (x0, x1, y0, y1), black, range) else { return 0 };
            let candidates = candidates(&v, (x0, x1, y0, y1), black, noise);
            let n_cand = candidates.len();
            let kept: Vec<_> = candidates.into_par_iter().filter(|&(x, y, _)| !lit_around(&v, x, y, black, noise)).collect();
            // (real light kept above doesn't count against the limit)
            let sites = (x1 - x0) * (y1 - y0);
            let limit = max_share * sites as f64;
            if limit.is_nan() || kept.len() as f64 > limit {
                return 0;
            }
            if std::env::var_os("LIGHTCRAFT_PROFILE").is_some() {
                eprintln!(
                    "  hot pixels: noise σ² = {:.3}·L + {:.1} (σ at 0: {:.1}, at 1 %: {:.1}), {n_cand} candidates, {} real light",
                    noise.a,
                    noise.b,
                    noise.sigma(0.0),
                    noise.sigma(0.01 * range),
                    n_cand - kept.len()
                );
                // the strongest excesses below the threshold, to see how far the dots are
                let mut hist = [0usize; 12];
                let mut buf2 = Vec::with_capacity(8);
                for y in (y0..y1).step_by(1) {
                    for x in x0..x1 {
                        let s = v.at(x as isize, y as isize);
                        let max = v.neighbours(x, y, &mut buf2);
                        if s <= max {
                            continue;
                        }
                        let m = median(&mut buf2);
                        let k = ((s - max) / noise.sigma(m - black)) as usize;
                        hist[k.min(11)] += 1;
                    }
                }
                eprintln!("  hot pixels: photosites by (s - max neighbour) / σ, 0..11+: {hist:?}");
                // very bright photosites in dark surroundings, whatever the verdict
                let mut bright = 0;
                let mut buf4 = Vec::with_capacity(8);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let s = v.at(x as isize, y as isize) - black;
                        if s < 1500.0 {
                            continue;
                        }
                        v.neighbours(x, y, &mut buf4);
                        let m = median(&mut buf4) - black;
                        if m > 300.0 {
                            continue;
                        }
                        bright += 1;
                        if bright <= 4 {
                            eprintln!(
                                "  bright at ({x}, {y}), colour {}, s {s:.0}, median {m:.0}, lit {}:",
                                cfa.color_at(x, y),
                                lit_around(&v, x, y, black, noise)
                            );
                            for dy in -3isize..=3 {
                                let row: Vec<String> =
                                    (-3isize..=3).map(|dx| format!("{:6.0}", v.at(x as isize + dx, y as isize + dy) - black)).collect();
                                eprintln!("    {}", row.join(" "));
                            }
                        }
                    }
                }
                eprintln!("  bright photosites in dark surroundings: {bright}");
                // a few candidates rejected as real light: their 5 × 5 neighbourhood above black
                let mut shown = 0;
                let mut buf3 = Vec::with_capacity(8);
                for y in y0..y1 {
                    for x in x0..x1 {
                        if shown >= 6 {
                            break;
                        }
                        let s = v.at(x as isize, y as isize);
                        let max = v.neighbours(x, y, &mut buf3);
                        if s <= max {
                            continue;
                        }
                        let m = median(&mut buf3);
                        if s - max > 8.0 * noise.sigma(m - black) && lit_around(&v, x, y, black, noise) {
                            shown += 1;
                            eprintln!("  rejected at ({x}, {y}), colour {}:", cfa.color_at(x, y));
                            for dy in -2isize..=2 {
                                let row: Vec<String> =
                                    (-2isize..=2).map(|dx| format!("{:6.0}", v.at(x as isize + dx, y as isize + dy) - black)).collect();
                                eprintln!("    {}", row.join(" "));
                            }
                        }
                    }
                }
            }
            kept
        };
        for &(x, y, r) in &fixes {
            d[y * w + x] = r;
        }
        fixes.len()
    }
}

/// Fit `σ² = a · level + b` to the spread of (photosite − median of its same-colour neighbours) on a sample.
fn noise_model(v: &View<'_>, (x0, x1, y0, y1): (usize, usize, usize, usize), black: f32, range: f32) -> Option<Noise> {
    let bin_of = |level: f32| (((level.max(0.0) / range).sqrt() * BINS as f32) as usize).min(BINS - 1);
    let rows: Vec<usize> = (y0..y1).step_by(SAMPLE_STEP).collect();
    // (a deviation is a whole photosite value less a median of them, so a multiple of ½: kept as twice itself)
    let per_row: Vec<Vec<(usize, f32, u32)>> = rows
        .par_iter()
        .map(|&y| {
            (x0..x1)
                .step_by(SAMPLE_STEP)
                .map(|x| {
                    let m = v.median_at(x, y);
                    let level = m - black;
                    let dev = (v.at(x as isize, y as isize) - m).abs();
                    debug_assert_eq!((2.0 * dev).fract(), 0.0);
                    (bin_of(level), level, (2.0 * dev) as u32)
                })
                .collect()
        })
        .collect();
    // Per bin: the sum of the levels, their count and a histogram of the deviations. Counts add up in any order;
    // sums in floating point only when no partial sum is ever rounded: with a black level on a quarter step, every
    // level (a half step less a quarter one, under 2^17) is a whole number of quarters and every partial sum of them
    // stays far below 2^53 quarters, so the rows' sums are added in parallel. Any other black level keeps the order
    // the samples come in.
    let exact = black.is_finite() && black.abs() <= 65535.0 && (4.0 * black).fract() == 0.0;
    let mut bins = per_row
        .par_iter()
        .with_min_len(32)
        .fold(Bins::default, |mut bins, row| {
            for &(b, level, dev2) in row {
                bins.add(b, level, dev2, exact);
            }
            bins
        })
        .reduce(Bins::default, Bins::merge);
    if !exact {
        bins.sums = [0.0; BINS];
        for &(b, level, _) in per_row.iter().flatten() {
            bins.sums[b] += level as f64;
        }
    }
    // per bin: mean level and σ from the median absolute deviation (robust to the hot pixels themselves)
    let mut pts: Vec<(f64, f64, f64)> = Vec::new();
    for b in 0..BINS {
        let n = bins.counts[b];
        if n >= MIN_BIN_SAMPLES {
            let s = 1.4826 * bins.median(b) as f64;
            pts.push((bins.sums[b] / n as f64, s * s, n as f64));
        }
    }
    if pts.is_empty() {
        return None;
    }
    // weighted least squares for σ² = a·L + b, both kept ≥ 0
    let (sw, sl, sv) = pts.iter().fold((0.0, 0.0, 0.0), |(w, l, s), &(lv, var, n)| (w + n, l + n * lv, s + n * var));
    let (ml, mv) = (sl / sw, sv / sw);
    let (cov, varl) = pts.iter().fold((0.0, 0.0), |(c, vl), &(lv, var, n)| (c + n * (lv - ml) * (var - mv), vl + n * (lv - ml) * (lv - ml)));
    let a = if varl > 0.0 { (cov / varl).max(0.0) } else { 0.0 };
    let b = (mv - a * ml).max(0.0);
    (a.is_finite() && b.is_finite()).then_some(Noise { a: a as f32, b: b as f32 })
}

/// Photosites far above every same-colour neighbour, with the value to replace them by.
///
/// Every photosite of a row is compared with its neighbours at once: for each offset any CFA position has a
/// same-colour neighbour at, a mask per column keeps that neighbour where it is one of the photosite's (the
/// row's maximum and minimum then come out of plain loops over contiguous memory, which the compiler vectorises).
fn candidates(v: &View<'_>, (x0, x1, y0, y1): (usize, usize, usize, usize), black: f32, noise: Noise) -> Vec<(usize, usize, u16)> {
    // the offsets any CFA position uses, and per row of the pattern and offset, whether each column uses it
    let mut union: Vec<isize> = v.near.iter().flat_map(|n| n.off[..n.n].iter().copied()).collect();
    union.sort_unstable();
    union.dedup();
    // (`None`: no column of that pattern row uses the offset; an empty mask: every column does)
    let masks: Vec<Option<Vec<u16>>> = (0..v.ph * union.len())
        .into_par_iter()
        .map(|rk| {
            let (r, o) = (rk / union.len(), union[rk % union.len()]);
            let pattern: Vec<u16> =
                v.near[r * v.pw..][..v.pw].iter().map(|n| if n.off[..n.n].contains(&o) { u16::MAX } else { 0 }).collect();
            if pattern.iter().all(|&m| m == 0) {
                None
            } else if pattern.iter().all(|&m| m == u16::MAX) {
                Some(Vec::new())
            } else {
                // (column x uses pattern[x % pw])
                Some((0..x1).map(|x| pattern[x % v.pw]).collect())
            }
        })
        .collect();
    let n = x1 - x0;
    (y0..y1)
        .into_par_iter()
        .flat_map_iter(|y| {
            let r = y % v.ph;
            let (mut max, mut min) = (vec![0u16; n], vec![u16::MAX; n]);
            for (k, &o) in union.iter().enumerate() {
                let Some(mask) = &masks[r * union.len() + k] else { continue };
                let start = ((y * v.w + x0) as isize + o) as usize;
                let src = &v.d[start..start + n];
                if mask.is_empty() {
                    for ((mx, mn), &q) in max.iter_mut().zip(min.iter_mut()).zip(src) {
                        *mx = (*mx).max(q);
                        *mn = (*mn).min(q);
                    }
                } else {
                    for (((mx, mn), &q), &m) in max.iter_mut().zip(min.iter_mut()).zip(src).zip(&mask[x0..x1]) {
                        *mx = (*mx).max(q & m);
                        *mn = (*mn).min(q | !m);
                    }
                }
            }
            let row = &v.d[y * v.w + x0..][..n];
            let mut out = Vec::new();
            for (j, ((&s, &max), &min)) in row.iter().zip(&max).zip(&min).enumerate() {
                if s <= max {
                    continue;
                }
                let (s, max) = (s as f32, max as f32);
                // σ rises with level and the median is at least the dimmest neighbour, so σ there bounds the
                // threshold from below: most photosites fail it without sorting their neighbours
                if s - max <= K_HOT * noise.sigma(min as f32 - black) {
                    continue;
                }
                let x = x0 + j;
                let m = v.median_of(y * v.w + x, v.near(x, y));
                if s - max > K_HOT * noise.sigma(m - black) {
                    out.push((x, y, m.round().clamp(0.0, u16::MAX as f32) as u16));
                }
            }
            out
        })
        .collect()
}

/// Are at least [`MIN_LIT`] direct neighbours of `(x, y)` clearly above their own same-colour surroundings
/// (real light)? A single one is not enough: hot photosites also come in adjacent pairs.
fn lit_around(v: &View<'_>, x: usize, y: usize, black: f32, noise: Noise) -> bool {
    v.around[(y % v.ph) * v.pw + (x % v.pw)]
        .iter()
        .filter(|&&(dx, dy)| {
            let (nx, ny) = ((x as isize + dx) as usize, (y as isize + dy) as usize);
            let s = v.at(nx as isize, ny as isize);
            let m = v.median_at(nx, ny);
            s - m > K_SPOT * noise.sigma(m - black)
        })
        .count()
        >= MIN_LIT
}

#[cfg(test)]
mod tests {
    use crate::*;

    /// A `w × h` RGGB mosaic, black 512, white 16383, flat grey 2000 counts above black with
    /// deterministic noise of about σ ≈ 30 counts.
    fn mosaic(w: usize, h: usize) -> RawImage {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut noise = || {
            // sum of 4 uniforms, about N(0, 1)
            (0..4)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 11) as f32 / (1u64 << 53) as f32 - 0.5
                })
                .sum::<f32>()
                * 1.732
        };
        let data = (0..w * h).map(|_| (512.0 + 2000.0 + 30.0 * noise()).round() as u16).collect();
        RawImage {
            format: RawFormat::Arw,
            width: w,
            height: h,
            cpp: 1,
            data: RawData::U16(data),
            cfa: Cfa::bayer("RGGB"),
            bits: 14,
            black: BlackLevel::uniform(512.0),
            white: vec![16383.0],
            active_area: Rect::new(0, 0, w, h),
            crop: Rect::new(0, 0, w, h),
            orientation: Orientation::Normal,
            color: ColorData::default(),
            wb_multipliers: None,
            linearized: false,
            opcodes: OpcodeLists::default(),
            lens_metadata: Default::default(),
            pixel_aspect: 1.0,
            metadata: Metadata::default(),
        }
    }

    fn get(r: &RawImage, x: usize, y: usize) -> u16 {
        match &r.data {
            RawData::U16(d) => d[y * r.width + x],
            RawData::F32(_) => 0,
        }
    }

    fn set(r: &mut RawImage, x: usize, y: usize, v: u16) {
        let w = r.width;
        if let RawData::U16(d) = &mut r.data {
            d[y * w + x] = v;
        }
    }

    #[test]
    fn flat_noise_is_left_alone() {
        let mut r = mosaic(256, 256);
        let before = r.data.clone();
        assert_eq!(r.suppress_hot_pixels(), 0);
        assert_eq!(r.data, before);
    }

    #[test]
    fn single_hot_photosites_of_each_colour_are_replaced() {
        let mut r = mosaic(256, 256);
        // red (even, even), green (odd, even), blue (odd, odd)
        for &(x, y) in &[(100, 100), (101, 60), (151, 151)] {
            set(&mut r, x, y, 9000);
        }
        assert_eq!(r.suppress_hot_pixels(), 3);
        for &(x, y) in &[(100, 100), (101, 60), (151, 151)] {
            let v = get(&r, x, y) as f32;
            assert!((v - 2512.0).abs() < 120.0, "({x}, {y}) = {v}");
        }
    }

    #[test]
    fn an_adjacent_hot_pair_is_replaced() {
        let mut r = mosaic(256, 256);
        set(&mut r, 80, 80, 9000);
        set(&mut r, 80, 81, 8000);
        assert_eq!(r.suppress_hot_pixels(), 2);
        assert!(get(&r, 80, 80) < 2700 && get(&r, 80, 81) < 2700);
    }

    #[test]
    fn a_small_star_is_kept() {
        let mut r = mosaic(256, 256);
        // a point of light over a 3 × 3 block: brightest in the middle, its neighbours lit too
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let v = if dx == 0 && dy == 0 { 12000 } else { 5000 };
                set(&mut r, (120 + dx) as usize, (90 + dy) as usize, v);
            }
        }
        let before = r.data.clone();
        assert_eq!(r.suppress_hot_pixels(), 0);
        assert_eq!(r.data, before);
    }

    #[test]
    fn a_hot_photosite_in_a_dark_area_is_replaced() {
        let mut r = mosaic(256, 256);
        // a dark patch near black (noise is then read noise, smaller)
        for y in 32..96 {
            for x in 32..96 {
                set(&mut r, x, y, 512 + 20 + ((x * 7 + y * 13) % 11) as u16);
            }
        }
        set(&mut r, 64, 64, 1500);
        assert_eq!(r.suppress_hot_pixels(), 1);
        assert!(get(&r, 64, 64) < 600);
    }

    #[test]
    fn a_dense_star_field_keeps_its_stars_and_loses_its_hot_pixels() {
        let mut r = mosaic(256, 256);
        // 225 small stars: more candidates than 0.2 % of the photosites, every one of them real light
        for sy in 0..15 {
            for sx in 0..15 {
                let (cx, cy) = (16 + 16 * sx, 16 + 16 * sy);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let v = if dx == 0 && dy == 0 { 12000 } else { 5000 };
                        set(&mut r, (cx + dx) as usize, (cy + dy) as usize, v);
                    }
                }
            }
        }
        let hot = [(24, 24), (105, 72), (201, 153)];
        for &(x, y) in &hot {
            set(&mut r, x, y, 9000);
        }
        assert_eq!(r.suppress_hot_pixels(), 3);
        for &(x, y) in &hot {
            assert!(get(&r, x, y) < 2700, "({x}, {y}) = {}", get(&r, x, y));
        }
        assert_eq!(get(&r, 16, 16), 12000, "a star is left alone");
    }

    #[test]
    fn the_limit_is_the_callers() {
        let mut r = mosaic(256, 256);
        let hot = [(40, 40), (101, 60), (151, 151), (200, 30)];
        for &(x, y) in &hot {
            set(&mut r, x, y, 9000);
        }
        let before = r.data.clone();
        // 4 of 248 × 248 photosites: above a limit of 0.005 %, within 0.01 %
        assert_eq!(r.suppress_hot_pixels_with(5e-5), 0);
        assert_eq!(r.data, before);
        assert_eq!(r.suppress_hot_pixels_with(1e-4), 4);
        assert_eq!(r.clone().suppress_hot_pixels_with(f64::NAN), 0, "a limit that is not a number replaces nothing");
    }

    #[test]
    fn too_many_candidates_change_nothing() {
        let mut r = mosaic(128, 128);
        for y in (8..120).step_by(4) {
            for x in (8..120).step_by(4) {
                set(&mut r, x, y, 12000);
            }
        }
        let before = r.data.clone();
        assert_eq!(r.suppress_hot_pixels(), 0);
        assert_eq!(r.data, before);
    }

    /// The candidates skip sorting a photosite's neighbours when it can't pass with the dimmest of them as its
    /// median. With shot noise (σ rising with level) and photosites on an edge between a dark and a bright area,
    /// that shortcut must find exactly the candidates of the full test on every photosite.
    #[test]
    fn candidates_match_the_full_test_across_an_edge() {
        let (w, h, black) = (128usize, 128usize, 512.0f32);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut noise = || {
            (0..4)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 11) as f32 / (1u64 << 53) as f32 - 0.5
                })
                .sum::<f32>()
                * 1.732
        };
        // dark left, bright right, shot noise σ² = 4 · level + 100
        let mut data: Vec<u16> = (0..w * h)
            .map(|i| {
                let level = if i % w < w / 2 { 400.0 } else { 9000.0 };
                (black + level + (4.0 * level + 100.0).sqrt() * noise()).round() as u16
            })
            .collect();
        // photosites on both sides of the edge, from slightly to far above their brightest neighbours
        for (k, y) in (8..120).step_by(3).enumerate() {
            let x = w / 2 - 2 + k % 4;
            data[y * w + x] = (black + 9000.0 + 60.0 * (k % 9) as f32 + 150.0) as u16;
        }
        let d = &data;
        let cfa = Cfa::bayer("RGGB").unwrap();
        let phases = super::phases(&cfa);
        let v = super::View::new(d, w, &cfa, &phases);
        let area = (super::MARGIN, w - super::MARGIN, super::MARGIN, h - super::MARGIN);
        let noise = super::noise_model(&v, area, black, 16383.0 - black).unwrap();
        assert!(noise.sigma(9000.0) > 2.0 * noise.sigma(400.0), "the fit sees shot noise: {noise:?}");
        // the full test on every photosite
        let mut buf = Vec::new();
        let mut full = Vec::new();
        for y in area.2..area.3 {
            for x in area.0..area.1 {
                let s = v.at(x as isize, y as isize);
                let max = v.neighbours(x, y, &mut buf);
                let m = super::median(&mut buf);
                if s > max && s - max > super::K_HOT * noise.sigma(m - black) {
                    full.push((x, y, m.round() as u16));
                }
            }
        }
        assert!(full.len() >= 10, "the edge has candidates to find: {}", full.len());
        assert_eq!(super::candidates(&v, area, black, noise), full);
    }

    /// The X-Trans pattern of Fujifilm's sensors (0 red, 1 green, 2 blue).
    fn xtrans() -> Cfa {
        let rows = ["GGRGGB", "GGBGGR", "BRGRBG", "GGBGGR", "GGRGGB", "RBGBRG"];
        let pattern = rows.iter().flat_map(|r| r.bytes()).map(|c| match c {
            b'R' => 0,
            b'G' => 1,
            _ => 2,
        });
        Cfa { width: 6, height: 6, origin_x: 0, origin_y: 0, pattern: pattern.collect() }
    }

    /// A mosaic with everything the passes tell apart: shot noise over a gradient, a dark patch, hot photosites
    /// (single, in pairs, of every colour), small stars and a clipped highlight.
    fn scene(w: usize, h: usize, cfa: Cfa, seed: u64) -> RawImage {
        let mut r = mosaic(w, h);
        r.cfa = Some(cfa);
        let mut seed = seed;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f32 / (1u64 << 53) as f32
        };
        for y in 0..h {
            for x in 0..w {
                let level = if x < w / 3 && y < h / 3 { 15.0 } else { 200.0 + 6000.0 * x as f32 / w as f32 };
                let n: f32 = (0..4).map(|_| rnd() - 0.5).sum::<f32>() * 1.732;
                set(&mut r, x, y, (512.0 + level + (2.0 * level + 64.0).sqrt() * n).round().clamp(0.0, 16383.0) as u16);
            }
        }
        for k in 0..60 {
            let (x, y) = (6 + (rnd() * (w - 12) as f32) as usize, 6 + (rnd() * (h - 12) as f32) as usize);
            let v = (3000.0 + 12000.0 * rnd()) as u16;
            set(&mut r, x, y, v);
            if k % 5 == 0 {
                set(&mut r, x + 1, y, v / 2 + 600);
            }
            if k % 7 == 0 {
                // a small star around it instead
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1)] {
                    set(&mut r, (x as isize + dx) as usize, (y as isize + dy) as usize, v / 2);
                }
            }
        }
        for y in h - 20..h - 8 {
            for x in w - 20..w - 8 {
                set(&mut r, x, y, 16383);
            }
        }
        r
    }

    #[test]
    fn the_sorting_network_sorts_every_input() {
        // (a comparator network that sorts every 0/1 input sorts every input)
        for bits in 0u32..256 {
            let mut v: [u16; 8] = std::array::from_fn(|i| ((bits >> i) & 1) as u16);
            let mut want = v;
            want.sort_unstable();
            super::sort8(&mut v);
            assert_eq!(v, want, "{bits:08b}");
        }
        let mut seed = 7u64;
        for _ in 0..2000 {
            let mut v: [u16; 8] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (seed >> 52) as u16
            });
            let mut want = v;
            want.sort_unstable();
            super::sort8(&mut v);
            assert_eq!(v, want);
        }
    }

    #[test]
    fn the_median_is_the_one_a_full_sort_gives() {
        let mut seed = 11u64;
        for n in 1..40 {
            for _ in 0..50 {
                let v: Vec<f32> = (0..n)
                    .map(|_| {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        ((seed >> 58) as f32) * 0.25
                    })
                    .collect();
                let (mut a, mut b) = (v.clone(), v);
                assert_eq!(super::median(&mut a).to_bits(), reference::median(&mut b).to_bits(), "{a:?}");
            }
        }
        assert_eq!(super::median(&mut []), 0.0);
    }

    /// The noise model's per-bin median, from a histogram of the small deviations and a list of the large ones, is the
    /// median of the deviations themselves.
    #[test]
    fn the_binned_median_is_the_median_of_the_deviations() {
        let mut seed = 5u64;
        for n in [1usize, 2, 3, 8, 63, 64, 65, 500, 2001] {
            for spread in [40u64, 3000, 200_000] {
                let mut bins = super::Bins::default();
                let mut devs = Vec::new();
                for _ in 0..n {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    // mostly small, some past the histogram
                    let dev2 = ((seed >> 33) % spread) as u32 * if (seed >> 20).is_multiple_of(7) { 3 } else { 1 };
                    bins.add(3, 1.0, dev2, true);
                    devs.push(dev2 as f32 * 0.5);
                }
                assert_eq!(bins.median(3).to_bits(), reference::median(&mut devs).to_bits(), "{n} values up to {spread}");
            }
        }
    }

    /// The passes give exactly what they gave before they were made faster (the reference below): the same
    /// photosites replaced by the same values, on Bayer and X-Trans mosaics, at the default limit and at one that
    /// gives up.
    #[test]
    fn suppression_matches_the_reference_bit_for_bit() {
        for (name, cfa) in [("bayer", Cfa::bayer("RGGB").unwrap()), ("bggr", Cfa::bayer("BGGR").unwrap()), ("xtrans", xtrans())] {
            for (k, (w, h)) in [(256usize, 192usize), (193, 157), (300, 211)].into_iter().enumerate() {
                let mut base = scene(w, h, cfa.clone(), 0x1234_5678_9abc_def1 ^ (k as u64 * 977));
                // (a black level on a quarter step lets the noise model add its levels up in parallel; any other
                // adds them in sample order)
                for black in [512.0, 511.75, 512.3] {
                    base.black = BlackLevel::uniform(black);
                    for limit in [super::super::HOT_PIXEL_MAX_SHARE, 1e-3, 1e-5] {
                        let (mut fast, mut slow) = (base.clone(), base.clone());
                        let n = fast.suppress_hot_pixels_with(limit);
                        assert_eq!(n, reference::suppress(&mut slow, limit), "{name} {w}×{h}, black {black}, at {limit}");
                        assert_eq!(fast.data, slow.data, "{name} {w}×{h}, black {black}, at {limit}");
                        if limit == super::super::HOT_PIXEL_MAX_SHARE {
                            assert!(n > 10, "{name} {w}×{h}: the scene has hot photosites to replace ({n})");
                        }
                    }
                }
            }
        }
    }

    /// Remove Hot Pixels as it was written before the passes were made faster (fixed-size neighbour arrays, a
    /// sorting network and the CFA position stepped along each row): kept to prove the two agree.
    mod reference {
        use super::super::{BINS, K_HOT, K_SPOT, MARGIN, MIN_BIN_SAMPLES, MIN_LIT, Noise, Phase, SAMPLE_STEP, phases};
        use crate::{RawData, RawImage};

        pub fn median(v: &mut [f32]) -> f32 {
            if v.is_empty() {
                return 0.0;
            }
            v.sort_by(f32::total_cmp);
            let n = v.len();
            if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) }
        }

        struct View<'a> {
            d: &'a [u16],
            w: usize,
            pw: usize,
            ph: usize,
            phases: &'a [Phase],
        }

        impl View<'_> {
            fn at(&self, x: isize, y: isize) -> f32 {
                self.d[y as usize * self.w + x as usize] as f32
            }
            fn phase(&self, x: usize, y: usize) -> &Phase {
                &self.phases[(y % self.ph) * self.pw + (x % self.pw)]
            }
            fn neighbours(&self, x: usize, y: usize, buf: &mut Vec<f32>) -> f32 {
                buf.clear();
                let mut max = f32::MIN;
                for &(dx, dy) in &self.phase(x, y).same {
                    let v = self.at(x as isize + dx, y as isize + dy);
                    max = max.max(v);
                    buf.push(v);
                }
                max
            }
        }

        pub fn suppress(r: &mut RawImage, max_share: f64) -> usize {
            let Some(cfa) = r.cfa.clone() else { return 0 };
            let (w, h, a) = (r.width, r.height, r.active_area);
            let black = r.black.mean();
            let range = (r.white.iter().copied().fold(0.0f32, f32::max) - black).max(1.0);
            let RawData::U16(d) = &mut r.data else { return 0 };
            assert!(a.width >= 4 * MARGIN && a.height >= 4 * MARGIN && w * h == d.len());
            let phases = phases(&cfa);
            if phases.iter().any(|p| p.same.len() < 4) {
                return 0;
            }
            let (x0, x1, y0, y1) = (a.x + MARGIN, a.x + a.width - MARGIN, a.y + MARGIN, a.y + a.height - MARGIN);
            let fixes = {
                let v = View { d: d.as_slice(), w, pw: cfa.width, ph: cfa.height, phases: &phases };
                let Some(noise) = noise_model(&v, (x0, x1, y0, y1), black, range) else { return 0 };
                let mut buf = Vec::with_capacity(8);
                let mut cand = Vec::new();
                for y in y0..y1 {
                    for x in x0..x1 {
                        let s = v.at(x as isize, y as isize);
                        let max = v.neighbours(x, y, &mut buf);
                        if s <= max {
                            continue;
                        }
                        let m = median(&mut buf);
                        if s - max > K_HOT * noise.sigma(m - black) {
                            cand.push((x, y, m.round().clamp(0.0, u16::MAX as f32) as u16));
                        }
                    }
                }
                let kept: Vec<_> = cand.into_iter().filter(|&(x, y, _)| !lit_around(&v, x, y, black, noise, &mut buf)).collect();
                let limit = max_share * ((x1 - x0) * (y1 - y0)) as f64;
                if limit.is_nan() || kept.len() as f64 > limit {
                    return 0;
                }
                kept
            };
            for &(x, y, r) in &fixes {
                d[y * w + x] = r;
            }
            fixes.len()
        }

        fn noise_model(v: &View<'_>, (x0, x1, y0, y1): (usize, usize, usize, usize), black: f32, range: f32) -> Option<Noise> {
            let bin_of = |level: f32| (((level.max(0.0) / range).sqrt() * BINS as f32) as usize).min(BINS - 1);
            let mut bins: Vec<(Vec<f32>, f64, usize)> = vec![(Vec::new(), 0.0, 0); BINS];
            let mut buf = Vec::with_capacity(8);
            for y in (y0..y1).step_by(SAMPLE_STEP) {
                for x in (x0..x1).step_by(SAMPLE_STEP) {
                    v.neighbours(x, y, &mut buf);
                    let m = median(&mut buf);
                    let level = m - black;
                    let b = bin_of(level);
                    bins[b].0.push((v.at(x as isize, y as isize) - m).abs());
                    bins[b].1 += level as f64;
                    bins[b].2 += 1;
                }
            }
            let pts: Vec<(f64, f64, f64)> = bins
                .into_iter()
                .filter(|(dev, _, n)| *n >= MIN_BIN_SAMPLES && !dev.is_empty())
                .map(|(mut dev, sum, n)| {
                    let s = 1.4826 * median(&mut dev) as f64;
                    (sum / n as f64, s * s, n as f64)
                })
                .collect();
            if pts.is_empty() {
                return None;
            }
            let (sw, sl, sv) = pts.iter().fold((0.0, 0.0, 0.0), |(w, l, s), &(lv, var, n)| (w + n, l + n * lv, s + n * var));
            let (ml, mv) = (sl / sw, sv / sw);
            let (cov, varl) =
                pts.iter().fold((0.0, 0.0), |(c, vl), &(lv, var, n)| (c + n * (lv - ml) * (var - mv), vl + n * (lv - ml) * (lv - ml)));
            let a = if varl > 0.0 { (cov / varl).max(0.0) } else { 0.0 };
            let b = (mv - a * ml).max(0.0);
            (a.is_finite() && b.is_finite()).then_some(Noise { a: a as f32, b: b as f32 })
        }

        fn lit_around(v: &View<'_>, x: usize, y: usize, black: f32, noise: Noise, buf: &mut Vec<f32>) -> bool {
            v.phase(x, y)
                .around
                .iter()
                .filter(|&&(dx, dy)| {
                    let (nx, ny) = ((x as isize + dx) as usize, (y as isize + dy) as usize);
                    let s = v.at(nx as isize, ny as isize);
                    v.neighbours(nx, ny, buf);
                    let m = median(buf);
                    s - m > K_SPOT * noise.sigma(m - black)
                })
                .count()
                >= MIN_LIT
        }
    }
}
