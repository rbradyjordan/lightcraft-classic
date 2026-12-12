//! Lightroom Classic's Copy Settings window: every panel with its parts, each mask by itself, Check All,
//! Check None, and Copy. What is ticked is kept for the next time; the masks are those of the active photo.
//!
//! It takes the place of LightCraft's group checklist while the Classic layout is on; the engine copies
//! item by item (`lightcraft_engine::classic_copy`).

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;

/// The window's state: the masks ticked (the items live in `UiState::classic_copy_items`).
#[derive(Clone, Debug, Default)]
pub struct Copy {
    pub masks: Vec<u32>,
}

/// A panel and its parts, `(id, label)`; a panel without parts is its own item.
struct Group {
    label: &'static str,
    parts: &'static [(&'static str, &'static str)],
}

const fn g(label: &'static str, parts: &'static [(&'static str, &'static str)]) -> Group {
    Group { label, parts }
}

const COLUMNS: [&[Group]; 3] = [
    &[
        g("Treatment & Profile", &[("treatmentProfile", "")]),
        g(
            "Basic",
            &[
                ("wb", "White Balance"),
                ("exposure", "Exposure"),
                ("contrast", "Contrast"),
                ("highlights", "Highlights"),
                ("shadows", "Shadows"),
                ("whites", "Whites"),
                ("blacks", "Blacks"),
                ("texture", "Texture"),
                ("clarity", "Clarity"),
                ("dehaze", "Dehaze"),
                ("vibrance", "Vibrance"),
                ("saturation", "Saturation"),
            ],
        ),
        g("Curve", &[("curveParametric", "Parametric Curve"), ("curvePoint", "Point Curve")]),
    ],
    &[
        g("Color Mixer", &[("mixer", "Mixer"), ("pointColor", "Point Color")]),
        g("Color Grading", &[("grading", "")]),
        g(
            "Detail",
            &[
                ("enhance", "Denoise, Raw Details, Super Resolution"),
                ("sharpening", "Sharpening"),
                ("lumaNr", "Luminance Noise Reduction"),
                ("colorNr", "Color Noise Reduction"),
            ],
        ),
        g(
            "Lens Corrections",
            &[
                ("ca", "Remove Chromatic Aberration"),
                ("lensProfile", "Enable Profile Corrections"),
                ("distortion", "Manual Distortion"),
                ("lensVignetting", "Manual Vignetting"),
            ],
        ),
        g("Transform", &[("uprightMode", "Upright Mode"), ("uprightTransforms", "Upright Transforms"), ("manualTransform", "Manual Transform")]),
    ],
    &[
        g("Lens Blur", &[("lensBlur", "")]),
        g("Effects", &[("vignette", "Post-Crop Vignetting"), ("grain", "Grain"), ("glow", "Glow")]),
        g("Remove", &[("spots", "Healing, Clone and Remove"), ("redEye", "Red Eye")]),
        g("Crop", &[("cropRect", "Crop Rectangle"), ("cropAngle", "Straighten Angle"), ("cropAspect", "Aspect Ratio")]),
        g("Process Version", &[("process", "")]),
        g("Calibration", &[("calibration", "")]),
        g("High Dynamic Range", &[("hdr", "HDR Mode")]),
    ],
];

/// What Lightroom leaves unticked the first time: the per-photo work.
const OFF_BY_DEFAULT: [&str; 5] = ["enhance", "cropRect", "cropAngle", "cropAspect", "lensBlur"];

fn all_items() -> Vec<String> {
    COLUMNS.iter().flat_map(|c| c.iter()).flat_map(|g| g.parts.iter()).map(|(id, _)| (*id).to_string()).collect()
}

