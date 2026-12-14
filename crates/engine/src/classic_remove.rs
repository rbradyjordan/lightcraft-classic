//! LightCraft Classic: generative Remove. A [`SpotMode::Generative`] spot is filled by an engine
//! ([`Inpainter`]) and the result is kept as pixels in the library (`lightcraft_pipeline::genfill`);
//! the spot itself holds only settings: the engine, the model pin, the seeds and which variation
//! shows (`docs/generative-remove.md`).
//!
//! - **Engines.** `patchmatch` is built in ([`PatchMatch`], always there, seeded). Others are
//!   registered by id ([`register_engine`]): the LaMa client in `crate::classic_remove_helper` (a Core
//!   ML helper process, when its model pack is installed) registers `lama`, and the RORem client in
//!   `crate::classic_remove_rorem` (a diffusion model run by the `lcc-generate` process) registers
//!   `rorem`. They all take the same [`FillInput`] and give back pictures in the same model domain, so
//!   the rest of this module doesn't know which one ran. With none asked for, the first of
//!   [`PREFERENCE`] that can run fills; when it fails, the ones after it do ([`run`]).
//! - **Generating** ([`Session::remove_generate`]) takes what needs the session now (the source to
//!   read, the spot, the engine) and runs the rest on its own thread as an Activity task that can be
//!   cancelled; [`Session::remove_poll`] (from `segment_poll`, every frame) applies finished batches
//!   as one undoable develop change. Without background mode (CLI, MCP, tests) the command waits.
//! - **The model domain.** The fill is made over a context box around the hole (the hole's bounds
//!   padded by 0.6, at least 512 source pixels, `genfill::context_box`), scaled to the engine's working
//!   size. Its pixels go to the engine white-balanced and exposed on the hole's surroundings (their
//!   median maps to 0.18 per channel) and soft-clipped to 0..1 ([`to_model`]); the result comes back
//!   through the inverse ([`from_model`]), so what is stored is camera-linear source values.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, GenFill, GenModelPin, GenState, GenVariation, Spot, SpotMode};
use lightcraft_pipeline::SourceInfo;
use lightcraft_pipeline::genfill::{self, GenPatch};
use lightcraft_raster::Rgb32f;
use serde_json::{Value, json};

use crate::Session;

/// How many variations a Generate makes.
pub const VARIATIONS_PER_RUN: usize = 3;
/// The built-in engine's id.
pub const PATCHMATCH: &str = "patchmatch";
/// The LaMa engine's id (registered by the helper client when its pack is installed).
pub const LAMA: &str = "lama";
/// The RORem engine's id (registered by its client when the generative pack is installed).
pub const ROREM: &str = "rorem";
/// The engines a person can ask for, in the order `remove.status` lists them.
pub const KNOWN_ENGINES: [&str; 3] = [PATCHMATCH, LAMA, ROREM];
/// The engines best first: the default is the first that can run, and a failing one gives way to the
/// ones after it.
pub const PREFERENCE: [&str; 3] = [ROREM, LAMA, PATCHMATCH];
/// The built-in engine's working size (long side, model pixels).
const PATCHMATCH_EDGE: usize = 512;
/// Exposure the hole's surroundings are normalized to in the model domain.
const MID_GREY: f32 = 0.18;
/// The soft clip's encoding gamma (model values are `(t / (1 + t))^(1/GAMMA)`).
const GAMMA: f32 = 2.2;

/// A picture in the model domain: RGB in 0..1, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelImage {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[f32; 3]>,
}

/// What an engine fills: the context box in the model domain, the hole (pixels to make), which
/// pixels may be read as context (`false`: outside the photo's crop or lens coverage; their values
/// are not to be used), and one seed per variation wanted.
pub struct FillInput<'a> {
    pub image: &'a ModelImage,
    pub hole: &'a [bool],
    pub valid: &'a [bool],
    pub seeds: &'a [u64],
    /// The number the first of these variations has among all the spot's batches (batch `g` starts at
    /// `g * VARIATIONS_PER_RUN`): an engine that ignores seeds (LaMa) varies its input by it instead.
    pub first: usize,
    /// Where an engine that knows how far it is says so: `(done, total)` in its own units.
    pub progress: &'a (dyn Fn(u64, u64) + Sync),
    /// Where an engine says what it is doing when that isn't filling (RORem waiting for another run:
    /// `classic_remove_rorem::WAITING`); empty goes back to the job's own words.
    pub note: &'a (dyn Fn(&str) + Sync),
}

