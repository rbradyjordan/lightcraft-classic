//! LightCraft Classic: the Export dialog laid out as Lightroom Classic's, in the dark theme. A narrow preset list on
//! the left (no empty column), "Export To" on top, and the settings in Lightroom's sections, each under a bar that
//! opens and closes it. The rows themselves are the dialog's own (`super`), so every setting and id is unchanged.

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_engine::export::{ExportOptions, Resize};
use serde_json::json;

use super::{LightcraftApp, Tokens, button, check, choice_combo, choice_menu, export_dialog_params, export_size, text};
use crate::classic::lrc;
use crate::state::Dialog;

const PRESETS_W: f32 = 178.0;

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A section's bar: Lightroom's bordered strip with its triangle, bold title and, closed, a word on what it holds.
/// Returns whether the section is open.
fn section(ui: &mut egui::Ui, t: &Tokens, title: &str, open_by_default: bool, summary: &str) -> bool {
    let id = egui::Id::unique(("classic-export-section", title));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(open_by_default);
    ui.add_space(5.0);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 21.0), Sense::click());
    if resp.clicked() && !craft::ui::runtime::measure::active(ui.ctx()) {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let p = ui.painter();
    let (top, bottom) = if resp.hovered() { (rgb(0x565656), rgb(0x464646)) } else { (rgb(0x4c4c4c), rgb(0x3c3c3c)) };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
    p.line_segment([pos2(r.left() + 1.0, r.top() + 1.5), pos2(r.right() - 1.0, r.top() + 1.5)], Stroke::new(1.0, rgb(0x626262)));
    p.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, rgb(0x1a1a1a)), StrokeKind::Inside);
    let c = pos2(r.left() + 12.0, r.center().y);
    if !lrc::paint(p, if open { "DuskDisclosureLightOpen" } else { "DuskDisclosureLightClosed" }, c, 0.8) {
        let tri = if open {
            vec![pos2(c.x - 4.0, c.y - 2.5), pos2(c.x + 4.0, c.y - 2.5), pos2(c.x, c.y + 3.5)]
        } else {
            vec![pos2(c.x - 2.5, c.y - 4.0), pos2(c.x + 3.5, c.y), pos2(c.x - 2.5, c.y + 4.0)]
        };
        p.add(egui::Shape::convex_polygon(tri, rgb(0xc8c8c8), Stroke::NONE));
    }
    p.text(pos2(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(title), t.semibold(12.0), t.text);
    if !open && !summary.is_empty() {
        p.text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, summary, t.font(11.5), t.text_label);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, crate::i18n::tr(title)));
    if open {
        ui.add_space(6.0);
    }
    open
}

/// The size Resize to Fit is set to, in its own unit: "Long Edge 2048 px", "1080 × 1350 px", "12.0 MP", "50%" (a
/// megapixel or percent value is not a pixel count).
fn size_summary(r: &Resize) -> String {
    use lightcraft_engine::export::ResizeMode as R;
    let edge = |label: &str| format!("{} {} px", crate::i18n::tr(label), r.value.round() as u32);
    match r.mode {
        R::LongEdge => edge("Long Edge"),
        R::ShortEdge => edge("Short Edge"),
        R::Width => edge("Width"),
        R::Height => edge("Height"),
        R::WidthHeight | R::Dimensions => format!("{} × {} px", r.value.round() as u32, r.height),
        R::Megapixels => format!("{:.1} MP", r.value),
        R::Percent => format!("{}%", r.value.round() as u32),
    }
}

/// A section's rows, set in from the bar's edges as Lightroom's are.
fn rows(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 12.0).max(1.0));
            add(ui);
        });
    });
    ui.add_space(3.0);
}

