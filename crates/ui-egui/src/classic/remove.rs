//! LightCraft Classic: Lightroom Classic's Remove panel (the Remove tool, Q). Top to bottom: `Mode :` with
//! Remove, Heal and Clone as icon buttons, `Size`, `☑ Use generative AI (i)`, Feather and Opacity (Heal and Clone),
//! the Selected sub-panel for the spot picked on the photo, Tool Overlay, Visualize Spots, then the eye toggle and
//! `Reset | Close`. The non-Classic layout keeps its own panel (`panels/right/crop.rs::remove`).
//!
//! With Use generative AI on, a stroke painted in Remove mode becomes a generative spot (`spot.add {mode:
//! "generative"}`, see `panels/detail/retouch.rs`), filled in the background by the best engine installed: RORem
//! when the generative pack is here, else LaMa when its pack is, else the built-in fill. A generative spot's Selected sub-panel has its Opacity,
//! `Variations ← n/N → •••` (Delete Variation), `⊕ Generate` and a row for a fill being made, out of date or
//! missing. Every change goes through an engine command; this file only reads the session.

use egui::{Align2, Color32, CornerRadius, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_develop::{ControlSpec, GenState, Section, Spot, SpotMode, Track};
use serde_json::json;

use super::shell::pill_button;
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// The Remove tool's modes as Lightroom Classic shows them: (tool, label, tip). Remove covers the content-aware
/// fill (`fill`) too: there it is Remove with Use generative AI off.
const MODES: [(&str, &str, &str); 3] = [
    ("remove", "Remove", "Remove: paints the distraction out"),
    ("heal", "Heal", "Heal: matches the texture, light and shading of a sampled area"),
    ("clone", "Clone", "Clone: copies the sampled area exactly"),
];

/// Whether `tool` is the Remove mode (painted out from its surroundings, not from a source).
fn remove_mode(tool: &str) -> bool {
    matches!(tool, "remove" | "fill")
}

/// The `spot.add` mode a stroke paints with in `ctx`'s window: in the Classic shell, Remove becomes a generative
/// spot while Use generative AI is on.
pub(crate) fn stroke_mode(app: &LightcraftApp, ctx: &egui::Context, brush: &'static str) -> &'static str {
    // without a model (RORem or LaMa) the checkbox reads off and strokes are plain Remove spots
    if app.ui.remove_generative && remove_mode(brush) && crate::classic::shell_on_in(ctx) && engine_in_use().0 != "patchmatch" {
        "generative"
    } else {
        brush
    }
}

/// The engine generative Remove uses now, as the panel says it: (engine id, plain name).
fn engine_in_use() -> (&'static str, &'static str) {
    use lightcraft_engine::classic_remove::{LAMA, ROREM, default_engine};
    match default_engine() {
        ROREM => ("rorem", "RORem, the generative model pack on this Mac"),
        LAMA => ("lama", "LaMa, the model pack on this Mac"),
        _ => ("patchmatch", "the built-in fill (patches of the photo around the spot)"),
    }
}

/// Whether the LaMa model is on disk (the web build has no models).
fn lama_on_disk() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return lightcraft_engine::classic_remove_lama::model_installed();
    #[cfg(target_arch = "wasm32")]
    false
}

fn plain(id: &'static str, label: &'static str, min: f64, max: f64, default: f64) -> ControlSpec {
    ControlSpec { id, label, section: Section::Detail, min, max, default, step: 1.0, decimals: 0, track: Track::Plain }
}

/// The Remove panel for photo `id`.
pub(crate) fn panel(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let real = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
    let interactive = real && ui.is_enabled() && app.session.active() == Some(id);
    if !interactive {
        ui.disable();
    }
    let t = Tokens::get(ui.ctx());
    let d = app.session.develop_of(id).unwrap_or_default();
    let selected = app.session.active_spot.filter(|i| *i < d.spots.len());
    let sel: Option<(usize, Spot)> = selected.map(|i| (i, d.spots[i].clone()));
    if interactive && let Some((_, sp)) = &sel {
        (app.ui.remove_size, app.ui.remove_feather, app.ui.remove_opacity) = (sp.size as f32, sp.feather as f32, sp.opacity as f32);
    }
    if interactive {
        keys(app, ui, &sel);
        refill_moved(app, ui);
    }
    let margin = egui::Margin { left: 10, right: 10, top: 6, bottom: 4 };
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Remove")).font(t.semibold(11.0)).color(Color32::from_gray(0xd8)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                info(ui, &t, "removeInfo", "Paint over a distraction to remove it. Remove fills it from its surroundings, Heal blends in a sampled area, Clone copies one exactly.");
                let n = if d.spots.len() == 1 { crate::i18n::tr("1 spot").to_string() } else { crate::i18n::tr_format!("{} spots", d.spots.len()) };
                ui.label(egui::RichText::new(n).font(t.font(9.5)).color(t.text_dim));
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Mode :")).font(t.font(10.0)).color(t.text_label));
            ui.add_space(4.0);
            for (tool, label, tip) in MODES {
                let on = if tool == "remove" { remove_mode(&app.ui.tool) } else { app.ui.tool == tool };
                if mode_button(ui, tool, on).on_hover_text(format!("{} — {}", crate::i18n::tr(label), crate::i18n::tr(tip))).clicked() && interactive {
                    // Remove keeps the content-aware fill when that was the brush
                    if !(tool == "remove" && remove_mode(&app.ui.tool)) {
                        app.ui.tool = tool.to_owned();
                    }
                }
            }
        });
    });
    let removing = remove_mode(&app.ui.tool);
    let size = sel.as_ref().map_or(app.ui.remove_size as f64, |(_, sp)| sp.size) * 1000.0;
    slider(app, ui, id, selected, interactive, &plain("ui.removeSize", "Size", 1.0, 250.0, 20.0), size, true, Some(("size", 1000.0)));
    generative_row(app, ui, &t, interactive, removing);
    if !removing {
        let feather = sel.as_ref().map_or(app.ui.remove_feather as f64, |(_, sp)| sp.feather);
        slider(app, ui, id, selected, interactive, &plain("ui.removeFeather", "Feather", 0.0, 100.0, 50.0), feather, true, Some(("feather", 1.0)));
        let opacity = sel.as_ref().map_or(app.ui.remove_opacity as f64, |(_, sp)| sp.opacity);
        slider(app, ui, id, selected, interactive, &plain("ui.removeOpacity", "Opacity", 0.0, 100.0, 100.0), opacity, true, Some(("opacity", 1.0)));
    }
    if let Some((i, sp)) = &sel {
        selected_panel(app, ui, &t, id, *i, sp, interactive);
    }
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 4, bottom: 2 }).show(ui, |ui| {
        crate::panels::right::tool_overlay_options(app, ui);
        ui.add_space(2.0);
        let mut v = app.ui.visualize_spots;
        if crate::panels::right::crop_checkbox(ui, "check:remove.visualizeSpots", "Visualize Spots", &mut v) && interactive {
            app.ui.visualize_spots = v;
        }
    });
    if app.ui.visualize_spots {
        let spec = plain("ui.spotsThreshold", "Threshold", 0.0, 100.0, 50.0);
        let out = crate::widgets::slider_salted(
            ui,
            &spec,
            app.ui.spots_threshold as f64,
            interactive,
            None,
            egui::Id::unique(("classic-remove-threshold", id)),
        );
        if interactive && let Some(v) = out.value {
            app.ui.spots_threshold = v as f32;
        }
    }
    footer(app, ui, &t, interactive, d.spots.len());
}

