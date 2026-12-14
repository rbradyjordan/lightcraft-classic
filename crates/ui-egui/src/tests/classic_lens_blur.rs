//! LightCraft Classic: Lens Blur's Brush Refinement end to end in the Classic shell. The group opens, Focus / Blur
//! arm a brush, a drag on the photo records a stroke (through the same loupe code the window runs), the photo
//! renders again with the stroke (a Focus stroke keeps what it covers sharp, a Blur stroke blurs what it covers),
//! Auto Mask is carried on the stroke, the brush's Size / Feather / Flow / Amount sliders are there, and Reset
//! clears both brushes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);
const W: usize = 240;
const H: usize = 160;

/// A scratch folder that goes away with the test.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Fine vertical stripes all over (detail a blur takes away), as a PNG.
fn write_stripes(path: &Path) {
    let data: Vec<[u8; 4]> = (0..H).flat_map(|_| (0..W).map(|x| if x % 4 < 2 { [210, 210, 210, 255] } else { [50, 50, 50, 255] })).collect();
    let png = lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: W, height: H, data }),
        &Default::default(),
    )
    .expect("png");
    std::fs::write(path, png).expect("write the photo");
}

fn on_disk(tag: &str) -> (Scratch, lightcraft_engine::Session) {
    let dir = std::env::temp_dir().join(format!("lc-classic-lensblur-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("originals")).expect("scratch folder");
    let photo = dir.join("originals").join("stripes.png");
    write_stripes(&photo);
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir.join("library"), false).expect("open the library");
    s.execute("library.import", &json!({"paths": [photo.to_string_lossy()]})).expect("import");
    let id = s.catalog.photos().next().expect("a photo").id;
    s.execute("library.select", &json!({"ids": [id.0]})).expect("select");
    (Scratch(dir), s)
}

fn run(h: &mut Headless, c: &str, p: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
    assert_eq!(r["ok"], true, "{c}: {r}");
    h.settle(SETTLE);
    r
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(SETTLE);
}

fn pointer(h: &mut Headless, events: Value, alt: bool) {
    let r = h.request("ui.pointer", json!({"events": events, "alt": alt}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

/// A drag across the photo from `(x0, y)` to `(x1, y)`, in steps (normalized image coordinates).
fn drag(h: &mut Headless, x0: f64, x1: f64, y: f64) {
    let mut ev = vec![json!({"kind": "down", "x": x0, "y": y})];
    for i in 1..=6 {
        ev.push(json!({"kind": "drag", "x": x0 + (x1 - x0) * i as f64 / 6.0, "y": y}));
    }
    ev.push(json!({"kind": "up", "x": x1, "y": y}));
    // (one event a frame, as a real drag arrives)
    for e in ev {
        pointer(h, json!([e]), false);
    }
}

fn develop(h: &Headless) -> std::sync::Arc<lightcraft_develop::DevelopSettings> {
    let id = h.app.session.active().expect("a photo");
    h.app.session.develop_of(id).expect("its settings")
}

/// The active photo rendered whole at the test photo's size.
fn render(h: &mut Headless) -> lightcraft_raster::Rgba8 {
    let id = h.app.session.active().expect("a photo");
    h.app.session.render_now(id, W, H).expect("render").image
}

/// Stripe contrast (0..255) over the 9 × 9 pixels around the normalized point `(x, y)`: how much detail the blur left.
fn detail(img: &lightcraft_raster::Rgba8, x: f64, y: f64) -> f32 {
    let (cx, cy) = ((x * img.width as f64) as usize, (y * img.height as f64) as usize);
    let mut sum = 0.0;
    let mut n = 0.0;
    for yy in cy.saturating_sub(4)..(cy + 5).min(img.height) {
        let row: Vec<f32> = (cx.saturating_sub(4)..(cx + 5).min(img.width)).map(|xx| img.get(xx, yy)[1] as f32).collect();
        let hi = row.iter().cloned().fold(f32::MIN, f32::max);
        let lo = row.iter().cloned().fold(f32::MAX, f32::min);
        sum += hi - lo;
        n += 1.0;
    }
    sum / n
}

/// The striped photo in Classic Develop with Lens Blur on (a fixed round focus in the middle) and its panel open.
fn classic_lens_blur(tag: &str, depth: bool) -> (Scratch, Headless) {
    let (dir, session) = on_disk(tag);
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1512.0, 1300.0], 1.0);
    run(&mut h, "view.theme", json!({"theme": "classic"}));
    run(&mut h, "view.classicLayout", json!({"on": true}));
    run(&mut h, "view.detail", json!({"develop": true}));
    // only Lens Blur open in the right column, so the whole panel is on screen
    for k in ["basic", "toneCurve", "hsl", "grading", "detail", "lens", "transform", "effects", "calibration", "histogram"] {
        let key = format!("classic.{k}");
        if !h.app.ui.section_folded(&key) {
            h.app.ui.folded_sections.push(key);
        }
    }
    h.app.ui.folded_sections.retain(|k| k != "classic.lensblur");
    let mut lens = json!({"enabled": true, "amount": 100.0, "shape": "round"});
    if depth {
        // a depth map: the left half near, the right half far; the focus on the near half
        let side = 64;
        let map: Vec<f32> = (0..side * side).map(|i| if i % side < side / 2 { 0.9 } else { 0.1 }).collect();
        lens = json!({"enabled": true, "amount": 100.0, "depth": lightcraft_develop::SegMask::from_depth(side, &map), "subject_range": [0.0, 45.0]});
    }
    run(&mut h, "develop.merge", json!({"settings": {"lens_blur": lens}}));
    h.settle(SETTLE);
    assert!(has(&h, "classicLensBlur:brushRefinement"), "the Brush Refinement group is drawn");
    (dir, h)
}

/// Brush Refinement in the Classic shell: open the group, paint a Focus stroke where the photo is blurred and a
/// Blur stroke where it is sharp, through the loupe as the window does; the strokes are recorded and the render
/// changes where they were painted (and nowhere far from them); Auto Mask rides on the stroke; Reset clears both.
#[test]
fn classic_brush_refinement_paints_focus_and_blur_and_the_render_follows() {
    let (_dir, mut h) = classic_lens_blur("paint", false);
    let before = render(&mut h);
    // the fixed round focus: the middle sharp, the left edge blurred
    let (mid0, left0, right0) = (detail(&before, 0.5, 0.5), detail(&before, 0.1, 0.5), detail(&before, 0.9, 0.5));
    assert!(mid0 > 100.0 && left0 < 40.0 && right0 < 40.0, "before: middle {mid0}, left {left0}, right {right0}");

    click(&mut h, "classicLensBlur:brushRefinement");
    // Lightroom Classic's rows: Focus / Blur, Reset, Auto Mask, and the brush's sliders
    for id in ["button:lensBlurFocus", "button:lensBlurBlur", "button:lensBlurBrushReset", "slider:ui.brushSize", "slider:ui.brushFeather", "slider:ui.brushFlow", "slider:ui.lensBlurBrushAmount"] {
        assert!(has(&h, id), "{id} is shown: {:?}", h.app.widgets.iter().map(|(w, _)| w.as_str()).filter(|w| w.contains("ensBlur") || w.contains("brush")).collect::<Vec<_>>());
    }
    assert!(has(&h, "check:lensBlurAutoMask"), "Auto Mask is a registered control");

    // Focus on the blurred left edge
    click(&mut h, "button:lensBlurFocus");
    assert_eq!(h.app.ui.tool, "lensBlurFocus");
    assert!(has(&h, "button:lensBlurFocus"), "the group stays open while its brush is in use");
    h.app.ui.brush_size = 0.08;
    h.app.ui.brush_flow = 100.0;
    h.app.ui.brush_feather = 20.0;
    drag(&mut h, 0.06, 0.16, 0.5);
    let b = develop(&h).lens_blur.clone();
    assert_eq!(b.focus_strokes.len(), 1, "one Focus stroke recorded: {:?}", b.focus_strokes);
    assert!(b.blur_strokes.is_empty());
    assert!(b.focus_strokes[0].points.len() >= 2, "the drag's points: {:?}", b.focus_strokes[0].points);
    assert!((b.focus_strokes[0].size - 0.08).abs() < 1e-6 && b.focus_strokes[0].flow == 100.0 && b.focus_strokes[0].feather == 20.0);
    // Visualize Depth's picture of the refinement covers the stroke and nothing far from it
    let (cover, none) = lightcraft_pipeline::lens_blur::brush_coverage(&develop(&h), W, H);
    let cover = cover.expect("the Focus brush's coverage");
    assert!(none.is_none(), "no Blur strokes yet");
    assert!(cover.data[(H / 2) * W + W / 10] > 0.5, "the stroke is covered: {}", cover.data[(H / 2) * W + W / 10]);
    assert!(cover.data[(H / 2) * W + W * 9 / 10] < 0.01, "far from it, nothing");
    let focused = render(&mut h);
    let left1 = detail(&focused, 0.1, 0.5);
    assert!(left1 > left0 + 60.0, "the Focus stroke sharpens the left edge: {left0} → {left1}");
    assert!((detail(&focused, 0.9, 0.5) - right0).abs() < 8.0, "the right edge is untouched");

    // Blur on the sharp middle
    click(&mut h, "button:lensBlurBlur");
    assert_eq!(h.app.ui.tool, "lensBlurBlur");
    drag(&mut h, 0.45, 0.55, 0.5);
    let b = develop(&h).lens_blur.clone();
    assert_eq!(b.blur_strokes.len(), 1, "one Blur stroke recorded");
    let blurred = render(&mut h);
    let mid2 = detail(&blurred, 0.5, 0.5);
    assert!(mid2 < mid0 - 60.0, "the Blur stroke blurs the middle: {mid0} → {mid2}");
    assert!(detail(&blurred, 0.1, 0.5) > left0 + 60.0, "the Focus stroke still holds");

    // Auto Mask rides on the next stroke
    click(&mut h, "check:lensBlurAutoMask");
    assert!(h.app.ui.brush_auto_mask, "Auto Mask ticked");
    drag(&mut h, 0.3, 0.32, 0.2);
    let b = develop(&h).lens_blur.clone();
    assert_eq!(b.blur_strokes.len(), 2);
    assert!(b.blur_strokes[1].auto_mask && !b.blur_strokes[0].auto_mask, "Auto Mask is the stroke's");
    click(&mut h, "check:lensBlurAutoMask");
    assert!(!h.app.ui.brush_auto_mask);

    // Reset: both brushes gone, the render as before
    click(&mut h, "button:lensBlurBrushReset");
    let b = develop(&h).lens_blur.clone();
    assert!(b.focus_strokes.is_empty() && b.blur_strokes.is_empty(), "Reset clears both brushes");
    let reset = render(&mut h);
    assert!((detail(&reset, 0.5, 0.5) - mid0).abs() < 8.0 && (detail(&reset, 0.1, 0.5) - left0).abs() < 8.0);
}

/// With a depth map (Classic's own blur by depth), the Focus and Blur brushes change the blur where they paint.
#[test]
fn classic_brush_refinement_refines_the_depth_blur() {
    let (_dir, mut h) = classic_lens_blur("depth", true);
    let before = render(&mut h);
    let (near0, far0) = (detail(&before, 0.25, 0.5), detail(&before, 0.8, 0.5));
    assert!(near0 > 100.0 && far0 < 40.0, "by depth: near {near0} sharp, far {far0} blurred");
    click(&mut h, "classicLensBlur:brushRefinement");
    h.app.ui.brush_size = 0.08;
    h.app.ui.brush_flow = 100.0;
    h.app.ui.brush_feather = 20.0;
    click(&mut h, "button:lensBlurFocus");
    drag(&mut h, 0.75, 0.85, 0.5);
    click(&mut h, "button:lensBlurBlur");
    drag(&mut h, 0.2, 0.3, 0.5);
    let b = develop(&h).lens_blur.clone();
    assert_eq!((b.focus_strokes.len(), b.blur_strokes.len()), (1, 1));
    let after = render(&mut h);
    let (near1, far1) = (detail(&after, 0.25, 0.5), detail(&after, 0.8, 0.5));
    assert!(far1 > far0 + 60.0, "the Focus brush sharpens the far side: {far0} → {far1}");
    assert!(near1 < near0 - 60.0, "the Blur brush blurs the near side: {near0} → {near1}");
}


/// Lightroom Classic shows the panels under an open tool drawer, but the loupe gives the pointer to that tool: picking
/// Focus with the Masking drawer open closes the drawer, so the stroke reaches Lens Blur (and makes no mask); a Lens
/// Blur brush still armed when a drawer opens is put down.
#[test]
fn classic_lens_blur_brush_closes_an_open_tool_drawer() {
    use crate::state::RightPanel;
    let (_dir, mut h) = classic_lens_blur("drawer", false);
    for (panel, right) in [("panel.masking", RightPanel::Masking), ("panel.remove", RightPanel::Remove), ("panel.crop", RightPanel::Crop)] {
        run(&mut h, panel, json!({}));
        assert_eq!(h.app.ui.right, right, "{panel}");
        if !has(&h, "button:lensBlurFocus") {
            click(&mut h, "classicLensBlur:brushRefinement");
        }
        click(&mut h, "button:lensBlurFocus");
        assert_eq!(h.app.ui.right, RightPanel::Edit, "{panel}: picking the brush closes the drawer");
        assert_eq!(h.app.ui.tool, "lensBlurFocus", "{panel}: and the brush stays picked");
        let (masks, spots, strokes) = (develop(&h).masks.len(), develop(&h).spots.len(), develop(&h).lens_blur.focus_strokes.len());
        drag(&mut h, 0.2, 0.3, 0.3);
        let d = develop(&h);
        assert_eq!(d.lens_blur.focus_strokes.len(), strokes + 1, "{panel}: the stroke is Lens Blur's");
        assert_eq!((d.masks.len(), d.spots.len()), (masks, spots), "{panel}: no mask or spot made");
        // a drawer opened over the armed brush puts it down
        run(&mut h, "panel.masking", json!({}));
        assert_eq!(h.app.ui.right, RightPanel::Masking);
        assert!(!h.app.ui.tool.starts_with("lensBlur"), "{panel}: the brush is put down under Masking: {:?}", h.app.ui.tool);
        run(&mut h, "panel.edit", json!({}));
    }
}

/// The wheel over the photo resizes the Lens Blur brush (as it does Masking's), instead of zooming the photo.
#[test]
fn classic_wheel_resizes_the_lens_blur_brush() {
    let (_dir, mut h) = classic_lens_blur("wheel", false);
    click(&mut h, "classicLensBlur:brushRefinement");
    click(&mut h, "button:lensBlurFocus");
    let (size, zoom) = (h.app.ui.brush_size, h.app.ui.zoom);
    pointer(&mut h, json!([{"kind": "move", "x": 0.5, "y": 0.5}]), false);
    let r = h.request("ui.scroll", json!({"dy": -2.0, "unit": "line", "source": "wheel"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(h.app.ui.brush_size > size * 1.1, "the brush grows: {size} → {}", h.app.ui.brush_size);
    assert_eq!(h.app.ui.zoom, zoom, "the photo is not zoomed");
}
