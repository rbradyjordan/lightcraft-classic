//! Lightroom Classic's Crop & Straighten panel, and its Transform panel, under the Classic shell.
//!
//! Lightroom's rows, measured on Brady's capture 53.jpg (points, x from the box's inner left edge, a 275-pt box):
//! `Tool :  Crop & Straighten` (32, a darker gradient), the crop-frame tool in its round well with `Aspect :`, the
//! ratio popup and the padlock (40), `Auto` over the level, `Angle` and its slider (63), `Constrain to Image` (31),
//! `Tool Overlay :  Always` (34), and `Reset | Close` in the foot (27). LightCraft Classic adds, between them: ratio
//! chips (Original 1:1 4:5 2:3 16:9, a custom W : H entry, swap), a hint for the level until the first straighten,
//! 90° turns and flips, the guide overlay picker with a drawing of each guide (Grid, Thirds, Diagonal, Triangle,
//! Golden Ratio, Golden Spiral, Aspect Ratios), and the size the crop gives in pixels, megapixels and share of the
//! photo. The commands are upstream's (`crop.aspect`, `crop.straighten`, `crop.reset`, `photo.rotateLeft`, …): the
//! panel only draws them Lightroom's way. Upstream's own Crop panel (with its Geometry section) is unchanged outside
//! the Classic shell; in it, Geometry is the Transform panel, as in Lightroom.

use super::{json, LightcraftApp, layout, Rect, Color32, vec2, pos2, Stroke, rgb, Sense, register, Tokens, CornerRadius, Align2, StrokeKind, lrc, PhotoId, text_shadowed, pill_button, RightPanel, DevelopSettings, group_title, group_title_reset, edit};
use crate::panels::detail::Gesture;
use crate::state::CropOverlay;

/// LightCraft Classic's crop preferences, saved with the app settings.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CropPrefs {
    /// Tool Overlay: when the guides show, "always", "auto" (while the crop is dragged) or "never".
    pub guides: String,
    /// The Aspect Ratios guide is the one shown (instead of `ui.crop_overlay`).
    pub aspects: bool,
    /// The level's hint has had its turn (the photo was straightened once).
    pub hint_seen: bool,
}

impl Default for CropPrefs {
    fn default() -> Self {
        CropPrefs { guides: "always".into(), aspects: false, hint_seen: false }
    }
}

/// Tool Overlay's choices: (stored value, label).
pub(crate) const GUIDE_MODES: [(&str, &str); 3] = [("always", "Always"), ("auto", "Auto"), ("never", "Never")];

/// The ratios the Aspect Ratios guide draws, landscape (turned to match a portrait crop).
const ASPECT_GUIDES: [(f32, f32); 6] = [(1.0, 1.0), (5.0, 4.0), (7.0, 5.0), (3.0, 2.0), (4.0, 3.0), (16.0, 9.0)];

/// A crop guide as Lightroom Classic lists them (Tools ▸ Crop Guide Overlay): upstream's overlays plus Aspect Ratios.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Guide {
    Std(CropOverlay),
    Aspects,
}

/// Lightroom's order (O steps through it): (guide, label, name for commands and widget ids).
pub(crate) const GUIDES: [(Guide, &str, &str); 7] = [
    (Guide::Std(CropOverlay::Grid), "Grid", "grid"),
    (Guide::Std(CropOverlay::Thirds), "Thirds", "thirds"),
    (Guide::Std(CropOverlay::Diagonal), "Diagonal", "diagonal"),
    (Guide::Std(CropOverlay::Triangle), "Triangle", "triangle"),
    (Guide::Std(CropOverlay::Golden), "Golden Ratio", "golden"),
    (Guide::Std(CropOverlay::Spiral), "Golden Spiral", "spiral"),
    (Guide::Aspects, "Aspect Ratios", "aspects"),
];

/// The ratio chips: (label, `crop.aspect` value).
const CHIPS: [(&str, &str); 5] = [("Original", "original"), ("1:1", "1x1"), ("4:5", "4x5"), ("2:3", "2x3"), ("16:9", "16x9")];

/// Whether the crop works as Lightroom's does (the box stays, the photo turns and moves under it): the setting, and
/// always under the Classic layout, whose panel offers no other style (Lightroom has none) and whose Crop Frame tool
/// draws the box that way.
pub(crate) fn crop_lightroom(app: &LightcraftApp) -> bool {
    app.ui.settings.crop_lightroom() || crate::classic::layout::on(app)
}

pub(crate) fn current_guide(app: &LightcraftApp) -> Guide {
    if app.ui.settings.classic_crop.aspects { Guide::Aspects } else { Guide::Std(app.ui.crop_overlay) }
}

fn set_guide(app: &mut LightcraftApp, g: Guide) {
    match g {
        Guide::Aspects => app.ui.settings.classic_crop.aspects = true,
        Guide::Std(o) => {
            app.ui.settings.classic_crop.aspects = false;
            app.ui.crop_overlay = o;
        }
    }
}

fn guide_label(g: Guide) -> &'static str {
    GUIDES.iter().find(|(k, ..)| *k == g).map_or("None", |(_, label, _)| label)
}

/// `view.cropOverlay` (O while cropping) under the Classic layout: Lightroom's seven guides in its order, Aspect
/// Ratios included. `None` outside it (upstream's cycle runs).
pub(crate) fn cycle_crop_overlay(app: &mut LightcraftApp) -> Option<Result<serde_json::Value, String>> {
    if !layout::on(app) {
        return None;
    }
    let now = current_guide(app);
    let next = GUIDES.iter().position(|(g, ..)| *g == now).map_or(0, |i| (i + 1) % GUIDES.len());
    set_guide(app, GUIDES[next].0);
    Some(Ok(json!({"overlay": GUIDES[next].2})))
}

/// Whether a crop drag (a handle, the photo under the box, a new box, a turn) is under way.
fn crop_dragging(app: &LightcraftApp) -> bool {
    matches!(app.gesture, Some(Gesture::CropHandle { .. } | Gesture::CropPan { .. } | Gesture::CropNewBox { .. } | Gesture::CropRotate { .. }))
}

/// The guide lines the crop tool draws on a `w × h` crop, in the crop's own (u, v): upstream's overlay outside the
/// Classic layout; under it, the chosen guide (Aspect Ratios too) as Tool Overlay allows (Never: none; Auto: only
/// while the crop is dragged).
pub(crate) fn crop_guides(app: &LightcraftApp, w: f32, h: f32) -> Vec<Vec<(f32, f32)>> {
    if !layout::on(app) {
        return crate::panels::crop_overlay::paths(app.ui.crop_overlay, app.ui.crop_overlay_orient, w, h);
    }
    let shown = match app.ui.settings.classic_crop.guides.as_str() {
        "never" => false,
        "auto" => crop_dragging(app),
        _ => true,
    };
    if !shown {
        return Vec::new();
    }
    guide_paths(current_guide(app), app.ui.crop_overlay_orient, w, h)
}