/// `☑ Use generative AI (i)`, and `Download…` (the LaMa pack) while neither model (RORem, LaMa) is here (its
/// download's progress and Cancel while it comes down). Only Remove mode makes generative spots.
fn generative_row(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, interactive: bool, removing: bool) {
    use lightcraft_engine::classic_models::{self as models, State};
    let (engine, name) = engine_in_use();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 2, bottom: 2 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            // generative fill needs a model (RORem or LaMa): without one the box is off and can't be ticked
            let model = engine != "patchmatch";
            ui.add_enabled_ui(removing && model, |ui| {
                let mut on = app.ui.remove_generative && model;
                if crate::panels::right::crop_checkbox(ui, "check:remove.generative", "Use generative AI", &mut on) && interactive {
                    app.ui.remove_generative = on;
                }
            });
            let tip = if engine == "rorem" {
                crate::i18n::tr_format!(
                    "Strokes in Remove mode are filled on this Mac by {name}, which generates what belongs behind the distraction. A Generate makes three different variations to pick from: about 25 seconds for a small spot and a minute and a half for a large one on an M3 Max, one Generate at a time. RORem is under the CreativeML Open RAIL++-M licence, whose use restrictions apply to what you make with it: {licence}",
                    name = crate::i18n::tr(name),
                    licence = lightcraft_engine::classic_models::GENERATE_LICENCE_URL
                )
            } else if model {
                crate::i18n::tr_format!(
                    "Strokes in Remove mode are filled on this Mac by {name}, at once, from the surroundings. Each fill comes as three variations to pick from (LaMa's differ only slightly); Generate makes three more.",
                    name = crate::i18n::tr(name)
                )
            } else {
                crate::i18n::tr("Generative fill needs a model on this Mac: LaMa (Download…, 216 MB) or RORem, the Generative Remove pack in the Setup Assistant (Help menu). Until one is here, strokes use the plain Remove.").to_string()
            };
            info(ui, t, "removeGenerativeInfo", &tip);
            if !model && lightcraft_engine::classic_models::pack("remove").is_some() {
                match models::state("remove") {
                    State::Running { done, total } => {
                        let pct = if total > 0 { done * 100 / total } else { 0 };
                        ui.label(egui::RichText::new(crate::i18n::tr_format!("Downloading {}%", pct)).font(t.font(10.0)).color(t.text_dim));
                        if link(ui, t, "removeDownloadCancel", "Cancel").clicked() && interactive {
                            let _ = app.run("classic.models.cancel", json!({"pack": "remove"}));
                        }
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    }
                    state => {
                        if !lama_on_disk() {
                            let label = if matches!(state, State::Failed(_)) { "Try Again…" } else { "Download…" };
                            let r = link(ui, t, "removeDownload", label).on_hover_text(crate::i18n::tr(
                                "Fetch the LaMa model (216 MB, Apache 2.0) so Remove fills with it. It runs on this Mac; nothing is uploaded.",
                            ));
                            if r.clicked() && interactive {
                                match app.run("classic.models.download", json!({"pack": "remove"})) {
                                    Ok(_) => ui.ctx().request_repaint(),
                                    Err(e) => app.toast(ui.ctx(), e),
                                }
                            }
                        }
                    }
                }
            }
        });
        if let State::Failed(e) = models::state("remove") {
            ui.label(egui::RichText::new(e).font(t.font(9.5)).color(t.text_dim));
        }
    });
}

