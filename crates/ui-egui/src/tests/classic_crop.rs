//! LightCraft Classic: Lightroom Classic's Crop & Straighten panel (`crate::classic::shell::crop_panel`): its rows in
//! Lightroom's order, the ratio chips and padlock, the level, turns and flips, Constrain to Image, Tool Overlay and the
//! guide picker (Aspect Ratios included, and O stepping through Lightroom's seven), the size readout, Reset | Close, the
//! Crop Frame tool, and the Transform panel that takes upstream's Geometry section.

use std::time::Duration;

use serde_json::json;

use crate::classic::shell::{crop_frame_armed, crop_guides};
use crate::headless::Headless;
use crate::state::{CropOverlay, RightPanel};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn rect(h: &Headless, id: &str) -> Option<egui::Rect> {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r)
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(SETTLE);
}

fn run(h: &mut Headless, c: &str, p: serde_json::Value) -> serde_json::Value {
    let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
    assert_eq!(r["ok"], true, "{c}: {r}");
    h.settle(SETTLE);
    r
}

/// One 64 × 48 photo in Classic Develop with the Crop tool open.
fn classic_crop(name: &str) -> Headless {
    let library = crate::tests_fixtures::SyntheticLibrary::new(name);
    let app = library.app();
    let mut h = Headless::new(app, [1512.0, 982.0], 1.0);
    for (c, p) in [
        ("view.theme", json!({"theme": "classic"})),
        ("view.classicLayout", json!({"on": true})),
        ("view.detail", json!({"develop": true})),
        ("panel.crop", json!({})),
    ] {
        let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
        assert_eq!(r["ok"], true, "{c}: {r}");
    }
    assert!(h.settle(SETTLE));
    assert_eq!(h.app.ui.right, RightPanel::Crop);
    h
}

fn develop(h: &Headless) -> std::sync::Arc<lightcraft_develop::DevelopSettings> {
    let id = h.app.session.active().expect("a photo");
    h.app.session.develop_of(id).expect("its settings")
}

#[test]
fn classic_crop_panel_has_lightrooms_rows_in_order_and_no_geometry() {
    let h = classic_crop("classic-crop-rows");
    let order = [
        "cropToolName",
        "dropdown:cropAspect",
        "button:cropChip:1x1",
        "button:straightenAuto",
        "button:straightenTool",
        "cropHint",
        "button:cropRotateLeft",
        "check:cropConstrain",
        "dropdown:cropGuides",
        "dropdown:cropOverlay",
        "cropSize",
        "button:cropClose",
    ];
    let mut last = f32::MIN;
    for id in order {
        let r = rect(&h, id).unwrap_or_else(|| panic!("{id} drawn"));
        assert!(r.center().y > last, "{id} below the row before it: {r:?}");
        last = r.center().y;
    }
    for id in ["button:cropFrameTool", "button:cropLock", "button:cropChip:original", "button:cropChip:custom", "button:cropSwapAspect", "button:cropRotateRight", "button:cropFlipH", "button:cropFlipV", "button:cropReset"] {
        assert!(rect(&h, id).is_some(), "{id} drawn");
    }
    // Lightroom's order inside the rows: the padlock right of the ratio popup, Reset left of Close, the level left of the slider
    assert!(rect(&h, "button:cropLock").unwrap().left() > rect(&h, "dropdown:cropAspect").unwrap().right());
    assert!(rect(&h, "button:cropReset").unwrap().right() < rect(&h, "button:cropClose").unwrap().left());
    // upstream's panel is not drawn: no Geometry dropdown, no Style segments; the Transform panel holds Geometry
    assert!(rect(&h, "dropdown:upright").is_none() && rect(&h, "button:cropStyle-lightroom").is_none());
    assert!(rect(&h, "section:classic.transform").is_some(), "Lightroom's Transform panel");
    assert!(rect(&h, "button:upright:auto").is_some(), "Upright modes as buttons");
}

