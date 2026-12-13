//! LightCraft Classic: the Import dialog's File Handling choices as Lightroom Classic has them, "Build Previews"
//! (Minimal / Embedded & Sidecar / Standard / 1:1) and "Build Smart Previews", run after the import ends.
//!
//! Minimal and Embedded & Sidecar build nothing more: background preparation already makes the thumbnails from the
//! files' embedded previews (LightCraft has no separate sidecar-preview path). Standard and 1:1 queue the engine's
//! standard-size or full-size previews of the imported photos; smart previews queue after them, one build at a time.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::LightcraftApp;

/// What the Import dialog's File Handling group is set to (saved with the app settings).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportPrefs {
    /// "minimal" | "embedded" | "standard" | "full"
    pub previews: String,
    pub smart_previews: bool,
}

impl Default for ImportPrefs {
    fn default() -> Self {
        ImportPrefs { previews: "minimal".into(), smart_previews: false }
    }
}

const PREVIEWS: [(&str, &str); 4] = [("minimal", "Minimal"), ("embedded", "Embedded & Sidecar"), ("standard", "Standard"), ("full", "1:1")];

fn measuring(ui: &egui::Ui) -> bool {
    ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx())
}

/// The File Handling group, drawn in the Import dialog's options under the Classic layout.
pub(crate) fn file_handling(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    use craft::ui::buttons::Button;
    use craft::ui::choice::Checkbox;
    use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Trigger};
    use craft::ui::menu::{Menu, MenuItem};
    if !super::layout::on(app) {
        return;
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    ui.add_space(4.0);
    ui.label(egui::RichText::new(crate::i18n::tr("File Handling")).color(t.text).strong());
    let prefs = &mut app.ui.settings.classic_import;
    ui.horizontal(|ui| {
        // (the label column of the dialog's other fields)
        ui.allocate_ui_with_layout(egui::vec2(78.0, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(78.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Build Previews")).color(t.text_label));
        });
        let shown = PREVIEWS.iter().find(|(k, _)| *k == prefs.previews).map_or(PREVIEWS[0].1, |(_, l)| *l);
        let face = Button::new(crate::i18n::tr("Build Previews").to_owned()).painted(crate::i18n::tr(shown).to_owned()).id_salt("importPreviews").show(ui);
        if !measuring(ui) {
            crate::widgets::register_response("combo:importPreviews", face.response.rect, &face.response);
        }
        Menu::new(crate::i18n::tr("Build Previews").to_owned()).id_salt(("importPreviews", "menu")).values().opened_by(&face.response, Trigger::Click).show(
            ui,
            |ui, _| {
                for (key, label) in PREVIEWS {
                    let row = MenuItem::new(crate::i18n::tr(label).to_owned()).id_salt(("importPreviews", key)).entry_checked(prefs.previews == key).show(ui);
                    if !measuring(ui) {
                        crate::widgets::register_response(format!("button:importPreviews-{key}"), row.response.rect, &row.response);
                        if row.ran {
                            prefs.previews = key.to_string();
                        }
                    }
                }
            },
        );
    });
    let shown = Checkbox::new(Bind::bound(&mut prefs.smart_previews))
        .id_salt("importSmartPreviews")
        .label(crate::i18n::tr("Build Smart Previews").to_owned())
        .show(ui);
    if !measuring(ui) {
        crate::widgets::register_response("check:importSmartPreviews", shown.response.rect, &shown.response);
    }
    ui.add_space(4.0);
}

/// After an import (not Auto Import, not a Local folder read): build what File Handling asked for, for the photos it
/// brought in.
pub(crate) fn after(app: &mut LightcraftApp, ids: &[u64]) {
    if !super::layout::on(app) || ids.is_empty() {
        return;
    }
    let prefs = app.ui.settings.classic_import.clone();
    let size = match prefs.previews.as_str() {
        "standard" => Some("standard"),
        "full" => Some("full"),
        _ => None,
    };
    if let Some(size) = size
        && let Err(e) = app.run("library.buildPreviews", json!({"size": size, "ids": ids, "queue": true}))
    {
        log::warn!("import: build previews: {e}");
    }
    if prefs.smart_previews
        && let Err(e) = app.run("library.smartPreviews", json!({"ids": ids, "background": true, "queue": true}))
    {
        log::warn!("import: smart previews: {e}");
    }
}