/// The Selected sub-panel for spot `i`: its fill, Opacity where it belongs here, and for a generative spot its
/// variations, Generate and its state.
fn selected_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, id: PhotoId, i: usize, sp: &Spot, interactive: bool) {
    crate::widgets::divider(ui);
    let generative = sp.mode == SpotMode::Generative;
    let state = generative.then(|| app.session.remove_spot_state(id, sp));
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 4, bottom: 2 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Selected")).font(t.semibold(10.5)).color(Color32::from_gray(0xd8)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, t, "removeSpotDelete", "Delete").on_hover_text(crate::i18n::tr("Delete this spot (⌫)")).clicked() && interactive {
                    let _ = app.run("spot.delete", json!({}));
                }
                if !generative
                    && sp.mode != SpotMode::Fill
                    && link(ui, t, "removeSpotRefresh", "Refresh").on_hover_text(crate::i18n::tr("Pick a new source (/)")).clicked()
                    && interactive
                {
                    let _ = app.run("spot.refreshSource", json!({}));
                }
            });
        });
        let fill = match sp.mode {
            SpotMode::Generative => match sp.generated.as_ref().map_or("", |g| g.engine.as_str()) {
                "rorem" => "Generative (RORem)",
                "lama" => "Generative (LaMa)",
                _ => "Generative (built-in fill)",
            },
            SpotMode::Remove => "Remove",
            SpotMode::Fill => "Remove (content-aware)",
            SpotMode::Heal => "Heal",
            SpotMode::Clone => "Clone",
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Fill :")).font(t.font(10.0)).color(t.text_label));
            let r = ui.label(egui::RichText::new(crate::i18n::tr(fill)).font(t.font(10.5)).color(t.text));
            register(ui, "label:removeFill", r.rect);
        });
    });
    // Remove spots take their Opacity here; Heal and Clone have it above
    if matches!(sp.mode, SpotMode::Remove | SpotMode::Fill | SpotMode::Generative) {
        slider(app, ui, id, Some(i), interactive, &plain("ui.removeOpacity", "Opacity", 0.0, 100.0, 100.0), sp.opacity, true, Some(("opacity", 1.0)));
    }
    if !generative {
        return;
    }
    let g = sp.generated.clone().unwrap_or_default();
    let (n, at) = (g.variations.len(), g.selected.min(g.variations.len().saturating_sub(1)));
    let more_key = egui::Id::unique(("classic-remove-variation-menu", id, i));
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Variations")).font(t.font(10.0)).color(t.text_label));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, t, "removeVariationMore", "•••").clicked() && interactive {
                    ui.data_mut(|m| m.insert_temp(more_key, !m.get_temp::<bool>(more_key).unwrap_or(false)));
                }
                if ui
                    .add_enabled(at + 1 < n, arrow_button(t, "removeVariationNext", "→"))
                    .on_hover_text(crate::i18n::tr("Next variation (⌥→)"))
                    .clicked()
                    && interactive
                {
                    let _ = app.run("remove.selectVariation", json!({"index": at + 1}));
                }
                let shown = if n == 0 { "– / –".to_string() } else { format!("{} / {}", at + 1, n) };
                let r = ui.label(egui::RichText::new(shown).font(t.font(10.5)).color(t.text));
                register(ui, "label:removeVariation", r.rect);
                if ui
                    .add_enabled(at > 0, arrow_button(t, "removeVariationPrev", "←"))
                    .on_hover_text(crate::i18n::tr("Previous variation (⌥←)"))
                    .clicked()
                    && interactive
                {
                    let _ = app.run("remove.selectVariation", json!({"index": at - 1}));
                }
            });
        });
        if ui.data(|m| m.get_temp::<bool>(more_key).unwrap_or(false)) && n > 0 {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pill_button(ui, t, "removeDeleteVariation", "Delete Variation", false).clicked() && interactive {
                        let _ = app.run("remove.deleteVariation", json!({"index": at}));
                        ui.data_mut(|m| m.insert_temp(more_key, false));
                    }
                });
            });
        }
        ui.add_space(4.0);
        let running = state == Some(GenState::Pending) && (n > 0 || app.session.activity.any_of(&["remove"]));
        match state {
            Some(GenState::Pending) if running => {
                // this spot's batch: how far its engine is, when it says (RORem counts its steps), or that it waits
                // for another Generate to finish
                let task = app.session.remove_task(id, g.uid);
                let text = match task {
                    Some(k) if k.detail == lightcraft_engine::classic_remove_rorem::WAITING => crate::i18n::tr("Waiting for another Generate…").to_string(),
                    Some(k) if k.total > 0 => crate::i18n::tr_format!("Generating… {}%", k.done.min(k.total) * 100 / k.total),
                    _ => crate::i18n::tr("Generating…").to_string(),
                };
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    let r = ui.label(egui::RichText::new(text).font(t.font(10.0)).color(t.text_dim));
                    register(ui, "label:removeState", r.rect);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(ui, t, "removeCancel", "Cancel", false).clicked() && interactive {
                            let _ = app.run("remove.cancel", json!({}));
                        }
                    });
                });
                // the finished batch is applied by the session's poll; keep frames coming until it lands
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            }
            Some(GenState::Pending) => {
                ui.horizontal(|ui| {
                    let r = ui.label(egui::RichText::new(crate::i18n::tr("No fill yet")).font(t.font(10.0)).color(t.text_dim));
                    register(ui, "label:removeState", r.rect);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(ui, t, "removeGenerate", "⊕ Generate", false).clicked() && interactive {
                            generate(app, ui);
                        }
                    });
                });
            }
            Some(s @ (GenState::NeedsUpdate | GenState::Missing)) => {
                let (text, button) = if s == GenState::Missing {
                    ("This fill's file is missing from the library", "⊕ Generate")
                } else {
                    ("The photo changed under this fill", "Update")
                };
                ui.horizontal(|ui| {
                    let r = ui.label(egui::RichText::new(crate::i18n::tr(text)).font(t.font(10.0)).color(Color32::from_rgb(0xe0, 0xb4, 0x3c)));
                    register(ui, "label:removeState", r.rect);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(ui, t, "removeGenerate", button, false).clicked() && interactive {
                            generate(app, ui);
                        }
                    });
                });
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(ui, t, "removeGenerate", "⊕ Generate", false)
                            .on_hover_text(crate::i18n::tr("Make three more variations"))
                            .clicked()
                            && interactive
                        {
                            generate(app, ui);
                        }
                    });
                });
            }
        }
    });
}