#[test]
fn classic_crop_chips_padlock_and_swap_set_the_ratio() {
    let mut h = classic_crop("classic-crop-chips");
    click(&mut h, "button:cropChip:1x1");
    let d = develop(&h);
    let (w, h1) = d.crop.aspect.expect("locked to 1:1");
    assert_eq!(w, h1, "1:1");
    // the size readout: 48 × 48 of a 64 × 48 photo, three quarters of it
    let id = h.app.session.active().unwrap();
    assert_eq!(crate::classic::shell::crop_size(&h.app, id), Some((48, 48, 75)));
    click(&mut h, "button:cropChip:4x5");
    let (w, h1) = develop(&h).crop.aspect.expect("locked to 4:5");
    assert!(((w as f64 / h1 as f64) - 5.0 / 4.0).abs() < 0.01, "4:5 taken landscape, like the crop: {w}x{h1}");
    click(&mut h, "button:cropSwapAspect");
    let (w2, h2) = develop(&h).crop.aspect.unwrap();
    assert_eq!((w2, h2), (h1, w), "X swaps width and height");
    click(&mut h, "button:cropLock");
    assert!(develop(&h).crop.aspect.is_none(), "the padlock unlocks");
    click(&mut h, "button:cropLock");
    assert!(develop(&h).crop.aspect.is_some(), "and locks again");
    // the aspect popup lists the presets
    click(&mut h, "dropdown:cropAspect");
    click(&mut h, "button:cropAspect-16x9");
    let (w, h1) = develop(&h).crop.aspect.unwrap();
    assert!(((w.max(h1) as f64 / w.min(h1) as f64) - 16.0 / 9.0).abs() < 0.01);
}

#[test]
fn classic_crop_turns_flips_constrain_reset_and_close() {
    let mut h = classic_crop("classic-crop-keys");
    click(&mut h, "button:cropFlipH");
    assert!(develop(&h).crop.flip_h, "flipped across");
    click(&mut h, "button:cropFlipV");
    assert!(develop(&h).crop.flip_v, "flipped up and down");
    let before = develop(&h).orientation;
    click(&mut h, "button:cropRotateRight");
    assert_ne!(develop(&h).orientation, before, "turned 90°");
    click(&mut h, "button:cropRotateLeft");
    assert_eq!(develop(&h).orientation, before, "and back");
    click(&mut h, "check:cropConstrain");
    assert!(develop(&h).geometry.constrain_crop, "Constrain to Image");
    // the hint stays until the first straighten
    assert!(!h.app.ui.settings.classic_crop.hint_seen);
    run(&mut h, "crop.straighten", json!({"angle": 2.5}));
    assert!(h.app.ui.settings.classic_crop.hint_seen && rect(&h, "cropHint").is_none(), "straightened once: no more hint");
    click(&mut h, "button:cropChip:1x1");
    click(&mut h, "button:cropReset");
    let d = develop(&h);
    assert!(d.crop.geometry.angle == 0.0 && d.crop.aspect.is_none(), "Reset puts the crop and the angle back: {:?}", d.crop);
    click(&mut h, "button:straightenTool");
    assert_eq!(h.app.ui.tool, "straighten", "the level arms the Straighten tool");
    click(&mut h, "button:straightenTool");
    assert!(h.app.ui.tool.is_empty(), "and puts it back");
    click(&mut h, "button:cropClose");
    assert_eq!(h.app.ui.right, RightPanel::Edit, "Close leaves the tool for the Edit panels");
}