fn guide_paths(g: Guide, orient: u8, w: f32, h: f32) -> Vec<Vec<(f32, f32)>> {
    match g {
        Guide::Aspects => aspect_paths(w, h),
        Guide::Std(o) => crate::panels::crop_overlay::paths(o, orient, w, h),
    }
}

/// Lightroom's Aspect Ratios guide: the largest box of each common ratio centred in the crop (turned as the crop is),
/// leaving out the crop's own ratio.
pub(crate) fn aspect_paths(w: f32, h: f32) -> Vec<Vec<(f32, f32)>> {
    let (w, h) = (w.max(1e-3), h.max(1e-3));
    let crop = w / h;
    let mut out = Vec::new();
    for (a, b) in ASPECT_GUIDES {
        let r = if w >= h { a / b } else { b / a };
        if (r - crop).abs() / crop < 0.01 {
            continue;
        }
        let (du, dv) = if r > crop { (1.0, crop / r) } else { (r / crop, 1.0) };
        let (u0, v0) = ((1.0 - du) / 2.0, (1.0 - dv) / 2.0);
        out.push(vec![(u0, v0), (u0 + du, v0), (u0 + du, v0 + dv), (u0, v0 + dv), (u0, v0)]);
    }
    out
}

// ------------------------------------------------------------------------------------------------ crop frame tool

fn frame_id() -> egui::Id {
    egui::Id::unique("classic-crop-frame-tool")
}

/// Whether Lightroom's Crop Frame tool is out of its well (the next drag on the photo draws a new box).
pub(crate) fn crop_frame_armed(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(frame_id())).unwrap_or(false)
}

/// A press on the photo with the Crop Frame tool out: true, and the tool goes back to its well (it draws one box).
pub(crate) fn crop_frame_take(ctx: &egui::Context, on_photo: bool) -> bool {
    if on_photo && crop_frame_armed(ctx) {
        ctx.data_mut(|d| d.remove::<bool>(frame_id()));
        return true;
    }
    false
}

pub(crate) fn crop_frame_put_back(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(frame_id()));
}

// ------------------------------------------------------------------------------------------------ drawing helpers

fn vgrad(p: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
}

/// The rows reach the box's edges, past the 4-pt margin `panel_box` gives its content.
fn wide(r: Rect) -> Rect {
    r.expand2(vec2(4.0, 0.0))
}

/// Lightroom's hairline between two rows of the panel.
fn row_rule(ui: &egui::Ui, r: Rect) {
    let w = wide(r);
    ui.painter().line_segment([pos2(w.left(), r.top() + 0.5), pos2(w.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x414141)));
}

fn row(ui: &mut egui::Ui, h: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover()).0
}

/// Lightroom's popup value: the text, then its little up / down arrows (no box). `left` or `right` anchors it.
#[allow(clippy::too_many_arguments)] // a painted widget: its place, look and state
fn popup_face(ui: &mut egui::Ui, id: &str, text: &str, font: egui::FontId, col: Color32, at: egui::Pos2, right: bool, enabled: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), font.clone(), col);
    let w = g.size().x + 16.0;
    let r = if right { Rect::from_min_size(pos2(at.x - w, at.y - 10.0), vec2(w, 20.0)) } else { Rect::from_min_size(pos2(at.x, at.y - 10.0), vec2(w, 20.0)) };
    let resp = ui.interact(r, egui::Id::unique(("classic-crop-popup", id)), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, enabled, text));
    register(ui, format!("dropdown:{id}"), r);
    let ink = if !enabled { rgb(0x7c7c7c) } else if resp.hovered() { rgb(0xf0f0f0) } else { col };
    let shade = Color32::from_black_alpha(150);
    let at_text = pos2(r.left(), r.center().y - g.size().y / 2.0);
    let p = ui.painter();
    p.galley(at_text + vec2(1.0, 1.0), p.layout_no_wrap(text.to_string(), font, shade), shade);
    p.galley(at_text, g, ink);
    // the up / down arrows
    let (ax, cy) = (r.right() - 5.0, r.center().y);
    let arrow = rgb(0x8c8c8c);
    p.add(egui::Shape::convex_polygon(vec![pos2(ax - 3.0, cy - 1.5), pos2(ax + 3.0, cy - 1.5), pos2(ax, cy - 5.5)], arrow, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![pos2(ax - 3.0, cy + 1.5), pos2(ax, cy + 5.5), pos2(ax + 3.0, cy + 1.5)], arrow, Stroke::NONE));
    resp
}

/// A row of a popup menu: a tick when `checked`, an optional drawing, the label. Whether it was clicked.
fn menu_row(ui: &mut egui::Ui, id: &str, label: &str, checked: bool, enabled: bool, w: f32, glyph: Option<&dyn Fn(&egui::Painter, Rect)>) -> bool {
    let t = Tokens::get(ui.ctx());
    let h = if glyph.is_some() { 26.0 } else { 20.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, checked, label));
    register(ui, id.to_string(), r);
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(r, CornerRadius::same(3), rgb(0x3d6fb8));
    }
    let ink = if !enabled { rgb(0x707070) } else if resp.hovered() { rgb(0xffffff) } else { rgb(0xdcdcdc) };
    if checked {
        let c = pos2(r.left() + 10.0, r.center().y);
        p.line(vec![c + vec2(-3.5, 0.0), c + vec2(-1.0, 3.0), c + vec2(4.0, -3.5)], Stroke::new(1.6, ink));
    }
    let mut x = r.left() + 22.0;
    if let Some(draw) = glyph {
        let g = Rect::from_min_size(pos2(x, r.center().y - 9.0), vec2(28.0, 18.0));
        draw(p, g);
        x = g.right() + 8.0;
    }
    p.text(pos2(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(label), t.font(12.0), ink);
    enabled && resp.clicked()
}

/// A small drawing of guide `g` in `r`: a 3:2 frame with the guide's lines, as the tool lays them on the crop.
pub(crate) fn guide_glyph(p: &egui::Painter, r: Rect, g: Guide, orient: u8, ink: Color32) {
    let f = Rect::from_center_size(r.center(), vec2(r.width().min(r.height() * 1.5), r.width().min(r.height() * 1.5) / 1.5));
    p.rect_filled(f, CornerRadius::ZERO, rgb(0x2a2a2a));
    let at = |(u, v): (f32, f32)| pos2(f.left() + u * f.width(), f.top() + v * f.height());
    for line in guide_paths(g, orient, 3.0, 2.0) {
        p.add(egui::Shape::line(line.into_iter().map(at).collect(), Stroke::new(1.0, ink.gamma_multiply(0.85))));
    }
    p.rect_stroke(f, CornerRadius::ZERO, Stroke::new(1.0, ink), StrokeKind::Inside);
}