/// A fill engine. `fill` returns one picture per seed, the input's size, in the model domain; the
/// pixels outside the hole are not used (the composite keeps the photo's own there).
pub trait Inpainter: Send + Sync {
    /// The id saved with the spot ([`GenFill::engine`]).
    fn engine(&self) -> &str;
    /// The model it runs, saved with the spot; `None` for an engine without one.
    fn model(&self) -> Option<GenModelPin>;
    /// The long side, in model pixels, it works best at (the context box is scaled down to it).
    fn working_edge(&self) -> usize;
    /// Fill `input`; `cancelled` is polled between steps and makes it return `Err("cancelled")`.
    fn fill(&self, input: &FillInput<'_>, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Vec<ModelImage>, String>;
}

/// The built-in engine: multi-scale PatchMatch completion (`lightcraft_inpaint`), one run per seed.
pub struct PatchMatch;

impl Inpainter for PatchMatch {
    fn engine(&self) -> &str {
        PATCHMATCH
    }
    fn model(&self) -> Option<GenModelPin> {
        None
    }
    fn working_edge(&self) -> usize {
        PATCHMATCH_EDGE
    }
    fn fill(&self, input: &FillInput<'_>, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Vec<ModelImage>, String> {
        let ModelImage { w, h, rgb } = input.image;
        let flat: Vec<f32> = rgb.iter().flatten().copied().collect();
        // invalid context is part of what is made, so nothing is copied from it
        let hole: Vec<bool> = input.hole.iter().zip(input.valid).map(|(h, v)| *h || !*v).collect();
        input
            .seeds
            .iter()
            .map(|&seed| {
                let params = lightcraft_inpaint::CompleteParams { seed, ..Default::default() };
                let out = match lightcraft_inpaint::complete_with(*w, *h, 3, &flat, &hole, &params, cancelled) {
                    Ok(Some(out)) => out,
                    Ok(None) => lightcraft_inpaint::membrane_fill(*w, *h, 3, &flat, &hole),
                    Err(_) => return Err("cancelled".to_string()),
                };
                Ok(ModelImage { w: *w, h: *h, rgb: out.as_chunks::<3>().0.to_vec() })
            })
            .collect()
    }
}

/// Makes an engine ready to run, or says why it can't (its pack isn't installed, the helper is
/// missing): what [`register_engine`] takes.
pub type Provider = fn() -> Result<Arc<dyn Inpainter>, String>;

static PROVIDERS: Mutex<Vec<(&'static str, Provider)>> = Mutex::new(Vec::new());

fn lock_providers() -> std::sync::MutexGuard<'static, Vec<(&'static str, Provider)>> {
    PROVIDERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The registered engines, the app's own (LaMa, RORem) registered on first use unless something else
/// registered that id first.
fn providers() -> std::sync::MutexGuard<'static, Vec<(&'static str, Provider)>> {
    static BUILT_IN: std::sync::Once = std::sync::Once::new();
    #[cfg(not(target_arch = "wasm32"))]
    BUILT_IN.call_once(|| {
        let taken = |id: &str| lock_providers().iter().any(|(k, _)| *k == id);
        if !taken(LAMA) {
            crate::classic_remove_lama::register();
        }
        if !taken(ROREM) {
            crate::classic_remove_rorem::register();
        }
    });
    lock_providers()
}

/// Each engine's last failure that another engine filled in for: `(engine, why)`, shown by
/// `remove.status` so a fallback is never silent. Kept per engine, so RORem failing doesn't hide why
/// LaMa failed after it.
static LAST_FAILURE: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Make engine `id` available (the LaMa client calls this with [`LAMA`] at start). A later call for
/// the same id replaces the provider.
pub fn register_engine(id: &'static str, provider: Provider) {
    let mut p = lock_providers();
    p.retain(|(k, _)| *k != id);
    p.push((id, provider));
}

/// Engine `id`, ready to run, or why it isn't.
pub fn engine(id: &str) -> Result<Arc<dyn Inpainter>, String> {
    if id == PATCHMATCH {
        return Ok(Arc::new(PatchMatch));
    }
    let provider = providers().iter().find(|(k, _)| *k == id).map(|(_, p)| *p);
    match provider {
        Some(p) => p(),
        None if id == LAMA => Err("The LaMa model pack isn't installed".into()),
        None if id == ROREM => Err("The Generative Remove (RORem) model pack isn't installed".into()),
        None => Err(format!("no fill engine `{id}`")),
    }
}

/// The engine used when none is asked for: the first of [`PREFERENCE`] that can run (RORem, then
/// LaMa, then the built-in one, which always can).
pub fn default_engine() -> &'static str {
    pick_default(|id| engine(id).is_ok())
}

/// The first of [`PREFERENCE`] that `can_run` says can run; the built-in one when none of the others can.
pub fn pick_default(can_run: impl Fn(&str) -> bool) -> &'static str {
    PREFERENCE.into_iter().find(|id| *id == PATCHMATCH || can_run(id)).unwrap_or(PATCHMATCH)
}

/// The engines that fill in, in order, when `failed` fails: the ones after it in [`PREFERENCE`]; the
/// built-in one for an engine not in it.
pub fn fallback_chain(failed: &str) -> &'static [&'static str] {
    match PREFERENCE.iter().position(|e| *e == failed) {
        Some(i) => &PREFERENCE[i + 1..],
        None => &PREFERENCE[PREFERENCE.len() - 1..],
    }
}

/// Engine `id` as the app names it to a person.
pub fn engine_name(id: &str) -> &str {
    match id {
        ROREM => "RORem",
        LAMA => "LaMa",
        PATCHMATCH => "the built-in fill",
        other => other,
    }
}

/// Every known engine and whether it can run now (`remove.status`).
pub fn engines_status() -> Vec<Value> {
    let mut ids: Vec<&str> = KNOWN_ENGINES.to_vec();
    let failed = LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (k, _) in providers().iter() {
        if !ids.contains(k) {
            ids.push(k);
        }
    }
    ids.into_iter()
        .map(|id| {
            let mut row = match engine(id) {
                Ok(e) => json!({"id": id, "available": true, "model": e.model(), "builtIn": id == PATCHMATCH}),
                Err(why) => json!({"id": id, "available": false, "reason": why, "builtIn": false}),
            };
            if let Some((_, why)) = failed.iter().find(|(e, _)| e == id) {
                row["lastError"] = json!(why);
            }
            row
        })
        .collect()
}

