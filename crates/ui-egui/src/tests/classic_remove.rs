//! Headless tests of LightCraft Classic's Remove panel: its rows per mode, Use generative AI turning a Remove
//! stroke into a generative spot that fills in the background, the variation picker (arrows, ⌥←, Delete
//! Variation, Generate), and the non-Classic Remove panel left as it was.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lightcraft_develop::{GenState, Spot, SpotMode};
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);
/// Long enough for the built-in fill to make a batch of variations of a small photo.
const FILL: Duration = Duration::from_secs(120);

/// A scratch folder that goes away with the test.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A gradient with a red disc in the middle, as a PNG.
fn write_photo(path: &Path) {
    let (w, h) = (240usize, 160usize);
    let data: Vec<[u8; 4]> =
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                if (x as f64 - 120.0).hypot(y as f64 - 80.0) < 9.0 { [230, 20, 20, 255] } else { [60 + (x / 6) as u8, 110 + (y / 8) as u8, 140, 255] }
            })
            .collect();
    let png = lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: w, height: h, data }),
        &Default::default(),
    )
    .expect("png");
    std::fs::write(path, png).expect("write the photo");
}

fn run(h: &mut Headless, c: &str, p: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
    assert_eq!(r["ok"], true, "{c}: {r}");
    r
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn has_like(h: &Headless, part: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w.contains(part))
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(SETTLE);
}