/// Lightroom's padlock: a gold body with the shackle closed into it, or lifted and swung open.
fn padlock(p: &egui::Painter, r: Rect, locked: bool, hot: bool) {
    let body = Rect::from_min_size(pos2(r.right() - 14.0, r.bottom() - 10.5), vec2(14.0, 10.5));
    let shackle = Stroke::new(2.2, if hot { rgb(0xe2e2e2) } else { rgb(0xc4c4c4) });
    let (cx, top) = if locked { (body.center().x, body.top() - 7.0) } else { (body.left() - 1.5, body.top() - 9.5) };
    let rad = 4.2;
    let arc: Vec<egui::Pos2> = (0..=12).map(|k| {
        let a = std::f32::consts::PI * (1.0 + k as f32 / 12.0);
        pos2(cx + rad * a.cos(), top + rad + rad * a.sin())
    }).collect();
    p.add(egui::Shape::line(arc, shackle));
    // the legs: both into the body when locked; open, only the right one comes down (into the body)
    if locked {
        p.line_segment([pos2(cx - rad, top + rad), pos2(cx - rad, body.top() + 1.0)], shackle);
    } else {
        p.line_segment([pos2(cx - rad, top + rad), pos2(cx - rad, top + rad + 2.5)], shackle);
    }
    p.line_segment([pos2(cx + rad, top + rad), pos2(cx + rad, body.top() + 1.0)], shackle);
    let (a, b) = if hot { (rgb(0xb5ab62), rgb(0x968a3c)) } else { (rgb(0x9f9651), rgb(0x847a33)) };
    vgrad(p, body.shrink(0.5), a, b);
    p.rect_stroke(body, CornerRadius::same(1), Stroke::new(1.0, rgb(0x5e5620)), StrokeKind::Inside);
}

/// The Crop Frame tool's glyph in its well, drawn as Lightroom's: a light set square with a ruler edge, outlined dark,
/// and a pencil across it.
fn frame_glyph(p: &egui::Painter, c: egui::Pos2, ink: Color32) {
    let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    let dark = rgb(0x161616);
    let arms = [Rect::from_min_max(at(-8.0, -8.5), at(-3.5, 8.0)), Rect::from_min_max(at(-8.0, 3.5), at(8.5, 8.0))];
    for a in arms {
        p.rect_filled(a.expand(1.0), CornerRadius::ZERO, dark);
    }
    for a in arms {
        p.rect_filled(a, CornerRadius::ZERO, ink);
    }
    for k in 0..4 {
        let y = -6.5 + 3.0 * k as f32;
        p.line_segment([at(-8.0, y), at(-6.0, y)], Stroke::new(1.0, dark));
        let x = -1.5 + 3.0 * k as f32;
        p.line_segment([at(x, 8.0), at(x, 6.0)], Stroke::new(1.0, dark));
    }
    // the pencil
    p.line_segment([at(-1.5, 1.5), at(8.0, -8.0)], Stroke::new(3.6, dark));
    p.line_segment([at(-1.0, 1.0), at(7.5, -7.5)], Stroke::new(1.6, ink));
}

/// The level: a spirit level across a ring of ticks; `lit` while the Straighten tool is out.
fn level_glyph(p: &egui::Painter, c: egui::Pos2, lit: bool, hot: bool) {
    let ink = if lit { rgb(0xf4f4f4) } else if hot { rgb(0xdadada) } else { rgb(0xb0b0b0) };
    if lit {
        p.circle_filled(c, 14.0, rgb(0x6a6a6a));
    }
    for k in 0..12 {
        let a = std::f32::consts::TAU * k as f32 / 12.0;
        if (a.sin()).abs() < 0.2 {
            continue;
        }
        let (s, co) = a.sin_cos();
        p.line_segment([pos2(c.x + 11.0 * co, c.y + 11.0 * s), pos2(c.x + 13.5 * co, c.y + 13.5 * s)], Stroke::new(1.0, ink));
    }
    let bar = Rect::from_center_size(c, vec2(25.0, 5.0));
    p.rect(bar, CornerRadius::same(1), rgb(0x3a3a3a), Stroke::new(1.0, ink), StrokeKind::Inside);
    let vial = Rect::from_center_size(c, vec2(7.0, 3.0));
    p.rect_filled(vial, CornerRadius::same(1), if lit { rgb(0xd8d8d8) } else { rgb(0x9a9a9a) });
}

/// One of the four small keys (turn left / right, flip across / up and down), the toolbar keys' look.
fn key(ui: &mut egui::Ui, id: &str, r: Rect, on: bool, tip: &str, draw: impl Fn(&egui::Painter, Rect, Color32)) -> bool {
    let resp = ui.interact(r, egui::Id::unique(("classic-crop-key", id)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, crate::i18n::tr(tip)));
    register(ui, format!("button:{id}"), r);
    let (top, bottom, ink) = if on {
        (rgb(0xd4d4d4), rgb(0xb4b4b4), rgb(0x2a2a2a))
    } else if resp.is_pointer_button_down_on() {
        (rgb(0x444444), rgb(0x505050), rgb(0xe0e0e0))
    } else if resp.hovered() {
        (rgb(0x6c6c6c), rgb(0x5a5a5a), rgb(0xe0e0e0))
    } else {
        (rgb(0x626262), rgb(0x505050), rgb(0xb4b4b4))
    };
    let face = if on { "toolbar_button_sm_down" } else if resp.hovered() { "toolbar_button_sm_over" } else { "toolbar_button_sm" };
    let ink = if lrc::present() && !on && resp.hovered() { rgb(0x2a2a2a) } else { ink };
    if !lrc::paint_nine_within(ui.painter(), face, r, [4.0, 4.0, 4.0, 4.0], [7.0, 9.0, 7.0, 9.0]) {
        vgrad(ui.painter(), r, top, bottom);
        ui.painter().rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, rgb(0x2a2a2a)), StrokeKind::Inside);
    }
    draw(ui.painter(), r, ink);
    resp.on_hover_text(crate::i18n::tr(tip)).clicked()
}

/// A turning arrow: three quarters of a ring with its head, `cw` clockwise.
fn turn_glyph(p: &egui::Painter, c: egui::Pos2, cw: bool, ink: Color32) {
    let rad = 5.0;
    let s = if cw { 1.0 } else { -1.0 };
    // from the top, round the far side, ending on the near top quarter
    let pts: Vec<egui::Pos2> = (0..=14).map(|k| {
        let a = -std::f32::consts::FRAC_PI_2 - s * (std::f32::consts::PI * 1.5) * (k as f32 / 14.0);
        pos2(c.x + rad * a.cos(), c.y + rad * a.sin())
    }).collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.4, ink)));
    // the head, at the start (the top), pointing along the turn
    let tip = pos2(c.x + s * 3.5, c.y - rad);
    p.add(egui::Shape::convex_polygon(
        if cw { vec![tip + vec2(0.0, -3.0), tip + vec2(3.0, 0.0), tip + vec2(0.0, 3.0)] } else { vec![tip + vec2(0.0, -3.0), tip + vec2(0.0, 3.0), tip + vec2(-3.0, 0.0)] },
        ink,
        Stroke::NONE,
    ));
}