fn generate(app: &mut LightcraftApp, ui: &egui::Ui) {
    generate_spot(app, ui, json!({}));
}

fn generate_spot(app: &mut LightcraftApp, ui: &egui::Ui, params: serde_json::Value) {
    match app.run("remove.generate", params) {
        Ok(r) => {
            if let Some(why) = r["fellBack"].as_str() {
                use lightcraft_engine::classic_remove::engine_name;
                let from = engine_name(r["fellBackFrom"].as_str().unwrap_or_default());
                let used = engine_name(r["engine"].as_str().unwrap_or_default());
                app.toast(ui.ctx(), crate::i18n::tr_format!("{from} couldn't run ({why}); {used} made these", from = from, why = why, used = used));
            }
            ui.ctx().request_repaint();
        }
        Err(e) => app.toast(ui.ctx(), e),
    }
}

/// Generative spots moved or resized since their fill was made get a Generate once the pointer is up (the
/// stand-in of the new hole renders meanwhile); each new shape is tried once.
fn refill_moved(app: &mut LightcraftApp, ui: &egui::Ui) {
    if ui.input(|i| i.pointer.any_down()) {
        return;
    }
    for (i, uid, shape) in app.session.remove_moved_spots() {
        if app.ui.remove_refilled.contains(&(uid, shape)) {
            continue;
        }
        app.ui.remove_refilled.push((uid, shape));
        let over = app.ui.remove_refilled.len().saturating_sub(64);
        app.ui.remove_refilled.drain(..over);
        generate_spot(app, ui, json!({"spot": i}));
    }
}

