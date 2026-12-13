//! (LightCraft Classic) Camera Raw's exposure for a camera nobody measured, estimated from the camera's own JPEGs.
//!
//! The last resort of the Camera Raw base (`files::load`'s `camera_raw_base`): a camera whose Adobe Standard profile
//! is installed but that neither Adobe's table ([`crate::adobe_cameras`]) nor our measured one covers. Exposure only,
//! never colour or a film simulation. Each raw of such a camera the app develops is offered here; in the background
//! one at a time, up to [`MAX_FRAMES`] per camera, its Camera Raw base is rendered at two exposures and compared with
//! the camera's embedded JPEG: for each mid-grey JPEG pixel the exposure at which the render matches it, the median of
//! those is the frame's estimate. Once [`MIN_FRAMES`] frames qualify, the camera's exposure is their median plus
//! [`JPEG_BIAS`] (camera JPEGs sit darker in the midtones than Camera Raw's default render), taken again once at
//! [`MAX_FRAMES`]. The results are kept in the settings folder (`camera_raw/exposure-estimates.json`) per camera and
//! raw variant.
//!
//! Measured on 4 cameras with known values (Dec 2026, Fujifilm X-T30 II and X100VI, Sony ILCE-7M4 and ILCE-7): a
//! single frame is ±0.3 EV, the per-camera median of 5 or more frames with the bias within ±0.12 EV. Frames that would
//! mislead are skipped: a JPEG with more than 5 % of its pixels blown to white, one whose contrast is far from the
//! render's (log and cine picture profiles, strong picture styles and effects), and Fujifilm frames shot with a
//! dynamic-range setting above DR100.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};

/// Frames a camera needs before its estimate is used.
pub(crate) const MIN_FRAMES: usize = 5;
/// Frames kept per camera.
pub(crate) const MAX_FRAMES: usize = 20;
/// EV added to the median of the frames: camera JPEGs are this much darker in the midtones than Camera Raw's default
/// render (fitted on Fujifilm X-T30 II and X100VI, Sony ILCE-7M4 and ILCE-7 against their known values).
pub(crate) const JPEG_BIAS: f64 = 0.18;
/// Long edge the frames are compared at.
const EDGE: usize = 640;
/// The JPEG's linear luminance that counts as mid-grey.
const MID: (f64, f64) = (0.08, 0.35);
/// The two exposures each pass renders at, apart.
const STEP: f64 = 0.25;
/// Share of the JPEG's pixels blown to white (every channel 250 or more) past which a frame is skipped.
const MAX_CLIPPED: f64 = 0.05;
/// Range of the JPEG's midtone contrast over the render's a frame must fall in.
const CONTRAST: (f64, f64) = (0.7, 1.4);

#[derive(Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    cameras: BTreeMap<String, Camera>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Camera {
    /// file id → the frame's estimate (EV)
    #[serde(default)]
    frames: BTreeMap<String, f64>,
    /// file id → why the frame was skipped
    #[serde(default)]
    skipped: BTreeMap<String, String>,
    /// The exposure in use: set when the camera reaches [`MIN_FRAMES`] frames and again at [`MAX_FRAMES`], not at every
    /// frame between (each change re-renders the camera's photos).
    #[serde(default)]
    published: Option<f64>,
}

impl Camera {
    fn estimate(&self) -> Option<f64> {
        self.published.filter(|v| v.is_finite())
    }

    /// Record a frame's estimate (EV), publishing the camera's exposure at [`MIN_FRAMES`] and [`MAX_FRAMES`] frames.
    fn add(&mut self, id: String, ev: f64) {
        self.frames.insert(id, (ev * 1000.0).round() / 1000.0);
        let n = self.frames.len();
        if n == MIN_FRAMES || n == MAX_FRAMES || (n > MIN_FRAMES && self.published.is_none()) {
            let m = median(self.frames.values().copied().collect()) + JPEG_BIAS;
            self.published = Some((m * 1000.0).round() / 1000.0);
        }
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        return f64::NAN;
    }
    if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) }
}

/// Where the estimates are kept (none in unit tests, other crates' tests included ([`crate::host_data_off`]), or when
/// `LIGHTCRAFT_EXPOSURE_ESTIMATE=off`).
fn path() -> Option<PathBuf> {
    if crate::host_data_off() || std::env::var_os("LIGHTCRAFT_EXPOSURE_ESTIMATE").is_some_and(|v| v == "off" || v == "0") {
        return None;
    }
    Some(crate::config::config_dir()?.join("camera_raw").join("exposure-estimates.json"))
}

fn store() -> &'static Mutex<Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| {
        let s = path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Mutex::new(s)
    })
}