// ------------------------------------------------------------------------------ blob store

/// Store `patch` in `library` (content-addressed, written atomically: a temporary file in the same
/// folder, synced, then renamed); its SHA-256. A fill already there is left as it is.
pub fn write_blob(library: &Path, patch: &GenPatch) -> std::io::Result<String> {
    let bytes = genfill::encode(patch);
    let sha = lightcraft_denoise_core::hash::sha256_hex(&bytes);
    let path = genfill::blob_path(library, &sha).ok_or_else(|| std::io::Error::other("not a hash"))?;
    if path.is_file() {
        return Ok(sha);
    }
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    // unique per process, thread and write: two batches storing the same fill at once don't share a file
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{sha}.{}.{:?}.{n}.tmp", std::process::id(), std::thread::current().id()).replace(['(', ')', ' '], ""));
    let written = (|| {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| sha)
}

/// Every fill the catalog's photos refer to, in any develop state they keep (the current one, history
/// steps, versions, the import look), so undo and versions never lose their pixels.
pub fn referenced_blobs(catalog: &lightcraft_catalog::Catalog) -> HashSet<String> {
    let mut keep = HashSet::new();
    for p in catalog.photos() {
        let states = std::iter::once(&p.develop)
            .chain(p.versions.iter().map(|v| &v.settings))
            .chain(p.history.iter().map(|h| &h.settings))
            .chain(p.import_look.iter());
        for s in states {
            for sp in &s.spots {
                if let Some(g) = &sp.generated {
                    keep.extend(g.variations.iter().map(|v| v.blob.clone()));
                }
            }
        }
    }
    keep
}

/// Delete the fill files in `library` that `keep` doesn't name (and leftover temporary files); how
/// many were deleted. Not scheduled yet: catalog compaction is meant to call it.
pub fn collect_garbage(library: &Path, keep: &HashSet<String>) -> std::io::Result<usize> {
    let root = library.join(genfill::BLOB_DIR);
    let mut removed = 0;
    let Ok(shards) = std::fs::read_dir(&root) else { return Ok(0) };
    for shard in shards.flatten() {
        let Ok(files) = std::fs::read_dir(shard.path()) else { continue };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            let stem = name.strip_suffix(&format!(".{}", genfill::BLOB_EXT));
            // a temporary file younger than an hour may be a write in progress
            let stale = |f: &std::fs::DirEntry| f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 3600);
            let unused = match stem {
                Some(sha) => genfill::valid_hash(sha) && !keep.contains(sha),
                None => name.ends_with(".tmp") && stale(&f),
            };
            if unused && f.path().is_file() {
                std::fs::remove_file(f.path())?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}

// ------------------------------------------------------------------------------ the model domain

/// How a context box went into the model domain, to come back out of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Domain {
    /// Per-channel gains that bring the hole's surroundings to mid grey.
    pub gains: [f32; 3],
}

/// `crop` (camera-linear) in the model domain, the hole's surroundings (`ring`) normalized to mid
/// grey per channel and the result soft-clipped to 0..1.
pub fn to_model(crop: &Rgb32f, ring: &[bool]) -> (ModelImage, Domain) {
    let gains: [f32; 3] = std::array::from_fn(|c| {
        let mut v: Vec<f32> = crop.data.iter().zip(ring).filter(|(_, r)| **r).map(|(p, _)| p[c]).filter(|v| v.is_finite()).collect();
        if v.is_empty() {
            v = crop.data.iter().map(|p| p[c]).filter(|v| v.is_finite()).collect();
        }
        let m = if v.is_empty() {
            MID_GREY
        } else {
            let k = v.len() / 2;
            *v.select_nth_unstable_by(k, f32::total_cmp).1
        };
        MID_GREY / m.max(1e-4)
    });
    let rgb = crop
        .data
        .iter()
        .map(|p| {
            std::array::from_fn(|c| {
                let t = if p[c].is_finite() { (p[c] * gains[c]).max(0.0) } else { 0.0 };
                (t / (1.0 + t)).powf(1.0 / GAMMA)
            })
        })
        .collect();
    (ModelImage { w: crop.width, h: crop.height, rgb }, Domain { gains })
}

/// The inverse of [`to_model`]: model pictures back to camera-linear source values.
pub fn from_model(m: &ModelImage, d: &Domain) -> GenPatch {
    let data = m
        .rgb
        .iter()
        .map(|p| {
            std::array::from_fn(|c| {
                let y = if p[c].is_finite() { p[c].clamp(0.0, 1.0).powf(GAMMA).min(0.9999) } else { 0.0 };
                y / (1.0 - y) / d.gains[c]
            })
        })
        .collect();
    GenPatch { w: m.w, h: m.h, data }
}

// ------------------------------------------------------------------------------ generating

/// The seed of variation `k` of batch `generation` of spot `uid` on `photo`.
pub fn seed(photo: PhotoId, uid: u64, generation: u32, k: usize) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(("lc-genfill", photo.0, uid, generation, k as u64)).max(1)
}

/// What identifies `photo`'s source to its generative fills (the render gets it as
/// `SourceInfo::gen_source`): the source as text and its size.
pub fn gen_source(photo: &lightcraft_catalog::Photo) -> (String, u32, u32) {
    (format!("{:?}", photo.source), photo.width, photo.height)
}

