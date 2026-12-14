//! Generative spots ([`SpotMode::Generative`]): stored fills that replace a spot in the *source*,
//! before any develop step.
//!
//! A fill is made once (by the engine: `lightcraft_engine::classic_remove`) and kept as pixels in
//! the library's `generated/` folder, content-addressed by SHA-256 ([`blob_path`]). The pixels are
//! camera-linear source values over a box of the stored (EXIF-oriented, uncropped, uncorrected)
//! source, so white balance, exposure, tone, crop, lens corrections and Upright never invalidate
//! them: [`patch_source`] composites them into the source and the render then samples and develops
//! the patched source exactly as it does the photo.
//!
//! At every render the fill is matched to the photo around it: the difference between the photo
//! and the fill just outside the hole is spread across the hole by a membrane (Laplace) fill and
//! added, so the fill meets the photo without a seam even when the source changed a little under it
//! (`docs/generative-remove.md`). A fill whose pixels are not in the library (moved without its
//! `generated/` folder) or not made yet renders a built-in PatchMatch fill as a stand-in, never
//! the original object. So does one made for another photo (a spot copied, synced or applied in a
//! preset: [`for_this_photo`]) and one made before the spot was moved or resized ([`made_for`]).
//!
//! **Order.** Generative fills are made in the source, before every other spot, whatever the list
//! order: a later generative spot sees the earlier ones' fills. A Remove/Heal/Clone/Fill spot listed
//! *before* a generative spot whose hole covers it is dropped from the render ([`drop_covered`]): the
//! fill replaced what it retouched. The others render after the fills, on the developed (patched)
//! photo, so their heal and clone sources read the filled pixels.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use lightcraft_develop::{DevelopSettings, GenFill, GenHole, GenModelPin, GenVariation, Spot, SpotMode};
use lightcraft_geom::Point;
use lightcraft_raster::Rgb32f;
use lightcraft_raster::resample::{Filter, resize};

use crate::SourceInfo;

/// The library folder fills are kept in.
pub const BLOB_DIR: &str = "generated";
/// A fill file's extension.
pub const BLOB_EXT: &str = "lcgen";
const MAGIC: &[u8; 4] = b"LCGN";
/// The fill file format this build writes and reads.
pub const BLOB_VERSION: u8 = 1;
/// How samples are stored: `sqrt(v / scale)` as 16-bit, which keeps shadows fine-grained.
const ENC_SQRT_U16: u8 = 1;
const HEADER: usize = 4 + 1 + 1 + 2 + 4 + 4 + 4;
/// The largest fill a file may hold (a damaged or hostile header must not allocate gigabytes); fills are made
/// at an engine's working size, well under it.
const MAX_SIDE: u32 = 2048;
/// A context box is at least this many source pixels on its long side, so small spots keep detail.
pub const MIN_CONTEXT: f64 = 512.0;
/// The context padded around a stroke is at most this many source pixels on each side, so a long stroke's
/// box stays near the stroke instead of growing with it.
pub const MAX_PAD: f64 = 768.0;
/// The PatchMatch stand-in works at most at this size (its result is upsampled and seam-matched).
const STANDIN_EDGE: usize = 512;

/// A fill's pixels: camera-linear source values, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct GenPatch {
    pub w: usize,
    pub h: usize,
    pub data: Vec<[f32; 3]>,
}

impl GenPatch {
    pub fn image(&self) -> Rgb32f {
        Rgb32f { width: self.w, height: self.h, data: self.data.clone() }
    }
}

/// The bytes of a fill file: a small versioned header (magic, version, encoding, size, scale) and
/// the zlib-compressed samples.
pub fn encode(p: &GenPatch) -> Vec<u8> {
    let peak = p.data.iter().flatten().fold(0f32, |m, v| if v.is_finite() { m.max(*v) } else { m });
    let scale = if peak > 0.0 { peak } else { 1.0 };
    let mut raw = Vec::with_capacity(p.data.len() * 6);
    for v in p.data.iter().flatten() {
        let q = if v.is_finite() { (v.max(0.0) / scale).sqrt().min(1.0) } else { 0.0 };
        raw.extend_from_slice(&((q * 65535.0).round() as u16).to_le_bytes());
    }
    let mut out = Vec::with_capacity(HEADER + raw.len() / 2);
    out.extend_from_slice(MAGIC);
    out.push(BLOB_VERSION);
    out.push(ENC_SQRT_U16);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(p.w as u32).to_le_bytes());
    out.extend_from_slice(&(p.h as u32).to_le_bytes());
    out.extend_from_slice(&scale.to_le_bytes());
    out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
    out
}

