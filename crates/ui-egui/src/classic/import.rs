//! LightCraft Classic: the Import window's remembered choices, its Import Presets, and the File Handling choices as
//! Lightroom Classic has them, "Build Previews" (Minimal / Embedded & Sidecar / Standard / 1:1) and "Build Smart
//! Previews", run after the import ends. The window itself is `crate::dialogs::import::classic`.
//!
//! Minimal and Embedded & Sidecar build nothing more: background preparation already makes the thumbnails from the
//! files' embedded previews (LightCraft has no separate sidecar-preview path). Standard and 1:1 queue the engine's
//! standard-size or full-size previews of the imported photos; smart previews queue after them, one build at a time.
//!
//! As Lightroom does, the window opens with the choices the last import was started with (saved with the app
//! settings, `ui.json`), and an Import Preset keeps a set of them under a name.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::LightcraftApp;

/// What the Import window remembers (saved with the app settings).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportPrefs {
    /// "minimal" | "embedded" | "standard" | "full"
    pub previews: String,
    pub smart_previews: bool,
    /// The window's choices when the last import started (`None` before the first): the next window opens with them.
    pub last: Option<ImportSettings>,
    /// Import Presets, by name.
    pub presets: Vec<NamedImport>,
    /// The Import Preset menu's choice ("" = None): the preset the window's choices were last loaded from.
    pub preset: String,
    /// Source ▸ Include Subfolders.
    pub subfolders: bool,
    /// Source ▸ Devices ▸ Eject after import.
    pub eject: bool,
    /// The window's compact form (no source panel or grid), as Lightroom's ▲ button gives.
    pub compact: bool,
    /// Folders imported from lately, newest first (the FROM menu).
    pub recent_sources: Vec<String>,
    /// Folders copied or moved into lately, newest first (the TO menu).
    pub recent_destinations: Vec<String>,
}

impl Default for ImportPrefs {
    fn default() -> Self {
        ImportPrefs {
            previews: "minimal".into(),
            smart_previews: false,
            last: None,
            presets: Vec::new(),
            preset: String::new(),
            subfolders: true,
            eject: false,
            compact: false,
            recent_sources: Vec::new(),
            recent_destinations: Vec::new(),
        }
    }
}

/// How many recent sources and destinations the menus keep.
pub const RECENT: usize = 8;

/// An Import Preset: the window's choices under a name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NamedImport {
    pub name: String,
    pub settings: ImportSettings,
}

/// The Import window's choices that outlive one import (not the source or which photos are checked).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportSettings {
    /// "dng" | "copy" | "move" | "add"
    pub mode: String,
    /// Copy / Move: the folder ("" = the library's Originals).
    pub destination: String,
    /// Destination ▸ Organize: "" (by date) | "flat" (into one folder).
    pub organize: String,
    /// Destination ▸ Date Format: a key of `crate::dialogs::import::classic::DATE_FORMATS`.
    pub date_format: String,
    pub into_subfolder: bool,
    pub subfolder: String,
    /// File Renaming.
    pub rename: bool,
    pub rename_template: String,
    pub rename_text: String,
    pub rename_custom: String,
    pub rename_start: usize,
    /// Apply During Import.
    pub develop_preset: String,
    pub metadata_preset: String,
    pub keywords: String,
    /// File Handling ▸ Make a Second Copy To.
    pub second_copy: bool,
    pub second_copy_to: String,
    /// File Handling ▸ Add to Collection.
    pub add_to_collection: bool,
    pub collection: Option<u64>,
    pub new_collection: String,
    /// File Handling ▸ Build Previews and Build Smart Previews.
    pub previews: String,
    pub smart_previews: bool,
}

/// Note `path` first in a recent list (no repeats, at most [`RECENT`]).
pub fn note_recent(list: &mut Vec<String>, path: &str) {
    let path = path.trim();
    if path.is_empty() {
        return;
    }
    list.retain(|p| p != path);
    list.insert(0, path.to_string());
    list.truncate(RECENT);
}

/// Eject the volume mounted at `root` (Source ▸ Eject after import), on a worker thread: `diskutil eject` on macOS.
pub fn eject(root: &str) {
    let root = root.to_string();
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || match std::process::Command::new("/usr/sbin/diskutil").arg("eject").arg(&root).output() {
        Ok(out) if out.status.success() => log::info!("import: ejected {root}"),
        Ok(out) => log::warn!("import: couldn't eject {root}: {}", String::from_utf8_lossy(&out.stderr).trim()),
        Err(e) => log::warn!("import: couldn't eject {root}: {e}"),
    });
    #[cfg(not(target_os = "macos"))]
    log::info!("import: ejecting {root} is done by the system here");
}

pub(crate) const PREVIEWS: [(&str, &str); 4] = [("minimal", "Minimal"), ("embedded", "Embedded & Sidecar"), ("standard", "Standard"), ("full", "1:1")];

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
