//! Lightroom's Snapshots and History panels, in Develop's left column (and in the clock's window): plain 19-pt rows
//! on the panel body. History lists the newest step first; a step that moved one slider shows by how much and where
//! it ended, in two dim columns on the right ("Exposure  +0.35  0.35"); the step the photo is at is lit and the steps
//! after it (Go to History Step went back) are dim. Snapshots are the photo's named versions.

use egui::{Align2, Rect, Sense, Stroke, pos2, vec2};
use lightcraft_catalog::PhotoId;
use serde_json::json;

use super::{rgb, text_shadowed};
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

const ROW_H: f32 = 19.0;

/// One row: the name on the left, up to two numbers on the right; `lit` the row in force, `dim` one undone.
fn row(ui: &mut egui::Ui, t: &Tokens, id: &str, name: &str, numbers: [Option<&str>; 2], lit: bool, dim: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    register(ui, id, r);
    let p = ui.painter();
    if lit {
        p.rect_filled(r, 0.0, rgb(0x6a6a6a));
    } else if resp.hovered() {
        p.rect_filled(r, 0.0, rgb(0x5a5a5a));
    }
    let ink = if lit {
        rgb(0xf0f0f0)
    } else if dim {
        rgb(0x8a8a8a)
    } else {
        rgb(0xd2d2d2)
    };
    let numbers_w = if numbers.iter().any(Option::is_some) { 104.0 } else { 0.0 };
    let clip = Rect::from_min_max(r.min, pos2(r.right() - numbers_w - 4.0, r.bottom()));
    let g = p.layout_no_wrap(name.to_string(), t.font(11.0), ink);
    p.with_clip_rect(clip).galley(pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, ink);
    let num_ink = if lit { rgb(0xd8d8d8) } else { rgb(0x9c9c9c) };
    if let Some(delta) = numbers[0] {
        p.text(pos2(r.right() - 58.0, r.center().y), Align2::RIGHT_CENTER, delta, t.font(10.5), num_ink);
    }
    if let Some(value) = numbers[1] {
        p.text(pos2(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, value, t.font(10.5), num_ink);
    }
    resp
}

/// The History panel's body for photo `id`: newest step first. `salt` keeps two copies apart (the left column and
/// the clock's window).
pub(super) fn history_body(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, id: PhotoId, salt: &str) {
    let steps = lightcraft_engine::classic_history::steps(&app.session, id);
    let cursor = app.session.catalog.photo(id).and_then(|p| p.history_index());
    let interactive = ui.is_enabled() && app.session.active() == Some(id);
    let mut go = None;
    ui.add_space(2.0);
    for (i, s) in steps.iter().enumerate().rev() {
        let label = crate::i18n::history_label(s["label"].as_str().unwrap_or_default(), &app.session.presets);
        let lit = cursor == Some(i);
        let dim = cursor.is_some_and(|c| i > c);
        let rid = if salt.is_empty() { format!("classicHistory:{i}") } else { format!("classicHistory:{salt}:{i}") };
        let resp = row(ui, t, &rid, &label, [s["delta"].as_str(), s["value"].as_str()], lit, dim);
        if resp.clicked() && interactive && !lit {
            go = Some(i);
        }
    }
    if steps.is_empty() {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
        text_shadowed(ui.painter(), pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("No history"), t.font(11.0), rgb(0x8a8a8a));
    }
    ui.add_space(2.0);
    if let Some(i) = go
        && let Err(e) = app.run("history.restore", json!({"index": i}))
    {
        app.toast(ui.ctx(), e);
    }
}

/// The Snapshots panel's body: the photo's named versions by name, the one the photo matches lit. A click restores
/// one; a right-click updates or deletes it.
pub(super) fn snapshots_body(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, id: PhotoId, salt: &str) {
    let Some(p) = app.session.catalog.photo(id).cloned() else { return };
    let interactive = ui.is_enabled() && app.session.active() == Some(id);
    let mut shown: Vec<(usize, &lightcraft_catalog::Version)> = p.versions.iter().enumerate().filter(|(_, v)| !v.auto).collect();
    shown.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    let mut run: Option<(&str, serde_json::Value)> = None;
    ui.add_space(2.0);
    for (i, v) in &shown {
        let current = *v.settings == *p.develop;
        let rid = if salt.is_empty() { format!("classicSnapshot:{i}") } else { format!("classicSnapshot:{salt}:{i}") };
        let resp = row(ui, t, &rid, &v.name, [None, None], current, false);
        if resp.clicked() && interactive {
            run = Some(("version.restore", json!({"index": i})));
        }
        resp.context_menu(|ui| {
            if ui.button(crate::i18n::tr("Update with Current Settings")).clicked() {
                run = Some(("version.update", json!({"index": i})));
                ui.close();
            }
            if ui.button(crate::i18n::tr("Delete")).clicked() {
                run = Some(("version.delete", json!({"index": i})));
                ui.close();
            }
        });
    }
    if shown.is_empty() {
        ui.add_space(ROW_H);
    }
    ui.add_space(2.0);
    if let Some((cmd, params)) = run.filter(|_| interactive)
        && let Err(e) = app.run(cmd, params)
    {
        app.toast(ui.ctx(), e);
    }
}

/// A header's small glyph button (+ or ×), lit under the pointer.
fn header_glyph(ui: &mut egui::Ui, hr: Rect, from_right: f32, id: &str, tip: &str, plus: bool) -> bool {
    let r = Rect::from_center_size(pos2(hr.right() - from_right, hr.center().y), vec2(20.0, 20.0));
    let resp = ui.interact(r, egui::Id::unique(("classic-header-glyph", id)), Sense::click()).on_hover_text(crate::i18n::tr(tip));
    register(ui, id, r);
    let ink = if resp.hovered() { rgb(0xf0f0f0) } else { rgb(0xa8a8a8) };
    let c = r.center();
    let k = Stroke::new(1.5, ink);
    if plus {
        ui.painter().line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], k);
        ui.painter().line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], k);
    } else {
        ui.painter().line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], k);
        ui.painter().line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], k);
    }
    resp.clicked()
}

/// The + on the Snapshots header: Lightroom's New Snapshot dialog, the same one ⌘N opens (the date and time as the name
/// to confirm).
pub(super) fn snapshots_plus(app: &mut LightcraftApp, ui: &mut egui::Ui, hr: Rect, salt: &str) {
    let id = if salt.is_empty() { "classicSnapshot:create".to_string() } else { format!("classicSnapshot:{salt}:create") };
    if header_glyph(ui, hr, 16.0, &id, "Create Snapshot", true)
        && app.session.active().is_some()
        && let Err(e) = crate::classic::keys::new_snapshot(app)
    {
        app.toast(ui.ctx(), e);
    }
}

/// The × on the History header: Clear History (the current settings stay as the one step).
pub(super) fn history_clear(app: &mut LightcraftApp, ui: &mut egui::Ui, hr: Rect, salt: &str) {
    let id = if salt.is_empty() { "classicHistory:clear".to_string() } else { format!("classicHistory:{salt}:clear") };
    if header_glyph(ui, hr, 16.0, &id, "Clear History", false)
        && app.session.active().is_some()
        && let Err(e) = app.run("history.clear", json!({}))
    {
        app.toast(ui.ctx(), e);
    }
}