/// Lightroom Classic's Remove keys that belong to the panel: ⌥← / ⌥→ step through a generative spot's variations,
/// ⌥⇧G turns Use generative AI on or off.
fn keys(app: &mut LightcraftApp, ui: &egui::Ui, sel: &Option<(usize, Spot)>) {
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    let alt = egui::Modifiers::ALT;
    if ui.input_mut(|i| i.consume_key(alt | egui::Modifiers::SHIFT, egui::Key::G)) && remove_mode(&app.ui.tool) {
        app.ui.remove_generative = !app.ui.remove_generative;
    }
    let Some((_, sp)) = sel else { return };
    let Some(g) = sp.generated.as_ref().filter(|_| sp.mode == SpotMode::Generative) else { return };
    let step = if ui.input_mut(|i| i.consume_key(alt, egui::Key::ArrowLeft)) {
        -1
    } else if ui.input_mut(|i| i.consume_key(alt, egui::Key::ArrowRight)) {
        1
    } else {
        return;
    };
    let to = g.selected as i64 + step;
    if to >= 0 && (to as usize) < g.variations.len() {
        let _ = app.run("remove.selectVariation", json!({"index": to}));
    }
}

/// A slider row; with a spot selected (`spot`) and a `key`, it edits that spot too (`spot.update`, one undo step
/// per drag), else only the brush for new spots.
#[allow(clippy::too_many_arguments)]
fn slider(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    id: PhotoId,
    spot: Option<usize>,
    interactive: bool,
    spec: &ControlSpec,
    value: f64,
    enabled: bool,
    key: Option<(&'static str, f64)>,
) {
    // a gesture belongs to the photo and spot it began on
    let out =
        crate::widgets::slider_salted(ui, spec, value, interactive && enabled, None, egui::Id::unique(("classic-remove-field", id, spot, spec.id)));
    let Some((key, scale)) = key else { return };
    if interactive && let Some(v) = out.value {
        match key {
            "size" => app.ui.remove_size = (v / scale) as f32,
            "feather" => app.ui.remove_feather = v as f32,
            _ => app.ui.remove_opacity = v as f32,
        }
    }
    if interactive && spot.is_some() {
        crate::panels::edit::apply_slider_out(app, spec, out, |app, v| app.run("spot.update", json!({key: v / scale})));
    }
}

/// The foot of the panel: the eye (hide or show the spots' outlines and pins, as H does), Find Dust, and
/// Lightroom's Reset and Close.
fn footer(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, interactive: bool, spots: usize) {
    use crate::state::ToolOverlay;
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            let shown = app.ui.tool_overlay != ToolOverlay::Never;
            if eye_button(ui, t, shown).on_hover_text(crate::i18n::tr("Show or hide the spots on the photo (H)")).clicked() && interactive {
                app.ui.tool_overlay = if shown { ToolOverlay::Never } else { ToolOverlay::Auto };
            }
            if pill_button(ui, t, "healFindDust", "Find Dust", false)
                .on_hover_text(crate::i18n::tr("Heal the small, soft dark spots sensor dust leaves on smooth areas"))
                .clicked()
                && interactive
            {
                match app.run("spot.findDust", json!({})) {
                    Ok(r) => {
                        let n = r["added"].as_u64().unwrap_or(0);
                        let msg = if n == 0 {
                            crate::i18n::tr("No dust spots found").to_string()
                        } else {
                            crate::i18n::tr_format!("Healed {} dust spots", n)
                        };
                        app.toast(ui.ctx(), msg);
                    }
                    Err(e) => app.toast(ui.ctx(), e),
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(ui, t, "healClose", "Close", false).clicked() {
                    app.ui.tool.clear();
                    let _ = app.run("panel.edit", json!({}));
                }
                if pill_button(ui, t, "healReset", "Reset", false).on_hover_text(crate::i18n::tr("Delete every spot on this photo")).clicked()
                    && interactive
                {
                    for i in (0..spots).rev() {
                        let _ = app.run("spot.delete", json!({"index": i}));
                    }
                }
            });
        });
    });
}