/// What a fill depends on upstream (the source's size, the engine and its model; not the file's path,
/// [`genfill::input_key`]): a different key at render time makes the variations stale, and the render
/// shows the stand-in.
pub fn input_key(photo: &lightcraft_catalog::Photo, engine: &str, model: Option<&GenModelPin>) -> String {
    genfill::input_key(&gen_source(photo), engine, model)
}

/// A uid for a new generative spot on photo `id` (its seeds derive from it): different from the
/// other spots' of `d`, and from one made at another moment.
pub(crate) fn new_spot_uid(id: PhotoId, d: &DevelopSettings) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_nanos()).unwrap_or(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let taken: Vec<u64> = d.spots.iter().filter_map(|sp| Some(sp.generated.as_ref()?.uid)).collect();
    let mut uid = BuildHasherDefault::<DefaultHasher>::default().hash_one((id.0, now, n, d.spots.len())).max(1);
    while taken.contains(&uid) {
        uid = uid.wrapping_add(1).max(1);
    }
    uid
}

/// Generative spots of `d` brought in from another photo (pasted, synced, Auto Synced or applied in a
/// preset onto `photo`, whose settings were `before`) start over there: a new uid, no variations,
/// waiting for a Generate (the stand-in renders meanwhile). A spot is brought in when its uid is none
/// of `before`'s generative spots' (each spot's uid is its own, and a copy gets a new one here), so the
/// photo's own spots, and its own settings pasted back onto it, are left as they are. Called only where
/// settings are copied from one photo to another, never on an ordinary edit: a renamed, moved or
/// relinked photo keeps its fills. Whether any changed.
pub(crate) fn rebind_foreign(photo: &lightcraft_catalog::Photo, before: &DevelopSettings, d: &mut DevelopSettings) -> bool {
    let own: Vec<u64> = before.spots.iter().filter(|sp| sp.mode == SpotMode::Generative).filter_map(|sp| Some(sp.generated.as_ref()?.uid)).collect();
    let mut changed = false;
    for i in 0..d.spots.len() {
        let foreign = d.spots[i].mode == SpotMode::Generative && d.spots[i].generated.as_ref().is_some_and(|g| !own.contains(&g.uid));
        if foreign {
            let uid = new_spot_uid(photo.id, d);
            if let Some(g) = d.spots[i].generated.as_mut() {
                *g = GenFill { uid, engine: g.engine.clone(), engine_pinned: g.engine_pinned, state: GenState::Pending, ..Default::default() };
                changed = true;
            }
        }
    }
    changed
}

/// Keys of `d`'s fills made before keys left out the file's path ([`genfill::input_key_legacy`]) that
/// were made for `photo`, replaced by today's ([`genfill::upgrade_key`]). Whether any changed.
pub(crate) fn upgrade_keys(photo: &lightcraft_catalog::Photo, d: &mut DevelopSettings) -> bool {
    let src = gen_source(photo);
    let mut changed = false;
    for g in d.spots.iter_mut().filter(|sp| sp.mode == SpotMode::Generative).filter_map(|sp| sp.generated.as_mut()) {
        changed |= genfill::upgrade_key(g, &src);
    }
    changed
}

impl Session {
    /// [`Session::develop_op`] for settings copied onto photo `id` from another photo (paste, sync,
    /// Auto Sync, a preset): generative spots brought in start over ([`rebind_foreign`]).
    pub(crate) fn develop_op_copied(
        &self,
        id: PhotoId,
        before: &DevelopSettings,
        mut settings: DevelopSettings,
        label: &str,
    ) -> Option<lightcraft_catalog::Op> {
        rebind_foreign(self.catalog.photo(id)?, before, &mut settings);
        self.develop_op(id, settings, label)
    }
}

/// One batch of variations to make, with everything it needs (no session).
pub struct GenJob {
    pub photo: PhotoId,
    pub uid: u64,
    pub generation: u32,
    pub spot: Spot,
    pub settings: DevelopSettings,
    pub source: crate::media::SourceRef,
    pub info: SourceInfo,
    pub engine: Arc<dyn Inpainter>,
    pub seeds: Vec<u64>,
    pub library: PathBuf,
    /// The photo's source as fills know it ([`gen_source`]): the key is made for the engine that fills.
    pub gen_source: (String, u32, u32),
    /// Whether the built-in engine may fill in when this one fails (no engine was asked for).
    pub fallback: bool,
    /// Whether the engine was asked for by name (it then stays the spot's: [`GenFill::engine_pinned`]).
    pub pinned: bool,
    /// The Activity row the engine's progress goes to, if any.
    pub progress: Option<crate::activity::TaskHandle>,
}

/// A finished batch.
#[derive(Debug)]
pub struct GenDone {
    pub photo: PhotoId,
    pub uid: u64,
    pub engine: String,
    pub model: Option<GenModelPin>,
    pub input_key: String,
    pub variations: Vec<GenVariation>,
    /// Why the engine asked for failed, when the built-in one made these instead: `(engine, why)`.
    pub fell_back: Option<(String, String)>,
    pub pinned: bool,
}