#[test]
fn classic_crop_tool_overlay_and_guides() {
    let mut h = classic_crop("classic-crop-guides");
    assert_eq!(h.app.ui.settings.classic_crop.guides, "always", "Lightroom's default");
    assert!(!crop_guides(&h.app, 3.0, 2.0).is_empty(), "guides on the crop");
    click(&mut h, "dropdown:cropGuides");
    click(&mut h, "cropGuides:never");
    assert_eq!(h.app.ui.settings.classic_crop.guides, "never");
    assert!(crop_guides(&h.app, 3.0, 2.0).is_empty(), "Never: no guides");
    click(&mut h, "dropdown:cropGuides");
    click(&mut h, "cropGuides:auto");
    assert!(crop_guides(&h.app, 3.0, 2.0).is_empty(), "Auto: none until the crop is dragged");
    click(&mut h, "dropdown:cropGuides");
    click(&mut h, "cropGuides:always");
    // the picker: Aspect Ratios is one of Lightroom's guides
    click(&mut h, "dropdown:cropOverlay");
    for k in ["grid", "thirds", "diagonal", "triangle", "golden", "spiral", "aspects"] {
        assert!(rect(&h, &format!("cropOverlay:{k}")).is_some(), "{k} listed");
    }
    click(&mut h, "cropOverlay:aspects");
    assert!(h.app.ui.settings.classic_crop.aspects);
    assert_eq!(crop_guides(&h.app, 3.0, 2.0), crate::classic::shell::aspect_paths(3.0, 2.0));
    // O steps on in Lightroom's order: Aspect Ratios → Grid → Thirds
    run(&mut h, "view.cropOverlay", json!({}));
    assert!(!h.app.ui.settings.classic_crop.aspects && h.app.ui.crop_overlay == CropOverlay::Grid);
    run(&mut h, "view.cropOverlay", json!({}));
    assert_eq!(h.app.ui.crop_overlay, CropOverlay::Thirds);
}

#[test]
fn classic_crop_frame_tool_goes_out_and_back() {
    let mut h = classic_crop("classic-crop-frame");
    assert!(!crop_frame_armed(&h.view.ctx));
    click(&mut h, "button:cropFrameTool");
    assert!(crop_frame_armed(&h.view.ctx), "out of its well");
    click(&mut h, "button:cropFrameTool");
    assert!(!crop_frame_armed(&h.view.ctx), "back");
    click(&mut h, "button:cropFrameTool");
    click(&mut h, "button:cropClose");
    assert!(!crop_frame_armed(&h.view.ctx), "closing the tool puts it back");
}

#[test]
fn classic_crop_keys_still_work_with_the_new_panel() {
    let mut h = classic_crop("classic-crop-esc");
    // A locks and unlocks the ratio, X swaps it, as before
    click(&mut h, "button:cropChip:2x3");
    let before = develop(&h).crop.aspect.expect("2:3");
    let r = h.request("ui.key", json!({"key": "X"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let (w, h1) = develop(&h).crop.aspect.unwrap();
    assert_eq!((w, h1), (before.1, before.0), "X swaps");
    // O steps the guide in Lightroom's order (Thirds → Diagonal)
    let r = h.request("ui.key", json!({"key": "O"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert_eq!(h.app.ui.crop_overlay, CropOverlay::Diagonal);
    // Esc puts back the crop the tool found and leaves the tool (batch 1)
    let r = h.request("ui.key", json!({"key": "Escape"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(develop(&h).crop.aspect.is_none(), "Esc cancels the crop: {:?}", develop(&h).crop);
    assert_ne!(h.app.ui.right, RightPanel::Crop, "and leaves the tool");
}

#[test]
fn crop_panel_outside_classic_is_upstreams() {
    let library = crate::tests_fixtures::SyntheticLibrary::new("classic-crop-upstream");
    let mut h = Headless::new(library.app(), [1512.0, 982.0], 1.0);
    let r = h.request("engine.execute", json!({"command": "panel.crop", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE));
    assert!(rect(&h, "cropToolName").is_none(), "no Classic rows");
    assert!(rect(&h, "dropdown:cropAspect").is_some(), "upstream's aspect button");
    // upstream's O cycle, None included
    h.app.ui.crop_overlay = CropOverlay::Spiral;
    let r = h.request("engine.execute", json!({"command": "view.cropOverlay", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(h.app.ui.crop_overlay, CropOverlay::None);
    assert_eq!(crop_guides(&h.app, 3.0, 2.0), crate::panels::crop_overlay::paths(CropOverlay::None, 0, 3.0, 2.0));
}