/// The preset list: Lightroom Presets (the stock ones) and User Presets, a click loads one; Add saves the dialog's
/// settings under the typed name, Remove deletes the chosen user preset.
#[allow(clippy::too_many_arguments)]
fn presets(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    t: &Tokens,
    height: f32,
    opts: &mut ExportOptions,
    full_size: &mut bool,
    resize: &mut Resize,
    limit_kb: &mut u32,
    preset_name: &mut String,
) {
    let measuring = craft::ui::runtime::measure::active(ui.ctx());
    let chosen_id = egui::Id::unique("classic-export-preset");
    let chosen: Option<String> = ui.data(|d| d.get_temp(chosen_id));
    let list = app.session.all_export_presets();
    ui.label(egui::RichText::new(format!("{}:", crate::i18n::tr("Preset"))).color(t.text_label).size(11.5));
    ui.add_space(2.0);
    // as tall as its presets (no empty well), within the column
    let well_h = (list.len() as f32 * 20.0 + 52.0).clamp(120.0, (height - 78.0).max(120.0));
    let (well, _) = ui.allocate_exact_size(vec2(PRESETS_W, well_h), Sense::hover());
    ui.painter().rect(well, CornerRadius::ZERO, rgb(0x2a2a2a), Stroke::new(1.0, rgb(0x161616)), StrokeKind::Inside);
    ui.painter().line_segment([pos2(well.left(), well.bottom() + 0.5), pos2(well.right(), well.bottom() + 0.5)], Stroke::new(1.0, rgb(0x5a5a5a)));
    let mut load = None;
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(well.shrink(1.0)).layout(egui::Layout::top_down(egui::Align::Min)));
    egui::ScrollArea::vertical().id_salt("classic-export-presets").auto_shrink([false, false]).show(&mut inner, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(3.0);
        for (builtin, title) in [(true, "Lightroom Presets"), (false, "User Presets")] {
            let open_id = egui::Id::unique(("classic-export-preset-group", builtin));
            let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(true);
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
            if resp.clicked() && !measuring {
                open = !open;
                ui.data_mut(|d| d.insert_temp(open_id, open));
            }
            let c = pos2(r.left() + 11.0, r.center().y);
            let tri = if open {
                vec![pos2(c.x - 3.5, c.y - 2.0), pos2(c.x + 3.5, c.y - 2.0), pos2(c.x, c.y + 3.0)]
            } else {
                vec![pos2(c.x - 2.0, c.y - 3.5), pos2(c.x + 3.0, c.y), pos2(c.x - 2.0, c.y + 3.5)]
            };
            ui.painter().add(egui::Shape::convex_polygon(tri, rgb(0xa8a8a8), Stroke::NONE));
            ui.painter().text(pos2(r.left() + 21.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(title), t.font(12.0), t.text);
            if !open {
                continue;
            }
            for (p, _) in list.iter().filter(|(_, b)| *b == builtin) {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
                let on = chosen.as_deref() == Some(p.name.as_str());
                if on {
                    ui.painter().rect_filled(r, 0.0, rgb(0xb4b4b4));
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 0.0, rgb(0x3a3a3a));
                }
                let name = crate::i18n::builtin_label(&p.name, builtin);
                ui.painter().with_clip_rect(r.intersect(ui.clip_rect())).text(
                    pos2(r.left() + 30.0, r.center().y),
                    Align2::LEFT_CENTER,
                    name,
                    t.font(12.0),
                    if on { rgb(0x161616) } else { t.text_label },
                );
                crate::widgets::register_response(format!("exportPreset:{}", p.name), r, &resp);
                if resp.clicked() && !measuring {
                    load = Some(p.name.clone());
                }
            }
        }
    });
    if let Some(name) = load
        && let Ok(params) = app.session.export_params(&json!({"preset": name}))
    {
        let o = ExportOptions::from_json(&params);
        *full_size = o.resize.is_none();
        *resize = super::super::dialog_resize(&params, &o);
        *limit_kb = o.limit_kb.unwrap_or(0);
        *opts = o;
        ui.data_mut(|d| d.insert_temp(chosen_id, name));
    }
    ui.add_space(6.0);
    ui.allocate_ui_with_layout(vec2(PRESETS_W, 24.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(PRESETS_W);
        text(ui, "field:exportPresetName", "Preset name", preset_name, "New preset name");
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let named = !preset_name.trim().is_empty();
        if button(ui, "exportSavePreset", "Add", named) {
            let params = export_dialog_params(opts, *full_size, resize, *limit_kb);
            let name = preset_name.trim().to_string();
            match app.run("export.savePreset", json!({"name": name, "params": params})) {
                Ok(_) => {
                    ui.data_mut(|d| d.insert_temp(chosen_id, name));
                    preset_name.clear();
                }
                Err(e) => app.toast(ui.ctx(), e),
            }
        }
        let removable = chosen.as_ref().filter(|c| list.iter().any(|(p, b)| !*b && &p.name == *c)).cloned();
        if button(ui, "exportRemovePreset", "Remove", removable.is_some())
            && let Some(name) = removable
        {
            match app.run("export.deletePreset", json!({"name": name})) {
                Ok(_) => ui.data_mut(|d| d.remove::<String>(chosen_id)),
                Err(e) => app.toast(ui.ctx(), e),
            }
        }
    });
}

