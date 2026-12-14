//! LightCraft Classic: the LaMa fill engine for generative Remove. It is the `remove` model pack
//! (`classic_models`, a Core ML package) run by the `lcc-remove` helper through
//! `crate::classic_remove_helper`, behind the same [`Inpainter`] the built-in PatchMatch fill has.
//!
//! LaMa is registered as [`LAMA`] the first time an engine is looked up ([`register`]). It can run
//! when the helper is next to the app and the model is on disk: the installed pack, or
//! `LIGHTCRAFT_REMOVE_MODEL` (a `LaMa.mlpackage` folder, for testing a model without installing
//! the pack). Otherwise looking it up says why, and Remove uses the built-in fill.
//!
//! LaMa gives the same answer for the same input, so its seeds are not used: variation `n` of a spot
//! sees a slightly different context box (`classic_remove_helper::plan`). A diffusion pack later
//! registers its own id the same way and uses the seeds.

use std::path::PathBuf;
use std::sync::Arc;

use lightcraft_develop::GenModelPin;

use crate::classic_remove::{FillInput, Inpainter, LAMA, ModelImage};
use crate::classic_remove_helper as helper;

/// The pack the model comes from, and the folder inside it Core ML loads.
const PACK: &str = "remove";
const PACKAGE: &str = "LaMa.mlpackage";
/// What is saved with a spot filled by it (the pinned weights' SHA-256 names the model exactly).
const VERSION: &str = "lama-coreml-1";
const WEIGHTS_SHA256: &str = "d0541f6044a94cd4982bfdac074fc1ccfe11d8f1f590c299d6b5071b501fc184";

/// Make LaMa available to generative Remove (once, before engines are looked up).
pub fn register() {
    crate::classic_remove::register_engine(LAMA, provider);
}

/// The model package to load: `LIGHTCRAFT_REMOVE_MODEL`, else the installed pack's; or why there is none.
pub fn model_path() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("LIGHTCRAFT_REMOVE_MODEL").map(PathBuf::from) {
        return if p.is_dir() { Ok(p) } else { Err(format!("LIGHTCRAFT_REMOVE_MODEL names no model folder ({})", p.display())) };
    }
    let pack = crate::classic_models::pack(PACK).ok_or("The LaMa model pack isn't known to this build")?;
    if !pack.installed() {
        return Err("The LaMa model pack isn't installed".into());
    }
    pack.folder().map(|d| d.join(PACKAGE)).ok_or_else(|| "this computer has no folder for the app's models".into())
}

/// Whether the LaMa model is on disk (the helper may still be missing).
pub fn model_installed() -> bool {
    model_path().is_ok()
}

/// LaMa, ready to run, or why it can't: what [`register`] hands the engine registry.
fn provider() -> Result<Arc<dyn Inpainter>, String> {
    if !cfg!(target_os = "macos") {
        return Err("LaMa runs on Core ML, which only macOS has".into());
    }
    let model = model_path()?;
    if !helper::available() {
        return Err("The Remove helper (lcc-remove) isn't next to the app, so LaMa can't run".into());
    }
    // the compiled copy goes next to the package (`<pack>/compiled`; the pack's download clears it)
    let cache = model.parent().map_or_else(|| model.join("compiled"), |d| d.join("compiled"));
    let overridden = std::env::var_os("LIGHTCRAFT_REMOVE_MODEL").is_some();
    Ok(Arc::new(Lama { model, cache, overridden }))
}

/// What fills made with LaMa record as their model: the pinned pack's version and weights hash; with
/// `LIGHTCRAFT_REMOVE_MODEL` (`overridden`) a test model, which may be any build, so no hash is claimed.
pub fn model_pin(overridden: bool) -> GenModelPin {
    if overridden {
        GenModelPin { pack: PACK.into(), version: OVERRIDE_VERSION.into(), sha256: String::new() }
    } else {
        GenModelPin { pack: PACK.into(), version: VERSION.into(), sha256: WEIGHTS_SHA256.into() }
    }
}

/// [`GenModelPin::version`] of fills made with a model named by `LIGHTCRAFT_REMOVE_MODEL`.
pub const OVERRIDE_VERSION: &str = "test-override (LIGHTCRAFT_REMOVE_MODEL)";

/// The LaMa engine: one helper fill per variation.
pub struct Lama {
    model: PathBuf,
    cache: PathBuf,
    /// The model came from `LIGHTCRAFT_REMOVE_MODEL`, not the installed pack ([`model_pin`]).
    overridden: bool,
}

impl Inpainter for Lama {
    fn engine(&self) -> &str {
        LAMA
    }

    fn model(&self) -> Option<GenModelPin> {
        Some(model_pin(self.overridden))
    }

    fn working_edge(&self) -> usize {
        helper::DEFAULT_SIDE
    }

    fn fill(&self, input: &FillInput<'_>, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Vec<ModelImage>, String> {
        let ModelImage { w, h, rgb } = input.image;
        let flat: Vec<f32> = rgb.iter().flatten().copied().collect();
        let spec = helper::ModelSpec { model: &self.model, cache: &self.cache, units: helper::ComputeUnits::All };
        let crop = helper::FillInput { width: *w, height: *h, rgb: &flat, hole: input.hole, valid: Some(input.valid) };
        (0..input.seeds.len())
            .map(|k| {
                // the variation's number on its spot picks its context box, so a later Generate differs too
                let variation = u32::try_from(input.first + k).unwrap_or(u32::MAX);
                match helper::fill(&spec, &crop, variation, cancelled) {
                    Ok(f) => Ok(ModelImage { w: *w, h: *h, rgb: f.rgb.as_chunks::<3>().0.to_vec() }),
                    Err(helper::RemoveError::Cancelled) => Err("cancelled".to_string()),
                    Err(e) => Err(e.to_string()),
                }
            })
            .collect()
    }
}