/// A flip: two triangles mirrored across a dotted axis, `across` (left / right) or up and down.
fn flip_glyph(p: &egui::Painter, c: egui::Pos2, across: bool, ink: Color32) {
    let tr = |x: f32, y: f32| if across { pos2(c.x + x, c.y + y) } else { pos2(c.x + y, c.y + x) };
    p.add(egui::Shape::convex_polygon(vec![tr(-1.5, -5.0), tr(-1.5, 5.0), tr(-7.0, 5.0)], ink, Stroke::NONE));
    p.add(egui::Shape::closed_line(vec![tr(1.5, -5.0), tr(7.0, 5.0), tr(1.5, 5.0)], Stroke::new(1.0, ink)));
    for k in 0..4 {
        let y = -6.0 + 3.5 * k as f32;
        p.line_segment([tr(0.0, y), tr(0.0, y + 1.8)], Stroke::new(1.0, ink));
    }
}

/// A ratio chip: a small stadium, lit when it is the crop's ratio.
fn chip(ui: &mut egui::Ui, id: &str, label: &str, on: bool, w: f32, tip: &str, draw: Option<&dyn Fn(&egui::Painter, Rect, Color32)>) -> bool {
    let t = Tokens::get(ui.ctx());
    let font = t.font(10.5);
    let w = if draw.is_some() { w } else { ui.painter().layout_no_wrap(label.to_string(), font.clone(), t.text).size().x + 14.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(w, 18.0), Sense::click());
    register(ui, format!("button:{id}"), r);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, if label.is_empty() { crate::i18n::tr(tip) } else { label }));
    let fill = if on {
        rgb(0xb4b4b4)
    } else if resp.is_pointer_button_down_on() {
        rgb(0x3a3a3a)
    } else if resp.hovered() {
        rgb(0x565656)
    } else {
        rgb(0x444444)
    };
    let p = ui.painter();
    let face = if resp.is_pointer_button_down_on() { "PanelButtonPushed" } else if resp.hovered() { "PanelButtonOver" } else { "PanelButtonNormal" };
    if on || !lrc::paint_nine(p, face, r, [9.0, 0.0, 9.0, 0.0]) {
        p.rect(r, CornerRadius::same(9), fill, Stroke::new(1.0, if on { rgb(0x8a8a8a) } else { rgb(0x3c3c3c) }), StrokeKind::Inside);
    }
    let ink = if on { rgb(0x141414) } else { rgb(0xdcdcdc) };
    match draw {
        Some(draw) => draw(p, r, ink),
        None => {
            p.text(r.center(), Align2::CENTER_CENTER, label, font, ink);
        }
    }
    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(crate::i18n::tr(tip)) };
    resp.clicked()
}

/// Whether the locked ratio `aspect` (× 100) is `x : y` in either orientation.
/// A preset's `WxH` value as numbers.
fn ratio_of(value: &str) -> Option<(f64, f64)> {
    let (x, y) = value.split_once('x')?;
    Some((x.parse::<f64>().ok()?, y.parse::<f64>().ok()?))
}

fn same_ratio(aspect: Option<(u32, u32)>, x: f64, y: f64) -> bool {
    let Some((w, h)) = aspect.filter(|(w, h)| *w > 0 && *h > 0) else { return false };
    let (r, q) = (w as f64 / h as f64, x / y);
    (r - q).abs() / q < 0.004 || (1.0 / r - q).abs() / q < 0.004
}

/// A typed W : H as `crop.aspect` takes it: `3`, `2.5` and `3,5` read; zero, negative, text, huge, or a ratio past
/// the crop's limit are not a ratio.
pub(crate) fn custom_ratio(w: &str, h: &str) -> Option<(f64, f64)> {
    let num = |t: &str| t.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0);
    let (x, y) = (num(w)?, num(h)?);
    (1.0 / lightcraft_geom::MAX_RATIO..=lightcraft_geom::MAX_RATIO).contains(&(x / y)).then_some((x, y))
}

/// The custom ratio entry (W : H and Apply), in the aspect popup and behind the chips' "…". Whether a ratio was set.
fn custom_entry(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, salt: &str) -> bool {
    let t = Tokens::get(ui.ctx());
    let key = egui::Id::unique(("classic-crop-custom", id.0));
    let (mut w, mut h): (String, String) = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| ("3".into(), "2".into()));
    let mut apply = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(egui::RichText::new(crate::i18n::tr("Custom")).font(t.font(11.5)).color(t.text_label));
        let fw = ui.add(egui::TextEdit::singleline(&mut w).id(egui::Id::unique(("classic-crop-w", salt))).desired_width(38.0).font(t.font(11.5)));
        register(ui, format!("field:cropCustomW{salt}"), fw.rect);
        ui.label(":");
        let fh = ui.add(egui::TextEdit::singleline(&mut h).id(egui::Id::unique(("classic-crop-h", salt))).desired_width(38.0).font(t.font(11.5)));
        register(ui, format!("field:cropCustomH{salt}"), fh.rect);
        let enter = (fw.lost_focus() || fh.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let go = ui.button(crate::i18n::tr("Apply"));
        register(ui, format!("button:cropCustomApply{salt}"), go.rect);
        apply = go.clicked() || enter;
    });
    ui.data_mut(|d| d.insert_temp(key, (w.clone(), h.clone())));
    if apply {
        match custom_ratio(&w, &h) {
            Some((x, y)) => {
                // as given: taller than wide is a portrait crop
                let _ = app.run("crop.aspect", json!({"aspect": [x, y]}));
                return true;
            }
            None => app.toast(ui.ctx(), crate::i18n::tr("Type two numbers for the ratio, such as 3 and 2")),
        }
    }
    false
}

// ------------------------------------------------------------------------------------------------ the panel

