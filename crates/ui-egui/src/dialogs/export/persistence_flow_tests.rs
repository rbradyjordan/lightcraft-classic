//! LightCraft Classic's Export dialog keeps its Image Sizing (size, Don't Enlarge, Resolution) the way Lightroom
//! Classic does: it reopens with the last export's settings, Export with Previous repeats them, a restart (a new app
//! on the same library) still has them, and a user preset stores and restores every sizing field. The settings typed
//! in the dialog reach the exported file: its pixel size and the resolution written in it.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lightcraft_engine::export::{ExportFormat, Resize, ResizeMode};
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::Dialog;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(60);
type Writes = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// A library folder of its own (removed at the end), never the owner's.
struct Library(PathBuf);
impl Library {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("lc-export-keep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
/// A folder that is there (the library's own), for the dialog's export folder: Export with Previous checks that its
/// folder still exists and asks for another one when it doesn't (upstream 0.24), and the files themselves are caught in
/// memory by `write_shared` anyway.
fn export_folder(lib: &Library) -> String {
    lib.0.to_string_lossy().into_owned()
}
impl Drop for Library {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The Classic window on `lib` (a new library gets the demo photos), its exports caught in memory.
fn classic(lib: &Path, writes: &Writes) -> Headless {
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(lib, true).unwrap();
    let sink = writes.clone();
    let services = Services {
        png: None,
        write_shared: Some(Arc::new(move |path: &str, bytes: &[u8]| {
            sink.lock().unwrap().push((path.to_owned(), bytes.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(s, services);
    app.ui.settings.classic_layout = true;
    app.ui.view = crate::state::ViewMode::PhotoGrid;
    let mut h = Headless::new(app, [1600.0, 1500.0], 1.0);
    h.settle(T);
    let first = h.app.session.visible_cloned().first().copied().expect("demo photos");
    ask(&mut h, "engine.execute", json!({"command": "library.select", "params": {"ids": [first.0]}}));
    h
}

fn ask(h: &mut Headless, method: &str, params: Value) -> Value {
    let r = h.request(method, params, T);
    assert_eq!(r["ok"], true, "{method}: {r}");
    h.step();
    h.step();
    r
}

fn edit(h: &mut Headless, id: &str, text: &str) {
    ask(h, "ui.clickWidget", json!({"id": id}));
    ask(h, "ui.key", json!({"key": "A", "cmd": true, "ctrl": true}));
    ask(h, "ui.text", json!({"text": text}));
    ask(h, "ui.key", json!({"key": "Enter"}));
}

fn open(h: &mut Headless) {
    ask(h, "engine.execute", json!({"command": "dialog.export", "params": {}}));
    h.settle(T);
}

/// Scroll the dialog's sections down to Image Sizing (below the fold in Lightroom's layout too).
fn scroll_to_sizing(h: &mut Headless) {
    ask(h, "ui.hoverWidget", json!({"id": "field:exportNaming"}));
    ask(h, "ui.scroll", json!({"dy": -2000.0}));
    h.settle(T);
}

/// The dialog's Image Sizing: (full size, resize, ppi).
fn sizing(h: &Headless) -> (bool, Resize, u16) {
    let Some(Dialog::Export { full_size, resize, opts, .. }) = &h.app.ui.dialog else { panic!("no Export dialog") };
    (*full_size, *resize, opts.ppi)
}

/// Wait for the running export; the files it wrote (taken).
fn finish(h: &mut Headless, writes: &Writes) -> Vec<(String, Vec<u8>)> {
    assert!(h.step_until(T, |h| h.app.export.is_none()), "the export finishes");
    let out = std::mem::take(&mut *writes.lock().unwrap());
    assert!(!out.is_empty(), "the export wrote a file: {:?}", h.app.last_export_result);
    out
}

/// A JPEG's pixel size and its JFIF density (unit, x, y).
fn jpeg_facts(b: &[u8]) -> ((usize, usize), (u8, u16, u16)) {
    assert!(b.starts_with(&[0xFF, 0xD8]), "a JPEG");
    let (mut i, mut size, mut density) = (2, None, None);
    while i + 4 <= b.len() && size.is_none() {
        let (marker, len) = (b[i + 1], u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize);
        let seg = &b[i + 4..i + 2 + len];
        if marker == 0xE0 && seg.starts_with(b"JFIF\0") {
            density = Some((seg[7], u16::from_be_bytes([seg[8], seg[9]]), u16::from_be_bytes([seg[10], seg[11]])));
        }
        if matches!(marker, 0xC0..=0xC2) {
            size = Some((u16::from_be_bytes([seg[3], seg[4]]) as usize, u16::from_be_bytes([seg[1], seg[2]]) as usize));
        }
        i += 2 + len;
    }
    (size.expect("a frame header"), density.expect("a JFIF density"))
}

/// The written image's long edge and ppi.
fn written(files: &[(String, Vec<u8>)]) -> (usize, u16) {
    let (_, bytes) = files.iter().find(|(p, _)| p.ends_with(".jpg")).expect("a JPEG was written");
    let ((w, h), (unit, x, y)) = jpeg_facts(bytes);
    assert_eq!(unit, 1, "JFIF density in dots per inch");
    assert_eq!(x, y);
    (w.max(h), x)
}

/// Scenario: in the Classic Export dialog, set the long edge and the resolution by typing, export; the file has that
/// size and ppi. Reopen the dialog: the same settings. Export with Previous: the same file size and ppi. A new app on
/// the same library (a restart) opens the dialog with them, and Export with Previous there repeats them too.
#[test]
fn classic_export_sizing_keeps_across_reopen_previous_and_restart() {
    let lib = Library::new("restart");
    let writes: Writes = Arc::default();
    let mut h = classic(&lib.0, &writes);
    open(&mut h);
    scroll_to_sizing(&mut h);
    let (full, ..) = sizing(&h);
    if full {
        ask(&mut h, "ui.clickWidget", json!({"id": "check:exportFullSize"}));
    }
    edit(&mut h, "sliderValue:export.sizePx", "1000");
    edit(&mut h, "sliderValue:export.ppi", "300");
    let (full, resize, ppi) = sizing(&h);
    assert!(!full);
    assert_eq!((resize.mode, resize.value, ppi), (ResizeMode::LongEdge, 1000.0, 300), "the typed values are in the dialog");
    if let Some(Dialog::Export { opts, dir, .. }) = &mut h.app.ui.dialog {
        opts.format = ExportFormat::Jpeg;
        *dir = export_folder(&lib);
    }
    h.settle(T);
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogOk"}));
    assert!(h.app.ui.dialog.is_none(), "Export started");
    assert_eq!(written(&finish(&mut h, &writes)), (1000, 300), "the file has the size and resolution chosen");

    open(&mut h);
    let (full, resize, ppi) = sizing(&h);
    assert_eq!((full, resize.mode, resize.value, ppi), (false, ResizeMode::LongEdge, 1000.0, 300), "the dialog reopens with them");
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogCancel"}));

    ask(&mut h, "engine.execute", json!({"command": "app.exportPrevious", "params": {}}));
    assert_eq!(written(&finish(&mut h, &writes)), (1000, 300), "Export with Previous repeats them");

    drop(h);
    let mut h = classic(&lib.0, &writes);
    open(&mut h);
    let (full, resize, ppi) = sizing(&h);
    assert_eq!((full, resize.mode, resize.value, ppi), (false, ResizeMode::LongEdge, 1000.0, 300), "after a restart too");
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogCancel"}));
    ask(&mut h, "engine.execute", json!({"command": "app.exportPrevious", "params": {}}));
    assert_eq!(written(&finish(&mut h, &writes)), (1000, 300), "Export with Previous after a restart");
}

/// Scenario: a user preset added in the Classic Export dialog keeps every Image Sizing field (the mode, both
/// dimensions, Don't Enlarge, the resolution); another preset changes them, and choosing the user preset brings all
/// of them back, after a restart too, and exports with them.
#[test]
fn classic_export_user_preset_restores_every_sizing_field() {
    let lib = Library::new("preset");
    let writes: Writes = Arc::default();
    let mut h = classic(&lib.0, &writes);
    open(&mut h);
    let want = Resize { mode: ResizeMode::WidthHeight, value: 900.0, height: 700, dont_enlarge: false };
    if let Some(Dialog::Export { full_size, resize, opts, dir, .. }) = &mut h.app.ui.dialog {
        *full_size = false;
        *resize = want;
        opts.ppi = 150;
        opts.format = ExportFormat::Jpeg;
        *dir = export_folder(&lib);
    }
    h.settle(T);
    edit(&mut h, "field:exportPresetName", "Proof Sheet");
    ask(&mut h, "ui.clickWidget", json!({"id": "button:exportSavePreset"}));
    assert!(h.app.session.export_presets.iter().any(|p| p.name == "Proof Sheet"), "the preset was added");
    ask(&mut h, "ui.clickWidget", json!({"id": "exportPreset:JPEG (Large)"}));
    assert!(sizing(&h).0, "another preset changed the sizing");
    ask(&mut h, "ui.clickWidget", json!({"id": "exportPreset:Proof Sheet"}));
    assert_eq!(sizing(&h), (false, want, 150), "the user preset brings every sizing field back");
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogCancel"}));

    drop(h);
    let mut h = classic(&lib.0, &writes);
    open(&mut h);
    ask(&mut h, "ui.clickWidget", json!({"id": "exportPreset:Proof Sheet"}));
    assert_eq!(sizing(&h), (false, want, 150), "after a restart too");
    if let Some(Dialog::Export { dir, .. }) = &mut h.app.ui.dialog {
        *dir = export_folder(&lib);
    }
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogOk"}));
    let files = finish(&mut h, &writes);
    let (_, bytes) = files.iter().find(|(p, _)| p.ends_with(".jpg")).expect("a JPEG");
    let ((w, hh), (_, ppi, _)) = jpeg_facts(bytes);
    assert!(w <= 900 && hh <= 700 && (w == 900 || hh == 700), "fits inside 900 x 700 touching one side: {w} x {hh}");
    assert_eq!(ppi, 150);
}

/// Scenario: Resize to Fit set to 1080 × 1350 (Width & Height, Don't Enlarge off), then one export at full size.
/// As in Lightroom Classic, the values are not forgotten: reopened (also after a restart) the dialog is at full size
/// and turning full size off brings them back; a preset saved at full size keeps them too, and the file is full size.
#[test]
fn classic_full_size_keeps_the_resize_to_fit_values() {
    let lib = Library::new("fullsize");
    let writes: Writes = Arc::default();
    let mut h = classic(&lib.0, &writes);
    open(&mut h);
    let fit = Resize { mode: ResizeMode::WidthHeight, value: 1080.0, height: 1350, dont_enlarge: false };
    if let Some(Dialog::Export { full_size, resize, opts, dir, .. }) = &mut h.app.ui.dialog {
        *full_size = false;
        *resize = fit;
        opts.ppi = 300;
        opts.format = ExportFormat::Jpeg;
        *dir = export_folder(&lib);
    }
    h.settle(T);
    scroll_to_sizing(&mut h);
    ask(&mut h, "ui.clickWidget", json!({"id": "check:exportFullSize"}));
    assert!(sizing(&h).0, "full size");
    edit(&mut h, "field:exportPresetName", "Masters");
    ask(&mut h, "ui.clickWidget", json!({"id": "button:exportSavePreset"}));
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogOk"}));
    let files = finish(&mut h, &writes);
    let full = h.app.session.catalog.photo(h.app.session.selected()[0]).map(|p| lightcraft_engine::export::output_size(p, &Default::default()));
    let (_, bytes) = files.iter().find(|(p, _)| p.ends_with(".jpg")).expect("a JPEG");
    assert_eq!(Some(jpeg_facts(bytes).0), full, "the export itself is full size");

    for restart in [false, true] {
        if restart {
            drop(h);
            h = classic(&lib.0, &writes);
        }
        open(&mut h);
        assert_eq!(sizing(&h), (true, fit, 300), "reopened at full size, the Resize to Fit values kept (restart: {restart})");
        ask(&mut h, "ui.clickWidget", json!({"id": "exportPreset:JPEG (Small)"}));
        ask(&mut h, "ui.clickWidget", json!({"id": "exportPreset:Masters"}));
        assert_eq!(sizing(&h), (true, fit, 300), "the preset saved at full size keeps them too (restart: {restart})");
        ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogCancel"}));
    }
}

/// Scenario: a size and a resolution typed without Enter, then Export clicked at once: the file has them, and the
/// dialog reopens with them.
#[test]
fn classic_typed_sizing_without_enter_reaches_the_file_and_the_next_export() {
    let lib = Library::new("noenter");
    let writes: Writes = Arc::default();
    let mut h = classic(&lib.0, &writes);
    open(&mut h);
    scroll_to_sizing(&mut h);
    if let Some(Dialog::Export { opts, dir, full_size, .. }) = &mut h.app.ui.dialog {
        opts.format = ExportFormat::Jpeg;
        *full_size = false;
        *dir = export_folder(&lib);
    }
    h.settle(T);
    ask(&mut h, "ui.clickWidget", json!({"id": "sliderValue:export.sizePx"}));
    ask(&mut h, "ui.key", json!({"key": "A", "cmd": true, "ctrl": true}));
    ask(&mut h, "ui.text", json!({"text": "1000"}));
    ask(&mut h, "ui.clickWidget", json!({"id": "sliderValue:export.ppi"}));
    ask(&mut h, "ui.key", json!({"key": "A", "cmd": true, "ctrl": true}));
    ask(&mut h, "ui.text", json!({"text": "300"}));
    ask(&mut h, "ui.clickWidget", json!({"id": "button:dialogOk"}));
    assert_eq!(written(&finish(&mut h, &writes)), (1000, 300), "the typed values reach the file");
    open(&mut h);
    let (full, resize, ppi) = sizing(&h);
    assert_eq!((full, resize.value, ppi), (false, 1000.0, 300), "and the next export");
}

/// Settings saved before `fitSize` existed open the dialog as they did: a sized last export or preset at its size, a
/// full-size one at the default Resize to Fit values; a sized one never takes a `fitSize` over its own size.
#[test]
fn settings_saved_without_fit_size_open_as_before() {
    use lightcraft_engine::export::ExportOptions;
    let shown = |p: Value| super::dialog_resize(&p, &ExportOptions::from_json(&ExportOptions::known_keys_only(&p)));
    assert_eq!(shown(json!({"format": "jpeg", "longEdge": 0, "ppi": 240})), Resize::default());
    assert_eq!(shown(json!({})), Resize::default());
    let sized = Resize { mode: ResizeMode::Width, value: 1600.0, height: 0, dont_enlarge: false };
    let p = json!({"resize": sized, "dontEnlarge": false});
    assert_eq!(shown(p.clone()), sized);
    let mut both = p;
    both["fitSize"] = json!(Resize { mode: ResizeMode::Percent, value: 50.0, height: 0, dont_enlarge: true });
    assert_eq!(shown(both), sized, "the export's own size wins");
}
