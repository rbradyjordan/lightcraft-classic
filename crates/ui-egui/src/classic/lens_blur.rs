//! Lightroom Classic's Lens Blur panel under the Classic shell, and its tools on the photo.
//!
//! Lightroom's rows, from its own panel definition (Develop module, Lightroom Classic 15): Apply, Blur Amount, the
//! Bokeh row (Circle, Bubble, 5-Blade, Ring, Anamorphic), Boost, Cat Eye, Focal Range (the Subject and point focus
//! buttons over a slider with four handles, Near … Far), Visualize Depth, and Brush Refinement. LightCraft Classic's
//! Focal Range slider shows the photo's depth histogram under its handles; the handles speak Lightroom's 0 (nearest) ..
//! 100 (farthest) depth scale ([`lightcraft_pipeline::lens_blur::DepthScale`]). Upstream's Lens Blur section (and its
//! Transition slider, which the outer handles stand in for here) is unchanged outside the Classic shell.

use super::{json, DevelopSettings, LightcraftApp, Tokens, register, edit, group_title, vec2, Sense, pos2, lrc, Stroke, rgb, text_shadowed, Align2, Rect, CornerRadius, StrokeKind, Color32, layout};
use crate::panels::detail::CanvasMap;
use crate::state::RightPanel;
use lightcraft_develop::Bokeh;
use lightcraft_pipeline::lens_blur::{DepthView, focal_range, ramp_of};
use std::sync::Arc;

/// Visualize Depth: on for the session, as Lightroom's checkbox.
fn visualize_id() -> egui::Id {
    egui::Id::unique("classicLensBlurVisualize")
}

/// Whether Visualize Depth is ticked.
pub(crate) fn visualize_on(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(visualize_id())).unwrap_or(false)
}

/// The tool on the photo that picks the focus by depth (Lightroom's crosshair button).
pub(crate) const POINT_TOOL: &str = "lensBlurPoint";

/// The photo's depth map, decoded once per map (the panel and the loupe ask every frame).
fn depth_view(ctx: &egui::Context, d: &DevelopSettings) -> Option<Arc<DepthView>> {
    let depth = d.lens_blur.depth.as_ref()?;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (depth.side, &depth.data).hash(&mut h);
        h.finish()
    };
    let id = egui::Id::unique("classicLensBlurDepth");
    if let Some((k, v)) = ctx.data(|m| m.get_temp::<(u64, Arc<DepthView>)>(id))
        && k == key
    {
        return Some(v);
    }
    let v = Arc::new(DepthView::of(d)?);
    ctx.data_mut(|m| m.insert_temp(id, (key, v.clone())));
    Some(v)
}