/// A fill file's pixels; `None` for anything that isn't a whole fill file of a version this build reads.
pub fn decode(bytes: &[u8]) -> Option<GenPatch> {
    if bytes.len() < HEADER || &bytes[..4] != MAGIC || bytes[4] != BLOB_VERSION || bytes[5] != ENC_SQRT_U16 {
        return None;
    }
    let u32_at = |i: usize| Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    let (w, h) = (u32_at(8)?, u32_at(12)?);
    let scale = f32::from_le_bytes(bytes.get(16..20)?.try_into().ok()?);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let n = w as usize * h as usize * 3;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&bytes[HEADER..], n * 2).ok()?;
    if raw.len() != n * 2 {
        return None;
    }
    let data = raw
        .as_chunks::<6>()
        .0
        .iter()
        .map(|c| {
            let at = |i: usize| f32::from(u16::from_le_bytes([c[i], c[i + 1]])) / 65535.0;
            [at(0), at(2), at(4)].map(|q| q * q * scale)
        })
        .collect();
    Some(GenPatch { w: w as usize, h: h as usize, data })
}

/// Whether `sha` is a SHA-256 in lowercase hex (what names a fill file).
pub fn valid_hash(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Where fill `sha` lives in `library`: `generated/<first two hex digits>/<sha>.lcgen`; `None` for a
/// name that isn't a hash (it must never reach outside the folder).
pub fn blob_path(library: &Path, sha: &str) -> Option<PathBuf> {
    valid_hash(sha).then(|| library.join(BLOB_DIR).join(&sha[..2]).join(format!("{sha}.{BLOB_EXT}")))
}

/// The libraries fills are looked up in. Fill files are named by their content, so one found in any
/// of them is the one asked for.
static LIBRARIES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Fills read recently (most recent last), so a slider drag doesn't decompress them at every render.
static READ: Mutex<Vec<(String, Arc<GenPatch>)>> = Mutex::new(Vec::new());
const READ_KEEP: usize = 24;

/// Look fills up in `library` too (the engine calls this when it opens a library).
pub fn register_library(library: &Path) {
    let mut l = LIBRARIES.lock().unwrap_or_else(|e| e.into_inner());
    if !l.iter().any(|p| p == library) {
        l.push(library.to_path_buf());
    }
}

/// Fill `sha`'s pixels from a registered library; `None` when no library holds a readable copy
/// (also when its file went since it was read: the render then shows the stand-in that the
/// spot's state, `Missing`, says it does).
pub fn load(sha: &str) -> Option<Arc<GenPatch>> {
    if !exists(sha) {
        return None;
    }
    {
        let mut r = READ.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = r.iter().position(|(k, _)| k == sha) {
            let hit = r.remove(i);
            let p = hit.1.clone();
            r.push(hit);
            return Some(p);
        }
    }
    let roots = LIBRARIES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // a file whose bytes don't hash to its name was damaged (or replaced): it is not that fill
    let patch = roots
        .iter()
        .filter_map(|root| blob_path(root, sha))
        .find_map(|p| std::fs::read(p).ok().filter(|b| sha256_hex(b) == sha).and_then(|b| decode(&b)))
        .map(Arc::new)?;
    let mut r = READ.lock().unwrap_or_else(|e| e.into_inner());
    r.push((sha.to_string(), patch.clone()));
    let over = r.len().saturating_sub(READ_KEEP);
    r.drain(..over);
    Some(patch)
}

/// Lowercase hex SHA-256 of `bytes` (what names a fill file).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether fill `sha` is in a registered library (as a file; [`load`] also checks its contents).
pub fn exists(sha: &str) -> bool {
    let roots = LIBRARIES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    roots.iter().filter_map(|root| blob_path(root, sha)).any(|p| p.is_file())
}

/// Whether `s` has a generative spot (and so renders through [`patch_source`]).
pub fn has_generative(s: &DevelopSettings) -> bool {
    s.spots.iter().any(|sp| sp.mode == SpotMode::Generative)
}

/// A spot's stroke and radius in pixels of the stored `src_w × src_h` source, given the frame that maps
/// normalized (transformed-image) coordinates onto it.
pub struct SourceStroke {
    pub pts: Vec<(f64, f64)>,
    pub r: f64,
}

/// `spot` in source pixels: its points through the lens / perspective warp and the user's orientation
/// back onto the stored source. `None` without points.
pub fn stroke_in_source(spot: &Spot, frame: &crate::geometry::Frame) -> Option<SourceStroke> {
    let (ow, oh) = (frame.ow, frame.oh);
    let inv = frame.orient.inverse();
    let pts: Vec<(f64, f64)> = spot
        .points
        .iter()
        .map(|p| {
            let t = Point::new(p.x * ow, p.y * oh);
            let o = frame.warp.as_ref().map_or(t, |w| w.to_source(t, 1));
            inv.map(o.x, o.y, ow, oh)
        })
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if pts.is_empty() {
        return None;
    }
    let size = if spot.size.is_finite() { spot.size.clamp(0.0, 2.0) } else { 0.0 };
    Some(SourceStroke { pts, r: (size * ow.max(oh)).max(1.0) })
}

/// The box (source pixels, `[x0, y0, x1, y1]`) a fill of `stroke` is made over: the stroke's bounds
/// padded by 0.6 of their long side (at least 96 px, at most [`MAX_PAD`]), at least [`MIN_CONTEXT`] on each side where the
/// source allows, clamped to the `w × h` source.
pub fn context_box(stroke: &SourceStroke, w: usize, h: usize) -> [usize; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in &stroke.pts {
        (x0, y0, x1, y1) = (x0.min(x - stroke.r), y0.min(y - stroke.r), x1.max(x + stroke.r), y1.max(y + stroke.r));
    }
    let pad = (0.6 * (x1 - x0).max(y1 - y0)).clamp(96.0, MAX_PAD);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let half_w = ((x1 - x0) / 2.0 + pad).max(MIN_CONTEXT / 2.0);
    let half_h = ((y1 - y0) / 2.0 + pad).max(MIN_CONTEXT / 2.0);
    // shifted inside the source where it can be, then clamped
    let span = |c: f64, half: f64, n: usize| {
        let n = n as f64;
        let len = (2.0 * half).min(n);
        let a = (c - len / 2.0).clamp(0.0, n - len);
        (a.floor() as usize, ((a + len).ceil() as usize).min(n as usize))
    };
    let ((bx0, bx1), (by0, by1)) = (span(cx, half_w, w), span(cy, half_h, h));
    [bx0, by0, bx1, by1]
}

/// The distance from every pixel centre of box `b` (row-major) to the stroke, the chain of capsules
/// joining its consecutive points (one point: a disc), where it is within `reach`; `f32::INFINITY`
/// farther away. Each row visits only the segments whose bounds (grown by `reach`) cross it and only
/// the columns they span, so the cost follows the area the stroke sweeps, not box × points.
pub fn distance_in_box(stroke: &SourceStroke, b: [usize; 4], reach: f64) -> Vec<f32> {
    use rayon::prelude::*;
    let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
    let mut d = vec![f32::INFINITY; bw * bh];
    if bw == 0 || bh == 0 || stroke.pts.is_empty() {
        return d;
    }
    let (ox, oy) = (b[0] as f64, b[1] as f64);
    let span = |lo: f64, hi: f64, n: usize| ((lo - 0.5).floor().clamp(0.0, n as f64) as usize, (hi + 0.5).ceil().clamp(0.0, n as f64) as usize);
    // each segment in box pixels with the box rows and columns it can reach
    let segs: Vec<((f64, f64), (f64, f64), (usize, usize), (usize, usize))> = (0..stroke.pts.len().saturating_sub(1).max(1))
        .map(|i| {
            let a = stroke.pts[i];
            let c = stroke.pts.get(i + 1).copied().unwrap_or(a);
            let (a, c) = ((a.0 - ox, a.1 - oy), (c.0 - ox, c.1 - oy));
            let xs = span(a.0.min(c.0) - reach, a.0.max(c.0) + reach, bw);
            let ys = span(a.1.min(c.1) - reach, a.1.max(c.1) + reach, bh);
            (a, c, xs, ys)
        })
        .filter(|s| s.2.0 < s.2.1 && s.3.0 < s.3.1)
        .collect();
    d.par_chunks_mut(bw).enumerate().for_each(|(y, row)| {
        let py = y as f64 + 0.5;
        for &(a, c, (x0, x1), (y0, y1)) in &segs {
            if y < y0 || y >= y1 {
                continue;
            }
            let (dx, dy) = (c.0 - a.0, c.1 - a.1);
            let len2 = dx * dx + dy * dy;
            for (x, cell) in row.iter_mut().enumerate().take(x1).skip(x0) {
                let px = x as f64 + 0.5;
                let t = if len2 > 0.0 { (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let e = (px - a.0 - t * dx).hypot(py - a.1 - t * dy);
                if e <= reach && (e as f32) < *cell {
                    *cell = e as f32;
                }
            }
        }
    });
    d
}

/// The hole (fully replaced) and the soft alpha a fill is composited with, over box `b` of the source:
/// 1 inside the stroke's radius, easing to 0 over the feather band (at least 2 px), times the opacity.
pub fn alpha_in_box(stroke: &SourceStroke, spot: &Spot, b: [usize; 4]) -> (Vec<bool>, Vec<f32>) {
    let band = (stroke.r * 0.25 * (spot.feather / 100.0).clamp(0.0, 1.0)).max(2.0);
    let opacity = (spot.opacity / 100.0).clamp(0.0, 1.0) as f32;
    let dist = distance_in_box(stroke, b, stroke.r + band);
    let alpha: Vec<f32> = dist
        .iter()
        .map(|&d| {
            let t = ((f64::from(d) - stroke.r) / band).clamp(0.0, 1.0);
            (1.0 - t * t * (3.0 - 2.0 * t)) as f32
        })
        .collect();
    let hole = alpha.iter().map(|a| *a > 0.0).collect();
    (hole, alpha.into_iter().map(|a| a * opacity).collect())
}

/// SHA-256 of `bytes` as a u64 (its first eight bytes, at least 1): a hash that is the same in every
/// build, unlike std's `DefaultHasher`.
fn stable_u64(bytes: &[u8]) -> u64 {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(bytes);
    u64::from_le_bytes(std::array::from_fn(|i| d[i])).max(1)
}

/// Hash of `spot`'s own points and size: what a fill is made for ([`GenHole::shape`]). SHA-256 based,
/// so it is the same in every build; [`made_for`] also accepts [`shape_key_legacy`].
pub fn shape_key(spot: &Spot) -> u64 {
    let mut b = b"lc-genfill-shape-v2".to_vec();
    for p in &spot.points {
        b.extend_from_slice(&p.x.to_bits().to_le_bytes());
        b.extend_from_slice(&p.y.to_bits().to_le_bytes());
    }
    b.extend_from_slice(&spot.size.to_bits().to_le_bytes());
    stable_u64(&b)
}

/// The shape key fills made before [`shape_key`] was SHA-256 based carry (std's `DefaultHasher`, which
/// may change between Rust releases): still accepted, so those fills keep rendering in this build.
pub fn shape_key_legacy(spot: &Spot) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    let pts: Vec<(u64, u64)> = spot.points.iter().map(|p| (p.x.to_bits(), p.y.to_bits())).collect();
    BuildHasherDefault::<DefaultHasher>::default().hash_one(("lc-genfill-shape", pts, spot.size.to_bits())).max(1)
}

/// `stroke` (pixels of a `w × h` source) kept with a fill, normalized to the source, for `spot` as it is now.
pub fn hole_of(stroke: &SourceStroke, spot: &Spot, w: usize, h: usize) -> GenHole {
    let (fw, fh) = (w.max(1) as f64, h.max(1) as f64);
    GenHole { points: stroke.pts.iter().map(|&(x, y)| [x / fw, y / fh]).collect(), radius: stroke.r / fw.max(fh), shape: shape_key(spot) }
}

/// A kept hole in pixels of a `w × h` source; `None` without points.
fn stroke_of_hole(hole: &GenHole, w: usize, h: usize) -> Option<SourceStroke> {
    let (fw, fh) = (w as f64, h as f64);
    let pts: Vec<(f64, f64)> =
        hole.points.iter().map(|p| (p[0] * fw, p[1] * fh)).filter(|(x, y)| x.is_finite() && y.is_finite()).collect();
    let r = hole.radius * fw.max(fh);
    (!pts.is_empty() && r.is_finite()).then(|| SourceStroke { pts, r: r.max(1.0) })
}

/// Whether variation `v` was made for `spot` as it is now (the same points and size). One kept from
/// before holes were stored counts as made for it.
pub fn made_for(spot: &Spot, v: &GenVariation) -> bool {
    v.hole.as_ref().is_none_or(|h| h.shape == shape_key(spot) || h.shape == shape_key_legacy(spot))
}

/// What starts a key made by [`input_key`] (keys made before have none: [`input_key_legacy`]).
pub const INPUT_KEY_V2: &str = "v2-";

/// The key a fill carries ([`GenFill::input_key`]): the size of the source it was made from (`source`:
/// [`SourceInfo::gen_source`]; its text, the file's path, is left out, so renaming, moving, relinking
/// or converting the file keeps the fill), the engine and its model. SHA-256 based, the same in every
/// build. Fills copied onto another photo are told apart when they are copied (the engine's
/// `classic_remove::rebind_foreign`), not by this key.
pub fn input_key(source: &(String, u32, u32), engine: &str, model: Option<&GenModelPin>) -> String {
    let mut b = b"lc-genfill-input-v2".to_vec();
    b.extend_from_slice(&source.1.to_le_bytes());
    b.extend_from_slice(&source.2.to_le_bytes());
    b.extend_from_slice(engine.as_bytes());
    b.push(0);
    b.extend_from_slice(format!("{model:?}").as_bytes());
    format!("{INPUT_KEY_V2}{:016x}", stable_u64(&b))
}

/// The key fills made before [`input_key`] carry: std's `DefaultHasher` of the source's text (with its
/// path), size, engine and model.
pub fn input_key_legacy(source: &(String, u32, u32), engine: &str, model: Option<&GenModelPin>) -> String {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    let h = BuildHasherDefault::<DefaultHasher>::default().hash_one((&source.0, source.1, source.2, engine, model));
    format!("{h:016x}")
}

/// Whether `g`'s key fits the source `src` describes. An empty key (a spot not filled yet) fits. A key
/// made before [`input_key`] ([`input_key_legacy`]) always fits: it held the file's path, so it can't
/// tell a renamed or moved file from another one, and losing a fill is worse (fills copied onto another
/// photo were started over when copied); [`upgrade_key`] replaces it on an edit.
pub fn key_fits(g: &GenFill, src: &(String, u32, u32)) -> bool {
    g.input_key.is_empty() || !g.input_key.starts_with(INPUT_KEY_V2) || input_key(src, &g.engine, g.model.as_ref()) == g.input_key
}

/// `g`'s key made by [`input_key`] when it is one made before that the source `src` gives
/// ([`input_key_legacy`]: certainly made for this file); whether it changed.
pub fn upgrade_key(g: &mut GenFill, src: &(String, u32, u32)) -> bool {
    let old = !g.input_key.is_empty() && !g.input_key.starts_with(INPUT_KEY_V2);
    if old && input_key_legacy(src, &g.engine, g.model.as_ref()) == g.input_key {
        g.input_key = input_key(src, &g.engine, g.model.as_ref());
        return true;
    }
    false
}

/// Whether `g`'s variations were made for the photo `info` describes ([`key_fits`]). Without a key on
/// either side (a spot not filled yet, a render that doesn't say which photo) nothing is ruled out.
pub fn for_this_photo(g: &GenFill, info: &SourceInfo) -> bool {
    info.gen_source.as_ref().is_none_or(|src| key_fits(g, src))
}

/// `s` without the non-generative spots that come before a generative spot whose stroke covers them
/// (their whole disc within its radius; distances in normalized coordinates, which are at least the
/// long-edge ones, so a doubtful spot is kept); `None` when there are none.
pub fn drop_covered(s: &DevelopSettings) -> Option<DevelopSettings> {
    let covered = |i: usize| {
        let sp = &s.spots[i];
        s.spots[i + 1..].iter().filter(|g| g.mode == SpotMode::Generative).any(|g| {
            !sp.points.is_empty()
                && sp.points.iter().all(|p| {
                    let d = g.points.iter().map(|q| (p.x - q.x).hypot(p.y - q.y)).fold(f64::MAX, f64::min);
                    d + sp.size <= g.size
                })
        })
    };
    let drop: Vec<bool> = (0..s.spots.len()).map(|i| s.spots[i].mode != SpotMode::Generative && covered(i)).collect();
    if !drop.contains(&true) {
        return None;
    }
    let mut out = s.clone();
    let mut k = 0;
    out.spots.retain(|_| {
        k += 1;
        !drop[k - 1]
    });
    Some(out)
}

/// Box `b` of `src`.
pub fn crop(src: &Rgb32f, b: [usize; 4]) -> Rgb32f {
    let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
    Rgb32f::from_fn(bw, bh, |x, y| src.get(b[0] + x, b[1] + y))
}

/// The built-in fill of the hole in `img` (PatchMatch, seeded), at most [`STANDIN_EDGE`] on its long
/// side; what renders while a fill is missing or not made yet, and the built-in engine's result.
pub fn patchmatch_fill(img: &Rgb32f, hole: &[bool], seed: u64, max_edge: usize) -> Rgb32f {
    let (w, h) = (img.width, img.height);
    let k = (max_edge as f64 / w.max(h) as f64).min(1.0);
    let (sw, sh) = (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1));
    let small = if (sw, sh) == (w, h) { img.clone() } else { resize(img, sw, sh, Filter::Lanczos3) };
    let small_hole: Vec<bool> = if (sw, sh) == (w, h) {
        hole.to_vec()
    } else {
        // a small pixel is part of the hole when any of the hole's pixels under it is
        (0..sh)
            .flat_map(|y| (0..sw).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (x0, x1) = (x * w / sw, ((x + 1) * w).div_ceil(sw).min(w));
                let (y0, y1) = (y * h / sh, ((y + 1) * h).div_ceil(sh).min(h));
                (y0..y1).any(|yy| (x0..x1).any(|xx| hole[yy * w + xx]))
            })
            .collect()
    };
    let flat: Vec<f32> = small.data.iter().flatten().copied().collect();
    let params = lightcraft_inpaint::CompleteParams { seed, ..Default::default() };
    let out = lightcraft_inpaint::complete(sw, sh, 3, &flat, &small_hole, &params)
        .unwrap_or_else(|| lightcraft_inpaint::membrane_fill(sw, sh, 3, &flat, &small_hole));
    Rgb32f { width: sw, height: sh, data: out.as_chunks::<3>().0.to_vec() }
}

