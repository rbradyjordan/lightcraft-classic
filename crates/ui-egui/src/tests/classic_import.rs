//! LightCraft Classic: Lightroom Classic's import window (`dialogs::import::classic`). File ▸ Import opens it before
//! anything is scanned; a source picked in it is scanned in place and every choice made stays; Include Subfolders
//! scans again; Sort and New Photos order the grid; File Renaming, Destination and Apply During Import go into the
//! import; the choices are remembered for the next window. The upstream review's widget ids are still there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use crate::dialogs::import::ImportDialog;
use crate::headless::Headless;
use crate::state::Dialog;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

/// A scratch folder that goes away with the test, however it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("lc-ui-classic-import-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn path(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_png(path: &Path, seed: u8) {
    let (w, h) = (24usize, 16usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [(i % w * 9) as u8, (i / w * 13) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A library in `dir/library`, Classic theme and layout, and `dir/shoot` holding a.png, b.png and day2/c.png.
fn classic(dir: &Scratch) -> Headless {
    write_png(&dir.0.join("shoot/b.png"), 2);
    write_png(&dir.0.join("shoot/a.png"), 1);
    write_png(&dir.0.join("shoot/day2/c.png"), 3);
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(dir.path("library"), false).unwrap();
    let mut h = Headless::new(LightcraftApp::new(session, Services { png: None, ..Default::default() }), [1512.0, 982.0], 1.0);
    for (c, p) in [("view.theme", json!({"theme": "classic"})), ("view.classicLayout", json!({"on": true}))] {
        let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
        assert_eq!(r["ok"], true, "{c}: {r}");
    }
    assert!(h.settle(SETTLE));
    h
}

fn run(h: &mut Headless, c: &str, p: serde_json::Value) -> serde_json::Value {
    let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
    assert_eq!(r["ok"], true, "{c}: {r}");
    assert!(h.settle(SETTLE));
    h.step();
    r
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    assert!(h.settle(SETTLE));
    h.step();
}

fn window(h: &mut Headless) -> &mut ImportDialog {
    let Some(Dialog::Import { opts }) = &mut h.app.ui.dialog else { panic!("no import window") };
    opts
}

fn names(h: &mut Headless) -> Vec<String> {
    let mut v: Vec<String> = window(h).candidates.iter().map(|c| c.name.clone()).collect();
    v.sort();
    v
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn rect(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

/// File ▸ Import Photos… opens the window with nothing scanned, and with Lightroom's parts; picking a folder scans it
/// in the same window, keeping what was chosen before.
#[test]
fn file_import_opens_the_window_and_a_source_scans_in_place() {
    let dir = Scratch::new("open");
    let mut h = classic(&dir);
    run(&mut h, "file.addPhotos", json!({}));
    assert!(window(&mut h).candidates.is_empty() && window(&mut h).sources.is_empty(), "nothing scanned yet");
    assert!(h.painted_text().iter().any(|t| t == "Select a source"), "{:?}", h.painted_text());
    for id in [
        "button:importFrom",
        "button:importTo",
        "button:importCopyDng",
        "button:importCopy",
        "button:importMove",
        "button:importAdd",
        "label:importModeHelp",
        "check:importSubfolders",
        "button:importView-all",
        "button:importView-new",
        "button:importView-dest",
        "button:importAll",
        "button:importNone",
        "combo:importSort",
        "slider:importThumbSize",
        "combo:importPreviews",
        "check:importSmartPreviews",
        "check:importSkipDuplicates",
        "check:importSecondCopy",
        "check:importAddToCollection",
        "combo:importPreset",
        "combo:importMetadata",
        "field:importKeywords",
        "combo:importPresetMenu",
        "button:importCompact",
        "label:importTotal",
        "button:dialogOk",
    ] {
        assert!(has(&h, id), "{id} missing: {:?}", h.app.widgets.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>());
    }
    // the top band's four ways in, Copy as DNG to Add, left to right
    let xs: Vec<f32> = ["button:importCopyDng", "button:importCopy", "button:importMove", "button:importAdd"].iter().map(|id| rect(&h, id).center().x).collect();
    assert!(xs.windows(2).all(|w| w[0] < w[1]), "{xs:?}");
    // the Source panel left of the grid, File Handling right of it
    assert!(rect(&h, "check:importSubfolders").right() < rect(&h, "button:importAll").left());
    assert!(rect(&h, "combo:importPreviews").left() > rect(&h, "combo:importSort").right());

    // Copy: File Renaming and Destination join the right column, as Lightroom's do (Add has neither)
    click(&mut h, "button:importCopy");
    for id in ["check:importRenameOn", "check:importIntoSubfolder", "combo:importOrganize", "combo:importDateFormat"] {
        assert!(has(&h, id), "{id} missing with Copy");
    }
    assert!(rect(&h, "check:importRenameOn").top() < rect(&h, "combo:importPreset").top(), "File Renaming above Apply During Import");
    assert!(rect(&h, "combo:importPreset").top() < rect(&h, "combo:importOrganize").top(), "Destination last");
    window(&mut h).keywords = "kept".into();
    click(&mut h, "button:importAdd");
    assert!(!has(&h, "check:importRenameOn") && !has(&h, "combo:importOrganize"));
    run(&mut h, "file.addFolder", json!({"path": dir.path("shoot")}));
    assert!(h.step_until(SETTLE, |h| h.app.scan.is_none()));
    h.step();
    assert_eq!(names(&mut h), ["a.png", "b.png", "c.png"]);
    let d = window(&mut h);
    assert_eq!(d.sources, [dir.path("shoot")]);
    assert_eq!(d.keywords, "kept", "a choice made before the scan stays");
    assert!(!d.copy, "Add stays chosen");
    assert_eq!(d.checked, [true, true, true]);
    for i in 0..3 {
        assert!(has(&h, &format!("import:{i}")), "cell {i}");
    }
    assert!(h.painted_text().iter().any(|t| t.starts_with("3 photos / ")), "{:?}", h.painted_text());
    // an import review never opened beside it
    assert!(h.app.review_pending.is_none());
}

/// Include Subfolders off scans the folder again for its own photos only; on again brings the subfolder's back.
#[test]
fn include_subfolders_scans_again() {
    let dir = Scratch::new("subfolders");
    let mut h = classic(&dir);
    run(&mut h, "file.addFolder", json!({"path": dir.path("shoot")}));
    assert!(h.step_until(SETTLE, |h| h.app.scan.is_none()));
    assert_eq!(names(&mut h), ["a.png", "b.png", "c.png"]);
    click(&mut h, "check:importSubfolders");
    assert!(!h.app.ui.settings.classic_import.subfolders);
    assert!(h.step_until(SETTLE, |h| h.app.scan.is_none()));
    h.step();
    assert_eq!(names(&mut h), ["a.png", "b.png"]);
    click(&mut h, "check:importSubfolders");
    assert!(h.step_until(SETTLE, |h| h.app.scan.is_none()));
    h.step();
    assert_eq!(names(&mut h), ["a.png", "b.png", "c.png"]);
}

/// Sort ▸ Checked State puts what is unchecked last; New Photos leaves out what the library has already.
#[test]
fn sort_and_new_photos_order_the_grid() {
    let dir = Scratch::new("sort");
    let mut h = classic(&dir);
    // b.png is in the library already
    run(&mut h, "library.import", json!({"paths": [dir.path("shoot/b.png")], "mode": "add"}));
    run(&mut h, "file.addFolder", json!({"path": dir.path("shoot")}));
    assert!(h.step_until(SETTLE, |h| h.app.scan.is_none()));
    h.step();
    let d = window(&mut h);
    let idx = |d: &ImportDialog, n: &str| d.candidates.iter().position(|c| c.name == n).unwrap();
    let (a, b, c) = (idx(d, "a.png"), idx(d, "b.png"), idx(d, "c.png"));
    assert!(!d.importable(b), "the library's photo is a duplicate");
    // click a's cell: unchecked
    click(&mut h, &format!("import:{a}"));
    assert!(!window(&mut h).checked[a]);
    window(&mut h).classic.sort = "checked".into();
    h.step();
    h.step();
    let y = |h: &Headless, i: usize| rect(h, &format!("import:{i}"));
    let (ra, rc) = (y(&h, a), y(&h, c));
    assert!((rc.top(), rc.left()) < (ra.top(), ra.left()), "checked c before unchecked a: {rc:?} {ra:?}");
    // New Photos: the duplicate's cell is gone
    click(&mut h, "button:importView-new");
    assert_eq!(window(&mut h).classic.view, "new");
    assert!(!has(&h, &format!("import:{b}")));
    assert!(has(&h, &format!("import:{a}")) && has(&h, &format!("import:{c}")));
    // Destination Folders: a heading per folder (Add: the folders the photos are in)
    click(&mut h, "button:importView-dest");
    h.step();
    let text = h.painted_text();
    assert!(text.iter().any(|t| t.ends_with("day2  ·  1")), "{:?}", text.iter().filter(|t| t.contains('·') || t.contains("shoot")).collect::<Vec<_>>());
}

/// File Renaming, Destination, Apply During Import and Copy go into the import; the next window opens with them.
#[test]
fn the_windows_choices_import_and_are_remembered() {
    let dir = Scratch::new("import");
    let mut h = classic(&dir);
    std::fs::create_dir_all(dir.0.join("dest")).unwrap();
    run(&mut h, "file.addFolder", json!({"path": dir.path("shoot")}));
    assert!(h.step_until(SETTLE, |h| h.app.scan.is_none()));
    h.step();
    click(&mut h, "button:importCopy");
    {
        let d = window(&mut h);
        d.destination = dir.path("dest");
        d.keywords = "trip".into();
        d.classic.organize = "flat".into();
        d.classic.into_subfolder = true;
        d.classic.subfolder = "Shoot".into();
        d.classic.rename_on = true;
        d.classic.rename_template = "customSeq".into();
        d.classic.rename_text = "Beach".into();
        d.classic.rename_start = 5;
    }
    h.step();
    h.step();
    assert!(has(&h, "field:importRenameStart") && has(&h, "field:importRenameText") && has(&h, "field:importSubfolder"));
    let sample = h.painted_text().into_iter().find(|t| t.starts_with("Beach-")).unwrap_or_default();
    assert!(sample.starts_with("Beach-5") || sample.starts_with("Beach-0"), "the sample name: {sample:?}");
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.step_until(SETTLE, |h| h.app.import.is_none() && h.app.ui.dialog.is_none()));
    let mut made: Vec<String> =
        std::fs::read_dir(dir.0.join("dest/Shoot")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    made.sort();
    assert_eq!(made.len(), 3, "{made:?}");
    assert!(made.iter().all(|n| n.starts_with("Beach-") && n.ends_with(".png")), "{made:?}");
    assert!(made.iter().any(|n| n.contains('5')), "the sequence starts at 5: {made:?}");
    let ids: Vec<_> = h.app.session.catalog.photos().map(|p| p.id).collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(h.app.session.catalog.keywords(), [("trip".to_string(), 3)], "keywords applied");
    // remembered: the next window opens with them
    let last = h.app.ui.settings.classic_import.last.clone().expect("remembered");
    assert_eq!((last.mode.as_str(), last.subfolder.as_str(), last.rename_start), ("copy", "Shoot", 5));
    assert_eq!(h.app.ui.settings.classic_import.recent_destinations, [dir.path("dest")]);
    assert_eq!(h.app.ui.settings.classic_import.recent_sources, [dir.path("shoot")]);
    run(&mut h, "file.addPhotos", json!({}));
    let d = window(&mut h);
    assert!(d.copy && !d.move_files);
    assert_eq!((d.destination.as_str(), d.keywords.as_str()), (dir.path("dest").as_str(), "trip"));
    assert_eq!((d.classic.rename_text.as_str(), d.classic.rename_start), ("Beach", 5));
}

/// An Import Preset saved from the footer gives its choices back after they changed; Delete takes it away.
#[test]
fn import_presets_save_load_and_delete() {
    let dir = Scratch::new("presets");
    let mut h = classic(&dir);
    run(&mut h, "file.addPhotos", json!({}));
    window(&mut h).keywords = "one".into();
    h.step();
    click(&mut h, "combo:importPresetMenu");
    click(&mut h, "button:importPresetSave");
    assert!(has(&h, "field:importPresetName"));
    click(&mut h, "field:importPresetName");
    let r = h.request("ui.text", json!({"text": "Card"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    click(&mut h, "button:importPresetName-ok");
    assert_eq!(h.app.ui.settings.classic_import.presets.len(), 1);
    assert_eq!(h.app.ui.settings.classic_import.presets[0].settings.keywords, "one");
    window(&mut h).keywords = "two".into();
    h.step();
    assert!(h.painted_text().iter().any(|t| t == "Card (edited)"), "{:?}", h.painted_text());
    click(&mut h, "combo:importPresetMenu");
    click(&mut h, "button:importPreset-0");
    assert_eq!(window(&mut h).keywords, "one");
    click(&mut h, "combo:importPresetMenu");
    click(&mut h, "button:importPresetDelete");
    assert!(h.app.ui.settings.classic_import.presets.is_empty());
}

/// Outside the Classic layout File ▸ Import is upstream's: the picker, then the review once the scan ends.
#[test]
fn upstream_import_is_unchanged() {
    let dir = Scratch::new("upstream");
    let mut h = classic(&dir);
    run(&mut h, "view.classicLayout", json!({"on": false}));
    run(&mut h, "file.addFolder", json!({"path": dir.path("shoot")}));
    assert!(h.step_until(SETTLE, |h| matches!(h.app.ui.dialog, Some(Dialog::Import { .. }))));
    h.step();
    assert!(has(&h, "button:importCopy") && !has(&h, "button:importCopyDng") && !has(&h, "check:importSubfolders"));
    assert_eq!(names(&mut h), ["a.png", "b.png", "c.png"]);
}