/// Make `job`'s variations and store them in its library. When its engine fails (not cancelled) and
/// `job.fallback` allows it, the engines after it ([`fallback_chain`]: LaMa when it can run, then the
/// built-in one) make them instead, and [`GenDone::engine`] and [`GenDone::fell_back`] say so.
pub fn run(mut job: GenJob, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<GenDone, String> {
    let (failed, why) = match run_with(&job, cancelled) {
        Err(why) if job.fallback && why != "cancelled" && job.engine.engine() != PATCHMATCH => (job.engine.engine().to_string(), why),
        r => return r,
    };
    let note = |engine: &str, why: &str| {
        eprintln!("lightcraft classic: the {engine} fill failed ({why}); filling with the next engine");
        let mut last = LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner());
        last.retain(|(e, _)| e != engine);
        last.push((engine.to_string(), why.to_string()));
    };
    note(&failed, &why);
    for &next in fallback_chain(&failed) {
        // (one that can't run here is passed over; the built-in one always can)
        let Ok(e) = engine(next) else { continue };
        job.engine = e;
        // the failed engine's progress isn't this one's
        if let Some(h) = &job.progress {
            h.progress(0, 0);
            h.detail(&job_detail(next));
        }
        match run_with(&job, cancelled) {
            // the spot isn't pinned to the engine that filled in: its next Generate picks the best one again
            Ok(d) => return Ok(GenDone { fell_back: Some((failed, why)), pinned: false, ..d }),
            Err(w) if w == "cancelled" || next == PATCHMATCH => return Err(w),
            Err(w) => note(next, &w),
        }
    }
    Err(why)
}