/// Known pixels kept around the hole's bounds when the seam correction is solved (and the only
/// part of a fill's box that is composited).
const SEAM_RING: usize = 32;
/// Long side (px) above which the seam correction is solved at reduced resolution and upsampled.
const SEAM_EDGE: usize = 512;

/// Fills resampled to a box size (the fill file's hash, the box size, the result), so the
/// Lanczos resample isn't redone on every render of a source level.
type Resized = (String, (usize, usize), Arc<Rgb32f>);
static RESIZED: Mutex<Vec<Resized>> = Mutex::new(Vec::new());
const RESIZED_KEEP: usize = 6;

/// Stored fill `blob` (`fill`) resampled to `bw × bh`, from [`RESIZED`] when it was before.
fn resized_fill(blob: Option<&str>, fill: &Rgb32f, bw: usize, bh: usize) -> Arc<Rgb32f> {
    let Some(blob) = blob else { return Arc::new(resize(fill, bw, bh, Filter::Lanczos3)) };
    if let Some((_, _, r)) = RESIZED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(b, d, _)| b == blob && *d == (bw, bh)) {
        return r.clone();
    }
    let r = Arc::new(resize(fill, bw, bh, Filter::Lanczos3));
    let mut c = RESIZED.lock().unwrap_or_else(|e| e.into_inner());
    c.push((blob.to_string(), (bw, bh), r.clone()));
    let over = c.len().saturating_sub(RESIZED_KEEP);
    c.drain(..over);
    r
}