/// The Lens Blur panel's body.
pub(crate) fn lens_blur_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &DevelopSettings) {
    let b = &d.lens_blur;
    let on = b.enabled;
    let tool_before = app.ui.tool.clone();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 2, bottom: 4 }).show(ui, |ui| {
        let mut v = on;
        let r = ui.checkbox(&mut v, egui::RichText::new(crate::i18n::tr("Apply")).font(t.font(10.5)));
        register(ui, "classicLensBlur:apply", r.rect);
        if r.changed() {
            let mut patch = json!({"enabled": v});
            // switched on the first time: Lightroom's starting amount
            if v && b.amount == 0.0 {
                patch["amount"] = json!(50.0);
            }
            let _ = app.run("develop.merge", json!({"settings": {"lens_blur": patch}, "label": "Lens Blur"}));
        }
    });
    edit::control(app, ui, d, "lensBlur.amount", on);
    bokeh_row(app, ui, t, b, on);
    edit::control(app, ui, d, "lensBlur.boost", on);
    edit::control(app, ui, d, "lensBlur.catEye", on);
    group_title(ui, t, "Focal Range");
    focal_range_row(app, ui, t, d, on);
    let view = depth_view(ui.ctx(), d);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 4, bottom: 2 }).show(ui, |ui| {
        let mut vis = visualize_on(ui.ctx());
        let r = ui.add_enabled(on && view.is_some(), egui::Checkbox::new(&mut vis, egui::RichText::new(crate::i18n::tr("Visualize Depth")).font(t.font(10.5))));
        register(ui, "classicLensBlur:visualize", r.rect);
        if r.changed() {
            ui.ctx().data_mut(|m| m.insert_temp(visualize_id(), vis));
        }
    });
    brush_refinement(app, ui, t, b);
    // the point tool works only while the blur is on and the map is there
    if (!on || view.is_none()) && app.ui.tool == POINT_TOOL && !ui.is_sizing_pass() {
        app.ui.tool.clear();
    }
    // The panels show under an open tool drawer (Crop, Healing, Red Eye, Masking, the profile browser), but the
    // loupe hands the pointer to that tool: a Lens Blur tool picked here (Focus, Blur, the point focus) closes the
    // drawer, as Lightroom Classic's does, or its strokes would go to the drawer's tool and never reach Lens Blur.
    if !ui.is_sizing_pass() && is_tool(&app.ui.tool) && app.ui.tool != tool_before && app.ui.right != RightPanel::Edit {
        let tool = std::mem::take(&mut app.ui.tool);
        let _ = app.run("panel.edit", json!({}));
        app.ui.tool = tool;
    }
}

/// Whether `tool` is one of Lens Blur's tools on the photo (its brushes, the point focus, upstream's shape).
pub(crate) fn is_tool(tool: &str) -> bool {
    tool.starts_with("lensBlur")
}