fn run_with(job: &GenJob, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<GenDone, String> {
    let decoded = job.source.load_source()?;
    let src: &Rgb32f = &decoded.image;
    if src.width == 0 || src.height == 0 {
        return Err("the photo has no pixels".into());
    }
    let frame = lightcraft_pipeline::geometry::Frame::with_lens(src.width, src.height, &job.settings, false, job.info.lens.as_ref());
    let stroke = genfill::stroke_in_source(&job.spot, &frame).ok_or("the spot has no points")?;
    let b = genfill::context_box(&stroke, src.width, src.height);
    let crop = genfill::crop(src, b);
    let (bw, bh) = (crop.width, crop.height);
    let (hole, _) = genfill::alpha_in_box(&stroke, &job.spot, b);
    if !hole.iter().any(|h| *h) {
        return Err("the spot doesn't cover any of the photo".into());
    }
    // the surroundings the exposure is matched on: just outside the hole
    let ring_r = stroke.r * 1.6 + 8.0;
    let near = genfill::distance_in_box(&stroke, b, ring_r);
    let ring: Vec<bool> = near.iter().zip(&hole).map(|(d, h)| !*h && d.is_finite()).collect();
    // scaled to the engine's working size (never up)
    let edge = job.engine.working_edge().max(16);
    let k = (edge as f64 / bw.max(bh) as f64).min(1.0);
    let (mw, mh) = (((bw as f64 * k).round() as usize).max(1), ((bh as f64 * k).round() as usize).max(1));
    let small = if (mw, mh) == (bw, bh) {
        crop.clone()
    } else {
        lightcraft_raster::resample::resize(&crop, mw, mh, lightcraft_raster::resample::Filter::Lanczos3)
    };
    let pick = |mask: &[bool], dilate: usize| -> Vec<bool> {
        (0..mw * mh)
            .map(|i| {
                let (x, y) = (i % mw, i / mw);
                let (x0, x1) = ((x.saturating_sub(dilate)) * bw / mw, ((x + 1 + dilate) * bw).div_ceil(mw).min(bw));
                let (y0, y1) = ((y.saturating_sub(dilate)) * bh / mh, ((y + 1 + dilate) * bh).div_ceil(mh).min(bh));
                (y0..y1).any(|yy| (x0..x1).any(|xx| mask[yy * bw + xx]))
            })
            .collect()
    };
    // removal models expect the hole a little larger than the object
    let small_hole = pick(&hole, 2);
    let small_ring = pick(&ring, 0);
    let (model_in, domain) = to_model(&small, &small_ring);
    // (v1: the whole context box is readable; crop and lens coverage are not masked yet)
    let valid = vec![true; mw * mh];
    let first = job.generation as usize * VARIATIONS_PER_RUN;
    let progress = |done: u64, total: u64| {
        if let Some(h) = &job.progress {
            h.progress(done, total);
        }
    };
    let note = |text: &str| {
        if let Some(h) = &job.progress {
            h.detail(if text.is_empty() { job_detail(job.engine.engine()) } else { text.to_string() }.as_str());
        }
    };
    let input = FillInput { image: &model_in, hole: &small_hole, valid: &valid, seeds: &job.seeds, first, progress: &progress, note: &note };
    let outs = job.engine.fill(&input, cancelled)?;
    if outs.len() != job.seeds.len() || outs.iter().any(|o| (o.w, o.h) != (mw, mh) || o.rgb.len() != mw * mh) {
        return Err(format!("the {} engine gave back pictures of the wrong size", job.engine.engine()));
    }
    let (sw, sh) = (src.width as f64, src.height as f64);
    let context = [b[0] as f64 / sw, b[1] as f64 / sh, b[2] as f64 / sw, b[3] as f64 / sh];
    // the hole they fill, kept with them: they are composited there, and a spot moved or resized since no longer matches
    let kept = genfill::hole_of(&stroke, &job.spot, src.width, src.height);
    let mut variations = Vec::with_capacity(outs.len());
    for (out, &seed) in outs.iter().zip(&job.seeds) {
        if cancelled() {
            return Err("cancelled".into());
        }
        let patch = from_model(out, &domain);
        let blob = write_blob(&job.library, &patch).map_err(|e| format!("couldn't store the fill in {}: {e}", job.library.display()))?;
        variations.push(GenVariation { seed, blob, w: mw as u32, h: mh as u32, context, hole: Some(kept.clone()) });
    }
    Ok(GenDone {
        photo: job.photo,
        uid: job.uid,
        engine: job.engine.engine().to_string(),
        model: job.engine.model(),
        // (the engine that made them: after a fallback the built-in one)
        input_key: genfill::input_key(&job.gen_source, job.engine.engine(), job.engine.model().as_ref()),
        variations,
        fell_back: None,
        pinned: job.pinned,
    })
}

/// What a Generate's Activity row says while engine `id` makes its variations.
fn job_detail(id: &str) -> String {
    format!("{VARIATIONS_PER_RUN} variations with {id}")
}

/// What the app tells the person when `engine` failed with `why` and engine `used` filled instead.
pub fn fallback_message(engine: &str, why: &str, used: &str) -> String {
    format!("{} couldn't run ({why}), so {} was used instead.", engine_name(engine), engine_name(used))
}

/// A batch being made on its own thread (background mode), applied by [`Session::remove_poll`].
pub(crate) struct Generating {
    pub rx: std::sync::mpsc::Receiver<Result<GenDone, String>>,
    pub photo: PhotoId,
    pub uid: u64,
    pub cancel: Arc<AtomicBool>,
    /// Its Activity row.
    pub task: u64,
}

/// `spots[i]` as a generative spot, or why it isn't one.
fn generative(d: &DevelopSettings, i: usize, c: &str) -> Result<(Spot, GenFill), String> {
    let sp = d.spots.get(i).ok_or_else(|| format!("{c}: no spot {i}"))?;
    if sp.mode != SpotMode::Generative {
        return Err(format!("{c}: spot {i} isn't a generative spot"));
    }
    Ok((sp.clone(), sp.generated.clone().unwrap_or_default()))
}

impl Session {
    /// Make [`VARIATIONS_PER_RUN`] more variations of generative spot `index` of the active photo,
    /// with its engine (or `engine`, which then becomes the spot's). In background mode this returns at once
    /// (`{"pending": true}`) and [`Session::remove_poll`] applies the batch; otherwise it waits and
    /// applies it.
    pub fn remove_generate(&mut self, index: usize, engine_id: Option<&str>) -> Result<Value, String> {
        const C: &str = "remove.generate";
        let photo = self.active().ok_or_else(|| format!("{C}: no active photo"))?;
        let lib = self.library.as_ref().ok_or_else(|| format!("{C}: no library is open"))?;
        if !lib.on_disk {
            return Err(format!("{C}: generated fills are kept in the library folder, and this library isn't one on disk"));
        }
        let library = lib.dir.clone();
        let mut d = (*self.develop_of(photo).ok_or_else(|| format!("{C}: no such photo"))?).clone();
        let (spot, mut fill) = generative(&d, index, C)?;
        if fill.uid != 0 && self.segmenter.generating.iter().any(|g| g.photo == photo && g.uid == fill.uid) {
            return Err(format!("{C}: this spot is being filled already"));
        }
        let asked = engine_id.filter(|e| !e.is_empty());
        // an engine asked for by name stays the spot's; otherwise the best one that can run now
        let id = match asked {
            Some(e) => e.to_string(),
            None if fill.engine_pinned && !fill.engine.is_empty() => fill.engine.clone(),
            None => default_engine().to_string(),
        };
        let pinned = asked.is_some() || (fill.engine_pinned && id == fill.engine);
        let engine = engine(&id).map_err(|e| format!("{C}: {e}"))?;
        let p = self.catalog.photo(photo).ok_or_else(|| format!("{C}: no such photo"))?.clone();
        if fill.uid == 0 {
            // made generative by an edit, pasted, or from an older file: it gets its own uid first, which
            // the finished batch finds it by
            fill.uid = new_spot_uid(photo, &d);
            d.spots[index].generated = Some(GenFill { uid: fill.uid, engine: id.clone(), engine_pinned: pinned, state: GenState::Pending, ..fill.clone() });
            self.set_develop(photo, d.clone(), "Generate").map_err(|e| format!("{C}: {e}"))?;
        }
        let gen_source = gen_source(&p);
        // with no engine asked for, a failing model gives way to the built-in fill (and says so)
        let fallback = asked.is_none();
        let source = self.media.source_ref(&p, crate::media::SourceLevel::Full);
        let info = self.source_info(photo);
        genfill::register_library(&library);
        let seeds: Vec<u64> = (0..VARIATIONS_PER_RUN).map(|k| seed(photo, fill.uid, fill.generation, k)).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let task = self.activity.start("remove", "Generating fill", crate::activity::Cancel::Flag(cancel.clone()));
        task.detail(&job_detail(&id));
        let progress = Some(task.handle());
        let job = GenJob {
            photo,
            uid: fill.uid,
            generation: fill.generation,
            spot,
            settings: d,
            source,
            info,
            engine,
            seeds,
            library,
            gen_source,
            fallback,
            pinned,
            progress,
        };
        if !self.segmenter.background {
            let flag = cancel.clone();
            let done = run(job, &move || flag.load(Ordering::Relaxed));
            drop(task);
            let done = done.map_err(|e| format!("{C}: {e}"))?;
            return self.remove_apply(done);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (flag, handle, task_id) = (cancel.clone(), task.handle(), task.id());
        std::thread::Builder::new()
            .name("classic-remove".into())
            .spawn(move || {
                let r = run(job, &move || flag.load(Ordering::Relaxed) || handle.is_cancelled());
                drop(task);
                let _ = tx.send(r);
            })
            .map_err(|e| format!("{C}: couldn't start generating: {e}"))?;
        self.segmenter.generating.push(Generating { rx, photo, uid: fill.uid, cancel, task: task_id });
        Ok(json!({"pending": true, "engine": id}))
    }

    /// Add a finished batch to its spot (found by its uid, wherever it is in the list now): the
    /// first new variation shows. One undoable develop change.
    pub(crate) fn remove_apply(&mut self, done: GenDone) -> Result<Value, String> {
        let mut d = (*self.develop_of(done.photo).ok_or("the photo is gone")?).clone();
        let i = d
            .spots
            .iter()
            .position(|sp| sp.mode == SpotMode::Generative && sp.generated.as_ref().is_some_and(|g| g.uid == done.uid))
            .ok_or("the spot was deleted before its fill was ready")?;
        let fell_back = done.fell_back.clone();
        let spot = d.spots[i].clone();
        let g = d.spots[i].generated.get_or_insert_with(GenFill::default);
        // variations made for the spot before it was moved or resized go (undo brings them back)
        g.variations.retain(|v| genfill::made_for(&spot, v));
        let first_new = g.variations.len();
        // a spot moved while this batch was made: it is shown as needing an update, not as ready
        let current = done.variations.iter().all(|v| genfill::made_for(&spot, v));
        g.variations.extend(done.variations);
        g.selected = first_new;
        g.generation += 1;
        g.engine = done.engine;
        g.engine_pinned = done.pinned;
        g.model = done.model;
        g.input_key = done.input_key;
        g.state = if current { GenState::Ready } else { GenState::NeedsUpdate };
        let (n, selected, engine) = (g.variations.len(), g.selected, g.engine.clone());
        self.set_develop(done.photo, d, "Generate").map_err(|e| e.to_string())?;
        let mut out = json!({"index": i, "variations": n, "selected": selected, "engine": engine});
        if let Some((from, why)) = fell_back {
            out["fellBack"] = json!(why);
            out["fellBackFrom"] = json!(from);
        }
        Ok(out)
    }

    /// Apply the batches finished since the last poll; their messages (failures) go to `messages`.
    /// Returns whether anything changed.
    pub(crate) fn remove_poll(&mut self, messages: &mut Vec<String>) -> bool {
        if self.segmenter.generating.is_empty() {
            // a model helper that quit for being idle is reaped, not left until the next fill
            crate::classic_remove_helper::reap_idle();
            return false;
        }
        let mut done = Vec::new();
        self.segmenter.generating.retain(|g| match g.rx.try_recv() {
            Ok(r) => {
                done.push(r);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                done.push(Err("generating the fill stopped".into()));
                false
            }
        });
        let mut changed = false;
        for r in done {
            let fell = r.as_ref().ok().and_then(|d| d.fell_back.clone().map(|(from, why)| (from, why, d.engine.clone())));
            match r.and_then(|d| self.remove_apply(d)) {
                Ok(_) => {
                    changed = true;
                    // a fallback is never silent
                    if let Some((from, why, used)) = fell {
                        messages.push(fallback_message(&from, &why, &used));
                    }
                }
                Err(e) if e == "cancelled" => {}
                Err(e) => messages.push(e),
            }
        }
        changed
    }

    /// The Activity row of the batch being made for `photo`'s spot `uid`, if one is.
    pub fn remove_task(&self, photo: PhotoId, uid: u64) -> Option<crate::activity::TaskInfo> {
        let g = self.segmenter.generating.iter().find(|g| g.photo == photo && g.uid == uid)?;
        self.activity.list().into_iter().find(|k| k.id == g.task)
    }

    /// Cancel the batches being made for the active photo's spot `uid` (all of the active photo's with `None`).
    pub fn remove_cancel(&mut self, uid: Option<u64>) -> usize {
        let mut n = 0;
        let active = self.active();
        for g in self.segmenter.generating.iter().filter(|g| Some(g.photo) == active && uid.is_none_or(|u| g.uid == u)) {
            g.cancel.store(true, Ordering::Relaxed);
            n += 1;
        }
        n
    }

    /// The active photo's generative spots moved or resized since their selected fill was made and not
    /// being filled now: `(index, uid, shape)`, for the app to queue a Generate.
    pub fn remove_moved_spots(&self) -> Vec<(usize, u64, u64)> {
        let Some(photo) = self.active() else { return Vec::new() };
        let d = self.develop_of(photo).unwrap_or_default();
        d.spots
            .iter()
            .enumerate()
            .filter(|(_, sp)| sp.mode == SpotMode::Generative)
            .filter_map(|(i, sp)| {
                let g = sp.generated.as_ref()?;
                let v = g.current()?;
                let busy = self.segmenter.generating.iter().any(|j| j.photo == photo && j.uid == g.uid);
                (!busy && !genfill::made_for(sp, v)).then(|| (i, g.uid, genfill::shape_key(sp)))
            })
            .collect()
    }

    /// A generative spot's state as it renders now: `pending` while it has no variation (or a batch is
    /// being made); `needsUpdate` when its variations were made for another photo or before the spot was
    /// moved or resized (the stand-in renders); `missing` when its selected variation's file isn't in the
    /// library or isn't intact.
    pub fn remove_spot_state(&self, photo: PhotoId, sp: &Spot) -> GenState {
        let Some(g) = &sp.generated else { return GenState::Pending };
        if self.segmenter.generating.iter().any(|j| j.photo == photo && j.uid == g.uid) {
            return GenState::Pending;
        }
        let foreign = self.catalog.photo(photo).is_some_and(|p| !genfill::key_fits(g, &gen_source(p)));
        match g.current() {
            None => GenState::Pending,
            Some(_) if foreign => GenState::NeedsUpdate,
            Some(v) if !genfill::made_for(sp, v) => GenState::NeedsUpdate,
            Some(v) if genfill::load(&v.blob).is_none() => GenState::Missing,
            Some(_) => g.state,
        }
    }
}

// ------------------------------------------------------------------------------ commands

pub(crate) fn specs() -> Vec<crate::cmd::CommandSpec> {
    use crate::cmd::{bad, cmd, has_active};
    fn spot_param(s: &Session, p: &Value, c: &str) -> crate::Result<usize> {
        match p.get("spot").and_then(Value::as_u64) {
            Some(i) => Ok(i as usize),
            None => s.active_spot.ok_or_else(|| bad(c, "no spot selected (pass spot)")),
        }
    }
    fn edit_fill(
        s: &mut Session,
        c: &str,
        label: &str,
        i: usize,
        f: impl FnOnce(&mut GenFill) -> std::result::Result<(), String>,
    ) -> crate::Result<Value> {
        let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
        let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
        generative(&d, i, c).map_err(|e| bad(c, e))?;
        let g = d.spots[i].generated.get_or_insert_with(GenFill::default);
        f(g).map_err(|e| bad(c, e))?;
        let out = json!({"spot": i, "variations": g.variations.len(), "selected": g.selected});
        s.set_develop(id, d, label)?;
        Ok(out)
    }
    vec![
        cmd!(
            "remove.generate",
            "Generate",
            [],
            None,
            "{spot? (the selected spot), engine?: patchmatch|lama|rorem} — makes 3 more variations of a generative spot and shows the first new one; in the app it runs in the background ({pending: true}), otherwise it waits → {index, variations, selected}",
            has_active,
            |s, p| {
                let c = "remove.generate";
                let i = spot_param(s, p, c)?;
                s.remove_generate(i, p.get("engine").and_then(Value::as_str)).map_err(|e| bad(c, e))
            }
        ),
        cmd!(
            "remove.selectVariation",
            "Select Variation",
            [],
            None,
            "{spot? (the selected spot), index} — the variation that shows",
            has_active,
            |s, p| {
                let c = "remove.selectVariation";
                let i = spot_param(s, p, c)?;
                let k = p.get("index").and_then(Value::as_u64).ok_or_else(|| bad(c, "missing index"))? as usize;
                edit_fill(s, c, "Select Variation", i, |g| {
                    if k >= g.variations.len() {
                        return Err(format!("no variation {k} (the spot has {})", g.variations.len()));
                    }
                    g.selected = k;
                    Ok(())
                })
            }
        ),
        cmd!(
            "remove.deleteVariation",
            "Delete Variation",
            [],
            None,
            "{spot? (the selected spot), index} — its file stays until unused files are cleaned up, so undo brings it back",
            has_active,
            |s, p| {
                let c = "remove.deleteVariation";
                let i = spot_param(s, p, c)?;
                let k = p.get("index").and_then(Value::as_u64).ok_or_else(|| bad(c, "missing index"))? as usize;
                edit_fill(s, c, "Delete Variation", i, |g| {
                    if k >= g.variations.len() {
                        return Err(format!("no variation {k} (the spot has {})", g.variations.len()));
                    }
                    g.variations.remove(k);
                    if g.selected > k || g.selected >= g.variations.len() {
                        g.selected = g.selected.saturating_sub(1);
                    }
                    if g.variations.is_empty() {
                        g.state = GenState::Pending;
                    }
                    Ok(())
                })
            }
        ),
        cmd!(
            "remove.cancel",
            "Cancel Generate",
            [],
            None,
            "{spot? (all of the active photo's)} — stops making variations → {cancelled}",
            has_active,
            |s, p| {
                let uid = match p.get("spot").and_then(Value::as_u64) {
                    Some(i) => {
                        let id = s.active().ok_or_else(|| bad("remove.cancel", "no active photo"))?;
                        let d = s.develop_of(id).unwrap_or_default();
                        Some(generative(&d, i as usize, "remove.cancel").map_err(|e| bad("remove.cancel", e))?.1.uid)
                    }
                    None => None,
                };
                Ok(json!({"cancelled": s.remove_cancel(uid)}))
            }
        ),
        cmd!(read "remove.status", "Remove Status", [], None, "{} → {engines: [{id, available, reason?, model?}], default, spots: [{index, engine, state, variations, selected}] (the active photo's generative spots)}", crate::cmd::always, |s, _| {
            let spots: Vec<Value> = match s.active() {
                Some(id) => {
                    let d = s.develop_of(id).unwrap_or_default();
                    d.spots
                        .iter()
                        .enumerate()
                        .filter(|(_, sp)| sp.mode == SpotMode::Generative)
                        .map(|(i, sp)| {
                            let g = sp.generated.clone().unwrap_or_default();
                            json!({"index": i, "engine": g.engine, "state": s.remove_spot_state(id, sp), "variations": g.variations.len(), "selected": g.selected})
                        })
                        .collect()
                }
                None => Vec::new(),
            };
            Ok(json!({"engines": engines_status(), "default": default_engine(), "spots": spots}))
        }),
    ]
}
