//! LightCraft Classic generative Remove: a generative spot is filled with the built-in engine, its
//! variations are stored in the library, picked and deleted with undo, and exported.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use lightcraft_develop::{GenState, SpotMode};
use lightcraft_pipeline::genfill::{self, GenPatch};
use lightcraft_raster::Rgb32f;
use serde_json::json;

use crate::Session;
use crate::classic_remove::{self, ModelImage};
use crate::export::{ExportOptions, export_photo};

const W: usize = 240;
const H: usize = 160;

/// A scratch folder that goes away with the test, however it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("lc-remove-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn in_object(x: usize, y: usize) -> bool {
    (x as f64 - 120.0).hypot(y as f64 - 80.0) < 9.0
}

/// A soft green-blue gradient with a red disc in the middle, as a PNG.
fn write_photo(path: &Path) {
    write_photo_blue(path, 140);
}

/// [`write_photo`] with the gradient's blue at `blue` (another photo of the same scene).
fn write_photo_blue(path: &Path, blue: u8) {
    let data: Vec<[u8; 4]> = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .map(|(x, y)| if in_object(x, y) { [230, 20, 20, 255] } else { [60 + (x / 6) as u8, 110 + (y / 8) as u8, blue, 255] })
        .collect();
    let png = lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: W, height: H, data }),
        &Default::default(),
    )
    .unwrap();
    std::fs::write(path, png).unwrap();
}

fn setup(tag: &str) -> (Scratch, Session) {
    let dir = Scratch::new(tag);
    let originals = dir.0.join("originals");
    std::fs::create_dir_all(&originals).unwrap();
    write_photo(&originals.join("disc.png"));
    let mut s = Session::new().with_fs();
    s.open_library(dir.0.join("library"), false).unwrap();
    s.execute("library.import", &json!({"paths": [originals.join("disc.png").to_string_lossy()]})).unwrap();
    let id = s.catalog.photos().next().unwrap().id;
    s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
    (dir, s)
}

fn fill(s: &Session) -> lightcraft_develop::GenFill {
    let d = s.develop_of(s.active().unwrap()).unwrap();
    d.spots.iter().find(|sp| sp.mode == SpotMode::Generative).and_then(|sp| sp.generated.clone()).unwrap()
}

/// The reddest pixel's red excess over green (linear), in the export.
fn red_excess(bytes: &[u8]) -> f32 {
    let img = lightcraft_codecs::decode(bytes, lightcraft_codecs::DecodeOptions::fit(W as u32, H as u32)).unwrap().to_working();
    img.data.iter().map(|p| p[0] - p[1]).fold(f32::MIN, f32::max)
}