/// The (i) mark with its explanation on hover.
fn info(ui: &mut egui::Ui, t: &Tokens, id: &str, tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    register(ui, format!("info:{id}"), r);
    let p = ui.painter();
    p.circle_stroke(r.center(), 5.5, Stroke::new(1.0, t.text_dim));
    p.text(r.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, "i", t.font(8.5), t.text_dim);
    resp.on_hover_text(crate::i18n::tr(tip))
}

/// A text link (Download…, Delete, •••).
fn link(ui: &mut egui::Ui, t: &Tokens, id: &str, text: &str) -> egui::Response {
    let resp = ui.add(
        egui::Label::new(egui::RichText::new(crate::i18n::tr(text)).font(t.font(10.0)).color(Color32::from_gray(0xc8)).underline())
            .sense(Sense::click()),
    );
    register(ui, format!("button:{id}"), resp.rect);
    resp
}

/// A small arrow button of the variation picker.
fn arrow_button<'a>(t: &'a Tokens, id: &'a str, text: &'a str) -> impl egui::Widget + 'a {
    move |ui: &mut egui::Ui| {
        let resp = ui.add(egui::Button::new(egui::RichText::new(text).font(t.font(11.0))).frame(false).min_size(vec2(16.0, 16.0)));
        register(ui, format!("button:{id}"), resp.rect);
        resp
    }
}