pub(super) fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, dlg: &mut Dialog) {
    use lightcraft_engine::export::{MetadataPolicy as M, SharpenAmount as A, SharpenFor as S};
    if craft::ui::runtime::measure::active(ui.ctx()) {
        ui.disable();
    }
    let Dialog::Export { opts, full_size, resize, preset_name, limit_kb, dir, photos } = dlg else { return };
    let n = photos.as_ref().map_or_else(|| app.session.selection.ids.len().max(1), |(_, ids)| ids.len());
    let height = (ui.ctx().content_rect().height() - 230.0).clamp(300.0, 620.0);
    // Export To: Hard Drive (the one place this app exports to), centred over the columns as Lightroom has it
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let label = ui.painter().text(pos2(bar.left() + PRESETS_W - 30.0, bar.center().y), Align2::RIGHT_CENTER, format!("{}:", crate::i18n::tr("Export To")), t.font(12.5), t.text);
    let face = Rect::from_min_size(pos2(label.right() + 8.0, bar.center().y - 10.0), vec2(112.0, 20.0));
    if !lrc::paint_nine(ui.painter(), "header_popup_st", face, [4.0, 3.0, 16.0, 3.0]) {
        ui.painter().rect(face, CornerRadius::same(3), rgb(0x444444), Stroke::new(1.0, rgb(0x1a1a1a)), StrokeKind::Inside);
    }
    ui.painter().text(pos2(face.left() + 9.0, face.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Hard Drive"), t.font(12.0), t.text);
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(PRESETS_W, height + 18.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(PRESETS_W);
            presets(app, ui, t, height + 18.0, opts, full_size, resize, limit_kb, preset_name);
            // what will be written, under the list
            ui.add_space(12.0);
            let size = if !opts.format.is_rendered() || *full_size {
                crate::i18n::tr("Full size").to_string()
            } else {
                format!("{} {}", crate::i18n::tr("Resize to"), size_summary(resize))
            };
            let place = if dir.trim().is_empty() { crate::i18n::tr("Folder chosen on export").to_string() } else { dir.rsplit('/').find(|s| !s.is_empty()).unwrap_or(dir).to_string() };
            let lines = [
                if n == 1 { crate::i18n::tr("One photo").to_string() } else { crate::i18n::tr_format!("{n} photos", n = n) },
                format!("{:?}", opts.format).to_uppercase(),
                size,
                format!("→ {place}"),
            ];
            for (i, line) in lines.iter().enumerate() {
                ui.add(egui::Label::new(egui::RichText::new(line).size(11.5).color(if i == 0 { t.text } else { t.text_label })).truncate());
            }
        });
        ui.add_space(8.0);
        ui.vertical(|ui| {
            let files = if n == 1 { crate::i18n::tr("Export One File").to_string() } else { crate::i18n::tr_format!("Export {n} Files", n = n) };
            ui.label(egui::RichText::new(files).color(t.text_label).size(11.5));
            ui.add_space(2.0);
            let frame = egui::Frame::NONE.fill(rgb(0x3a3a3a)).stroke(Stroke::new(1.0, rgb(0x161616))).inner_margin(egui::Margin { left: 6, right: 6, top: 2, bottom: 6 });
            frame.show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("classic-export-sections").max_height(height - 10.0).min_scrolled_height(height - 10.0).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width((ui.available_width() - 10.0).max(1.0));
                    let rendered = opts.format.is_rendered();
                    if section(ui, t, "Export Location", true, dir) {
                        rows(ui, |ui| super::export_destination_rows(app, ui, t, opts, dir));
                    }
                    if section(ui, t, "File Naming", true, &opts.naming) {
                        rows(ui, |ui| super::export_naming_rows(ui, opts));
                    }
                    let format = format!("{:?}", opts.format).to_uppercase();
                    if section(ui, t, "File Settings", true, &format) {
                        rows(ui, |ui| {
                            super::export_format_rows(ui, t, opts);
                            super::export_color_rows(ui, t, opts);
                            super::export_quality_rows(ui, t, opts, limit_kb);
                        });
                    }
                    if rendered {
                        let size = if *full_size { crate::i18n::tr("Full size").to_string() } else { size_summary(resize) };
                        if section(ui, t, "Image Sizing", true, &size) {
                            rows(ui, |ui| export_size(ui, full_size, resize, &mut opts.ppi));
                        }
                        let sharpening = match opts.sharpen {
                            S::None => crate::i18n::tr("Sharpening Off").to_string(),
                            s => format!("{} {:?}", crate::i18n::tr("Sharpening"), s),
                        };
                        if section(ui, t, "Output Sharpening", opts.sharpen != S::None, &sharpening) {
                            rows(ui, |ui| {
                                let kinds = [(S::None, "None", "none"), (S::Screen, "Screen", "screen"), (S::Matte, "Matte", "matte"), (S::Glossy, "Glossy", "glossy")];
                                choice_combo(ui, "Sharpen", "exportSharpen", &kinds, &mut opts.sharpen);
                                if opts.sharpen != S::None {
                                    let amounts = [(A::Low, "Low", "low"), (A::Standard, "Standard", "standard"), (A::High, "High", "high")];
                                    choice_menu(ui, "Amount", "exportSharpenAmount", &amounts, &mut opts.sharpen_amount);
                                }
                            });
                        }
                    }
                    if section(ui, t, "Metadata", true, &format!("{:?}", opts.metadata)) {
                        rows(ui, |ui| {
                            if rendered {
                                let kinds = [(M::All, "All", "all"), (M::AllExceptCamera, "No camera", "noCamera"), (M::Copyright, "Copyright", "copyright"), (M::None, "None", "none")];
                                choice_menu(ui, "Metadata", "exportMetadata", &kinds, &mut opts.metadata);
                            }
                            if !rendered || !matches!(opts.metadata, M::None | M::Copyright) {
                                check(ui, "check:exportRemoveLocation", "Remove location info", &mut opts.remove_location);
                            }
                        });
                    }
                    if rendered {
                        let mark = crate::i18n::tr(if opts.watermark.is_some() { "Watermark" } else { "No watermark" });
                        if section(ui, t, "Watermarking", true, mark) {
                            rows(ui, |ui| {
                                let held = photos.as_ref().map(|(_, ids)| ids.as_slice());
                                super::export_watermark(app, ui, opts, (!*full_size).then_some(*resize), held)
                            });
                        }
                    }
                    ui.add_space(8.0);
                });
            });
        });
    });
}

#[cfg(test)]
mod size_summary_tests {
    use lightcraft_engine::export::{Resize, ResizeMode as R};

    // A megapixel or percent size reads in its own unit, never as that many pixels, and both sides of a
    // two-sided fit show
    #[test]
    fn the_sizing_summary_names_the_unit_of_the_value() {
        let s = |mode, value, height| super::size_summary(&Resize { mode, value, height, dont_enlarge: true });
        assert!(!s(R::Megapixels, 24.0, 0).contains("px") && s(R::Megapixels, 24.0, 0).contains("MP"));
        assert!(!s(R::Percent, 50.0, 0).contains("px") && s(R::Percent, 50.0, 0).contains('%'));
        let both = s(R::WidthHeight, 1080.0, 1350);
        assert!(both.contains("1080") && both.contains("1350"), "{both}");
        assert_ne!(s(R::LongEdge, 2048.0, 0), s(R::ShortEdge, 2048.0, 0), "the edge it fits is named");
    }
}