/// The Crop & Straighten panel for photo `id` (`panels::right::crop` hands over to it under the Classic shell).
#[allow(clippy::cognitive_complexity)] // Lightroom's panel, row by row, top to bottom.
pub(crate) fn crop_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let t = Tokens::get(ui.ctx());
    let real = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
    let live = real && ui.is_enabled() && app.session.active() == Some(id);
    let d = app.session.develop_of(id).unwrap_or_default();
    if live && d.crop.geometry.angle != 0.0 && !app.ui.settings.classic_crop.hint_seen {
        app.ui.settings.classic_crop.hint_seen = true;
    }
    let straighten = app.ui.tool == "straighten";
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let original = app.session.catalog.photo(id).map(|p| {
        let (w, h) = (p.width.max(1) as f64, p.height.max(1) as f64);
        if d.orientation.swaps_axes() { h / w } else { w / h }
    });
    let aspect = app.crop_tool_aspect();
    let shadow = |ui: &egui::Ui, at: egui::Pos2, align: Align2, text: &str, size: f32, col: Color32| {
        text_shadowed(ui.painter(), at, align, crate::i18n::tr(text), Tokens::get(ui.ctx()).font(size), col);
    };

    // Tool : Crop & Straighten
    let r = row(ui, 32.0);
    vgrad(ui.painter(), Rect::from_min_max(pos2(r.left() - 4.0, r.top() - 6.0), pos2(r.right() + 4.0, r.bottom())), rgb(0x3f3f3f), rgb(0x4b4b4b));
    shadow(ui, pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, "Tool :", 11.5, rgb(0xb9b9b9));
    let name = if straighten { "Straighten" } else { "Crop & Straighten" };
    text_shadowed(ui.painter(), pos2(r.right() - 7.0, r.center().y), Align2::RIGHT_CENTER, crate::i18n::tr(name), t.semibold(11.5), rgb(0xbbbbbb));
    register(ui, "cropToolName", r);

    // the crop frame tool · Aspect : Original ⇕ · the padlock
    let r = row(ui, 40.0);
    row_rule(ui, r);
    let well = pos2(r.left() + 16.0, r.center().y);
    let armed = crop_frame_armed(ui.ctx());
    let wr = Rect::from_center_size(well, vec2(29.0, 29.0));
    let wresp = ui.interact(wr, egui::Id::unique("classic-crop-frame-well"), Sense::click());
    register(ui, "button:cropFrameTool", wr);
    wresp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, armed, crate::i18n::tr("Crop Frame Tool")));
    let wresp = wresp.on_hover_text(crate::i18n::tr("Crop Frame Tool: drag on the photo to draw a new crop"));
    // Lightroom's round well, a little darker than the panel; empty while its tool is out on the photo
    ui.painter().circle_filled(well, 14.0, if armed { rgb(0x2e2e2e) } else { rgb(0x474747) });
    if !armed {
        frame_glyph(ui.painter(), well, if wresp.hovered() { rgb(0xc4c4c4) } else { rgb(0x9a9a9a) });
    }
    if wresp.clicked() && live {
        if armed {
            crop_frame_put_back(ui.ctx());
        } else {
            ui.ctx().data_mut(|dd| dd.insert_temp(frame_id(), true));
        }
    }
    shadow(ui, pos2(r.left() + 36.0, r.center().y), Align2::LEFT_CENTER, "Aspect :", 11.5, rgb(0xbababa));
    // a ratio picked by name (a chip or the menu) keeps its name while the crop holds it, even when it is the photo's
    // own shape (2 × 3 on a 3:2 camera's photo reads 2 × 3, not Original)
    let chip_mem = egui::Id::unique(("classic-crop-chip", id.0));
    let chosen: Option<String> = ui.ctx().data(|dd| dd.get_temp::<String>(chip_mem));
    let named: Option<&str> = chosen
        .as_deref()
        .filter(|v| !matches!(*v, "original" | "free"))
        .filter(|v| ratio_of(v).is_some_and(|(x, y)| same_ratio(aspect, x, y)));
    let label = match named.and_then(|v| crate::panels::right::ASPECT_PRESETS.iter().find(|(_, k)| *k == v)) {
        Some((l, _)) => l.to_string(),
        None => crate::panels::right::aspect_label(aspect, original, &app.session.crop_aspects.custom),
    };
    let face = popup_face(ui, "cropAspect", crate::i18n::tr(&label), t.font(11.5), rgb(0xbababa), pos2(r.right() - 53.0, r.center().y), true, live);
    egui::Popup::menu(&face).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let mut picked = None;
        let presets = crate::panels::right::ASPECT_PRESETS;
        for (label_k, value) in presets.iter().filter(|(_, v)| *v == "original").chain(presets.iter().filter(|(_, v)| *v != "original")) {
            if menu_row(ui, &format!("button:cropAspect-{value}"), label_k, label == *label_k, true, 200.0, None) {
                picked = Some(*value);
            }
        }
        ui.separator();
        let set = custom_entry(app, ui, id, "");
        if let Some(value) = picked {
            let _ = app.run("crop.aspect", json!({"aspect": value}));
            ui.ctx().data_mut(|dd| dd.insert_temp(chip_mem, value.to_string()));
        } else if set {
            ui.ctx().data_mut(|dd| dd.remove::<String>(chip_mem));
        }
        if picked.is_some() || set {
            ui.close();
        }
    });
    let locked = aspect.is_some();
    let lr = Rect::from_min_size(pos2(r.right() - 30.0, r.center().y - 10.0), vec2(21.0, 20.0));
    let lresp = ui.interact(lr, egui::Id::unique("classic-crop-lock"), Sense::click());
    register(ui, "button:cropLock", lr);
    lresp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, locked, crate::i18n::tr("Lock aspect ratio (A)")));
    let lresp = lresp.on_hover_text(crate::i18n::tr(if locked { "Unlock the aspect ratio (A)" } else { "Lock the aspect ratio (A)" }));
    padlock(ui.painter(), lr, locked, lresp.hovered());
    if lresp.clicked() && live {
        let _ = app.run("crop.aspect", json!({"aspect": "toggle"}));
    }

    // ★ the ratio chips, a custom W : H, and swap
    let r = row(ui, 28.0);
    let mut chips = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.left() + 6.0, r.top() + 2.0), pos2(r.right() - 6.0, r.bottom()))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    chips.spacing_mut().item_spacing.x = 3.0;
    for (text, value) in CHIPS {
        let on = match value {
            "original" => label == "Original",
            // (the chip picked lights, also on the photo's own shape)
            _ if named.is_some() => named == Some(value),
            // (otherwise the photo's own shape reads as Original only)
            _ if label == "Original" => false,
            _ => ratio_of(value).is_some_and(|(x, y)| same_ratio(aspect, x, y)),
        };
        if chip(&mut chips, &format!("cropChip:{value}"), text, on, 0.0, "", None) && live {
            let _ = app.run("crop.aspect", json!({"aspect": value}));
            ui.ctx().data_mut(|dd| dd.insert_temp(chip_mem, value.to_string()));
        }
    }
    let dots = |p: &egui::Painter, r: Rect, ink: Color32| {
        for k in -1..=1 {
            p.circle_filled(r.center() + vec2(k as f32 * 4.0, 0.0), 1.2, ink);
        }
    };
    let custom_open = egui::Id::unique(("classic-crop-custom-open", id.0));
    if chip(&mut chips, "cropChip:custom", "", false, 22.0, "Custom ratio (W : H)", Some(&dots)) && live {
        let open = ui.data(|dd| dd.get_temp::<bool>(custom_open)).unwrap_or(false);
        ui.data_mut(|dd| dd.insert_temp(custom_open, !open));
    }
    let swap = |p: &egui::Painter, r: Rect, ink: Color32| {
        let c = r.center();
        let s = Stroke::new(1.2, ink);
        p.line_segment([c + vec2(-5.0, -2.0), c + vec2(5.0, -2.0)], s);
        p.add(egui::Shape::convex_polygon(vec![c + vec2(5.5, -2.0), c + vec2(2.5, -4.8), c + vec2(2.5, 0.8)], ink, Stroke::NONE));
        p.line_segment([c + vec2(-5.0, 2.5), c + vec2(5.0, 2.5)], s);
        p.add(egui::Shape::convex_polygon(vec![c + vec2(-5.5, 2.5), c + vec2(-2.5, -0.3), c + vec2(-2.5, 5.3)], ink, Stroke::NONE));
    };
    if chip(&mut chips, "cropSwapAspect", "", false, 22.0, "Swap the crop's width and height (X)", Some(&swap)) && live {
        let _ = app.run("crop.rotateAspect", json!({}));
    }
    if ui.data(|dd| dd.get_temp::<bool>(custom_open)).unwrap_or(false) {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 6, right: 6, top: 2, bottom: 4 }).show(ui, |ui| {
            if custom_entry(app, ui, id, "Chip") {
                ui.data_mut(|dd| dd.insert_temp(custom_open, false));
            }
        });
    }

    // Auto · the level · Angle and its slider · its value
    let r = row(ui, 60.0);
    row_rule(ui, r);
    let auto_r = Rect::from_min_max(pos2(r.left() + 6.0, r.top() + 6.0), pos2(r.right() - 12.0, r.top() + 26.0));
    let mut auto_ui = ui.new_child(egui::UiBuilder::new().max_rect(auto_r).layout(egui::Layout::right_to_left(egui::Align::Center)));
    if pill_button(&mut auto_ui, &t, "straightenAuto", "Auto", false).on_hover_text(crate::i18n::tr("Level the photo by its horizon or verticals")).clicked() && live {
        app.auto_straighten(ui.ctx());
    }
    let slide = Rect::from_min_max(pos2(r.left() + 22.0, r.top() + 30.0), pos2(r.right() - 10.0, r.bottom()));
    let mut slider_ui = ui.new_child(egui::UiBuilder::new().max_rect(slide).layout(egui::Layout::top_down(egui::Align::Min)));
    if let Some(spec) = lightcraft_develop::controls::find("crop.angle").copied() {
        let out = crate::widgets::slider(&mut slider_ui, &spec, d.crop.geometry.angle, live, Some("Angle"));
        crate::panels::edit::apply_slider_out(app, &spec, out, |app, v| app.run("crop.straighten", json!({"angle": v})));
    }
    let line = slider_ui.min_rect();
    let lc = pos2(r.left() + 16.0, if line.height() > 4.0 { line.center().y } else { r.top() + 42.0 });
    let lrr = Rect::from_center_size(lc, vec2(30.0, 30.0));
    let lresp = ui.interact(lrr, egui::Id::unique("classic-crop-level"), Sense::click());
    register(ui, "button:straightenTool", lrr);
    lresp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, straighten, crate::i18n::tr("Straighten Tool")));
    let lresp = lresp.on_hover_text(crate::i18n::tr("Straighten Tool: drag along a line that should be level (double-click for Auto)"));
    level_glyph(ui.painter(), lc, straighten, lresp.hovered());
    if live {
        if lresp.double_clicked() {
            app.ui.tool.clear();
            app.auto_straighten(ui.ctx());
        } else if lresp.clicked() {
            app.ui.tool = if straighten { String::new() } else { "straighten".into() };
        }
    }
    // ★ the level's hint, until the first straighten
    if !app.ui.settings.classic_crop.hint_seen {
        let text = crate::i18n::tr("Click the level, then drag along the horizon on the photo. Double-click it to level automatically.");
        let g = ui.painter().layout(text.to_string(), t.font(9.5), rgb(0x9a9a9a), ui.available_width() - 20.0);
        let r = row(ui, g.size().y + 8.0);
        ui.painter().galley(pos2(r.left() + 6.0, r.top() + 2.0), g, rgb(0x9a9a9a));
        let hint = ui.interact(r, egui::Id::unique("classic-crop-hint"), Sense::click());
        register(ui, "cropHint", r);
        if hint.on_hover_text(crate::i18n::tr("Click to hide")).clicked() {
            app.ui.settings.classic_crop.hint_seen = true;
        }
    }

    // ★ Rotate :  ⟲ ⟳  ⇋ ⇵
    let r = row(ui, 30.0);
    row_rule(ui, r);
    shadow(ui, pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, "Rotate :", 11.5, rgb(0xbababa));
    let k = |i: f32| Rect::from_min_size(pos2(r.left() + 83.0 + i * 30.0 + if i >= 2.0 { 10.0 } else { 0.0 }, r.center().y - 10.0), vec2(26.0, 20.0));
    if key(ui, "cropRotateLeft", k(0.0), false, "Rotate Left (90° counterclockwise)", |p, r, ink| turn_glyph(p, r.center(), false, ink)) && live {
        let _ = app.run("photo.rotateLeft", json!({}));
    }
    if key(ui, "cropRotateRight", k(1.0), false, "Rotate Right (90° clockwise)", |p, r, ink| turn_glyph(p, r.center(), true, ink)) && live {
        let _ = app.run("photo.rotateRight", json!({}));
    }
    if key(ui, "cropFlipH", k(2.0), d.crop.flip_h, "Flip Horizontal", |p, r, ink| flip_glyph(p, r.center(), true, ink)) && live {
        let _ = app.run("photo.flipHorizontal", json!({}));
    }
    if key(ui, "cropFlipV", k(3.0), d.crop.flip_v, "Flip Vertical", |p, r, ink| flip_glyph(p, r.center(), false, ink)) && live {
        let _ = app.run("photo.flipVertical", json!({}));
    }

    // Constrain to Image
    let r = row(ui, 31.0);
    row_rule(ui, r);
    let on = d.geometry.constrain_crop;
    if classic_check(ui, "check:cropConstrain", "Constrain to Image", on, pos2(r.left() + 6.0, r.center().y)) && live {
        let _ = app.run("develop.merge", json!({"settings": {"geometry": {"constrain_crop": !on}}, "label": "Constrain Crop"}));
    }

    // Tool Overlay :  Always ⇕
    let r = row(ui, 32.0);
    row_rule(ui, r);
    shadow(ui, pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, "Tool Overlay :", 11.5, rgb(0xbababa));
    // the value starts a clear gap after the label (Lightroom: "Tool Overlay :  Always"), however long it is translated
    let label_w = ui.painter().layout_no_wrap(crate::i18n::tr("Tool Overlay :").to_string(), t.font(11.5), rgb(0xbababa)).size().x;
    let mode = app.ui.settings.classic_crop.guides.clone();
    let mode_label = GUIDE_MODES.iter().find(|(k, _)| *k == mode).map_or("Always", |(_, l)| *l);
    let face_x = (r.left() + 6.0 + label_w + 10.0).max(r.left() + 92.0);
    let face = popup_face(ui, "cropGuides", crate::i18n::tr(mode_label), t.font(11.5), rgb(0xe6e6e6), pos2(face_x, r.center().y), false, live);
    let face = face.on_hover_text(crate::i18n::tr("When the guides show: always, only while the crop is dragged, or never"));
    egui::Popup::menu(&face).show(|ui| {
        for (k, l) in GUIDE_MODES {
            if menu_row(ui, &format!("cropGuides:{k}"), l, mode == k, true, 120.0, None) {
                app.ui.settings.classic_crop.guides = k.to_owned();
                ui.close();
            }
        }
    });

    // ★ Overlay :  [drawing] Thirds ⇕      O
    let r = row(ui, 30.0);
    let guide = current_guide(app);
    let orient = app.ui.crop_overlay_orient;
    shadow(ui, pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, "Overlay :", 11.5, rgb(0xbababa));
    let gr = Rect::from_min_size(pos2(r.left() + 83.0, r.center().y - 8.0), vec2(24.0, 16.0));
    guide_glyph(ui.painter(), gr, guide, orient, rgb(0xc8c8c8));
    let face = popup_face(ui, "cropOverlay", crate::i18n::tr(guide_label(guide)), t.font(11.5), rgb(0xe6e6e6), pos2(gr.right() + 7.0, r.center().y), false, live);
    let face = face.on_hover_text(crate::i18n::tr("The guide over the crop: O steps through them, Shift+O turns Triangle and Golden Spiral"));
    // the key that steps through the guides, as a keycap
    let cap = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(15.0, 15.0));
    ui.painter().rect(cap, CornerRadius::same(3), rgb(0x444444), Stroke::new(1.0, rgb(0x6a6a6a)), StrokeKind::Inside);
    ui.painter().text(cap.center(), Align2::CENTER_CENTER, "O", t.font(9.5), rgb(0xb0b0b0));
    egui::Popup::menu(&face).show(|ui| {
        for (g, l, k) in GUIDES {
            let draw = move |p: &egui::Painter, r: Rect| guide_glyph(p, r, g, orient, rgb(0xd0d0d0));
            if menu_row(ui, &format!("cropOverlay:{k}"), l, guide == g, true, 200.0, Some(&draw)) {
                set_guide(app, g);
                ui.close();
            }
        }
        ui.separator();
        let turns = matches!(guide, Guide::Std(CropOverlay::Triangle | CropOverlay::Spiral));
        if menu_row(ui, "cropOverlayOrient", "Flip Overlay (Shift+O)", false, turns, 200.0, None) {
            let _ = app.run("view.cropOverlayOrientation", json!({}));
        }
    });

    // ★ the size the crop gives: pixels, megapixels, share of the photo
    if let Some((w, h, share)) = crop_size(app, id) {
        let r = row(ui, 22.0);
        let text = format!("{w} × {h} px  ·  {:.1} MP  ·  {share}%", (w as f64 * h as f64) / 1e6);
        ui.painter().text(pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, &text, t.font(10.0), rgb(0xa4a4a4));
        register(ui, "cropSize", r);
        ui.ctx().data_mut(|dd| dd.insert_temp(egui::Id::unique("classic-crop-size-text"), text));
    }

    // Reset | Close
    let r = row(ui, 27.0);
    let foot = Rect::from_min_max(pos2(r.left() - 4.0, r.top()), pos2(r.right() + 4.0, r.bottom() + 8.0));
    ui.painter().rect_filled(foot, CornerRadius::ZERO, rgb(0x4b4b4b));
    ui.painter().line_segment([pos2(foot.left(), r.top() + 0.5), pos2(foot.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x000000)));
    ui.painter().line_segment([pos2(foot.left(), r.top() + 1.5), pos2(foot.right(), r.top() + 1.5)], Stroke::new(1.0, rgb(0x595959)));
    let font = t.font(12.0);
    let word = |ui: &mut egui::Ui, id: &str, text: &str, right: f32| -> egui::Response {
        let text = crate::i18n::tr(text);
        let w = ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x;
        let b = Rect::from_min_max(pos2(right - w - 4.0, r.top() + 3.0), pos2(right + 4.0, r.bottom() - 1.0));
        let resp = ui.interact(b, egui::Id::unique(("classic-crop-foot", id)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
        register(ui, format!("button:{id}"), b);
        text_shadowed(ui.painter(), pos2(right, r.center().y + 1.0), Align2::RIGHT_CENTER, text, font.clone(), if resp.hovered() { rgb(0xe8e8e8) } else { rgb(0xb9b9b9) });
        resp
    };
    let close = word(ui, "cropClose", "Close", r.right() - 8.0);
    ui.painter().line_segment([pos2(r.right() - 47.0, r.top() + 7.0), pos2(r.right() - 47.0, r.bottom() - 4.0)], Stroke::new(1.0, rgb(0x353535)));
    let reset = word(ui, "cropReset", "Reset", r.right() - 59.0).on_hover_text(crate::i18n::tr("Reset the crop and the angle (Cmd+Alt+R)"));
    if reset.clicked() && live {
        let _ = app.run("crop.reset", json!({}));
    }
    if close.clicked() && live {
        crop_frame_put_back(ui.ctx());
        let _ = app.run("tool.done", json!({}));
        if app.ui.right != RightPanel::Edit {
            let _ = app.run("panel.edit", json!({}));
        }
    }
}

/// The size photo `id` comes out at with its crop at full resolution, and the share of the photo's area it keeps (%).
pub(crate) fn crop_size(app: &LightcraftApp, id: PhotoId) -> Option<(u64, u64, u32)> {
    let p = app.session.catalog.photo(id)?;
    let mut d = DevelopSettings::clone(&*app.session.develop_of(id)?);
    if let Some(geometry) = app.crop_tool_preview().filter(|_| app.session.active() == Some(id)) {
        d.crop.geometry = geometry;
    }
    let (pw, ph) = (p.width.max(1) as usize, p.height.max(1) as usize);
    let (w, h) = lightcraft_pipeline::native_output_size(pw, ph, &d);
    let (w, h) = (w.round().max(1.0) as u64, h.round().max(1.0) as u64);
    let share = ((w as f64 * h as f64) / (pw as f64 * ph as f64) * 100.0).round().clamp(0.0, 999.0) as u32;
    Some((w, h, share))
}

/// Lightroom's square check box with its label at `at` (the box's left, the row's middle). Whether it was clicked.
fn classic_check(ui: &mut egui::Ui, id: &str, label: &str, on: bool, at: egui::Pos2) -> bool {
    let t = Tokens::get(ui.ctx());
    let label = crate::i18n::tr(label);
    let font = t.font(11.5);
    let w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE).size().x;
    let r = Rect::from_min_size(pos2(at.x, at.y - 10.0), vec2(24.0 + w, 20.0));
    let resp = ui.interact(r, egui::Id::unique(("classic-crop-check", id)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, label));
    register(ui, id.to_string(), r);
    let b = Rect::from_center_size(pos2(r.left() + 6.5, r.center().y), vec2(11.0, 11.0));
    if !lrc::paint(ui.painter(), if on { "DuskDarkCheckboxChecked" } else { "DuskDarkCheckbox" }, b.center() + vec2(1.0, 0.0), 1.0) {
        ui.painter().rect(b, CornerRadius::same(1), if on { rgb(0xc8c8c8) } else { rgb(0x3e3e3e) }, Stroke::new(1.0, rgb(0x262626)), StrokeKind::Inside);
        if on {
            let k = Stroke::new(1.6, rgb(0x1c1c1c));
            ui.painter().line(vec![pos2(b.left() + 2.5, b.center().y), pos2(b.left() + 4.8, b.bottom() - 2.8), pos2(b.right() - 2.5, b.top() + 2.5)], k);
        }
    }
    text_shadowed(ui.painter(), pos2(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, label, font, if resp.hovered() { rgb(0xe4e4e4) } else { rgb(0xbbbbbb) });
    resp.clicked()
}

// ------------------------------------------------------------------------------------------------ Transform

/// Lightroom Classic's Transform panel (Geometry under upstream's Crop panel): the Upright modes as buttons, Update or
/// the Guided guides, Constrain Crop, then the Transform sliders.
pub(crate) fn transform_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &DevelopSettings) {
    use lightcraft_develop::Upright;
    let modes = [
        (Upright::Off, "Off", "off"),
        (Upright::Auto, "Auto", "auto"),
        (Upright::Guided, "Guided", "guided"),
        (Upright::Level, "Level", "level"),
        (Upright::Vertical, "Vertical", "vertical"),
        (Upright::Full, "Full", "full"),
    ];
    let guided = d.geometry.upright == Upright::Guided;
    group_title(ui, t, "Upright");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 4 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (mode, label, key) in modes {
                if pill_button(ui, t, &format!("upright:{key}"), label, d.geometry.upright == mode).clicked() {
                    let r = app.run("geometry.upright", json!({"mode": mode}));
                    upright_note(app, ui.ctx(), r.as_ref().ok());
                    // Guided starts drawing guides on the photo; any other mode stops it
                    app.ui.tool = if mode == Upright::Guided { "guidedUpright".into() } else { String::new() };
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            if !guided && d.geometry.upright != Upright::Off && pill_button(ui, t, "uprightUpdate", "Update", false).clicked() {
                let mode = serde_json::to_value(d.geometry.upright).unwrap_or_default();
                let r = app.run("geometry.upright", json!({"mode": mode}));
                upright_note(app, ui.ctx(), r.as_ref().ok());
            }
            if guided {
                let drawing = app.ui.tool == "guidedUpright";
                if pill_button(ui, t, "uprightDraw", "Draw Guides", drawing).clicked() {
                    app.ui.tool = if drawing { String::new() } else { "guidedUpright".into() };
                }
                if !d.geometry.guides.is_empty() && pill_button(ui, t, "uprightClear", "Clear Guides", false).clicked() {
                    let _ = app.run("geometry.guides", json!({"guides": []}));
                }
            }
        });
        if guided {
            ui.label(
                egui::RichText::new(crate::i18n::tr_format!("{} of 4 guides — drag along lines that should be vertical or horizontal.", d.geometry.guides.len()))
                    .font(t.font(10.0))
                    .color(t.text_dim),
            );
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        let on = d.geometry.constrain_crop;
        if classic_check(ui, "check:transformConstrain", "Constrain Crop", on, pos2(r.left() + 2.0, r.center().y)) {
            let _ = app.run("develop.merge", json!({"settings": {"geometry": {"constrain_crop": !on}}, "label": "Constrain Crop"}));
        }
    });
    let ids: Vec<&'static str> = lightcraft_develop::controls::in_section(lightcraft_develop::Section::Geometry).filter(|c| c.id != "crop.angle").map(|c| c.id).collect();
    group_title_reset(app, ui, t, "Transform", &ids);
    for c in ids {
        edit::control(app, ui, d, c, true);
    }
}