pub fn default_items() -> Vec<String> {
    all_items().into_iter().filter(|i| !OFF_BY_DEFAULT.contains(&i.as_str())).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Tick {
    Off,
    Mixed,
    On,
}

/// A check box with its label at `at` (left, centre): whether it was clicked.
fn check(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, tick: Tick, at: egui::Pos2, bold: bool) -> bool {
    let font = if bold { t.semibold(12.0) } else { t.font(12.0) };
    let ink = Color32::from_gray(if bold { 0xe6 } else { 0xd0 });
    let text = ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), font, ink);
    let r = Rect::from_min_size(pos2(at.x, at.y - 10.0), vec2(22.0 + text.size().x, 20.0));
    let resp = ui.interact(r, egui::Id::unique("classic-copy").with(id), Sense::click());
    crate::widgets::register(ui, &format!("copy:{id}"), r);
    let b = Rect::from_center_size(pos2(r.left() + 7.0, r.center().y), vec2(14.0, 14.0));
    let p = ui.painter();
    let on = tick != Tick::Off;
    let fill = if on { Color32::from_rgb(0x2f, 0x7d, 0xe6) } else { Color32::from_gray(if resp.hovered() { 0x62 } else { 0x52 }) };
    p.rect(b, CornerRadius::same(3), fill, Stroke::new(1.0, Color32::from_gray(if on { 0x20 } else { 0x2a })), StrokeKind::Inside);
    match tick {
        Tick::On => {
            p.line(vec![b.left_center() + vec2(3.0, 0.5), b.center_bottom() + vec2(-1.0, -3.5), b.right_top() + vec2(-3.0, 3.5)], Stroke::new(1.7, Color32::WHITE));
        }
        Tick::Mixed => {
            p.line_segment([b.left_center() + vec2(3.5, 0.0), b.right_center() - vec2(3.5, 0.0)], Stroke::new(1.8, Color32::WHITE));
        }
        Tick::Off => {}
    }
    p.galley(pos2(r.left() + 22.0, r.center().y - text.size().y / 2.0), text, ink);
    resp.clicked()
}

/// A push button: whether it was clicked.
fn button(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, r: Rect, primary: bool) -> bool {
    let resp = ui.interact(r, egui::Id::unique("classic-copy").with(id), Sense::click());
    crate::widgets::register(ui, &format!("button:copy.{id}"), r);
    let hot = resp.hovered();
    let fill = if primary {
        Color32::from_rgb(if hot { 0x3d } else { 0x2f }, if hot { 0x8b } else { 0x7d }, if hot { 0xf2 } else { 0xe6 })
    } else {
        Color32::from_gray(if hot { 0x70 } else { 0x62 })
    };
    ui.painter().rect(r, CornerRadius::same(6), fill, Stroke::new(1.0, Color32::from_gray(0x24)), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::i18n::tr(label), t.font(12.5), Color32::from_gray(0xf4));
    resp.clicked()
}

fn toggle(items: &mut Vec<String>, ids: &[&str], on: bool) {
    items.retain(|i| !ids.contains(&i.as_str()));
    if on {
        items.extend(ids.iter().map(|i| (*i).to_string()));
    }
}

/// Open the window (the Copy… button, Settings ▸ Copy Settings…).
pub fn open(app: &mut LightcraftApp) {
    if app.ui.classic_copy_items.is_none() {
        app.ui.classic_copy_items = Some(default_items());
    }
    app.ui.classic_copy = Some(Copy::default());
}

pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(mut st) = app.ui.classic_copy.take() else { return };
    let Some(photo) = app.session.active() else { return };
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    let mut items = app.ui.classic_copy_items.clone().unwrap_or_else(default_items);
    let masks: Vec<(u32, String)> = app.session.develop_of(photo).map(|d| d.masks.iter().rev().map(|m| (m.id, m.name.clone())).collect()).unwrap_or_default();
    st.masks.retain(|id| masks.iter().any(|(m, _)| m == id));
    let rows = COLUMNS.iter().map(|c| c.iter().map(|g| 1 + if g.parts.len() > 1 || !g.parts.first().is_some_and(|p| p.1.is_empty()) { g.parts.len() } else { 0 }).sum::<usize>() + c.len()).max().unwrap_or(0);
    let rows = rows.max(masks.len() + 2);
    let (w, h) = (940.0_f32.min(screen.width() - 40.0), (rows as f32 * 19.0 + 150.0).min(screen.height() - 40.0));
    let win = Rect::from_center_size(screen.center(), vec2(w, h));
    let (mut done, mut cancel) = (false, false);
    egui::Area::new(egui::Id::unique("classic-copy")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (all, back) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        let _ = back;
        let p = ui.painter().clone();
        p.rect_filled(all, 0.0, Color32::from_black_alpha(110));
        p.rect(win.expand(1.0), CornerRadius::same(13), Color32::from_gray(0x33), Stroke::new(1.0, Color32::from_gray(0x12)), StrokeKind::Outside);
        p.text(pos2(win.left() + 18.0, win.top() + 20.0), Align2::LEFT_CENTER, crate::i18n::tr("Copy Settings"), t.semibold(13.0), Color32::from_gray(0xe8));
        p.line_segment([pos2(win.left(), win.top() + 38.0), pos2(win.right(), win.top() + 38.0)], Stroke::new(1.0, Color32::from_gray(0x24)));
        let well = Rect::from_min_max(pos2(win.left() + 14.0, win.top() + 52.0), pos2(win.right() - 14.0, win.bottom() - 58.0));
        p.rect_filled(well, CornerRadius::same(8), Color32::from_gray(0x3c));
        // (the second column holds the longest lines)
        let lefts = [0.0, 0.215, 0.535, 0.775].map(|f| well.left() + 20.0 + f * well.width());
        for (ci, col) in COLUMNS.iter().enumerate() {
            let x = lefts[ci];
            let mut y = well.top() + 22.0;
            for grp in col.iter() {
                let ids: Vec<&str> = grp.parts.iter().map(|(id, _)| *id).collect();
                let n = ids.iter().filter(|i| items.iter().any(|x| x == *i)).count();
                let tick = if n == 0 { Tick::Off } else if n == ids.len() { Tick::On } else { Tick::Mixed };
                if check(ui, &t, &format!("group:{}", grp.label), grp.label, tick, pos2(x, y), false) {
                    toggle(&mut items, &ids, tick != Tick::On);
                }
                y += 19.0;
                for (id, label) in grp.parts.iter().filter(|(_, l)| !l.is_empty()) {
                    let on = items.iter().any(|x| x == id);
                    if check(ui, &t, id, label, if on { Tick::On } else { Tick::Off }, pos2(x + 22.0, y), false) {
                        toggle(&mut items, &[id], !on);
                    }
                    y += 19.0;
                }
                y += 12.0;
            }
        }
        // Masking: every mask of the photo, newest first as in the Masks panel
        let x = lefts[3];
        let mut y = well.top() + 22.0;
        let n = st.masks.len();
        let tick = if n == 0 { Tick::Off } else if n == masks.len() { Tick::On } else { Tick::Mixed };
        if check(ui, &t, "group:Masking", "Masking", tick, pos2(x, y), false) && !masks.is_empty() {
            st.masks = if tick == Tick::On { Vec::new() } else { masks.iter().map(|(id, _)| *id).collect() };
        }
        y += 23.0;
        for (id, name) in &masks {
            let on = st.masks.contains(id);
            if check(ui, &t, &format!("mask:{id}"), name, if on { Tick::On } else { Tick::Off }, pos2(x + 22.0, y), false) {
                if on {
                    st.masks.retain(|m| m != id);
                } else {
                    st.masks.push(*id);
                }
            }
            y += 19.0;
        }
        if masks.is_empty() {
            ui.painter().text(pos2(x + 22.0, y), Align2::LEFT_CENTER, crate::i18n::tr("This photo has no masks"), t.font(11.0), Color32::from_gray(0x90));
        }
        // the foot: Check All, Check None, what the ticks amount to, Cancel and Copy
        let fy = win.bottom() - 29.0;
        let b = |left: f32, w: f32| Rect::from_min_size(pos2(left, fy - 13.0), vec2(w, 26.0));
        if button(ui, &t, "all", "Check All", b(win.left() + 16.0, 92.0), false) {
            items = all_items();
            st.masks = masks.iter().map(|(id, _)| *id).collect();
        }
        if button(ui, &t, "none", "Check None", b(win.left() + 116.0, 104.0), false) {
            items.clear();
            st.masks.clear();
        }
        let every = all_items();
        let subset = if items.len() == every.len() && st.masks.len() == masks.len() {
            "All settings"
        } else if items.is_empty() && st.masks.is_empty() {
            "Nothing"
        } else if st.masks.is_empty() && { let d = default_items(); d.len() == items.len() && d.iter().all(|i| items.contains(i)) } {
            "Default"
        } else {
            "Custom subset"
        };
        ui.painter().text(pos2(win.left() + 240.0, fy), Align2::LEFT_CENTER, format!("{}  {}", crate::i18n::tr("Subset:"), crate::i18n::tr(subset)), t.font(12.0), Color32::from_gray(0xc0));
        let sr = Rect::from_min_size(pos2(win.left() + 400.0, fy - 13.0), vec2(84.0, 26.0));
        if subset != "Default" && button(ui, &t, "default", "Default", sr, false) {
            items = default_items();
            st.masks.clear();
        }
        if button(ui, &t, "cancel", "Cancel", b(win.right() - 16.0 - 96.0 - 10.0 - 96.0, 96.0), false) {
            cancel = true;
        }
        if button(ui, &t, "copy", "Copy", b(win.right() - 16.0 - 96.0, 96.0), true) {
            done = true;
        }
    });
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        cancel = true;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        done = true;
    }
    app.ui.classic_copy_items = Some(items.clone());
    if done {
        match app.run("develop.copy", json!({"items": items, "masks": st.masks})) {
            Ok(_) => app.toast(ctx, crate::i18n::tr("Settings copied")),
            Err(e) => app.toast(ctx, e.to_string()),
        }
    } else if !cancel {
        app.ui.classic_copy = Some(st);
    }
}