fn pointer(h: &mut Headless, kind: &str, x: f64, y: f64) {
    let r = h.request("ui.pointer", json!({"events": [{"kind": kind, "x": x, "y": y}]}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
}

fn spots(h: &Headless) -> Vec<Spot> {
    h.app.session.develop_of(h.app.session.active().expect("active photo")).unwrap_or_default().spots.clone()
}

/// The demo session in the Classic Develop shell (or the upstream layout) with the Remove panel open.
fn remove_panel(classic: bool, session: lightcraft_engine::Session) -> Headless {
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1512.0, 1300.0], 1.0);
    if classic {
        run(&mut h, "view.theme", json!({"theme": "classic"}));
        run(&mut h, "view.classicLayout", json!({"on": true}));
        run(&mut h, "view.detail", json!({"develop": true}));
    } else {
        let r = h.request("ui.set", json!({"view": "detail"}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
    run(&mut h, "panel.remove", json!({}));
    run(&mut h, "view.toolOverlay", json!({"mode": "always"}));
    h.settle(SETTLE);
    h
}

/// A session with one photo in a library on disk (generated fills are kept in the library folder).
fn on_disk(tag: &str) -> (Scratch, lightcraft_engine::Session) {
    let dir = std::env::temp_dir().join(format!("lc-classic-remove-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("originals")).expect("scratch folder");
    let photo = dir.join("originals").join("disc.png");
    write_photo(&photo);
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir.join("library"), false).expect("open the library");
    s.execute("library.import", &json!({"paths": [photo.to_string_lossy()]})).expect("import");
    let id = s.catalog.photos().next().expect("a photo").id;
    s.execute("library.select", &json!({"ids": [id.0]})).expect("select");
    (Scratch(dir), s)
}

#[test]
fn the_classic_remove_panel_has_lightroom_classics_rows_per_mode() {
    let mut h = remove_panel(true, lightcraft_engine::Session::with_demo());
    for id in [
        "button:removeMode:remove",
        "button:removeMode:heal",
        "button:removeMode:clone",
        "check:remove.generative",
        "check:remove.visualizeSpots",
        "button:removeEye",
        "button:healReset",
        "button:healClose",
    ] {
        assert!(has(&h, id), "{id} is in the panel");
    }
    assert!(!has_like(&h, "dropdown:removeMode"), "the upstream Mode dropdown is not");
    // Heal (the first mode) has Feather and Opacity; Remove has neither: its Opacity is in Selected
    click(&mut h, "button:removeMode:heal");
    assert!(has_like(&h, "removeFeather") && has_like(&h, "removeOpacity"), "Heal shows Feather and Opacity");
    click(&mut h, "button:removeMode:remove");
    assert_eq!(h.app.ui.tool, "remove");
    assert!(!has_like(&h, "removeFeather") && !has_like(&h, "removeOpacity"), "Remove shows neither");
    assert!(has_like(&h, "removeSize"), "Size is there in every mode");
    // Use generative AI is a Remove-mode switch that needs a model (RORem or LaMa): without one the box stays
    // off (and strokes are plain Remove spots)
    let model = lightcraft_engine::classic_remove::default_engine() != lightcraft_engine::classic_remove::PATCHMATCH;
    click(&mut h, "check:remove.generative");
    assert_eq!(h.app.ui.remove_generative, model, "the box turns it on only with a model");
    if !model {
        pointer(&mut h, "down", 0.5, 0.5);
        pointer(&mut h, "up", 0.5, 0.5);
        assert!(spots(&h).iter().all(|sp| sp.mode != SpotMode::Generative), "without the model a stroke isn't generative");
    }
}

#[test]
fn with_generative_ai_a_remove_stroke_is_filled_and_its_variations_are_picked() {
    let (_dir, session) = on_disk("generative");
    let mut h = remove_panel(true, session);
    click(&mut h, "button:removeMode:remove");
    click(&mut h, "check:remove.generative");
    h.app.ui.remove_size = 0.06;
    if h.app.ui.remove_generative {
        pointer(&mut h, "down", 0.5, 0.5);
        pointer(&mut h, "up", 0.5, 0.5);
    } else {
        // without the LaMa model the box stays off: the built-in engine is asked for by name, as an agent can
        let r = h.app.run("spot.add", json!({"mode": "generative", "engine": "patchmatch", "points": [[0.5, 0.5]], "size": 0.06}));
        assert!(r.is_ok(), "{r:?}");
    }
    let s = spots(&h);
    assert_eq!(s.len(), 1, "one spot");
    assert_eq!(s[0].mode, SpotMode::Generative, "the stroke is a generative spot");
    // the fill is made in the background, the window keeps drawing, and it lands as 3 variations
    assert!(
        h.step_until(FILL, |h| spots(h).first().and_then(|sp| sp.generated.as_ref()).is_some_and(|g| g.variations.len() == 3)),
        "the first batch arrives: {:?}",
        spots(&h).first().and_then(|sp| sp.generated.clone())
    );
    h.settle(SETTLE);
    let g = spots(&h)[0].generated.clone().unwrap_or_default();
    assert_eq!((g.selected, g.state), (0, GenState::Ready));
    for id in ["label:removeFill", "label:removeVariation", "button:removeGenerate", "button:removeVariationNext"] {
        assert!(has(&h, id), "{id} is in Selected");
    }
    // → and ⌥← step through the variations
    click(&mut h, "button:removeVariationNext");
    assert_eq!(spots(&h)[0].generated.as_ref().map(|g| g.selected), Some(1));
    let r = h.request("ui.key", json!({"key": "ArrowLeft", "alt": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert_eq!(spots(&h)[0].generated.as_ref().map(|g| g.selected), Some(0), "⌥← goes back");
    // ••• ▸ Delete Variation
    click(&mut h, "button:removeVariationMore");
    click(&mut h, "button:removeDeleteVariation");
    assert_eq!(spots(&h)[0].generated.as_ref().map(|g| g.variations.len()), Some(2));
    // Generate makes three more, in the background, and shows the first new one
    click(&mut h, "button:removeGenerate");
    assert!(h.step_until(FILL, |h| spots(h)[0].generated.as_ref().is_some_and(|g| g.variations.len() == 5)), "the second batch arrives");
    assert_eq!(spots(&h)[0].generated.as_ref().map(|g| g.selected), Some(2));
}

#[test]
fn the_upstream_remove_panel_is_unchanged_and_ignores_the_generative_switch() {
    let mut h = remove_panel(false, lightcraft_engine::Session::with_demo());
    assert!(has(&h, "dropdown:removeMode"), "the upstream Mode dropdown");
    for id in ["button:removeMode:remove", "check:remove.generative", "button:removeEye", "button:healReset"] {
        assert!(!has(&h, id), "{id} is Classic only");
    }
    assert!(has_like(&h, "removeFeather") && has_like(&h, "removeOpacity"), "Size, Feather and Opacity for every mode");
    // a switch left on from the Classic shell doesn't change what a stroke makes here
    h.app.ui.remove_generative = true;
    h.app.ui.tool = "remove".into();
    h.app.ui.remove_size = 0.04;
    h.settle(SETTLE);
    pointer(&mut h, "down", 0.3, 0.5);
    pointer(&mut h, "up", 0.3, 0.5);
    let s = spots(&h);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].mode, SpotMode::Remove);
}