/// Upright that found nothing to correct says why, as a note over the photo.
fn upright_note(app: &mut LightcraftApp, ctx: &egui::Context, result: Option<&serde_json::Value>) {
    if let Some(note) = result.and_then(|r| r.get("note")).and_then(serde_json::Value::as_str) {
        app.toast_for(ctx, note.to_string(), 8.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_guides_are_centred_boxes_inside_the_crop_without_its_own_ratio() {
        for (w, h) in [(3.0f32, 2.0f32), (2.0, 3.0), (1.0, 1.0), (16.0, 9.0)] {
            let paths = aspect_paths(w, h);
            assert!(!paths.is_empty());
            for l in &paths {
                assert_eq!(l.len(), 5, "a closed box");
                let (u0, v0) = l[0];
                let (u1, v1) = l[2];
                assert!((0.0..=1.0001).contains(&u0) && (0.0..=1.0001).contains(&u1) && (0.0..=1.0001).contains(&v0) && (0.0..=1.0001).contains(&v1));
                // centred, and touching two opposite sides
                assert!(((u0 + u1) / 2.0 - 0.5).abs() < 1e-4 && ((v0 + v1) / 2.0 - 0.5).abs() < 1e-4, "{l:?}");
                assert!((u1 - u0 - 1.0).abs() < 1e-4 || (v1 - v0 - 1.0).abs() < 1e-4, "{l:?}");
                // in pixels the box is one of the ratios, turned like the crop
                let r = (u1 - u0) * w / ((v1 - v0) * h);
                assert!(ASPECT_GUIDES.iter().any(|(a, b)| ((if w >= h { a / b } else { b / a }) - r).abs() < 1e-3), "{r}");
                assert!((r - w / h).abs() / (w / h) >= 0.01, "the crop's own ratio is left out");
            }
        }
        // a 3:2 crop leaves 3:2 out
        assert_eq!(aspect_paths(3.0, 2.0).len(), ASPECT_GUIDES.len() - 1);
    }

    #[test]
    fn typed_ratios_read_as_crop_aspect_takes_them() {
        assert_eq!(custom_ratio("3", "2"), Some((3.0, 2.0)));
        assert_eq!(custom_ratio(" 2,5 ", "1"), Some((2.5, 1.0)));
        assert_eq!(custom_ratio("0", "2"), None);
        assert_eq!(custom_ratio("-3", "2"), None);
        assert_eq!(custom_ratio("a", "2"), None);
        assert_eq!(custom_ratio("1000", "1"), None, "past the crop's ratio limit");
        assert_eq!(custom_ratio("1001", "2"), None);
    }

    #[test]
    fn ratios_match_in_either_orientation() {
        assert!(same_ratio(Some((400, 500)), 4.0, 5.0));
        assert!(same_ratio(Some((500, 400)), 4.0, 5.0));
        assert!(!same_ratio(Some((300, 200)), 4.0, 5.0));
        assert!(!same_ratio(None, 1.0, 1.0));
    }
}