/// The footer's eye: open when the spots show.
fn eye_button(ui: &mut egui::Ui, t: &Tokens, open: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 18.0), Sense::click());
    register(ui, "button:removeEye", r);
    let ink = if resp.hovered() { t.text } else { Color32::from_gray(0xa0) };
    let (c, line) = (r.center(), Stroke::new(1.2, ink));
    let lid = |up: f32| {
        (0..=12)
            .map(|k| {
                let s = k as f32 / 12.0;
                pos2(c.x - 8.0 + 16.0 * s, c.y + up * 5.0 * (std::f32::consts::PI * s).sin())
            })
            .collect::<Vec<_>>()
    };
    let p = ui.painter();
    p.add(egui::Shape::line(lid(-1.0), line));
    p.add(egui::Shape::line(lid(1.0), line));
    p.circle_filled(c, 2.2, ink);
    if !open {
        p.line_segment([pos2(c.x - 8.0, c.y + 6.0), pos2(c.x + 8.0, c.y - 6.0)], line);
    }
    resp
}

/// One of the three Mode buttons: an eraser (Remove), a sticking plaster (Heal) or a stamp (Clone), lit when on.
fn mode_button(ui: &mut egui::Ui, tool: &str, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(30.0, 22.0), Sense::click());
    register(ui, format!("button:removeMode:{tool}"), r);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, tool));
    let fill = if on {
        Color32::from_gray(0xb4)
    } else if resp.hovered() {
        Color32::from_gray(0x56)
    } else {
        Color32::from_gray(0x48)
    };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, Color32::from_gray(if on { 0x8a } else { 0x42 })), StrokeKind::Inside);
    let ink = if on { Color32::from_gray(0x14) } else { Color32::from_gray(0xdc) };
    let line = Stroke::new(1.3, ink);
    let c = r.center();
    let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    match tool {
        // an eraser on the slant, its tip marked off
        "remove" => {
            let turn = |x: f32, y: f32| {
                let (s, k) = (-std::f32::consts::FRAC_PI_4).sin_cos();
                at(x * k - y * s, x * s + y * k)
            };
            p.add(egui::Shape::closed_line(vec![turn(-7.0, -3.2), turn(7.0, -3.2), turn(7.0, 3.2), turn(-7.0, 3.2)], line));
            p.line_segment([turn(-2.0, -3.2), turn(-2.0, 3.2)], line);
            p.line_segment([at(-1.0, 7.5), at(7.0, 7.5)], Stroke::new(1.0, ink));
        }
        // a sticking plaster with its pad
        "heal" => {
            let turn = |x: f32, y: f32| {
                let (s, k) = (std::f32::consts::FRAC_PI_4).sin_cos();
                at(x * k - y * s, x * s + y * k)
            };
            p.add(egui::Shape::closed_line(vec![turn(-8.0, -3.0), turn(8.0, -3.0), turn(8.0, 3.0), turn(-8.0, 3.0)], line));
            p.add(egui::Shape::closed_line(vec![turn(-2.5, -3.0), turn(2.5, -3.0), turn(2.5, 3.0), turn(-2.5, 3.0)], Stroke::new(1.0, ink)));
        }
        // a rubber stamp: handle, neck and base
        _ => {
            p.circle_stroke(at(0.0, -5.0), 2.8, line);
            p.line_segment([at(0.0, -2.2), at(0.0, 1.5)], line);
            p.add(egui::Shape::closed_line(vec![at(-6.5, 1.5), at(6.5, 1.5), at(6.5, 5.0), at(-6.5, 5.0)], line));
            p.line_segment([at(-7.5, 7.5), at(7.5, 7.5)], Stroke::new(1.0, ink));
        }
    }
    resp
}