/// The smooth correction (photo − fill spread from outside the hole across it) over the `rw × rh`
/// region whose known differences `diff` gives (row-major, 3 per pixel; `hole` marks the unknown
/// ones). A large region is solved at reduced resolution (each coarse cell the mean of its known
/// pixels, unknown when any of its pixels is) and upsampled bilinearly: the correction is smooth.
fn seam_correction(rw: usize, rh: usize, diff: &[f32], hole: &[bool]) -> Vec<f32> {
    let k = rw.max(rh).div_ceil(SEAM_EDGE).max(1);
    if k == 1 {
        return lightcraft_inpaint::membrane_fill(rw, rh, 3, diff, hole);
    }
    let (cw, ch) = (rw.div_ceil(k), rh.div_ceil(k));
    let mut sum = vec![0f32; cw * ch * 3];
    let mut n = vec![0u32; cw * ch];
    let mut unknown = vec![false; cw * ch];
    for y in 0..rh {
        for x in 0..rw {
            let (i, c) = (y * rw + x, (y / k) * cw + x / k);
            if hole[i] {
                unknown[c] = true;
            } else {
                n[c] += 1;
                for j in 0..3 {
                    sum[c * 3 + j] += diff[i * 3 + j];
                }
            }
        }
    }
    for c in 0..cw * ch {
        unknown[c] |= n[c] == 0;
        if !unknown[c] {
            for j in 0..3 {
                sum[c * 3 + j] /= n[c] as f32;
            }
        }
    }
    let coarse = lightcraft_inpaint::membrane_fill(cw, ch, 3, &sum, &unknown);
    let mut out = vec![0f32; rw * rh * 3];
    // bilinear, cell centres at (c + 0.5) * k; only the hole's pixels are used
    for y in 0..rh {
        let fy = ((y as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (ch - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(ch - 1);
        for x in 0..rw {
            if !hole[y * rw + x] {
                continue;
            }
            let fx = ((x as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (cw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(cw - 1);
            for j in 0..3 {
                let at = |cx: usize, cy: usize| coarse[(cy * cw + cx) * 3 + j];
                let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
                let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
                out[(y * rw + x) * 3 + j] = top + (bottom - top) * ty;
            }
        }
    }
    out
}

/// `fill` (any size; stored fill `blob`, when it is one) composited over box `b` of `img` for `spot`:
/// resampled to the box, matched to the photo by spreading (photo − fill) from outside the hole across
/// it, then blended by the soft alpha. Only the hole's bounds grown by [`SEAM_RING`] are worked on
/// (a long thin stroke's box can be the whole source), the correction at reduced resolution when that
/// is large ([`seam_correction`]).
fn composite(img: &mut Rgb32f, fill: &Rgb32f, blob: Option<&str>, b: [usize; 4], hole: &[bool], alpha: &[f32]) {
    let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
    let resized;
    let fill = if (fill.width, fill.height) == (bw, bh) {
        fill
    } else {
        resized = resized_fill(blob, fill, bw, bh);
        &*resized
    };
    // the hole's bounds (box pixels) and the region around them
    let (mut hx0, mut hy0, mut hx1, mut hy1) = (bw, bh, 0, 0);
    for y in 0..bh {
        let row = &hole[y * bw..(y + 1) * bw];
        if let (Some(a), Some(z)) = (row.iter().position(|h| *h), row.iter().rposition(|h| *h)) {
            (hx0, hy0, hx1, hy1) = (hx0.min(a), hy0.min(y), hx1.max(z + 1), hy1.max(y + 1));
        }
    }
    if hx1 <= hx0 || hy1 <= hy0 {
        return;
    }
    let (rx0, ry0) = (hx0.saturating_sub(SEAM_RING), hy0.saturating_sub(SEAM_RING));
    let (rx1, ry1) = ((hx1 + SEAM_RING).min(bw), (hy1 + SEAM_RING).min(bh));
    let (rw, rh) = (rx1 - rx0, ry1 - ry0);
    let mut diff = Vec::with_capacity(rw * rh * 3);
    let mut rhole = Vec::with_capacity(rw * rh);
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let (o, f) = (img.get(b[0] + x, b[1] + y), fill.get(x, y));
            diff.extend_from_slice(&[o[0] - f[0], o[1] - f[1], o[2] - f[2]]);
            rhole.push(hole[y * bw + x]);
        }
    }
    let spread = seam_correction(rw, rh, &diff, &rhole);
    let (spread, _) = spread.as_chunks::<3>();
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let a = alpha[y * bw + x];
            if a <= 0.0 {
                continue;
            }
            let (o, f, d) = (img.get(b[0] + x, b[1] + y), fill.get(x, y), spread[(y - ry0) * rw + x - rx0]);
            let v: [f32; 3] = std::array::from_fn(|c| {
                let g = f[c] + d[c];
                (o[c] + (g - o[c]) * a).max(0.0)
            });
            img.set(b[0] + x, b[1] + y, v);
        }
    }
}

/// `src` with every generative spot of `s` composited in, in list order (each sees the earlier
/// ones' fills): the selected variation's stored pixels over its context box, composited with the hole
/// it was made for; or, when there is none, its file can't be read, it was made for another photo or
/// before the spot was moved or resized, the built-in fill of the spot's current hole as a stand-in.
///
/// The work per spot is bounded by its context box (the stroke plus at most [`MAX_PAD`] around it);
/// the one whole-source pass is the copy the result is made in.
pub fn patch_source(src: &Rgb32f, info: &SourceInfo, s: &DevelopSettings) -> Rgb32f {
    let mut out = src.clone();
    let frame = crate::geometry::Frame::with_lens(src.width, src.height, s, false, info.lens.as_ref());
    let (sw, sh) = (src.width as f64, src.height as f64);
    for spot in s.spots.iter().filter(|sp| sp.mode == SpotMode::Generative) {
        let Some(now) = stroke_in_source(spot, &frame) else { continue };
        let stored = spot
            .generated
            .as_ref()
            .filter(|g| for_this_photo(g, info))
            .and_then(|g| g.current())
            .filter(|v| made_for(spot, v))
            .and_then(|v| Some((v, load(&v.blob)?)));
        // a fill covers the source pixels it was made for, whatever lens or Upright edits do to the spot since
        let stroke = stored.as_ref().and_then(|(v, _)| stroke_of_hole(v.hole.as_ref()?, src.width, src.height)).unwrap_or(now);
        let b = match &stored {
            Some((v, _)) => {
                let c = v.context;
                let px = |a: f64, n: f64| (a.clamp(0.0, 1.0) * n).round() as usize;
                [px(c[0], sw), px(c[1], sh), px(c[2], sw), px(c[3], sh)]
            }
            None => context_box(&stroke, src.width, src.height),
        };
        if b[2] <= b[0] || b[3] <= b[1] {
            continue;
        }
        let (hole, alpha) = alpha_in_box(&stroke, spot, b);
        if !hole.iter().any(|h| *h) {
            continue;
        }
        let (fill, blob) = match stored {
            Some((v, p)) => (p.image(), Some(v.blob.as_str())),
            None => {
                let seed = spot.generated.as_ref().map_or(1, |g| g.uid.max(1));
                (patchmatch_fill(&crop(&out, b), &hole, seed, STANDIN_EDGE), None)
            }
        };
        composite(&mut out, &fill, blob, b, &hole, &alpha);
    }
    out
}

/// Recently patched sources (the source each was made from, the key of what made it, the result): a
/// slider drag re-renders the same patched source, which the stage cache then recognises. One per
/// source level (thumbnail, preview, full size), so renders of several levels don't evict each other.
type Patched = (Weak<Rgb32f>, u64, Arc<Rgb32f>);
static RECENT: Mutex<Vec<Patched>> = Mutex::new(Vec::new());
const RECENT_KEEP: usize = 4;

/// [`patch_source`] of a shared source, the same `Arc` again while the source and the spots are.
pub fn patch_shared(src: &Arc<Rgb32f>, info: &SourceInfo, s: &DevelopSettings) -> Arc<Rgb32f> {
    let gen_spots: Vec<&Spot> = s.spots.iter().filter(|sp| sp.mode == SpotMode::Generative).collect();
    let key = crate::hash_of((
        format!("{gen_spots:?}"),
        format!("{:?}", crate::geometry::Frame::with_lens(src.width, src.height, s, false, info.lens.as_ref())),
        format!("{:?}", info.gen_source),
        // a fill file that turned up (or went) since changes what renders
        gen_spots.iter().filter_map(|sp| sp.generated.as_ref()?.current()).map(|v| exists(&v.blob)).collect::<Vec<_>>(),
    ));
    {
        let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        recent.retain(|(w, _, _)| w.strong_count() > 0);
        if let Some((_, _, p)) = recent.iter().find(|(w, k, _)| *k == key && w.upgrade().is_some_and(|a| Arc::ptr_eq(&a, src))) {
            return p.clone();
        }
    }
    let p = Arc::new(patch_source(src, info, s));
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    // the entry for this source replaces its last one; the oldest of the others goes past the limit
    recent.retain(|(w, _, _)| !w.upgrade().is_some_and(|a| Arc::ptr_eq(&a, src)));
    recent.push((Arc::downgrade(src), key, p.clone()));
    let over = recent.len().saturating_sub(RECENT_KEEP);
    recent.drain(..over);
    p
}