/// Brush Refinement: Lightroom's collapsed group; open, upstream's Focus / Blur brushes and their sliders.
fn brush_refinement(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, b: &lightcraft_develop::LensBlur) {
    let id = egui::Id::unique("classicLensBlurBrushesOpen");
    let open = ui.ctx().data(|m| m.get_temp::<bool>(id)).unwrap_or(false) || app.ui.tool == "lensBlurFocus" || app.ui.tool == "lensBlurBlur";
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    register(ui, "classicLensBlur:brushRefinement", r);
    let p = ui.painter();
    let icon = if resp.is_pointer_button_down_on() { "BrushRefinementDown" } else if resp.hovered() { "BrushRefinementOver" } else { "BrushRefinement" };
    let ic = pos2(r.left() + 18.0, r.center().y);
    if !lrc::paint(p, icon, ic, 0.8) {
        // a brush: its handle and its tip
        p.line_segment([ic + vec2(-6.0, 6.0), ic + vec2(3.0, -3.0)], Stroke::new(2.0, rgb(0xb4b4b4)));
        p.circle_filled(ic + vec2(4.5, -4.5), 3.0, rgb(0xb4b4b4));
    }
    text_shadowed(p, pos2(r.left() + 34.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Brush Refinement"), t.font(10.5), rgb(0xc8c8c8));
    let s = 3.5;
    let (tx, cy) = (r.right() - 14.0, r.center().y);
    let tri = if open {
        vec![pos2(tx - s, cy - s * 0.6), pos2(tx + s, cy - s * 0.6), pos2(tx, cy + s * 0.7)]
    } else {
        vec![pos2(tx + s * 0.6, cy - s), pos2(tx + s * 0.6, cy + s), pos2(tx - s * 0.7, cy)]
    };
    p.add(egui::Shape::convex_polygon(tri, rgb(0xa0a0a0), Stroke::NONE));
    if resp.clicked() {
        ui.ctx().data_mut(|m| m.insert_temp(id, !open));
        if open && app.ui.tool.starts_with("lensBlur") && app.ui.tool != POINT_TOOL {
            app.ui.tool.clear();
        }
    }
    if open {
        edit::lens_blur_brush(app, ui, b);
    }
}

/// The Bokeh row: one tile per shape, each showing it, the chosen one lit.
fn bokeh_row(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, b: &lightcraft_develop::LensBlur, on: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let name_w = (r.width() * 0.24).clamp(56.0, 90.0);
    let ink = if on { rgb(0xc8c8c8) } else { rgb(0x7c7c7c) };
    text_shadowed(ui.painter(), pos2(r.left() + 6.0 + name_w, r.center().y), Align2::RIGHT_CENTER, crate::i18n::tr("Bokeh"), t.font(10.5), ink);
    let (tw, gap) = (30.0, 5.0);
    let left = r.left() + 6.0 + name_w + 10.0;
    for (i, shape) in Bokeh::ALL.into_iter().enumerate() {
        let tile = Rect::from_min_size(pos2(left + i as f32 * (tw + gap), r.top() + 3.0), vec2(tw, 24.0));
        if tile.right() > r.right() - 2.0 {
            break;
        }
        let name = shape_name(shape);
        let resp = ui.interact(tile, ui.scope_id().with(("classicLensBlurBokeh", i)), if on { Sense::click() } else { Sense::hover() });
        register(ui, format!("classicLensBlur:bokeh:{name}"), tile);
        let chosen = b.bokeh == shape;
        let p = ui.painter();
        let fill = if chosen { rgb(0x4c4c4c) } else if resp.hovered() && on { rgb(0x3c3c3c) } else { rgb(0x333333) };
        p.rect(tile, CornerRadius::same(3), fill, Stroke::new(1.0, if chosen { rgb(0x9a9a9a) } else { rgb(0x262626) }), StrokeKind::Inside);
        let glyph = if !on { rgb(0x6c6c6c) } else if chosen { rgb(0xf0f0f0) } else { rgb(0xb0b0b0) };
        paint_bokeh(p, tile.shrink2(vec2(7.0, 4.0)), shape, glyph);
        let resp = resp.on_hover_text(crate::i18n::tr(shape.label()));
        if on && resp.clicked() && !chosen {
            let _ = app.run("develop.merge", json!({"settings": {"lens_blur": {"bokeh": name}}, "label": "Lens Blur Bokeh"}));
        }
    }
}

/// A Bokeh shape's stored name.
fn shape_name(b: Bokeh) -> &'static str {
    match b {
        Bokeh::Circle => "circle",
        Bokeh::Bubble => "bubble",
        Bokeh::Blade => "blade",
        Bokeh::Ring => "ring",
        Bokeh::Anamorphic => "anamorphic",
    }
}

/// A Bokeh shape's picture in `r`.
fn paint_bokeh(p: &egui::Painter, r: Rect, b: Bokeh, ink: Color32) {
    let c = r.center();
    let rad = r.height().min(r.width()) * 0.5;
    match b {
        Bokeh::Circle => {
            p.circle_filled(c, rad, ink);
        }
        Bokeh::Bubble => {
            p.circle_filled(c, rad, ink.gamma_multiply(0.35));
            p.circle_stroke(c, rad - 0.8, Stroke::new(1.6, ink));
        }
        Bokeh::Blade => {
            let pts: Vec<egui::Pos2> = (0..5)
                .map(|k| {
                    let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::TAU / 5.0;
                    pos2(c.x + rad * 1.08 * a.cos(), c.y + rad * 1.08 * a.sin() + 0.6)
                })
                .collect();
            p.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
        }
        Bokeh::Ring => {
            p.circle_stroke(c, rad - 1.6, Stroke::new(3.2, ink));
        }
        Bokeh::Anamorphic => {
            let pts: Vec<egui::Pos2> = (0..40)
                .map(|k| {
                    let a = k as f32 / 40.0 * std::f32::consts::TAU;
                    pos2(c.x + rad * 0.62 * a.cos(), c.y + rad * a.sin())
                })
                .collect();
            p.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
        }
    }
}

/// Where the Focal Range slider's handles are being dragged: the handle (0..3, 4 the band between the inner
/// two), the range at the press, and the depth scale value under the press.
#[derive(Clone, Copy)]
struct RangeDrag {
    handle: usize,
    start: [f64; 4],
    u0: f64,
}

/// Focal Range: the Subject and point buttons, the slider over the depth histogram, Near … Far.
#[allow(clippy::cognitive_complexity)] // One row of Lightroom's panel: buttons, the histogram slider and its labels.
fn focal_range_row(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &DevelopSettings, on: bool) {
    let b = &d.lens_blur;
    let view = depth_view(ui.ctx(), d);
    let range = focal_range(d);
    // the buttons
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let name_w = (row.width() * 0.24).clamp(56.0, 90.0);
    let usable = on && view.is_some();
    let buttons = [("subject", "SubjectFocus", "Focus on the subject"), ("point", "CrossHairs", "Click or drag on the photo to set what is in focus")];
    for (i, (key, icon, tip)) in buttons.into_iter().enumerate() {
        let r = Rect::from_center_size(pos2(row.left() + 6.0 + name_w + 22.0 + i as f32 * 32.0, row.center().y), vec2(26.0, 24.0));
        let resp = ui.interact(r, ui.scope_id().with(("classicLensBlurFocusBtn", key)), if usable { Sense::click() } else { Sense::hover() });
        register(ui, format!("classicLensBlur:{key}"), r);
        let lit = match key {
            "subject" => b.focus_range.is_none(),
            _ => app.ui.tool == POINT_TOOL,
        };
        let p = ui.painter();
        if lit && usable {
            p.rect(r, CornerRadius::same(3), rgb(0x505050), Stroke::new(1.0, rgb(0x8a8a8a)), StrokeKind::Inside);
        }
        let state = if resp.is_pointer_button_down_on() { "Down" } else if resp.hovered() && usable { "Over" } else { "" };
        let painted = lrc::paint_tinted(p, &format!("{icon}{state}"), r.center(), 0.9, if usable { Color32::WHITE } else { Color32::from_gray(110) });
        if !painted {
            let ink = if usable { rgb(0xc8c8c8) } else { rgb(0x6c6c6c) };
            let c = r.center();
            if key == "subject" {
                // a figure in a frame
                p.circle_stroke(c + vec2(0.0, -3.0), 3.0, Stroke::new(1.3, ink));
                p.line_segment([c + vec2(-5.5, 7.0), c + vec2(0.0, 1.5)], Stroke::new(1.3, ink));
                p.line_segment([c + vec2(5.5, 7.0), c + vec2(0.0, 1.5)], Stroke::new(1.3, ink));
            } else {
                p.circle_stroke(c, 6.0, Stroke::new(1.3, ink));
                for (a, z) in [(vec2(-9.0, 0.0), vec2(-3.0, 0.0)), (vec2(9.0, 0.0), vec2(3.0, 0.0)), (vec2(0.0, -9.0), vec2(0.0, -3.0)), (vec2(0.0, 9.0), vec2(0.0, 3.0))] {
                    p.line_segment([c + a, c + z], Stroke::new(1.3, ink));
                }
            }
        }
        let resp = resp.on_hover_text(crate::i18n::tr(tip));
        if usable && resp.clicked() {
            if key == "subject" {
                if b.focus_range.is_some() {
                    let _ = app.run("develop.merge", json!({"settings": {"lens_blur": {"focus_range": null}}, "label": "Lens Blur Focus"}));
                }
                if app.ui.tool == POINT_TOOL {
                    app.ui.tool.clear();
                }
            } else if app.ui.tool == POINT_TOOL {
                app.ui.tool.clear();
            } else {
                app.ui.tool = POINT_TOOL.into();
            }
        }
    }
    // the slider
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click_and_drag());
    let r = Rect::from_min_max(pos2(outer.left() + 12.0, outer.top() + 2.0), pos2(outer.right() - 12.0, outer.top() + 34.0));
    register(ui, "classicLensBlur:focalRange", r);
    let p = ui.painter();
    p.rect(r, CornerRadius::same(2), rgb(0x2a2a2a), Stroke::new(1.0, rgb(0x1e1e1e)), StrokeKind::Inside);
    let (Some(view), true) = (view.as_ref(), on) else {
        let text = if !on {
            crate::i18n::tr("Apply Lens Blur to see the photo's depth")
        } else if !lightcraft_engine::classic_scene::depth_installed() {
            crate::i18n::tr("Depth needs the depth model: Setup Assistant, in the Help menu")
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
            crate::i18n::tr("Finding the depth…")
        };
        p.text(r.center(), Align2::CENTER_CENTER, text, t.font(10.0), rgb(0x8a8a8a));
        near_far(p, t, outer, r);
        return;
    };
    let sc = &view.scale;
    // x across the slider is the depth itself, nearest at the left (0..1 ↔ depth 1..0)
    let x_of_u = |u: f64| -> f32 {
        let d = sc.d(u.clamp(0.0, 100.0) as f32);
        r.left() + (1.0 - d) * r.width()
    };
    let u_of_x = |x: f32| -> f64 { f64::from(sc.u(1.0 - ((x - r.left()) / r.width()).clamp(0.0, 1.0))) };
    // the histogram, 96 columns
    const COLS: usize = 96;
    let mut hist = [0u32; COLS];
    for v in &view.depth {
        let x = ((1.0 - v.clamp(0.0, 1.0)) * COLS as f32) as usize;
        hist[x.min(COLS - 1)] += 1;
    }
    let top = hist.iter().copied().max().unwrap_or(1).max(1) as f32;
    let rng = range.unwrap_or([0.0, 0.0, 100.0, 100.0]);
    let coc_at = |u: f64| -> f32 {
        if u < rng[1] {
            ((rng[1] - u) / (rng[1] - rng[0]).max(1.0)).clamp(0.0, 1.0) as f32
        } else if u > rng[2] {
            ((u - rng[2]) / (rng[3] - rng[2]).max(1.0)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    };
    let cw = r.width() / COLS as f32;
    for (i, n) in hist.iter().enumerate() {
        if *n == 0 {
            continue;
        }
        let h = (*n as f32 / top).sqrt() * (r.height() - 4.0);
        let x0 = r.left() + i as f32 * cw;
        let sharp = 1.0 - coc_at(u_of_x(x0 + cw * 0.5));
        let g = (0x5a as f32 + (0xc4 - 0x5a) as f32 * sharp) as u8;
        p.rect_filled(Rect::from_min_max(pos2(x0, r.bottom() - 2.0 - h), pos2(x0 + cw, r.bottom() - 2.0)), 0.0, Color32::from_gray(g));
    }
    // the focus trapezoid over it
    let xs = rng.map(x_of_u);
    let (y_hi, y_lo) = (r.top() + 3.0, r.bottom() - 2.0);
    let line = vec![pos2(r.left(), y_lo), pos2(xs[0], y_lo), pos2(xs[1], y_hi), pos2(xs[2], y_hi), pos2(xs[3], y_lo), pos2(r.right(), y_lo)];
    p.add(egui::Shape::line(line, Stroke::new(1.2, rgb(0xe8e8e8))));
    // the handles under the slider: the full-focus ones filled, the no-focus ones hollow
    let hy = r.bottom() + 6.0;
    for (i, x) in xs.iter().enumerate() {
        let tri = vec![pos2(*x, r.bottom() + 1.0), pos2(x + 5.0, hy + 4.0), pos2(x - 5.0, hy + 4.0)];
        if i == 1 || i == 2 {
            p.add(egui::Shape::convex_polygon(tri, rgb(0xd8d8d8), Stroke::new(1.0, rgb(0x1a1a1a))));
        } else {
            p.add(egui::Shape::closed_line(tri, Stroke::new(1.2, rgb(0xd8d8d8))));
        }
        register(ui, format!("classicLensBlur:focalRange:{i}"), Rect::from_center_size(pos2(*x, hy), vec2(12.0, 12.0)));
    }
    near_far(p, t, outer, r);
    // dragging a handle, or the band between the inner two
    let drag_id = ui.scope_id().with("classicLensBlurRangeDrag");
    if resp.drag_started()
        && let Some(q) = ui.input(|i| i.pointer.press_origin())
    {
        let near = xs.iter().enumerate().map(|(i, x)| (i, (x - q.x).abs())).min_by(|a, b| a.1.total_cmp(&b.1));
        let handle = match near {
            Some((i, dist)) if dist < 8.0 => i,
            _ if q.x > xs[1] && q.x < xs[2] => 4,
            Some((i, _)) => i,
            None => 4,
        };
        ui.ctx().data_mut(|m| m.insert_temp(drag_id, RangeDrag { handle, start: rng, u0: u_of_x(q.x) }));
        let _ = app.run("develop.beginInteraction", json!({"label": "Lens Blur Focal Range"}));
    }
    if resp.dragged()
        && let (Some(g), Some(q)) = (ui.ctx().data(|m| m.get_temp::<RangeDrag>(drag_id)), resp.interact_pointer_pos())
    {
        let u = u_of_x(q.x);
        let mut nr = g.start;
        if g.handle == 4 {
            let du = u - g.u0;
            nr = nr.map(|v| v + du);
        } else {
            // a handle stays between its neighbours
            let lo = if g.handle == 0 { -100.0 } else { g.start[g.handle - 1] };
            let hi = if g.handle == 3 { 200.0 } else { g.start[g.handle + 1] };
            // the outer handles past the slider's ends: the ramp keeps going
            let u = match g.handle {
                0 if q.x < r.left() => -f64::from(r.left() - q.x) / f64::from(r.width()) * 100.0,
                3 if q.x > r.right() => 100.0 + f64::from(q.x - r.right()) / f64::from(r.width()) * 100.0,
                _ => u,
            };
            nr[g.handle] = u.clamp(lo, hi);
        }
        let _ = app.run("develop.merge", json!({"settings": {"lens_blur": {"focus_range": nr}}, "label": "Lens Blur Focal Range"}));
    }
    if resp.drag_stopped() && ui.ctx().data(|m| m.get_temp::<RangeDrag>(drag_id)).is_some() {
        ui.ctx().data_mut(|m| m.remove::<RangeDrag>(drag_id));
        let _ = app.run("develop.endInteraction", json!({}));
    }
    // a double-click goes back to the subject
    if resp.double_clicked() && b.focus_range.is_some() {
        let _ = app.run("develop.merge", json!({"settings": {"lens_blur": {"focus_range": null}}, "label": "Lens Blur Focus"}));
    }
}

/// Near and Far under the slider's ends.
fn near_far(p: &egui::Painter, t: &Tokens, outer: Rect, r: Rect) {
    let y = outer.bottom() - 8.0;
    p.text(pos2(r.left(), y), Align2::LEFT_CENTER, crate::i18n::tr("Near"), t.font(9.5), rgb(0x9a9a9a));
    p.text(pos2(r.right(), y), Align2::RIGHT_CENTER, crate::i18n::tr("Far"), t.font(9.5), rgb(0x9a9a9a));
}

/// The focal range a point or a dragged box on the photo gives: the depths there, with ramps kept from `now`.
fn range_from_depths(mut us: Vec<f64>, now: [f64; 4]) -> Option<[f64; 4]> {
    us.retain(|u| u.is_finite());
    if us.is_empty() {
        return None;
    }
    us.sort_by(f64::total_cmp);
    let at = |q: f64| us[((us.len() - 1) as f64 * q).round() as usize];
    let (mut lo, mut hi) = (at(0.05), at(0.95));
    // a point: a little either side of it
    if hi - lo < 10.0 {
        let m = (lo + hi) * 0.5;
        (lo, hi) = (m - 5.0, m + 5.0);
    }
    let (near, far) = ((now[1] - now[0]).max(1.0), (now[3] - now[2]).max(1.0));
    Some([lo - near, lo, hi, hi + far])
}

/// The point focus tool on the photo: a click focuses on the depth under it, a drag on the depths in the box.
pub(crate) fn point_tool(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, map: &CanvasMap, d: &DevelopSettings) {
    let Some(view) = depth_view(ui.ctx(), d) else { return };
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let now = focal_range(d).unwrap_or_else(|| {
        let ramp = ramp_of(d.lens_blur.transition);
        [-ramp, 0.0, 50.0, 50.0 + ramp]
    });
    let u_at = |q: egui::Pos2| {
        let n = map.norm(q);
        f64::from(view.scale.u(view.at(n.x, n.y)))
    };
    let press = ui.input(|i| i.pointer.press_origin());
    if resp.dragged()
        && let (Some(a), Some(b)) = (press, resp.interact_pointer_pos())
    {
        let p = ui.painter_at(map.rect());
        let r = Rect::from_two_pos(a, b);
        p.rect_stroke(r, 0.0, Stroke::new(2.5, Color32::from_black_alpha(140)), StrokeKind::Middle);
        p.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Middle);
    }
    let picked = if resp.clicked() {
        resp.interact_pointer_pos().and_then(|q| range_from_depths(vec![u_at(q)], now))
    } else if resp.drag_stopped() {
        match (press, resp.interact_pointer_pos()) {
            (Some(a), Some(b)) => {
                let r = Rect::from_two_pos(a, b);
                let us: Vec<f64> = (0..24 * 24).map(|i| u_at(pos2(r.left() + (i % 24) as f32 / 23.0 * r.width(), r.top() + (i / 24) as f32 / 23.0 * r.height()))).collect();
                range_from_depths(us, now)
            }
            _ => None,
        }
    } else {
        None
    };
    if let Some(nr) = picked {
        let _ = app.run("develop.merge", json!({"settings": {"lens_blur": {"focus_range": nr}}, "label": "Lens Blur Focus"}));
    }
}

/// Visualize Depth over the photo: near warm, far cool, what is in focus lit, with Brush Refinement on top (a Focus
/// stroke lit as in focus, a Blur stroke taken out of it, as the blur treats them). Drawn through `map`, so it follows
/// the crop, the rotation and the zoom.
pub(crate) fn loupe_overlay(app: &LightcraftApp, ui: &egui::Ui, map: &CanvasMap, d: &DevelopSettings, clip: Rect) {
    if !d.lens_blur.enabled || !visualize_on(ui.ctx()) || !layout::on(app) {
        return;
    }
    let Some(view) = depth_view(ui.ctx(), d) else { return };
    let rng = focal_range(d).unwrap_or([0.0, 0.0, 100.0, 100.0]);
    let b = &d.lens_blur;
    // the picture's grid, in the photo's proportions (one normalized unit across and down, on screen)
    let (w, h) = {
        let o = map.screen(lightcraft_geom::Point::new(0.0, 0.0));
        let x = map.screen(lightcraft_geom::Point::new(1.0, 0.0)).distance(o).max(1.0);
        let y = map.screen(lightcraft_geom::Point::new(0.0, 1.0)).distance(o).max(1.0);
        let k = 256.0 / x.max(y);
        (((x * k).round() as usize).clamp(8, 256), ((y * k).round() as usize).clamp(8, 256))
    };
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h_ = std::collections::hash_map::DefaultHasher::new();
        (Arc::as_ptr(&view) as usize, rng.map(f64::to_bits), w, h).hash(&mut h_);
        for k in b.focus_strokes.iter().chain(&b.blur_strokes) {
            (k.points.len(), k.size.to_bits(), k.feather.to_bits(), k.flow.to_bits(), k.density.to_bits(), k.erase).hash(&mut h_);
            k.points.iter().for_each(|p| (p.x.to_bits(), p.y.to_bits()).hash(&mut h_));
            k.pressure.iter().for_each(|p| p.to_bits().hash(&mut h_));
        }
        b.focus_strokes.len().hash(&mut h_);
        h_.finish()
    };
    let id = egui::Id::unique("classicLensBlurVisualizeTex");
    let tex = match ui.ctx().data(|m| m.get_temp::<(u64, egui::TextureHandle)>(id)) {
        Some((k, t)) if k == key => t,
        _ => {
            let (focus, blur) = lightcraft_pipeline::lens_blur::brush_coverage(d, w, h);
            let at = |p: &Option<lightcraft_raster::Plane>, i: usize| p.as_ref().and_then(|p| p.data.get(i)).map_or(0.0, |v| v.clamp(0.0, 1.0));
            let pixels: Vec<Color32> = (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let z = view.at((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
                    let u = f64::from(view.scale.u(z));
                    let far = (u / 100.0).clamp(0.0, 1.0) as f32;
                    // near: amber, far: deep blue
                    let lerp = |a: f32, b: f32| a + (b - a) * far;
                    let (mut cr, mut cg, mut cb) = (lerp(250.0, 40.0), lerp(178.0, 70.0), lerp(60.0, 190.0));
                    let inside = u >= rng[1] && u <= rng[2];
                    let ramp = !inside && u > rng[0] && u < rng[3];
                    let lift = if inside { 0.6 } else if ramp { 0.25 } else { 0.0 };
                    // the Focus brush keeps what it paints in focus, the Blur brush takes it out (last word)
                    let lift = f32::max(lift, 0.6 * at(&focus, i)) * (1.0 - at(&blur, i));
                    cr += (255.0 - cr) * lift;
                    cg += (255.0 - cg) * lift;
                    cb += (255.0 - cb) * lift;
                    Color32::from_rgb(cr as u8, cg as u8, cb as u8)
                })
                .collect();
            let img = egui::ColorImage::new([w, h], pixels);
            let t = ui.ctx().load_texture("classic-lens-blur-depth", img, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|m| m.insert_temp(id, (key, t.clone())));
            t
        }
    };
    // a grid of the photo's normalized coordinates, each through the map
    const N: usize = 24;
    let mut mesh = egui::Mesh::with_texture(tex.id());
    for j in 0..=N {
        for i in 0..=N {
            let (u, v) = (i as f32 / N as f32, j as f32 / N as f32);
            let at = map.screen(lightcraft_geom::Point::new(f64::from(u), f64::from(v)));
            mesh.vertices.push(egui::epaint::Vertex { pos: at, uv: pos2(u, v), color: Color32::WHITE });
        }
    }
    let w = (N + 1) as u32;
    for j in 0..N as u32 {
        for i in 0..N as u32 {
            let a = j * w + i;
            mesh.add_triangle(a, a + 1, a + w);
            mesh.add_triangle(a + 1, a + w + 1, a + w);
        }
    }
    ui.painter_at(clip.intersect(map.rect())).add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A click focuses a little either side of the depth under it, a box on the depths inside it; the ramps the
    /// range had stay.
    #[test]
    fn a_point_or_a_box_sets_the_focal_range() {
        let now = [-80.0, 0.0, 30.0, 110.0];
        assert_eq!(range_from_depths(vec![40.0], now), Some([-45.0, 35.0, 45.0, 125.0]));
        let us: Vec<f64> = (0..=100).map(f64::from).collect();
        assert_eq!(range_from_depths(us, now), Some([-75.0, 5.0, 95.0, 175.0]));
        assert_eq!(range_from_depths(vec![f64::NAN], now), None);
        assert_eq!(range_from_depths(vec![], now), None);
    }

    #[test]
    fn every_bokeh_has_its_stored_name() {
        for b in Bokeh::ALL {
            let v: Bokeh = serde_json::from_value(json!(shape_name(b))).unwrap();
            assert_eq!(v, b);
        }
    }
}