#[test]
fn a_generative_spot_is_filled_picked_deleted_undone_and_exported() {
    let (dir, mut s) = setup("e2e");
    let id = s.active().unwrap();
    let o = ExportOptions::from_json(&json!({"format": "png", "width": W, "height": H}));
    let before = red_excess(&export_photo(&mut s, id, &o, 1).unwrap().bytes);
    assert!(before > 0.3, "the red disc shows before the spot: {before}");

    // add: the spot is made and its first 3 variations with it (the command waits outside the app)
    let r = s.execute("spot.add", &json!({"mode": "generative", "engine": "patchmatch", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    assert_eq!(r["generate"]["variations"], 3, "{r}");
    let g = fill(&s);
    assert_eq!((g.engine.as_str(), g.variations.len(), g.selected, g.generation, g.state), ("patchmatch", 3, 0, 1, GenState::Ready));
    let library = dir.0.join("library");
    for v in &g.variations {
        assert!(genfill::blob_path(&library, &v.blob).unwrap().is_file(), "variation {} is stored", v.blob);
    }
    let seeds: HashSet<u64> = g.variations.iter().map(|v| v.seed).collect();
    assert_eq!(seeds.len(), 3, "each variation has its own seed");

    // Generate again adds 3 and shows the first new one
    s.execute("remove.generate", &json!({})).unwrap();
    let g = fill(&s);
    assert_eq!((g.variations.len(), g.selected, g.generation), (6, 3, 2));

    // pick, then delete, the variation; undo brings it back
    s.execute("remove.selectVariation", &json!({"index": 1})).unwrap();
    assert_eq!(fill(&s).selected, 1);
    s.execute("remove.deleteVariation", &json!({"index": 1})).unwrap();
    assert_eq!(fill(&s).variations.len(), 5);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((fill(&s).variations.len(), fill(&s).selected), (6, 1));
    assert!(s.execute("remove.selectVariation", &json!({"index": 6})).is_err(), "no such variation");

    let status = s.execute("remove.status", &json!({})).unwrap();
    assert_eq!(status["spots"][0]["state"], "ready", "{status}");
    assert!(status["engines"].as_array().unwrap().iter().any(|e| e["id"] == "patchmatch" && e["available"] == true));

    // the export has the disc filled
    let after = red_excess(&export_photo(&mut s, id, &o, 1).unwrap().bytes);
    assert!(after < 0.08, "the red disc is gone from the export: {after}");

    // a library whose fill files went missing says so, and still never shows the disc
    std::fs::remove_dir_all(library.join(genfill::BLOB_DIR)).unwrap();
    assert_eq!(s.execute("remove.status", &json!({})).unwrap()["spots"][0]["state"], "missing");
    let standin = red_excess(&export_photo(&mut s, id, &o, 1).unwrap().bytes);
    assert!(standin < 0.12, "the stand-in fill hides the disc: {standin}");
}

#[test]
fn a_spot_with_an_engine_that_is_not_installed_is_refused_with_why() {
    let (_dir, mut s) = setup("no-lama");
    if classic_remove::engine(classic_remove::LAMA).is_ok() {
        return; // a helper registered LaMa in this process
    }
    let e = s.execute("spot.add", &json!({"mode": "generative", "engine": "lama", "points": [[0.5, 0.5]]})).unwrap_err();
    assert!(e.to_string().contains("LaMa"), "{e}");
    assert!(s.develop_of(s.active().unwrap()).unwrap().spots.is_empty(), "nothing was added");
}

#[test]
fn fills_are_stored_once_by_content_and_unused_ones_are_cleaned_up() {
    let dir = Scratch::new("blobs");
    let a = GenPatch { w: 2, h: 1, data: vec![[0.1, 0.2, 0.3], [0.4, 0.5, 0.6]] };
    let b = GenPatch { w: 1, h: 1, data: vec![[0.9, 0.9, 0.9]] };
    let sa = classic_remove::write_blob(&dir.0, &a).unwrap();
    assert_eq!(classic_remove::write_blob(&dir.0, &a).unwrap(), sa, "the same pixels are the same file");
    let sb = classic_remove::write_blob(&dir.0, &b).unwrap();
    assert_ne!(sa, sb);
    let keep: HashSet<String> = [sa.clone()].into();
    assert_eq!(classic_remove::collect_garbage(&dir.0, &keep).unwrap(), 1);
    assert!(genfill::blob_path(&dir.0, &sa).unwrap().is_file());
    assert!(!genfill::blob_path(&dir.0, &sb).unwrap().exists());
}

#[test]
fn the_model_domain_round_trips_camera_linear_values() {
    let crop = Rgb32f::from_fn(8, 4, |x, y| [0.01 * (x + 1) as f32, 0.3 + 0.1 * y as f32, 2.5]);
    let ring = vec![true; 32];
    let (m, d) = classic_remove::to_model(&crop, &ring);
    assert!(m.rgb.iter().flatten().all(|v| (0.0..=1.0).contains(v)), "model values are in 0..1");
    let back = classic_remove::from_model(&ModelImage { w: m.w, h: m.h, rgb: m.rgb.clone() }, &d);
    for (a, b) in crop.data.iter().flatten().zip(back.data.iter().flatten()) {
        assert!((a - b).abs() <= 1e-3 * a.max(0.01), "{a} came back as {b}");
    }
}

/// An engine whose model always fails, standing in for LaMa when its helper can't run.
struct Broken;

impl classic_remove::Inpainter for Broken {
    fn engine(&self) -> &str {
        "test-broken"
    }
    fn model(&self) -> Option<lightcraft_develop::GenModelPin> {
        None
    }
    fn working_edge(&self) -> usize {
        800
    }
    fn fill(&self, _: &classic_remove::FillInput<'_>, _: &(dyn Fn() -> bool + Sync)) -> Result<Vec<ModelImage>, String> {
        Err("the helper quit".into())
    }
}

/// When the model can't fill and no engine was asked for, the built-in fill makes the variations, the spot
/// records that the built-in engine made them, and the command and `remove.status` say why.
#[test]
fn a_failing_model_gives_way_to_the_built_in_fill_and_says_so() {
    classic_remove::register_engine("test-broken", || Ok(std::sync::Arc::new(Broken)));
    let (_dir, mut s) = setup("fallback");
    s.execute("spot.add", &json!({"mode": "generative", "engine": "test-broken", "generate": false, "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    assert_eq!(fill(&s).engine, "test-broken");
    let r = s.execute("remove.generate", &json!({})).unwrap();
    assert_eq!(r["engine"], "patchmatch", "{r}");
    assert!(r["fellBack"].as_str().is_some_and(|w| w.contains("helper quit")), "{r}");
    let g = fill(&s);
    assert_eq!((g.engine.as_str(), g.variations.len(), g.model.is_none()), ("patchmatch", 3, true));
    let status = s.execute("remove.status", &json!({})).unwrap();
    let row = status["engines"].as_array().unwrap().iter().find(|e| e["id"] == "test-broken").cloned().unwrap_or_default();
    assert!(row["lastError"].as_str().is_some_and(|w| w.contains("helper quit")), "{status}");
    assert_eq!(status["spots"][0]["engine"], "patchmatch", "{status}");
    // asked for by name, a failing engine is an error, not a silent swap
    let e = s.execute("remove.generate", &json!({"engine": "test-broken"})).unwrap_err();
    assert!(e.to_string().contains("helper quit"), "{e}");
}

/// RORem failing, standing in for the diffusion helper crashing or its files being unreadable.
struct BrokenRorem;

impl classic_remove::Inpainter for BrokenRorem {
    fn engine(&self) -> &str {
        classic_remove::ROREM
    }
    fn model(&self) -> Option<lightcraft_develop::GenModelPin> {
        Some(crate::classic_remove_rorem::model_pin(false))
    }
    fn working_edge(&self) -> usize {
        crate::classic_remove_rorem::LARGE
    }
    fn fill(&self, _: &classic_remove::FillInput<'_>, _: &(dyn Fn() -> bool + Sync)) -> Result<Vec<ModelImage>, String> {
        Err("the helper stopped (exit status: 1)".into())
    }
}

/// When RORem fails, the next engine that can run here (LaMa, else the built-in fill) makes the variations,
/// and what the person is told names RORem and the engine that filled in.
#[test]
fn a_failing_rorem_gives_way_to_the_next_engine_and_names_both() {
    // (registered under its own id, so the real `rorem` the other tests see is left alone)
    classic_remove::register_engine("test-broken-rorem", || Ok(std::sync::Arc::new(BrokenRorem)));
    let (_dir, mut s) = setup("rorem-fallback");
    s.execute("spot.add", &json!({"mode": "generative", "engine": "test-broken-rorem", "generate": false, "points": [[0.5, 0.5]], "size": 0.06}))
        .unwrap();
    let r = s.execute("remove.generate", &json!({})).unwrap();
    assert_eq!(r["fellBackFrom"], "rorem", "{r}");
    let used = r["engine"].as_str().unwrap_or_default().to_string();
    assert!(classic_remove::fallback_chain(classic_remove::ROREM).contains(&used.as_str()), "{r}");
    assert_eq!(fill(&s).variations.len(), 3);
    let said = classic_remove::fallback_message("rorem", r["fellBack"].as_str().unwrap_or_default(), &used);
    assert!(said.contains("RORem") && said.contains(classic_remove::engine_name(&used)), "{said}");
    // the spot isn't pinned to the engine that filled in: its next Generate picks the best one that can run again
    assert!(!fill(&s).engine_pinned, "{:?}", fill(&s));
}

/// With nothing asked for, the best engine that can run fills: RORem, then LaMa, then the built-in one; a
/// failing one gives way only to the ones after it.
#[test]
fn the_default_engine_is_the_best_one_that_can_run() {
    use classic_remove::{LAMA, PATCHMATCH, ROREM, fallback_chain, pick_default};
    assert_eq!(pick_default(|_| true), ROREM);
    assert_eq!(pick_default(|id| id != ROREM), LAMA);
    assert_eq!(pick_default(|id| id == ROREM), ROREM);
    assert_eq!(pick_default(|_| false), PATCHMATCH);
    assert_eq!(fallback_chain(ROREM), [LAMA, PATCHMATCH]);
    assert_eq!(fallback_chain(LAMA), [PATCHMATCH]);
    assert!(fallback_chain(PATCHMATCH).is_empty());
}

/// With `LIGHTCRAFT_GENERATE_HELPER` (a built stable-diffusion.cpp `sd-cli`) and `LIGHTCRAFT_GENERATE_MODEL_DIR`
/// (the generative pack's five files) set, a spot filled with RORem gets three different variations in one
/// helper run, pinned to the test model, and the disc is gone. Skipped otherwise (the 3.8 GB pack is downloaded
/// only when its owner asks). `LIGHTCRAFT_GENERATE_TEST_OUT` keeps the export there to look at.
#[test]
fn with_the_rorem_model_a_generate_makes_three_different_fills() {
    if std::env::var_os("LIGHTCRAFT_GENERATE_HELPER").is_none() || std::env::var_os("LIGHTCRAFT_GENERATE_MODEL_DIR").is_none() {
        lightcraft_testkit::skip!(Model, "set LIGHTCRAFT_GENERATE_HELPER and LIGHTCRAFT_GENERATE_MODEL_DIR to run RORem");
        return;
    }
    let (_dir, mut s) = setup("rorem");
    let id = s.active().unwrap();
    assert!(classic_remove::engine(classic_remove::ROREM).is_ok(), "{:?}", classic_remove::engine(classic_remove::ROREM).err());
    let o = ExportOptions::from_json(&json!({"format": "png", "width": W, "height": H}));
    let before = red_excess(&export_photo(&mut s, id, &o, 1).unwrap().bytes);
    // the helper's step lines reach the Generate's Activity row through its piped output
    let (activity, stop) = (s.activity.clone(), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let watch = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut seen = (0, 0);
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(k) = activity.list().into_iter().find(|k| k.kind == "remove" && k.total > 0) {
                    seen = seen.max((k.done, k.total));
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            seen
        })
    };
    let started = std::time::Instant::now();
    let r = s.execute("spot.add", &json!({"mode": "generative", "engine": "rorem", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    eprintln!("RORem: three variations in {:.1} s", started.elapsed().as_secs_f64());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let (done, total) = watch.join().unwrap();
    eprintln!("RORem progress seen: {done}/{total}");
    assert!(total > 0 && done > 0, "the steps were counted: {done}/{total}");
    assert!(r["generate"]["fellBack"].is_null(), "{r}");
    let g = fill(&s);
    assert_eq!((g.engine.as_str(), g.variations.len(), g.state), ("rorem", 3, GenState::Ready));
    let pin = g.model.clone().unwrap_or_default();
    assert_eq!((pin.pack.as_str(), pin.version.as_str(), pin.sha256.is_empty()), ("generate", crate::classic_remove_rorem::OVERRIDE_VERSION, true));
    let blobs: HashSet<&str> = g.variations.iter().map(|v| v.blob.as_str()).collect();
    assert_eq!(blobs.len(), 3, "each seed gives a different fill");
    let mut shown = Vec::new();
    for k in 0..3 {
        s.execute("remove.selectVariation", &json!({"index": k})).unwrap();
        let bytes = export_photo(&mut s, id, &o, 1).unwrap().bytes;
        if let Some(out) = std::env::var_os("LIGHTCRAFT_GENERATE_TEST_OUT").map(PathBuf::from) {
            let _ = std::fs::create_dir_all(&out);
            let _ = std::fs::write(out.join(format!("rorem-variation-{k}.png")), &bytes);
        }
        shown.push(red_excess(&bytes));
    }
    eprintln!("red excess before {before:.3}, after {shown:?}");
    assert!(shown.iter().all(|r| *r < before * 0.5), "the red disc is gone from every variation: {before} -> {shown:?}");
}

/// Without the LaMa model on disk (or its helper), the spot is filled by the built-in engine and
/// `remove.status` says why LaMa isn't used.
#[test]
fn without_the_lama_model_the_built_in_fill_is_used_and_status_says_why() {
    if classic_remove::engine(classic_remove::LAMA).is_ok() || classic_remove::engine(classic_remove::ROREM).is_ok() {
        return; // a model and its helper are here (`with_the_lama_model_…` and `with_the_rorem_model_…` cover that)
    }
    let (_dir, mut s) = setup("no-model");
    assert_eq!(classic_remove::default_engine(), classic_remove::PATCHMATCH);
    s.execute("spot.add", &json!({"mode": "generative", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    assert_eq!((fill(&s).engine.as_str(), fill(&s).variations.len()), ("patchmatch", 3));
    let status = s.execute("remove.status", &json!({})).unwrap();
    assert_eq!(status["default"], "patchmatch", "{status}");
    let lama = status["engines"].as_array().unwrap().iter().find(|e| e["id"] == "lama").cloned().unwrap_or_default();
    assert_eq!(lama["available"], false, "{status}");
    assert!(lama["reason"].as_str().is_some_and(|w| w.contains("LaMa")), "{status}");
}

/// With `LIGHTCRAFT_REMOVE_MODEL` (a LaMa.mlpackage) and `LIGHTCRAFT_REMOVE_HELPER` (a built `lcc-remove`) set,
/// LaMa fills through the helper: three distinct stored variations and the disc gone; it is the default unless
/// RORem can run too (RORem comes first). Skipped otherwise (the model is downloaded only when its owner asks).
#[test]
fn with_the_lama_model_the_default_fill_is_lama() {
    if std::env::var_os("LIGHTCRAFT_REMOVE_MODEL").is_none() || std::env::var_os("LIGHTCRAFT_REMOVE_HELPER").is_none() {
        lightcraft_testkit::skip!(Model, "set LIGHTCRAFT_REMOVE_MODEL and LIGHTCRAFT_REMOVE_HELPER to run LaMa");
        return;
    }
    let (_dir, mut s) = setup("lama");
    let id = s.active().unwrap();
    use classic_remove::{LAMA, ROREM, engine, pick_default};
    assert!(engine(LAMA).is_ok(), "{:?}", engine(LAMA).err());
    // the best engine that can run here, RORem (whether or not its pack is here too) left out
    assert_eq!(pick_default(|id| id != ROREM && engine(id).is_ok()), LAMA);
    let r = s.execute("spot.add", &json!({"mode": "generative", "engine": "lama", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    assert!(r["generate"]["fellBack"].is_null(), "{r}");
    let g = fill(&s);
    assert_eq!((g.engine.as_str(), g.variations.len()), ("lama", 3));
    assert!(g.model.as_ref().is_some_and(|m| m.pack == "remove"), "the model is pinned with the spot");
    let blobs: HashSet<&str> = g.variations.iter().map(|v| v.blob.as_str()).collect();
    assert!(blobs.len() >= 2, "the variations differ");
    let o = ExportOptions::from_json(&json!({"format": "png", "width": W, "height": H}));
    let after = red_excess(&export_photo(&mut s, id, &o, 1).unwrap().bytes);
    assert!(after < 0.08, "the red disc is gone from the export: {after}");
}

/// The active photo's first generative spot's state as `remove.status` reports it.
fn state(s: &mut Session) -> String {
    let status = s.execute("remove.status", &json!({})).unwrap();
    status["spots"][0]["state"].as_str().unwrap_or_default().to_string()
}

/// Moving or resizing a filled spot leaves its fill behind: the spot needs an update until a Generate
/// refills the new hole, which drops the old variations; undo brings the spot and its fill back.
#[test]
fn a_moved_spot_needs_a_refill_and_undo_brings_its_fill_back() {
    let (_dir, mut s) = setup("moved");
    s.execute("spot.add", &json!({"mode": "generative", "engine": "patchmatch", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    let before = fill(&s);
    assert_eq!((before.variations.len(), state(&mut s).as_str()), (3, "ready"));
    s.execute("spot.update", &json!({"move": [0.1, 0.0]})).unwrap();
    assert_eq!(state(&mut s), "needsUpdate");
    assert!(s.remove_moved_spots().iter().any(|m| m.1 == before.uid), "the app is told to refill it");
    s.execute("remove.generate", &json!({})).unwrap();
    let after = fill(&s);
    assert_eq!((after.uid, after.variations.len(), state(&mut s).as_str()), (before.uid, 3, "ready"));
    assert!(after.variations.iter().all(|v| !before.variations.contains(v)), "the old variations went");
    assert!(s.remove_moved_spots().is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill(&s), before);
    assert_eq!(state(&mut s), "ready");
}

/// A generative spot carried to another photo (paste, sync, a preset) starts over there with its own uid
/// and no variations, instead of showing the first photo's pixels; on its own photo it is left alone,
/// also after its file is renamed or moved (relinked) and the photo is edited again.
#[test]
fn a_fill_carried_to_another_photo_starts_over_there() {
    let (dir, mut s) = setup("carried");
    let second = dir.0.join("originals").join("disc2.png");
    write_photo_blue(&second, 120);
    s.execute("library.import", &json!({"paths": [second.to_string_lossy()]})).unwrap();
    let ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    let (a, b) = (s.active().unwrap(), *ids.iter().find(|i| Some(**i) != s.active()).unwrap());
    s.execute("spot.add", &json!({"mode": "generative", "engine": "patchmatch", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    let made = fill(&s);
    assert!(made.input_key.starts_with(genfill::INPUT_KEY_V2));
    let settings = (*s.develop_of(a).unwrap()).clone();
    // the same settings again on the same photo: nothing changes
    s.set_develop(a, settings.clone(), "Paste").unwrap();
    assert_eq!(fill(&s), made);

    // pasted onto another photo: starts over there
    s.execute("develop.copy", &json!({"groups": ["spots"]})).unwrap();
    s.execute("develop.paste", &json!({"ids": [b.0]})).unwrap();
    s.execute("library.select", &json!({"ids": [b.0]})).unwrap();
    let there = fill(&s);
    assert!(there.uid != made.uid && there.uid != 0);
    assert!(there.variations.is_empty() && there.input_key.is_empty());
    assert_eq!(state(&mut s), "pending");
    s.execute("remove.generate", &json!({"spot": 0})).unwrap();
    assert_eq!(state(&mut s), "ready");
    s.execute("library.select", &json!({"ids": [a.0]})).unwrap();
    // renamed and moved on disk (relinked): an edit afterwards keeps the fill, which still renders
    let moved_dir = dir.0.join("moved");
    std::fs::create_dir_all(&moved_dir).unwrap();
    let moved = moved_dir.join("renamed.png");
    std::fs::rename(dir.0.join("originals").join("disc.png"), &moved).unwrap();
    s.commit(
        "Relink",
        lightcraft_catalog::Op::Relink {
            id: a,
            file_name: "renamed.png".into(),
            source: lightcraft_catalog::Source::File { path: moved.to_string_lossy().to_string() },
            format: None,
            kind: None,
        },
    )
    .unwrap();
    assert_eq!(state(&mut s), "ready", "a renamed photo's fill needs an update");
    let mut edited = settings.clone();
    edited.light.exposure = 0.3;
    s.set_develop(a, edited, "Exposure").unwrap();
    assert_eq!(fill(&s), made, "an edit after a rename wiped the fill");
    assert_eq!(state(&mut s), "ready");

    // a fill keyed before keys left out the path (and made for this file) keeps rendering, and an edit
    // upgrades its key
    let mut legacy = (*s.develop_of(a).unwrap()).clone();
    let photo = s.catalog.photo(a).unwrap().clone();
    let g = legacy.spots.iter_mut().find_map(|sp| sp.generated.as_mut()).unwrap();
    g.input_key = genfill::input_key_legacy(&classic_remove::gen_source(&photo), &g.engine, g.model.as_ref());
    let old_key = g.input_key.clone();
    s.catalog
        .apply(lightcraft_catalog::Op::SetDevelop { id: a, settings: std::sync::Arc::new(legacy.clone()), label: "test".into(), edited: None })
        .unwrap();
    assert_eq!(fill(&s).input_key, old_key);
    assert_eq!(state(&mut s), "ready");
    legacy.light.exposure = 0.4;
    s.set_develop(a, legacy, "Exposure").unwrap();
    assert_eq!(fill(&s).input_key, made.input_key);
    assert_eq!((fill(&s).uid, fill(&s).variations.len()), (made.uid, made.variations.len()));

    // and pasted back onto its own photo, the first photo's own spot is left alone
    s.execute("develop.copy", &json!({"groups": ["spots"]})).unwrap();
    s.execute("develop.paste", &json!({"ids": [a.0]})).unwrap();
    assert_eq!((fill(&s).uid, fill(&s).variations.len()), (made.uid, made.variations.len()));
}

/// A spot made generative by an edit (no uid yet) can be filled; an engine asked for by name that can't run
/// refuses the stroke instead of adding a spot that can't be filled.
#[test]
fn a_spot_made_generative_by_an_edit_can_be_filled() {
    let (_dir, mut s) = setup("mode");
    s.execute("spot.add", &json!({"mode": "remove", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    s.execute("spot.update", &json!({"mode": "generative"})).unwrap();
    s.execute("remove.generate", &json!({"engine": "patchmatch"})).unwrap();
    assert_eq!((fill(&s).variations.len(), state(&mut s).as_str()), (3, "ready"));
    let n = s.develop_of(s.active().unwrap()).unwrap().spots.len();
    assert!(s.execute("spot.add", &json!({"mode": "generative", "engine": "no-such-engine", "points": [[0.2, 0.2]]})).is_err());
    assert_eq!(s.develop_of(s.active().unwrap()).unwrap().spots.len(), n);
}

/// The LaMa pack is fetched from one pinned revision, and a model named by `LIGHTCRAFT_REMOVE_MODEL` is not
/// recorded with the pinned weights' hash.
#[test]
fn the_lama_pack_is_pinned_and_a_test_model_claims_no_hash() {
    let pack = crate::classic_models::pack("remove").unwrap();
    assert!(!pack.files.is_empty());
    for f in pack.files {
        assert!(
            f.url.starts_with("https://huggingface.co/mlboydaisuke/LaMa-CoreML/resolve/5ed76e3799ab4cad31381750d29880c267477e18/LaMa.mlpackage/"),
            "{}",
            f.url
        );
        assert!(f.sha256.is_some());
    }
    let pinned = crate::classic_remove_lama::model_pin(false);
    assert_eq!(pinned.sha256.as_str(), pack.files[0].sha256.unwrap());
    let test = crate::classic_remove_lama::model_pin(true);
    assert!(test.sha256.is_empty() && test.version == crate::classic_remove_lama::OVERRIDE_VERSION);
    assert_ne!(
        genfill::input_key(&(String::new(), 10, 10), "lama", Some(&pinned)),
        genfill::input_key(&(String::new(), 10, 10), "lama", Some(&test))
    );
}

/// A sidecar read onto a photo (imported with it, or Read Metadata from File) brings fills that
/// start over unless they're already that photo's own: one copied beside another file must not
/// show the first photo's pixels.
#[test]
fn a_fill_read_from_another_photos_sidecar_starts_over() {
    let (_dir, mut s) = setup("sidecar");
    let a = s.active().unwrap();
    s.execute("spot.add", &json!({"mode": "generative", "engine": "patchmatch", "points": [[0.5, 0.5]], "size": 0.06})).unwrap();
    let made = fill(&s);
    let carried = (*s.develop_of(a).unwrap()).clone();
    let sc = crate::sidecar::SidecarData { develop: Some(crate::sidecar::DevelopPatch::Full(Box::new(carried.clone()))), ..Default::default() };

    // this photo's own sidecar read back: the fill stays
    let mut own = (**s.catalog.photo(a).unwrap()).clone();
    crate::sidecar::merge_into(&mut own, &sc, &s.lut_profiles, "now");
    assert_eq!(own.develop.spots[0].generated.as_ref().unwrap(), &made);

    // the same sidecar on a photo that never had this fill: it starts over
    let mut other = (**s.catalog.photo(a).unwrap()).clone();
    other.develop = std::sync::Arc::new(lightcraft_develop::DevelopSettings::default());
    assert!(crate::sidecar::merge_into(&mut other, &sc, &s.lut_profiles, "now").develop);
    let g = other.develop.spots[0].generated.as_ref().unwrap();
    assert!(g.uid != made.uid && g.uid != 0 && g.variations.is_empty());
    assert_eq!(g.state, GenState::Pending);
}
