//! (LightCraft Classic) The Adobe lens profiles Camera Raw installed on this Mac, read in place
//! (`/Library/Application Support/Adobe/CameraRaw/LensProfiles` and the same folder in the user's Library), matched to
//! a raw as Lightroom matches them: the lens the camera names (Exif `LensModel` = the profile's `stCamera:Lens`) on a
//! camera of the same make, preferring a raw-data profile, then one made for the same body, then Adobe's own.
//! Checked Dec 20 2026 against the owner's catalog: Lightroom chose the same file for every photo of the lenses it used
//! profiles for (1,264 photos). Canon's own RF lenses, which Lightroom corrects from the raw's own data, keep that.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use lightcraft_develop::{EmbeddedLens, LensSource};
use lightcraft_lensdb::lcp::{self, LcpHeader, LcpProfile, LcpShot};

fn dirs() -> Vec<PathBuf> {
    if let Some(d) = std::env::var_os("LIGHTCRAFT_ADOBE_LENSES") {
        return if d.is_empty() { Vec::new() } else { vec![d.into()] };
    }
    if crate::host_data_off() || !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let rel = "Library/Application Support/Adobe/CameraRaw/LensProfiles";
    let mut v = vec![std::path::Path::new("/").join(rel)];
    if let Some(home) = std::env::var_os("HOME") {
        v.push(std::path::Path::new(&home).join(rel));
    }
    v
}

fn files(dir: &std::path::Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() && depth < 6 => files(&p, out, depth + 1),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lcp")) && out.len() < 20_000 => out.push(p),
            _ => {}
        }
    }
}

/// Every profile's header, read once per process (the first 8 KB of each file).
fn index() -> &'static [(LcpHeader, PathBuf)] {
    static INDEX: OnceLock<Vec<(LcpHeader, PathBuf)>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut paths = Vec::new();
        for d in dirs() {
            files(&d, &mut paths, 0);
        }
        paths.sort();
        paths
            .into_iter()
            .filter_map(|p| {
                use std::io::Read;
                let mut buf = Vec::with_capacity(8192);
                std::fs::File::open(&p).ok()?.take(8192).read_to_end(&mut buf).ok()?;
                Some((lcp::parse_header(&String::from_utf8_lossy(&buf))?, p))
            })
            .collect()
    })
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The profile file Lightroom would choose for `lens` on a `make` `model` body.
pub fn choose(make: &str, model: &str, lens: &str) -> Option<&'static PathBuf> {
    let (lens, model) = (norm(lens), norm(model));
    let brand = norm(make).split(' ').next().unwrap_or_default().to_string();
    if lens.is_empty() || brand.is_empty() {
        return None;
    }
    // Canon's own RF lenses: Lightroom corrects from the lens data in the raw ("Camera Settings", for every one of
    // the 1,278 such photos in the owner's catalog), not from the installed profile of the same lens, which differs
    // (a photo with the RF 28-70 F2 rendered 3.8 dE from Camera Raw that way against 10.5 with the file)
    if brand == "canon" && lens.starts_with("rf") {
        return None;
    }
    index()
        .iter()
        .filter(|(h, _)| norm(&h.lens) == lens && norm(&h.make).starts_with(&brand))
        .min_by_key(|(h, p)| (!h.raw, norm(&h.model) != model, !h.adobe, p.file_name().map(|n| n.to_os_string())))
        .map(|(_, p)| p)
}

fn profile(path: &PathBuf) -> Option<Arc<LcpProfile>> {
    static PARSED: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<LcpProfile>>>>> = OnceLock::new();
    let cache = PARSED.get_or_init(Default::default);
    if let Some(p) = cache.lock().unwrap_or_else(PoisonError::into_inner).get(path) {
        return p.clone();
    }
    let parsed = std::fs::read(path).ok().filter(|b| b.len() < 64 << 20).and_then(|b| lcp::parse(&String::from_utf8_lossy(&b))).map(Arc::new);
    cache.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone(), parsed.clone());
    parsed
}

/// The correction of the installed Adobe profile for a raw with metadata `m`, developed `w` × `h` (unrotated) and
/// shown with `orientation`.
pub fn lookup(m: &lightcraft_meta::Metadata, w: f64, h: f64, orientation: lightcraft_geom::Orientation) -> Option<EmbeddedLens> {
    let focal = m.focal_length.filter(|f| f.is_finite() && *f > 0.0)?;
    let path = choose(m.make.as_deref()?, m.model.as_deref().unwrap_or_default(), m.lens_model.as_deref()?)?;
    let shot = LcpShot { focal, aperture: m.f_number, distance: None, width: w, height: h };
    let corr = profile(path)?.correction(&shot)?;
    Some(EmbeddedLens { source: LensSource::Adobe, ..lightcraft_pipeline::optics::reorient_lens(&corr, orientation, w, h) })
}

/// What the index holds, for the lens-profile cache key: changes when profiles are added or removed.
pub fn key() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (_, p) in index() {
        p.hash(&mut h);
    }
    h.finish()
}