fn save(s: &Store) {
    let Some(p) = path() else { return };
    let Some(dir) = p.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = dir.join(".exposure-estimates.json.tmp");
    if let Ok(text) = serde_json::to_vec_pretty(s)
        && std::fs::write(&tmp, text).is_ok()
    {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// The key of a camera: its make, model and raw variant (linear RGB or mosaic).
pub(crate) fn key(make: Option<&str>, model: &str, linear: bool) -> String {
    format!("{}|{}|{}", make.unwrap_or("").trim(), model.trim(), if linear { "linear" } else { "mosaic" })
}

/// The estimated exposure of a camera, once [`MIN_FRAMES`] frames qualified.
pub(crate) fn estimate(make: Option<&str>, model: &str, linear: bool) -> Option<f64> {
    path()?;
    store().lock().unwrap_or_else(PoisonError::into_inner).cameras.get(&key(make, model, linear))?.estimate()
}

/// Whether a camera has an estimate (either raw variant).
pub(crate) fn covers(make: Option<&str>, model: &str) -> bool {
    estimate(make, model, false).is_some() || estimate(make, model, true).is_some()
}

/// Identity of the estimates in use (0: none), for render cache keys.
pub(crate) fn cache_key() -> u64 {
    if path().is_none() {
        return 0;
    }
    let s = store().lock().unwrap_or_else(PoisonError::into_inner);
    let mut h = lightcraft_preview::Hasher128::new();
    h.str("exposure-estimates-v1");
    let mut any = false;
    for (k, c) in &s.cameras {
        if let Some(e) = c.estimate() {
            h.str(k).u64(e.to_bits());
            any = true;
        }
    }
    if any { h.finish().0 as u64 } else { 0 }
}

/// Identity of one camera's estimate (0: none), for the render keys of that camera's photos alone
/// (`files::camera_raw_key`).
pub(crate) fn camera_key(make: Option<&str>, model: &str) -> u64 {
    let (a, b) = (estimate(make, model, false), estimate(make, model, true));
    if a.is_none() && b.is_none() {
        return 0;
    }
    let bits = |v: Option<f64>| v.map_or(u64::MAX, f64::to_bits);
    lightcraft_preview::Hasher128::new().str("exposure-estimate-v1").u64(bits(a)).u64(bits(b)).finish().0 as u64
}

/// One measurement at a time.
static BUSY: AtomicBool = AtomicBool::new(false);

/// Frames whose measurement failed for a reason that may pass (no Camera Raw base yet, a decode error), this run: not
/// tried again until the next launch, and never recorded as skipped.
fn tried() -> &'static Mutex<std::collections::HashSet<String>> {
    static TRIED: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    TRIED.get_or_init(Default::default)
}

/// Why a frame was not measured.
#[derive(Debug)]
enum Skip {
    /// Something about the frame itself (blown, contrast, framing, too few midtones): recorded, never measured again.
    Frame(String),
    /// Something that may pass (the base or the file could not be read this time): measured again on a later run.
    Passing(String),
}

/// A stand-in for a file: its size and a hash of its first 256 KiB.
fn file_id(bytes: &[u8]) -> String {
    let head = &bytes[..bytes.len().min(256 * 1024)];
    format!("{}-{:016x}", bytes.len(), lightcraft_preview::Hasher128::new().update(head).finish().0 as u64)
}

/// Whether frames are measured: under the Classic shell, or with `LIGHTCRAFT_EXPOSURE_ESTIMATE` `on` or `sync` (the
/// CLI); never for upstream's window.
fn measuring() -> bool {
    crate::classic_defaults::classic_on() || std::env::var_os("LIGHTCRAFT_EXPOSURE_ESTIMATE").is_some_and(|v| v == "on" || v == "sync")
}

/// Offer a decoded raw of a camera that has no exposure yet: measured in the background when the camera still needs
/// frames and nothing else is being measured. `bytes` is the whole file.
pub(crate) fn offer(raw: &lightcraft_raw::RawImage, bytes: &[u8]) {
    if !measuring() || path().is_none() {
        return;
    }
    let Some(model) = raw.metadata.model.clone() else { return };
    let make = raw.metadata.make.clone();
    let linear = raw.cpp == 3;
    // a Fujifilm frame shot at DR200 or DR400 carries the camera's extra headroom in its JPEG
    if raw.format == lightcraft_raw::RawFormat::Raf && raw.color.baseline_exposure > 1.0 {
        return;
    }
    let k = key(make.as_deref(), &model, linear);
    let id = file_id(bytes);
    {
        let s = store().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(c) = s.cameras.get(&k)
            && (c.frames.len() >= MAX_FRAMES || c.frames.contains_key(&id) || c.skipped.contains_key(&id) || c.skipped.len() > 4 * MAX_FRAMES)
        {
            return;
        }
    }
    if tried().lock().unwrap_or_else(PoisonError::into_inner).contains(&id) {
        return;
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let bytes = bytes.to_vec();
    let work = move || {
        let result = measure(&bytes);
        if trace() {
            eprintln!("[exposure-estimate] {k} {id}: {result:?}");
        }
        {
            let mut s = store().lock().unwrap_or_else(PoisonError::into_inner);
            let c = s.cameras.entry(k).or_default();
            match result {
                Ok(ev) => c.add(id, ev),
                Err(Skip::Frame(why)) => {
                    c.skipped.insert(id, why);
                }
                Err(Skip::Passing(why)) => {
                    log::debug!("exposure estimate: {id} not measured this session: {why}");
                    tried().lock().unwrap_or_else(PoisonError::into_inner).insert(id);
                }
            }
            s.version = 1;
            save(&s);
        }
        BUSY.store(false, Ordering::Release);
    };
    // (`LIGHTCRAFT_EXPOSURE_ESTIMATE=sync`: measured before the load returns, for measuring the estimate from the CLI)
    if std::env::var_os("LIGHTCRAFT_EXPOSURE_ESTIMATE").is_some_and(|v| v == "sync") {
        work();
        return;
    }
    let spawned = std::thread::Builder::new().name("exposure-estimate".into()).spawn(work);
    if spawned.is_err() {
        BUSY.store(false, Ordering::Release);
    }
}

fn trace() -> bool {
    std::env::var_os("LIGHTCRAFT_ADOBE_TRACE").is_some_and(|v| v == "1")
}

/// Linear luminance of an sRGB pixel.
fn luminance(p: [u8; 4]) -> f64 {
    let lin = |c: u8| {
        let v = f64::from(c) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(p[0]) + 0.7152 * lin(p[1]) + 0.0722 * lin(p[2])
}

/// Share of the JPEG's centre 80 % blown to white (every channel 250 or more; one saturated channel is colour, not
/// a blown highlight).
fn blown_share(jpeg: &lightcraft_raster::Rgba8) -> f64 {
    let (w, h) = (jpeg.width, jpeg.height);
    let (mut blown, mut n) = (0usize, 0usize);
    for y in h / 10..h - h / 10 {
        for p in &jpeg.data[y * w + w / 10..y * w + w - w / 10] {
            n += 1;
            blown += usize::from(p[0].min(p[1]).min(p[2]) >= 250);
        }
    }
    blown as f64 / n.max(1) as f64
}

/// The JPEG's linear luminance over a `w` × `h` grid (each cell the mean of the JPEG pixels it covers); `None` for a
/// cell with a clipped channel (its luminance is not the scene's).
fn jpeg_at(jpeg: &lightcraft_raster::Rgba8, w: usize, h: usize) -> Vec<Option<f64>> {
    let (jw, jh) = (jpeg.width, jpeg.height);
    let span = |i: usize, n: usize, of: usize| (i * of / n, ((i + 1) * of / n).max(i * of / n + 1).min(of));
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (y0, y1) = span(y, h, jh);
        for x in 0..w {
            let (x0, x1) = span(x, w, jw);
            let (mut sum, mut n, mut clip) = (0.0, 0usize, false);
            for yy in y0..y1 {
                for p in &jpeg.data[yy * jw + x0..yy * jw + x1] {
                    clip |= p[0].max(p[1]).max(p[2]) >= 250;
                    sum += luminance(*p);
                    n += 1;
                }
            }
            out.push((!clip && n > 0).then(|| sum / n as f64));
        }
    }
    out
}

/// The Camera Raw base of `bytes` rendered at exposure `ev`, as linear luminance, with its size.
fn render_at(bytes: &[u8], ev: f64, wb: (f64, f64)) -> Result<lightcraft_raster::Rgba8, Skip> {
    let (img, info) = crate::files::load_bytes_at_exposure(bytes, EDGE * 2, ev).map_err(Skip::Passing)?;
    if info.proraw.is_none() {
        return Err(Skip::Passing("no Camera Raw base".into()));
    }
    // As Shot on the scale the decode reads it on (a camera that reads in Kelvin: its Kelvin as-shot white)
    let mut settings = lightcraft_develop::DevelopSettings::for_raw(wb.0, wb.1);
    if !info.relative_wb {
        (settings.wb.temp, settings.wb.tint) = (info.as_shot_temp, info.as_shot_tint);
        settings.wb.scale = lightcraft_develop::WbScale::Kelvin;
    }
    Ok(lightcraft_pipeline::render(&img, &info, &settings, &lightcraft_pipeline::RenderRequest::fit(EDGE, EDGE)).image)
}

/// One frame's estimate (EV): the median exposure at which the render matches the JPEG's mid-grey pixels.
fn measure(bytes: &[u8]) -> Result<f64, Skip> {
    let frame = |why: String| Err(Skip::Frame(why));
    let probe = crate::files::probe_bytes("estimate.raw", bytes).map_err(Skip::Passing)?;
    let wb = probe.as_shot_wb.unwrap_or((5500.0, 0.0));
    let Some(jpeg) = crate::files::embedded_preview_srgb(bytes, EDGE * 2) else { return frame("no embedded JPEG".into()) };
    let mut ev = 0.0;
    for pass in 0..2 {
        let lo = render_at(bytes, ev, wb)?;
        let hi = render_at(bytes, ev + STEP, wb)?;
        let (w, h) = (lo.width, lo.height);
        if hi.width != w || hi.height != h || w < 16 || h < 16 {
            return Err(Skip::Passing("renders differ in size".into()));
        }
        let (a_r, a_j) = (w as f64 / h as f64, jpeg.width as f64 / jpeg.height as f64);
        if (a_r / a_j - 1.0).abs() > 0.04 {
            return frame(format!("JPEG framing differs ({a_j:.3} vs {a_r:.3})"));
        }
        let j = jpeg_at(&jpeg, w, h);
        let mut evs = Vec::new();
        let (mut lj, mut lr) = (Vec::new(), Vec::new());
        for y in h / 10..h - h / 10 {
            for x in w / 10..w - w / 10 {
                let i = y * w + x;
                let Some(yj) = j[i] else { continue };
                let (y0, y1) = (luminance(lo.data[i]), luminance(hi.data[i]));
                if (0.02..0.6).contains(&yj) && (0.002..0.95).contains(&y0) {
                    lj.push(yj.log2());
                    lr.push(y0.log2());
                }
                if !(MID.0..MID.1).contains(&yj) || !(0.002..0.95).contains(&y0) || !(0.002..0.95).contains(&y1) {
                    continue;
                }
                let slope = (y1 / y0).log2();
                if slope < 0.02 {
                    continue;
                }
                evs.push(ev + STEP * (yj / y0).log2() / slope);
            }
        }
        if pass == 0 {
            let blown = blown_share(&jpeg);
            if blown > MAX_CLIPPED {
                return frame(format!("{:.0} % of the JPEG blown to white", 100.0 * blown));
            }
            let spread = |v: &mut Vec<f64>| {
                v.sort_by(f64::total_cmp);
                let n = v.len();
                v[n * 4 / 5] - v[n / 5]
            };
            if lj.len() < 500 {
                return frame("too few midtones".into());
            }
            let contrast = spread(&mut lj) / spread(&mut lr).max(1e-6);
            if !(CONTRAST.0..=CONTRAST.1).contains(&contrast) {
                return frame(format!("JPEG contrast {contrast:.2} of the render's"));
            }
        }
        if evs.len() < 200 {
            return frame("too few mid-grey pixels".into());
        }
        let m = median(evs);
        if !m.is_finite() || m.abs() > 4.0 {
            return frame(format!("estimate out of range ({m})"));
        }
        if pass == 0 {
            // the second pass brackets the first estimate, where the interpolation is exact
            ev = m - 0.5 * STEP;
        } else {
            return Ok(m);
        }
    }
    // (never reached: the second pass returns above)
    frame("no second pass".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_needs_five_frames_and_takes_their_median_plus_the_jpeg_bias() {
        let mut c = Camera::default();
        for (i, v) in [0.1, 0.3, 0.2, 0.5].iter().enumerate() {
            c.add(format!("f{i}"), *v);
        }
        assert_eq!(c.estimate(), None);
        c.add("f4".into(), 0.25);
        assert!((c.estimate().unwrap() - (0.25 + JPEG_BIAS)).abs() < 1e-9);
        // frames between the fifth and the last leave the published value alone (each change re-renders the camera)
        c.add("f5".into(), 0.9);
        c.add("f6".into(), 0.9);
        assert!((c.estimate().unwrap() - (0.25 + JPEG_BIAS)).abs() < 1e-9);
        for i in 7..MAX_FRAMES {
            c.add(format!("f{i}"), 0.9);
        }
        assert!((c.estimate().unwrap() - (0.9 + JPEG_BIAS)).abs() < 1e-9, "the last frame publishes again");
        assert_eq!(median(vec![1.0, 3.0, 2.0, 4.0]), 2.5);
    }

    #[test]
    fn unit_tests_keep_no_estimates() {
        assert!(path().is_none());
        assert_eq!(cache_key(), 0);
        assert_eq!(estimate(Some("SONY"), "ILCE-7M4", true), None);
    }

    #[test]
    fn keys_tell_variants_apart() {
        assert_ne!(key(Some("SONY"), "ILCE-7M4", true), key(Some("SONY"), "ILCE-7M4", false));
        assert_eq!(key(Some("SONY "), " ILCE-7M4", false), "SONY|ILCE-7M4|mosaic");
    }
}
