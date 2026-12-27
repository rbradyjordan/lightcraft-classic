//! LightCraft Classic: the import window laid out as Lightroom Classic's. Across the top FROM (the source, with its
//! menu), the four ways in (Copy as DNG | Copy | Move | Add, with a line on what the chosen one does) and TO (where
//! the files go); on the left the Source panel (Include Subfolders, Devices with Eject after import, the Files
//! tree); in the middle All Photos | New Photos | Destination Folders over the grid, with Check All, Uncheck All,
//! Sort and the thumbnail size under it; on the right File Handling, File Renaming, Apply During Import and
//! Destination; along the bottom the Import Preset menu, the compact switch and how many photos (and how much)
//! will come in.
//!
//! Nothing here imports by itself: every choice lands in the review's own fields ([`sync`]), so `import::start`
//! runs the import exactly as the upstream review would, and every widget id the upstream review registers for a
//! choice the window has is kept (`importCopy`, `importAll`, `import:{i}`, `combo:importPreset`…).
//!
//! The window opens before anything is scanned (File ▸ Import Photos…), with the choices the last import was
//! started with; picking a source scans it in place ([`super::scan::open_in_place`]) and keeps every choice.

use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::menu::{Menu, MenuItem};
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::controls::{self, button, register};
use super::{ImportDialog, LightcraftApp, Slot, Tokens};
use crate::classic::import::{ImportSettings, NamedImport, PREVIEWS, note_recent};
use crate::state::Dialog;

/// The window's choices that the review's own fields are made from ([`sync`]), and how its grid is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClassicChoices {
    /// "" (All Photos) | "new" (New Photos) | "dest" (Destination Folders)
    pub view: String,
    /// "" (Capture Time) | "checked" | "name" | "type"
    pub sort: String,
    /// Show: "" (All Files) | "raw" | "jpeg". The files it hides aren't imported ([`ImportDialog::importable`]).
    pub show: String,
    /// Destination ▸ Organize: "" (by date) | "flat" (into one folder).
    pub organize: String,
    /// Destination ▸ Date Format: a key of [`DATE_FORMATS`] ("" = the first).
    pub date_format: String,
    pub into_subfolder: bool,
    pub subfolder: String,
    /// File Renaming ▸ Rename Files.
    pub rename_on: bool,
    /// A key of [`RENAME_TEMPLATES`] ("" = the first).
    pub rename_template: String,
    /// Custom Text / Shoot Name.
    pub rename_text: String,
    /// The template typed by hand ("edit").
    pub rename_custom: String,
    /// Start Number (0 = 1).
    pub rename_start: usize,
    /// File Handling ▸ Make a Second Copy To.
    pub second_copy: bool,
    pub second_copy_to: String,
    /// File Handling ▸ Add to Collection: an album, or (`None`) a new one named `new_collection`.
    pub add_to_collection: bool,
    pub collection: Option<u64>,
    pub new_collection: String,
    /// The source is a camera or card: its volume's mount point ("" = a folder). Only Copy as DNG and Copy apply.
    pub device_root: String,
    /// The window took its choices from what it remembers (once, when it opened).
    pub remembered: bool,
    /// Add to Collection was set by what the window was opened for, not by the last import ([`remember_into`]).
    #[serde(skip)]
    pub collection_from_context: Option<CollectionFromContext>,
    /// A scan of the current source has ended (its photos are the candidates, none if it found none).
    pub scanned: bool,
}

/// An Add to Collection the window took from what it was opened for (photos dropped on a collection, an import from
/// one): it applies to this import only, so the one remembered for the next stays the last import's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionFromContext {
    /// What the context set: the album, or (`None`) a new one named `new_collection`.
    pub collection: Option<u64>,
    pub new_collection: String,
    /// The last import's Add to Collection, collection and new collection's name: remembered in its place unless the
    /// choice is changed in the window.
    pub last: (bool, Option<u64>, String),
}

/// Destination ▸ Date Format: key and folder template, as Lightroom lists them (the menu shows each for today).
pub const DATE_FORMATS: &[(&str, &str)] = &[
    ("ymd", "{date:%Y}/{date:%Y-%m-%d}"),
    ("y_md", "{date:%Y}/{date:%m-%d}"),
    ("y_m_d", "{date:%Y}/{date:%m}/{date:%d}"),
    ("y_ym_ymd", "{date:%Y}/{date:%Y-%m}/{date:%Y-%m-%d}"),
    ("y_B_d", "{date:%Y}/{date:%B}/{date:%d}"),
    ("y_b_d", "{date:%Y}/{date:%b}/{date:%d}"),
    ("ymd_flat", "{date:%Y-%m-%d}"),
    ("ybd_flat", "{date:%Y %b %d}"),
    ("ymd8", "{date:%Y%m%d}"),
    ("y_ymd8", "{date:%Y}/{date:%Y%m%d}"),
    ("y_md4", "{date:%Y}/{date:%m%d}"),
    ("y_B", "{date:%Y}/{date:%B}"),
    ("y_m", "{date:%Y}/{date:%m}"),
    ("y_ym", "{date:%Y}/{date:%Y-%m}"),
];

/// File Renaming ▸ Template: key, Lightroom's name, and the rename template (`{text}` = Custom Text / Shoot Name).
pub const RENAME_TEMPLATES: &[(&str, &str, &str)] = &[
    ("custom", "Custom Name", "{text}"),
    ("customNum", "Custom Name - Original File Number", "{text}-{num}"),
    ("customSeq", "Custom Name - Sequence", "{text}-{seq}"),
    ("dateName", "Date - Filename", "{date:%Y%m%d}-{name}"),
    ("filename", "Filename", "{name}"),
    ("filenameSeq", "Filename - Sequence", "{name}-{seq}"),
    ("shootNum", "Shoot Name - Original File Number", "{text}-{num}"),
    ("shootSeq", "Shoot Name - Sequence", "{text}-{seq}"),
    ("edit", "Custom Template…", ""),
];

/// The four ways in, as the top band names them, and what each does.
const MODES: [(&str, &str, &str); 4] = [
    ("dng", "Copy as DNG", "Copy photos as Digital Negative (DNG) and add to catalog"),
    ("copy", "Copy", "Copy photos to a new location and add to catalog"),
    ("move", "Move", "Move photos to a new location and add to catalog"),
    ("add", "Add", "Add photos to catalog without moving them"),
];

const VIEWS: [(&str, &str, &str); 3] = [("", "all", "All Photos"), ("new", "new", "New Photos"), ("dest", "dest", "Destination Folders")];

const SHOWS: [(&str, &str); 3] = [("", "All Files"), ("raw", "Raw"), ("jpeg", "JPEG")];
const SORTS: [(&str, &str); 4] = [("", "Capture Time"), ("checked", "Checked State"), ("name", "File Name"), ("type", "Media Type")];

const TOP_H: f32 = 66.0;
const FOOT_H: f32 = 36.0;
const LEFT_W: f32 = 232.0;
const RIGHT_W: f32 = 316.0;
const LABEL_W: f32 = 104.0;
const HEADER_H: f32 = 25.0;

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn tr(s: &str) -> &str {
    crate::i18n::tr(s)
}

fn vertical(p: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
}

/// Text with Lightroom's dark drop shadow under it.
fn shadowed(p: &egui::Painter, pos: egui::Pos2, align: Align2, text: impl ToString, font: egui::FontId, col: Color32) -> Rect {
    let text = text.to_string();
    p.text(pos + vec2(0.0, 1.0), align, &text, font.clone(), Color32::from_black_alpha(150));
    p.text(pos, align, text, font, col)
}

fn triangle(p: &egui::Painter, c: egui::Pos2, open: bool, right_side: bool, col: Color32) {
    let s = 4.0;
    let pts = if open {
        vec![pos2(c.x - s, c.y - s * 0.55), pos2(c.x + s, c.y - s * 0.55), pos2(c.x, c.y + s * 0.65)]
    } else if right_side {
        vec![pos2(c.x + s * 0.55, c.y - s), pos2(c.x + s * 0.55, c.y + s), pos2(c.x - s * 0.65, c.y)]
    } else {
        vec![pos2(c.x - s * 0.55, c.y - s), pos2(c.x - s * 0.55, c.y + s), pos2(c.x + s * 0.65, c.y)]
    };
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}

fn can_copy(app: &LightcraftApp) -> bool {
    app.session.library.as_ref().is_some_and(|l| l.on_disk) || app.services.pick_folder.is_some()
}

/// Custom Text / Shoot Name / a subfolder name as a template takes it: no braces, no folder separators.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '{' | '}' | '/' | '\\' | ':')).collect::<String>().trim().to_string()
}

fn date_format(key: &str) -> &'static str {
    DATE_FORMATS.iter().find(|(k, _)| *k == key).map_or(DATE_FORMATS[0].1, |(_, f)| f)
}

fn rename_entry(key: &str) -> (&'static str, &'static str, &'static str) {
    RENAME_TEMPLATES.iter().copied().find(|(k, _, _)| *k == key).unwrap_or(RENAME_TEMPLATES[0])
}

/// The size the import window opens at: Lightroom Classic's larger window under the Classic layout.
pub(crate) fn window_size(app: &LightcraftApp) -> [f32; 2] {
    if crate::classic::layout::on(app) { [1240.0, 800.0] } else { super::DIALOG_SIZE }
}

/// The rename template File Renaming makes ("" when Rename Files is off).
pub fn rename_template(c: &ClassicChoices) -> String {
    if !c.rename_on {
        return String::new();
    }
    let (key, _, template) = rename_entry(&c.rename_template);
    if key == "edit" {
        return c.rename_custom.trim().to_string();
    }
    let text = clean(&c.rename_text);
    template.replace("{text}", if text.is_empty() { "Untitled" } else { &text })
}

/// The folder template Destination makes: Into Subfolder, then by date in the chosen format (or into one folder).
/// `None`: one folder, the destination itself.
pub fn folder_template(c: &ClassicChoices) -> Option<String> {
    let sub = if c.into_subfolder { clean(&c.subfolder) } else { String::new() };
    match (c.organize.as_str(), sub.is_empty()) {
        ("flat", true) => None,
        ("flat", false) => Some(sub),
        (_, true) => Some(date_format(&c.date_format).to_string()),
        (_, false) => Some(format!("{sub}/{}", date_format(&c.date_format))),
    }
}

/// Make the review's own fields (folders, rename, second copy, album) from the window's choices, so the import
/// runs as the upstream review's would.
pub fn sync(d: &mut ImportDialog) {
    match folder_template(&d.classic) {
        None => {
            d.organize = "flat".into();
        }
        Some(t) => {
            d.organize = "custom".into();
            d.folder_template = t;
        }
    }
    d.rename = rename_template(&d.classic);
    d.backup = if d.classic.second_copy { d.classic.second_copy_to.trim().to_string() } else { String::new() };
    if d.classic.add_to_collection {
        d.album = d.classic.collection;
        // (an empty name is no new collection here, as before upstream made the new album an `Option`)
        let name = d.classic.new_collection.trim();
        d.new_album = (d.album.is_none() && !name.is_empty()).then(|| name.to_string());
    } else {
        d.album = None;
        d.new_album = None;
    }
    // (a card is copied: Move and Add are not offered for one)
    if !d.classic.device_root.is_empty() && (!d.copy || d.move_files) {
        d.set_transfer(true, false);
    }
    if !d.copy || d.move_files {
        d.dng = false;
    }
}

fn mode_of(d: &ImportDialog) -> &'static str {
    match (d.copy, d.move_files, d.dng) {
        (false, ..) => "add",
        (true, true, _) => "move",
        (true, false, true) => "dng",
        (true, false, false) => "copy",
    }
}

fn set_mode(d: &mut ImportDialog, mode: &str) {
    match mode {
        "dng" => {
            d.set_transfer(true, false);
            d.dng = true;
        }
        "copy" => {
            d.set_transfer(true, false);
            d.dng = false;
        }
        "move" => {
            d.set_transfer(true, true);
            d.dng = false;
        }
        _ => {
            d.set_transfer(false, false);
            d.dng = false;
        }
    }
}

/// The window's choices as an Import Preset (or the remembered last import) keeps them.
pub fn settings_of(app: &LightcraftApp, d: &ImportDialog) -> ImportSettings {
    let c = &d.classic;
    let prefs = &app.ui.settings.classic_import;
    ImportSettings {
        mode: mode_of(d).into(),
        destination: d.destination.trim().to_string(),
        organize: c.organize.clone(),
        date_format: c.date_format.clone(),
        into_subfolder: c.into_subfolder,
        subfolder: c.subfolder.clone(),
        rename: c.rename_on,
        rename_template: c.rename_template.clone(),
        rename_text: c.rename_text.clone(),
        rename_custom: c.rename_custom.clone(),
        rename_start: c.rename_start,
        develop_preset: d.preset.clone(),
        metadata_preset: d.metadata_preset.clone(),
        keywords: d.keywords.clone(),
        second_copy: c.second_copy,
        second_copy_to: c.second_copy_to.clone(),
        add_to_collection: c.add_to_collection,
        collection: c.collection,
        new_collection: c.new_collection.clone(),
        previews: prefs.previews.clone(),
        smart_previews: prefs.smart_previews,
    }
}

/// Set the window's choices from `s` (an Import Preset, or the last import). A preset, metadata preset or collection
/// that has gone since is left out; a card is still copied.
pub fn apply(app: &mut LightcraftApp, d: &mut ImportDialog, s: &ImportSettings) {
    let mode = if !can_copy(app) { "add" } else if s.mode.is_empty() { mode_of(d) } else { s.mode.as_str() };
    set_mode(d, mode);
    d.destination = s.destination.clone();
    let c = &mut d.classic;
    c.organize = s.organize.clone();
    c.date_format = s.date_format.clone();
    c.into_subfolder = s.into_subfolder;
    c.subfolder = s.subfolder.clone();
    c.rename_on = s.rename;
    c.rename_template = s.rename_template.clone();
    c.rename_text = s.rename_text.clone();
    c.rename_custom = s.rename_custom.clone();
    c.rename_start = s.rename_start;
    c.second_copy = s.second_copy;
    c.second_copy_to = s.second_copy_to.clone();
    c.add_to_collection = s.add_to_collection;
    c.collection = s.collection.filter(|id| app.session.catalog.album(lightcraft_catalog::AlbumId(*id)).is_some_and(|a| !a.folder && !a.is_smart()));
    c.new_collection = s.new_collection.clone();
    d.preset = if app.session.presets.iter().any(|p| p.id == s.develop_preset) { s.develop_preset.clone() } else { String::new() };
    d.metadata_preset =
        if app.session.metadata_presets.iter().any(|m| m.name == s.metadata_preset) { s.metadata_preset.clone() } else { String::new() };
    d.keywords = s.keywords.clone();
    let prefs = &mut app.ui.settings.classic_import;
    if PREVIEWS.iter().any(|(k, _)| *k == s.previews) {
        prefs.previews = s.previews.clone();
    }
    prefs.smart_previews = s.smart_previews;
    sync(d);
}

/// The volume `paths` are the camera or card of (its mount point), if one of them is a device's folder.
fn device_of(paths: &[String]) -> Option<String> {
    let devices = lightcraft_engine::devices::devices();
    paths.iter().find_map(|p| devices.iter().find(|d| d.path == *p || d.root == *p).map(|d| d.root.clone()))
}

/// A review opening under the Classic layout (a scan that ended, a drop): its choices are what the last import was
/// started with. `device`: the source is a camera or card.
pub(crate) fn remember_into(app: &mut LightcraftApp, d: &mut ImportDialog, device: bool) {
    if !crate::classic::layout::on(app) || d.classic.remembered {
        return;
    }
    d.classic.remembered = true;
    d.classic.device_root = device_of(&d.sources).or_else(|| device.then(|| d.sources.first().cloned()).flatten()).unwrap_or_default();
    // an album the review was opened for (photos dropped on a collection, an import from one) is kept: the window's
    // Add to Collection takes it, whatever the last import did
    let opened_for = (d.album, d.new_album.as_deref().map(str::trim).unwrap_or_default().to_string());
    let last = app.ui.settings.classic_import.last.clone();
    if let Some(last) = &last {
        apply(app, d, last);
    }
    if opened_for.0.is_some() || !opened_for.1.is_empty() {
        d.classic.add_to_collection = true;
        d.classic.collection = opened_for.0;
        d.classic.new_collection = if opened_for.0.is_none() { opened_for.1 } else { String::new() };
        // (for this import only: the next window still opens with the last import's collection)
        let last = last.unwrap_or_default();
        d.classic.collection_from_context = Some(CollectionFromContext {
            collection: d.classic.collection,
            new_collection: d.classic.new_collection.clone(),
            last: (last.add_to_collection, last.collection, last.new_collection),
        });
    }
    sync(d);
    d.classic.scanned = !d.candidates.is_empty() || d.classic.scanned;
}

/// An import from the window started: its choices are remembered for the next window, the source and destination
/// go first in the FROM and TO menus. Returns the card to eject after, when Eject after import is on.
pub(crate) fn started(app: &mut LightcraftApp, d: &ImportDialog) -> Option<String> {
    if !crate::classic::layout::on(app) {
        return None;
    }
    let mut settings = settings_of(app, d);
    // a collection the window was opened for is not the one the next import goes to: unless it was changed in the
    // window, the last import's choice is remembered in its place
    let c = &d.classic;
    if let Some(ctx) = &c.collection_from_context
        && c.add_to_collection
        && c.collection == ctx.collection
        && (c.collection.is_some() || c.new_collection.trim() == ctx.new_collection.trim())
    {
        (settings.add_to_collection, settings.collection, settings.new_collection) = ctx.last.clone();
    }
    let prefs = &mut app.ui.settings.classic_import;
    prefs.last = Some(settings);
    if d.classic.device_root.is_empty() {
        for s in d.sources.iter().rev() {
            note_recent(&mut prefs.recent_sources, s);
        }
    }
    if d.copy && !d.destination.trim().is_empty() {
        note_recent(&mut prefs.recent_destinations, d.destination.trim());
    }
    (prefs.eject && d.copy && !d.classic.device_root.is_empty()).then(|| d.classic.device_root.clone())
}

/// File ▸ Import Photos… (and Import from Folder… / Import from Device) under the Classic layout: the import window
/// opens at once, with the choices the last import was started with, and scans `paths` (if any) in place. An import
/// window already open takes the new source. Another dialog open: the upstream review's flow, which waits for it.
pub(crate) fn open(app: &mut LightcraftApp, paths: Vec<String>, device_root: Option<String>) -> Result<Value, String> {
    match &app.ui.dialog {
        Some(Dialog::Import { .. }) => {}
        Some(_) => {
            if paths.is_empty() {
                return Err(crate::i18n::tr("Close the open dialog first").to_string());
            }
            let copy = device_root.is_some();
            let r = super::open(app, paths);
            if copy && r.is_ok() && let Some(t) = &mut app.scan {
                t.copy = true;
            }
            return r;
        }
        None => {
            if app.review_pending.is_some() {
                return Err("an import review is waiting for the open dialog to close".into());
            }
            let mut d = ImportDialog::new(Vec::new());
            d.library = Some(app.session.library_generation());
            d.classic.device_root = device_root.clone().unwrap_or_default();
            remember_into(app, &mut d, device_root.is_some());
            app.renderer.forget_imports();
            app.review_listed = None;
            app.ui.dialog = Some(Dialog::Import { opts: Box::new(d) });
        }
    }
    if paths.is_empty() {
        return Ok(json!({"open": true}));
    }
    let Some(Dialog::Import { opts }) = app.ui.dialog.as_mut() else { return Ok(Value::Null) };
    let mut d = std::mem::take(opts.as_mut());
    let r = pick_source(app, &mut d, paths, device_root);
    if let Some(Dialog::Import { opts }) = app.ui.dialog.as_mut() {
        **opts = d;
    }
    r
}

/// Show `paths` as the window's source and scan them (a device: always with its subfolders).
fn pick_source(app: &mut LightcraftApp, d: &mut ImportDialog, paths: Vec<String>, device_root: Option<String>) -> Result<Value, String> {
    let device = device_root.is_some();
    d.sources = paths.clone();
    d.candidates = Default::default();
    d.checked.clear();
    d.trashed.clear();
    (d.scan_limited, d.unreadable, d.unsupported) = (false, 0, 0);
    d.last_clicked = None;
    d.classic.scanned = false;
    d.classic.device_root = device_root.unwrap_or_default();
    sync(d);
    app.renderer.forget_imports();
    let subfolders = device || app.ui.settings.classic_import.subfolders;
    super::scan::open_in_place(app, paths, subfolders)
}

/// What the grid shows: groups (a heading in Destination Folders, else one group without) of candidate indexes, in
/// the window's sort.
fn shown(app: &LightcraftApp, d: &ImportDialog) -> Vec<(Option<String>, Vec<usize>)> {
    use lightcraft_catalog::query::cmp_name;
    let mut order: Vec<usize> = (0..d.candidates.len()).filter(|i| d.kind_shown(*i) && (d.classic.view != "new" || d.importable(*i))).collect();
    let c = &d.candidates;
    let name = |i: usize| c[i].name.as_str();
    match d.classic.sort.as_str() {
        "checked" => order.sort_by(|a, b| {
            let on = |i: usize| d.checked.get(i).copied().unwrap_or(false) && d.importable(i);
            on(*b).cmp(&on(*a)).then_with(|| cmp_name(name(*a), name(*b)))
        }),
        "name" => order.sort_by(|a, b| cmp_name(name(*a), name(*b))),
        "type" => order.sort_by(|a, b| super::file_type(&c[*a]).cmp(&super::file_type(&c[*b])).then_with(|| cmp_name(name(*a), name(*b)))),
        _ => order.sort_by(|a, b| {
            // (no capture time: after those that have one)
            match (&c[*a].captured, &c[*b].captured) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| cmp_name(name(*a), name(*b)))
        }),
    }
    if d.classic.view != "dest" {
        return vec![(None, order)];
    }
    let organize = d.organize_param().ok().flatten();
    let root = destination_title(app, d);
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for i in order {
        let folder = if d.copy {
            let folders = super::body::destination_parts(app, d, &c[i], &organize).map(|(f, _)| f).unwrap_or_default();
            std::iter::once(root.clone()).chain(folders).collect::<Vec<_>>().join("/")
        } else {
            std::path::Path::new(&c[i].path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
        };
        match groups.iter_mut().find(|(f, _)| *f == folder) {
            Some((_, v)) => v.push(i),
            None => groups.push((folder, vec![i])),
        }
    }
    groups.sort_by(|a, b| cmp_name(&a.0, &b.0));
    groups.into_iter().map(|(f, v)| (Some(f), v)).collect()
}

/// The source as the top band names it.
fn source_title(d: &ImportDialog) -> String {
    if !d.classic.device_root.is_empty() {
        return std::path::Path::new(&d.classic.device_root).file_name().map_or_else(|| d.classic.device_root.clone(), |n| n.to_string_lossy().to_string());
    }
    match d.sources.as_slice() {
        [] => tr("Select a source").to_string(),
        [one] => std::path::Path::new(one).file_name().map_or_else(|| one.clone(), |n| n.to_string_lossy().to_string()),
        many => crate::i18n::tr_format!("{n} items", n = many.len()),
    }
}

/// Where the files go, as the top band names it.
fn destination_title(app: &LightcraftApp, d: &ImportDialog) -> String {
    if !d.copy {
        return tr("My Catalog").to_string();
    }
    let dest = d.destination.trim();
    if dest.is_empty() {
        return app.session.library.as_ref().map_or_else(|| tr("Library Originals").to_string(), |_| tr("Library Originals").to_string());
    }
    std::path::Path::new(dest).file_name().map_or_else(|| dest.to_string(), |n| n.to_string_lossy().to_string())
}

/// What the import will bring in: photos and bytes.
fn totals(d: &ImportDialog) -> (usize, u64) {
    let picked = (0..d.candidates.len()).filter(|i| d.checked.get(*i).copied().unwrap_or(false) && d.importable(*i));
    picked.fold((0, 0), |(n, b), i| (n + 1, b + d.candidates[i].file_size))
}

fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(if bytes > 0 { 1.0 } else { 0.0 }))
    }
}

/// The window (see the module docs). It takes the room the dialog's body has, whatever the window's size.
pub(super) fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &mut ImportDialog) {
    let measuring = controls::measuring(ui);
    let width = ui.available_width().max(480.0);
    let room = super::body::room_below(ui).map(|r| r - ui.spacing().item_spacing.y).unwrap_or_else(|| ui.available_height());
    let height = if room.is_finite() { room.floor().clamp(380.0, 4000.0) } else { 640.0 };
    let (full, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    // (a measuring run only needs the size: nothing in it may act or register)
    if measuring {
        return;
    }
    sync(d);
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(full, 0.0, rgb(0x1e1e1e));
    let top = Rect::from_min_size(full.min, vec2(full.width(), TOP_H));
    let foot = Rect::from_min_max(pos2(full.left(), full.bottom() - FOOT_H), full.max);
    let mid = Rect::from_min_max(pos2(full.left(), top.bottom()), pos2(full.right(), foot.top()));
    top_band(app, ui, &t, d, top);
    if app.ui.settings.classic_import.compact {
        let w = RIGHT_W.max(mid.width() * 0.5).min(mid.width());
        let right = Rect::from_center_size(mid.center(), vec2(w, mid.height()));
        ui.painter().rect_filled(mid, 0.0, rgb(0x2e2e2e));
        settings_panel(app, ui, &t, d, right);
    } else {
        let left = Rect::from_min_max(mid.min, pos2(mid.left() + LEFT_W, mid.bottom()));
        let right = Rect::from_min_max(pos2(mid.right() - RIGHT_W, mid.top()), mid.max);
        let centre = Rect::from_min_max(pos2(left.right(), mid.top()), pos2(right.left(), mid.bottom()));
        source_panel(app, ui, &t, d, left);
        centre_panel(app, ui, &t, d, centre);
        settings_panel(app, ui, &t, d, right);
    }
    footer(app, ui, &t, d, foot);
    sync(d);
}

fn child(ui: &mut egui::Ui, r: Rect, salt: &str) -> egui::Ui {
    ui.new_child(egui::UiBuilder::new().id_salt(("classic-import", salt)).max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)))
}

/// A clickable spot painted by hand, registered under `id` for scripts and tests.
fn spot(ui: &mut egui::Ui, id: &str, r: Rect, enabled: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(r, egui::Id::unique(("classic-import-spot", id)), sense);
    crate::widgets::register_response(id, r, &resp);
    resp
}

// ------------------------------------------------------------------------------------------------ top band

fn top_band(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog, r: Rect) {
    {
        let p = ui.painter();
        vertical(p, r, rgb(0x343434), rgb(0x1f1f1f));
        p.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, rgb(0x000000)));
        p.line_segment([pos2(r.left(), r.top() + 0.5), pos2(r.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x4a4a4a)));
    }
    // FROM
    let from = side_menu_face(ui, t, r, true, tr("FROM"), &source_title(d), "button:importFrom");
    from_menu(app, ui, d, &from);
    // TO
    let to = side_menu_face(ui, t, r, false, tr("TO"), &destination_title(app, d), "button:importTo");
    to_menu(app, ui, d, &to);
    // the four ways in
    let device = !d.classic.device_root.is_empty();
    let copying = can_copy(app);
    let chosen = mode_of(d);
    let p = ui.painter().clone();
    let galleys: Vec<_> = MODES
        .iter()
        .map(|(key, label, _)| {
            let on = *key == chosen;
            let font = if on { t.semibold(18.0) } else { t.font(13.5) };
            p.layout_no_wrap(tr(label).to_string(), font, Color32::WHITE)
        })
        .collect();
    let gap = 30.0;
    let total: f32 = galleys.iter().map(|g| g.size().x).sum::<f32>() + gap * (MODES.len() as f32 - 1.0);
    let mut x = r.center().x - total / 2.0;
    let base = r.top() + 31.0;
    for ((key, label, _), g) in MODES.iter().zip(&galleys) {
        let enabled = match *key {
            "add" => !device,
            "move" => !device && copying,
            _ => copying,
        };
        let size = g.size();
        let rect = Rect::from_min_size(pos2(x, base - size.y / 2.0), size);
        let id = match *key {
            "dng" => "button:importCopyDng",
            "copy" => "button:importCopy",
            "move" => "button:importMove",
            _ => "button:importAdd",
        };
        let resp = spot(ui, id, rect.expand2(vec2(6.0, 6.0)), enabled);
        let on = *key == chosen;
        let col = if on {
            rgb(0xeeeeee)
        } else if !enabled {
            rgb(0x4c4c4c)
        } else if resp.hovered() {
            rgb(0xc4c4c4)
        } else {
            rgb(0x8a8a8a)
        };
        let font = if on { t.semibold(18.0) } else { t.font(13.5) };
        shadowed(&p, rect.left_center(), Align2::LEFT_CENTER, tr(label), font, col);
        if resp.clicked() && enabled {
            set_mode(d, key);
        }
        x += size.x + gap;
        let _ = label;
    }
    let help = MODES.iter().find(|(k, _, _)| *k == chosen).map_or("", |(_, _, h)| *h);
    let hr = p.text(pos2(r.center().x, r.top() + 53.0), Align2::CENTER_CENTER, tr(help), t.font(11.0), rgb(0x8c8c8c));
    register(ui, "label:importModeHelp", hr);
}

/// FROM or TO: the small word over the name, the name with its ▾; the whole is the menu's face.
fn side_menu_face(ui: &mut egui::Ui, t: &Tokens, band: Rect, left: bool, word: &str, name: &str, id: &str) -> egui::Response {
    let p = ui.painter().clone();
    let max = band.width() * 0.26;
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), t.font(18.0), rgb(0xdcdcdc));
    job.wrap.max_width = max;
    job.wrap.max_rows = 1;
    let g = p.layout_job(job);
    let (x, align) = if left { (band.left() + 22.0, Align2::LEFT_CENTER) } else { (band.right() - 22.0, Align2::RIGHT_CENTER) };
    shadowed(&p, pos2(x, band.top() + 18.0), align, word, t.semibold(10.5), rgb(0x9a9a9a));
    let arrow_w = 14.0;
    let w = g.size().x + arrow_w;
    let left_x = if left { x } else { x - w };
    let face = Rect::from_min_size(pos2(left_x, band.top() + 30.0), vec2(w, g.size().y.max(20.0)));
    let resp = spot(ui, id, face.expand(3.0), true);
    let col = if resp.hovered() { rgb(0xffffff) } else { rgb(0xdcdcdc) };
    p.galley(pos2(face.left(), face.center().y - g.size().y / 2.0), g, col);
    let c = pos2(face.right() - 5.0, face.center().y + 1.0);
    p.add(egui::Shape::convex_polygon(vec![pos2(c.x - 4.0, c.y - 2.5), pos2(c.x + 4.0, c.y - 2.5), pos2(c.x, c.y + 2.5)], col, Stroke::NONE));
    resp
}

fn from_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &mut ImportDialog, face: &egui::Response) {
    let devices = lightcraft_engine::devices::devices();
    let recent = app.ui.settings.classic_import.recent_sources.clone();
    let mut pick: Option<(Vec<String>, Option<String>)> = None;
    let mut other = false;
    let picker = app.services.pick_folder.is_some();
    Menu::new(tr("From").to_owned()).id_salt("classic-import-from").opened_by(face, Trigger::Click).show(ui, |ui, _| {
        for (k, dv) in devices.iter().enumerate() {
            let row = MenuItem::new(dv.name.clone()).id_salt(("classic-import-from", "device", k)).entry_checked(d.classic.device_root == dv.root).show(ui);
            crate::widgets::register_response(format!("button:importFrom-device:{k}"), row.response.rect, &row.response);
            if row.ran {
                pick = Some((vec![dv.path.clone()], Some(dv.root.clone())));
            }
        }
        if !devices.is_empty() && (!recent.is_empty() || picker) {
            craft::ui::display::Divider::horizontal().show(ui);
        }
        for (k, path) in recent.iter().enumerate() {
            let name = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().to_string());
            let on = d.classic.device_root.is_empty() && d.sources.first() == Some(path);
            let row = MenuItem::new(name).id_salt(("classic-import-from", "recent", k)).entry_checked(on).show(ui);
            crate::widgets::register_response(format!("button:importFrom-recent:{k}"), row.response.rect, &row.response);
            if row.ran {
                pick = Some((vec![path.clone()], None));
            }
        }
        if picker {
            if !recent.is_empty() {
                craft::ui::display::Divider::horizontal().show(ui);
            }
            let row = MenuItem::new(tr("Other Source…").to_owned()).id_salt(("classic-import-from", "other")).show(ui);
            crate::widgets::register_response("button:importFrom-other", row.response.rect, &row.response);
            other |= row.ran;
        }
        if devices.is_empty() && recent.is_empty() && !picker {
            let _ = MenuItem::new(tr("Pick a folder under Files").to_owned()).id_salt(("classic-import-from", "none")).enabled(false).show(ui);
        }
    });
    if other && let Some(f) = app.services.pick_folder.as_mut().and_then(|f| f()) {
        pick = Some((vec![f], None));
    }
    if let Some((paths, root)) = pick
        && let Err(e) = pick_source(app, d, paths, root)
    {
        app.toast(ui.ctx(), e);
    }
}

fn to_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &mut ImportDialog, face: &egui::Response) {
    let recent = app.ui.settings.classic_import.recent_destinations.clone();
    let picker = app.services.pick_folder.is_some();
    let mut other = false;
    Menu::new(tr("To").to_owned()).id_salt("classic-import-to").opened_by(face, Trigger::Click).show(ui, |ui, _| {
        if !d.copy {
            let _ = MenuItem::new(tr("My Catalog").to_owned()).id_salt(("classic-import-to", "catalog")).entry_checked(true).show(ui);
            return;
        }
        let row = MenuItem::new(tr("Library Originals").to_owned()).id_salt(("classic-import-to", "library")).entry_checked(d.destination.trim().is_empty()).show(ui);
        crate::widgets::register_response("button:importTo-library", row.response.rect, &row.response);
        if row.ran {
            d.destination.clear();
        }
        for (k, path) in recent.iter().enumerate() {
            let name = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().to_string());
            let row = MenuItem::new(name).id_salt(("classic-import-to", "recent", k)).entry_checked(d.destination.trim() == path).show(ui);
            crate::widgets::register_response(format!("button:importTo-recent:{k}"), row.response.rect, &row.response);
            if row.ran {
                d.destination = path.clone();
            }
        }
        if picker {
            craft::ui::display::Divider::horizontal().show(ui);
            let row = MenuItem::new(tr("Other Destination…").to_owned()).id_salt(("classic-import-to", "other")).show(ui);
            crate::widgets::register_response("button:importTo-other", row.response.rect, &row.response);
            other |= row.ran;
        }
    });
    if other && let Some(f) = app.services.pick_folder.as_mut().and_then(|f| f()) {
        d.destination = f;
    }
}

// ------------------------------------------------------------------------------------------------ panels

/// A panel's header, as Lightroom's: the left column's title and triangle on the left, the right column's on the
/// right. Returns whether the panel is open (a click folds it).
fn section(ui: &mut egui::Ui, t: &Tokens, key: &str, title: &str, left: bool) -> bool {
    let id = egui::Id::unique(("classic-import-section", key));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click());
    crate::widgets::register_response(format!("section:import.{key}"), r, &resp);
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let p = ui.painter();
    let warm = if resp.hovered() { 6 } else { 0 };
    vertical(p, r, Color32::from_gray(0x3a + warm), Color32::from_gray(0x2e + warm));
    p.line_segment([pos2(r.left(), r.top() + 0.5), pos2(r.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x4a4a4a)));
    p.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, rgb(0x000000)));
    let cy = r.center().y;
    let (tri_x, text_x, align) = if left { (r.left() + 13.0, r.left() + 26.0, Align2::LEFT_CENTER) } else { (r.right() - 13.0, r.right() - 26.0, Align2::RIGHT_CENTER) };
    triangle(p, pos2(tri_x, cy), open, !left, rgb(0xb4b4b4));
    shadowed(p, pos2(text_x, cy), align, tr(title), t.font(13.0), rgb(0xbcbcbc));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, tr(title)));
    open
}

/// An open panel's body: Lightroom's lighter field with its rim.
fn panel_body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let made = egui::Frame::NONE
        .fill(rgb(0x505050))
        .stroke(Stroke::new(1.0, rgb(0x000000)))
        .inner_margin(egui::Margin { left: 8, right: 8, top: 7, bottom: 8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            add(ui);
        });
    let b = made.response.rect.shrink(1.0);
    ui.painter().line_segment([pos2(b.left(), b.top() + 0.5), pos2(b.right(), b.top() + 0.5)], Stroke::new(1.0, rgb(0x626262)));
}

/// A row with Lightroom's right-aligned label before its control.
fn row<R>(ui: &mut egui::Ui, t: &Tokens, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(LABEL_W, 22.0), Sense::hover());
        shadowed(ui.painter(), pos2(r.right() - 4.0, r.center().y), Align2::RIGHT_CENTER, tr(label), t.font(11.5), rgb(0xc8c8c8));
        add(ui)
    })
    .inner
}

/// A line of small text (a value, an example, a hint) set in from the label column.
fn note(ui: &mut egui::Ui, t: &Tokens, id: Option<&str>, text: &str, col: Color32) {
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        let r = ui.add(egui::Label::new(egui::RichText::new(text).font(t.font(10.5)).color(col)).truncate());
        if let Some(id) = id {
            register(ui, id, r.rect);
        }
    });
}

fn source_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog, r: Rect) {
    ui.painter().rect_filled(r, 0.0, rgb(0x2e2e2e));
    ui.painter().line_segment([pos2(r.right() - 0.5, r.top()), pos2(r.right() - 0.5, r.bottom())], Stroke::new(1.0, rgb(0x000000)));
    let mut ui = child(ui, r.shrink2(vec2(6.0, 6.0)), "source");
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 0.0;
    if !section(ui, t, "source", "Source", true) {
        return;
    }
    let body = Rect::from_min_max(ui.cursor().min, pos2(ui.max_rect().right(), ui.max_rect().bottom()));
    ui.painter().rect(body, 0.0, rgb(0x505050), Stroke::new(1.0, rgb(0x000000)), StrokeKind::Inside);
    ui.painter().line_segment([pos2(body.left() + 1.0, body.top() + 1.5), pos2(body.right() - 1.0, body.top() + 1.5)], Stroke::new(1.0, rgb(0x626262)));
    let mut inner = child(ui, body.shrink2(vec2(6.0, 6.0)), "source-body");
    let ui = &mut inner;
    ui.spacing_mut().item_spacing.y = 4.0;
    // Include Subfolders: a folder is scanned again with or without them
    let prefs = &mut app.ui.settings.classic_import;
    let before = prefs.subfolders;
    controls::check(ui, "check:importSubfolders", "Include Subfolders", &mut prefs.subfolders);
    let mut rescan: Option<(Vec<String>, Option<String>)> = None;
    if before != app.ui.settings.classic_import.subfolders && d.classic.device_root.is_empty() && !d.sources.is_empty() {
        rescan = Some((d.sources.clone(), None));
    }
    // Devices
    let devices = lightcraft_engine::devices::devices();
    if !devices.is_empty() {
        sub_heading(ui, t, "Devices");
        for (k, dv) in devices.iter().enumerate() {
            let on = d.classic.device_root == dv.root;
            if tree_line(ui, t, &format!("importDevice:{k}"), &dv.name, 0, None, on) {
                rescan = Some((vec![dv.path.clone()], Some(dv.root.clone())));
            }
        }
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            controls::check(ui, "check:importEject", "Eject after import", &mut app.ui.settings.classic_import.eject);
        });
        ui.add_space(4.0);
    }
    sub_heading(ui, t, "Files");
    let current = if d.classic.device_root.is_empty() { d.sources.first().cloned() } else { None };
    egui::ScrollArea::vertical().id_salt("classic-import-files").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (name, path) in roots() {
            folder_node(ui, t, &name, &path, 0, current.as_deref(), &mut rescan);
        }
    });
    if let Some((paths, root)) = rescan
        && let Err(e) = pick_source(app, d, paths, root)
    {
        app.toast(ui.ctx(), e);
    }
}

fn sub_heading(ui: &mut egui::Ui, t: &Tokens, title: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    shadowed(ui.painter(), pos2(r.left() + 2.0, r.center().y), Align2::LEFT_CENTER, tr(title), t.semibold(11.5), rgb(0xd0d0d0));
}

/// The Files tree's first level: the home folder's usual photo places, then the mounted volumes.
fn roots() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        out.push((home.file_name().map_or_else(|| "Home".to_string(), |n| n.to_string_lossy().to_string()), home.to_string_lossy().to_string()));
        for sub in ["Desktop", "Documents", "Downloads", "Pictures"] {
            let p = home.join(sub);
            if p.is_dir() {
                out.push((tr(sub).to_string(), p.to_string_lossy().to_string()));
            }
        }
    }
    if cfg!(target_os = "macos")
        && let Ok(rd) = std::fs::read_dir("/Volumes")
    {
        let mut vols: Vec<(String, String)> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| (e.file_name().to_string_lossy().to_string(), e.path().to_string_lossy().to_string()))
            .collect();
        vols.sort();
        out.extend(vols);
    }
    out
}

/// One line of the Source tree: a disclosure triangle (when `open` is given) and the name; highlighted when it is the
/// source. Returns whether the name was clicked.
fn tree_line(ui: &mut egui::Ui, t: &Tokens, id: &str, name: &str, depth: usize, open: Option<&mut bool>, on: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 19.0), Sense::hover());
    let x = r.left() + 4.0 + depth as f32 * 12.0;
    let resp = spot(ui, id, r, true);
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    if on {
        p.rect_filled(r, 0.0, rgb(0xb4b4b4));
    } else if resp.hovered() {
        p.rect_filled(r, 0.0, rgb(0x5c5c5c));
    }
    let ink = if on { rgb(0x161616) } else { rgb(0xc8c8c8) };
    let mut toggled = false;
    if let Some(open) = open {
        let tri = Rect::from_center_size(pos2(x + 5.0, r.center().y), vec2(14.0, 18.0));
        let hit = ui.interact(tri, egui::Id::unique(("classic-import-tri", id)), Sense::click());
        triangle(&p, tri.center(), *open, false, if on { rgb(0x2a2a2a) } else { rgb(0xa8a8a8) });
        if hit.clicked() {
            *open = !*open;
            toggled = true;
        }
    }
    // a folder glyph
    let g = Rect::from_min_size(pos2(x + 13.0, r.center().y - 4.5), vec2(12.0, 9.0));
    p.rect_filled(g, 1.0, if on { rgb(0x3a3a3a) } else { rgb(0x9a9a9a) });
    p.rect_filled(Rect::from_min_size(g.min - vec2(0.0, 2.0), vec2(5.0, 3.0)), 1.0, if on { rgb(0x3a3a3a) } else { rgb(0x9a9a9a) });
    p.text(pos2(x + 30.0, r.center().y), Align2::LEFT_CENTER, name, t.font(11.5), ink);
    resp.clicked() && !toggled
}

/// A folder of the Files tree and, opened, its subfolders (listed off the UI thread). A folder that holds the source
/// starts open.
fn folder_node(ui: &mut egui::Ui, t: &Tokens, name: &str, path: &str, depth: usize, current: Option<&str>, pick: &mut Option<(Vec<String>, Option<String>)>) {
    let key = egui::Id::unique(("classic-import-tree", path.to_string()));
    let holds = current.is_some_and(|c| std::path::Path::new(c).starts_with(path) && c.trim_end_matches('/') != path.trim_end_matches('/'));
    let mut open = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(holds);
    let was = open;
    let on = current.is_some_and(|c| c.trim_end_matches('/') == path.trim_end_matches('/'));
    if tree_line(ui, t, &format!("importFolder:{path}"), name, depth, Some(&mut open), on) {
        *pick = Some((vec![path.to_string()], None));
    }
    if open != was {
        ui.data_mut(|d| d.insert_temp(key, open));
    }
    if open && depth < 16 {
        for (n, p) in crate::panels::left::subfolders(ui, path).iter() {
            folder_node(ui, t, n, p, depth + 1, current, pick);
        }
    }
}

fn centre_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog, r: Rect) {
    let tabs = Rect::from_min_size(r.min, vec2(r.width(), 30.0));
    let bar = Rect::from_min_max(pos2(r.left(), r.bottom() - 38.0), r.max);
    let grid = Rect::from_min_max(pos2(r.left(), tabs.bottom()), pos2(r.right(), bar.top()));
    {
        let p = ui.painter();
        p.rect_filled(grid, 0.0, rgb(0x404040));
        vertical(p, tabs, rgb(0x2e2e2e), rgb(0x282828));
        p.line_segment([pos2(tabs.left(), tabs.bottom() - 0.5), pos2(tabs.right(), tabs.bottom() - 0.5)], Stroke::new(1.0, rgb(0x000000)));
        p.rect_filled(bar, 0.0, rgb(0x525252));
        p.line_segment([pos2(bar.left(), bar.top() + 0.5), pos2(bar.right(), bar.top() + 0.5)], Stroke::new(1.0, rgb(0x000000)));
        p.line_segment([pos2(bar.left(), bar.top() + 1.5), pos2(bar.right(), bar.top() + 1.5)], Stroke::new(1.0, rgb(0x666666)));
    }
    // All Photos | New Photos | Destination Folders
    let p = ui.painter().clone();
    let gs: Vec<_> = VIEWS.iter().map(|(_, _, l)| p.layout_no_wrap(tr(l).to_string(), t.font(12.5), Color32::WHITE)).collect();
    let gap = 26.0;
    let total: f32 = gs.iter().map(|g| g.size().x).sum::<f32>() + gap * 2.0;
    let mut x = tabs.center().x - total / 2.0;
    for ((key, name, label), g) in VIEWS.iter().zip(&gs) {
        let rect = Rect::from_min_size(pos2(x, tabs.center().y - g.size().y / 2.0), g.size());
        let resp = spot(ui, &format!("button:importView-{name}"), rect.expand2(vec2(6.0, 5.0)), true);
        let on = d.classic.view == *key;
        let col = if on { rgb(0xf0f0f0) } else if resp.hovered() { rgb(0xc8c8c8) } else { rgb(0x8c8c8c) };
        shadowed(&p, rect.left_center(), Align2::LEFT_CENTER, tr(label), if on { t.semibold(12.5) } else { t.font(12.5) }, col);
        if resp.clicked() {
            d.classic.view = key.to_string();
        }
        x += g.size().x + gap;
    }
    grid_area(app, ui, t, d, grid);
    // Check All, Uncheck All, Sort, Thumbnails
    let mut bar_ui = child(ui, bar.shrink2(vec2(10.0, 6.0)), "bar");
    bar_ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let n = d.candidates.len();
        if button(ui, "importAll", "Check All", false).clicked() {
            if d.checked.len() < n {
                d.checked.resize(n, false);
            }
            for i in 0..n {
                d.checked[i] = d.checked_by_default(i);
            }
        }
        if button(ui, "importNone", "Uncheck All", false).clicked() {
            d.checked.iter_mut().for_each(|c| *c = false);
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new(format!("{}:", tr("Sort"))).font(t.font(11.5)).color(rgb(0xd4d4d4)));
        if let Some(k) = controls::select(ui, "importSort", "Sort", &d.classic.sort, &SORTS, true) {
            d.classic.sort = k;
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new(format!("{}:", tr("Show"))).font(t.font(11.5)).color(rgb(0xd4d4d4)));
        if let Some(k) = controls::select(ui, "importShow", "Show", &d.classic.show, &SHOWS, true) {
            d.classic.show = k;
        }
        let room = ui.available_width();
        if room > 180.0 {
            ui.add_space((room - 300.0).max(0.0));
            ui.allocate_ui_with_layout(vec2(room.min(300.0), 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                super::body::thumb_size_slider(app, ui);
            });
        }
    });
}

/// The grid of what the source holds, or a word on why there is none.
fn grid_area(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog, r: Rect) {
    let say = |ui: &mut egui::Ui, text: &str, sub: Option<String>| {
        let p = ui.painter();
        shadowed(p, pos2(r.center().x, r.center().y - 10.0), Align2::CENTER_CENTER, text, t.font(15.0), rgb(0xb4b4b4));
        if let Some(sub) = sub {
            p.text(pos2(r.center().x, r.center().y + 14.0), Align2::CENTER_CENTER, sub, t.font(11.5), rgb(0x8c8c8c));
        }
    };
    if let Some((done, total)) = super::scan::in_place_progress(app) {
        let line = if total == 0 { tr("Looking for photos…").to_string() } else { crate::i18n::tr_format!("Reading photos: {done} of {total}", done = done, total = total) };
        say(ui, &line, None);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    if d.sources.is_empty() {
        say(ui, tr("Select a source"), Some(tr("A card under Devices, or a folder under Files").to_string()));
        return;
    }
    if d.candidates.is_empty() {
        let sub = super::scan_note(d).or_else(|| (!app.ui.settings.classic_import.subfolders && d.classic.device_root.is_empty()).then(|| tr("Include Subfolders is off").to_string()));
        say(ui, tr(if d.classic.scanned { "No photos found" } else { "Select a source" }), sub);
        return;
    }
    let groups = shown(app, d);
    let order: Vec<usize> = groups.iter().flat_map(|(_, v)| v.iter().copied()).collect();
    if order.is_empty() {
        let hidden = (0..d.candidates.len()).any(|i| !d.kind_shown(i));
        if hidden && !(0..d.candidates.len()).any(|i| d.kind_shown(i)) {
            let what = if d.classic.show == "raw" { "No raw files here" } else { "No JPEGs here" };
            say(ui, tr(what), Some(tr("Set Show to All Files to see every photo").to_string()));
        } else {
            say(ui, tr("No new photos"), Some(tr("Every photo here is in the library already").to_string()));
        }
        return;
    }
    let mut top = r.top();
    if let Some(n) = super::scan_note(d) {
        let note = Rect::from_min_size(r.min, vec2(r.width(), 18.0));
        let lr = ui.painter().text(pos2(note.left() + 8.0, note.center().y), Align2::LEFT_CENTER, n, t.font(10.5), t.caution);
        register(ui, "label:importScanNote", lr);
        top = note.bottom();
    }
    let area = Rect::from_min_max(pos2(r.left(), top), r.max);
    let w = area.width() - 12.0;
    let cell = super::thumb_size(app.ui.import_thumb_size).min(w.max(1.0));
    let cols = ((w / cell).floor() as usize).max(1);
    let cw = (w / cols as f32).floor();
    // lay out: a heading per group (Destination Folders), cells in rows
    let mut items: Vec<(Rect, Option<usize>, Option<String>)> = Vec::new();
    let mut y = 0.0;
    for (head, v) in &groups {
        if let Some(h) = head {
            items.push((Rect::from_min_size(pos2(0.0, y), vec2(w, 24.0)), None, Some(format!("{h}  ·  {}", v.len()))));
            y += 24.0;
        }
        for (k, i) in v.iter().enumerate() {
            let (c, rr) = (k % cols, k / cols);
            items.push((Rect::from_min_size(pos2(c as f32 * cw, y + rr as f32 * cw), vec2(cw, cw)), Some(*i), None));
        }
        y += v.len().div_ceil(cols) as f32 * cw;
    }
    let mut grid_ui = child(ui, area, "grid");
    let mut visible = std::collections::HashSet::new();
    let mut clicked: Option<usize> = None;
    egui::ScrollArea::vertical().id_salt("classic-import-grid").max_height(area.height()).auto_shrink([false, false]).show_viewport(&mut grid_ui, |ui, viewport| {
        let (whole, _) = ui.allocate_exact_size(vec2(w, y.max(1.0)), Sense::hover());
        for (local, i, head) in &items {
            if !local.intersects(viewport.expand(cw)) {
                continue;
            }
            let rect = local.translate(whole.min.to_vec2());
            if let Some(h) = head {
                let p = ui.painter();
                p.rect_filled(rect, 0.0, rgb(0x343434));
                p.line_segment([pos2(rect.left(), rect.bottom() - 0.5), pos2(rect.right(), rect.bottom() - 0.5)], Stroke::new(1.0, rgb(0x000000)));
                p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, h, t.font(11.5), rgb(0xd0d0d0));
                continue;
            }
            let Some(i) = *i else { continue };
            if let Ok(slot) = u32::try_from(i) {
                visible.insert(slot);
            }
            if cell_view(app, ui, t, d, i, rect) {
                clicked = Some(i);
            }
        }
    });
    if let Some(i) = clicked {
        let shift = ui.input(|input| input.modifiers.shift);
        d.click_in(&order, i, shift);
    }
    app.renderer.retain_imports(&visible);
}

/// One cell of the grid: Lightroom's grey cell with the thumbnail and, for a photo that can come in, its checkbox
/// (unchecked ones dimmed); one that can't says why. Returns whether it was clicked (`import:{i}`).
fn cell_view(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &ImportDialog, i: usize, rect: Rect) -> bool {
    let Some(c) = d.candidates.get(i).cloned() else { return false };
    let Ok(slot_index) = u32::try_from(i) else { return false };
    let ok = d.importable(i);
    let on = d.checked.get(i).copied().unwrap_or(false) && ok;
    let out = crate::panels::detail::host::target(
        ui,
        ("import-cell", i),
        rect,
        crate::panels::detail::host::Target::new(c.name.clone()).tooltip(super::body::candidate_tip(&c)).selected(on).pointer_only(),
    );
    crate::widgets::register_response(format!("import:{i}"), rect, &out.response);
    let hovered = out.response.hovered();
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let bg: u8 = match (on, hovered) {
        (true, false) => 0x92,
        (true, true) => 0x9c,
        (false, false) => 0x6c,
        (false, true) => 0x76,
    };
    p.rect_filled(rect, 0.0, Color32::from_gray(bg));
    let light = Color32::from_gray(bg.saturating_add(14));
    p.line_segment([pos2(rect.right() - 0.5, rect.top()), pos2(rect.right() - 0.5, rect.bottom())], Stroke::new(1.0, rgb(0x454545)));
    p.line_segment([pos2(rect.left(), rect.bottom() - 0.5), pos2(rect.right(), rect.bottom() - 0.5)], Stroke::new(1.0, rgb(0x454545)));
    p.line_segment([pos2(rect.left() + 0.5, rect.top()), pos2(rect.left() + 0.5, rect.bottom() - 1.0)], Stroke::new(1.0, light));
    p.line_segment([pos2(rect.left(), rect.top() + 0.5), pos2(rect.right() - 1.0, rect.top() + 0.5)], Stroke::new(1.0, light));
    let m = (rect.width() * 0.1).max(8.0);
    let inner = Rect::from_min_max(rect.min + vec2(m, m + 4.0), rect.max - vec2(m, m));
    app.renderer.import_preview(&mut app.session, &c, slot_index, super::body::thumb_edge(inner.width(), ui.ctx().pixels_per_point()));
    if let Some(tex) = app.renderer.textures.get(&Slot::Import(slot_index)) {
        let [tw, th] = tex.size;
        let s = (inner.width() / tw as f32).min(inner.height() / th as f32);
        let fit = Rect::from_center_size(inner.center(), vec2(tw as f32 * s, th as f32 * s));
        let tint = if on {
            Color32::WHITE
        } else if ok {
            Color32::from_gray(150)
        } else {
            Color32::from_gray(96)
        };
        p.image(tex.id(), fit, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
        p.rect_stroke(fit.expand(0.5), 0.0, Stroke::new(1.0, rgb(0x0a0a0a)), StrokeKind::Outside);
    } else {
        p.rect_filled(inner.shrink(inner.width() * 0.1), 0.0, Color32::from_gray(bg.saturating_sub(16)));
    }
    if ok {
        // Lightroom's checkbox, top left
        let cb = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(12.0, 12.0));
        p.rect(cb, 2.0, if on { rgb(0xeeeeee) } else { rgb(0xb8b8b8) }, Stroke::new(1.0, rgb(0x2a2a2a)), StrokeKind::Inside);
        if on {
            let ink = Stroke::new(1.8, rgb(0x1a1a1a));
            p.line_segment([cb.left_center() + vec2(2.5, 0.5), cb.center_bottom() + vec2(-1.0, -3.0)], ink);
            p.line_segment([cb.center_bottom() + vec2(-1.0, -3.0), cb.right_top() + vec2(-2.5, 3.0)], ink);
        }
    } else {
        let in_trash = c.existing.is_some_and(|id| app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).is_some_and(|p| p.deleted));
        let why = match (&c.duplicate, &c.error) {
            (Some(_), _) if in_trash => "In Recently Deleted",
            (Some(r), _) if r == "path" => "In library",
            (Some(_), _) => "Duplicate",
            (None, None) if d.copy && d.is_browsed(i) => "In library",
            (None, Some(_)) => "Unreadable",
            _ => "",
        };
        if !why.is_empty() {
            p.text(pos2(rect.left() + 6.0, rect.top() + 4.0), Align2::LEFT_TOP, tr(why), t.semibold(10.0), rgb(0x2a2a2a));
        }
    }
    out.clicked()
}

fn settings_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog, r: Rect) {
    ui.painter().rect_filled(r, 0.0, rgb(0x2e2e2e));
    ui.painter().line_segment([pos2(r.left() + 0.5, r.top()), pos2(r.left() + 0.5, r.bottom())], Stroke::new(1.0, rgb(0x000000)));
    let mut inner = child(ui, r.shrink2(vec2(6.0, 6.0)), "settings");
    egui::ScrollArea::vertical().id_salt("classic-import-settings").auto_shrink([false, false]).show(&mut inner, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        if section(ui, t, "fileHandling", "File Handling", false) {
            panel_body(ui, |ui| file_handling(app, ui, t, d));
        }
        ui.add_space(4.0);
        if d.copy {
            if section(ui, t, "fileRenaming", "File Renaming", false) {
                panel_body(ui, |ui| file_renaming(app, ui, t, d));
            }
            ui.add_space(4.0);
        }
        if section(ui, t, "applyDuringImport", "Apply During Import", false) {
            panel_body(ui, |ui| apply_during(app, ui, t, d));
        }
        ui.add_space(4.0);
        if d.copy {
            if section(ui, t, "destination", "Destination", false) {
                panel_body(ui, |ui| destination(app, ui, t, d));
            }
            ui.add_space(4.0);
        }
    });
}

fn file_handling(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog) {
    let prefs = &mut app.ui.settings.classic_import;
    row(ui, t, "Build Previews", |ui| {
        if let Some(k) = controls::select(ui, "importPreviews", "Build Previews", &prefs.previews, &PREVIEWS, true) {
            prefs.previews = k;
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        controls::check(ui, "check:importSmartPreviews", "Build Smart Previews", &mut prefs.smart_previews);
    });
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        let mut on = true;
        ui.add_enabled_ui(false, |ui| controls::check(ui, "check:importSkipDuplicates", "Don't Import Suspected Duplicates", &mut on))
            .response
            .on_disabled_hover_text(tr("A photo the library has already is never imported a second time: it is shown dimmed and left unchecked."));
    });
    ui.add_space(2.0);
    // Make a Second Copy To (a copy or move only: adding in place copies nothing)
    ui.add_enabled_ui(d.copy, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(LABEL_W + 4.0);
            controls::check(ui, "check:importSecondCopy", "Make a Second Copy To:", &mut d.classic.second_copy);
        });
        if d.classic.second_copy {
            ui.horizontal(|ui| {
                ui.add_space(LABEL_W + 22.0);
                let none = d.classic.second_copy_to.trim().is_empty();
                let shown = if none { tr("No folder chosen").to_string() } else { d.classic.second_copy_to.clone() };
                let r = ui.add(egui::Label::new(egui::RichText::new(shown).font(t.font(10.5)).color(if none { rgb(0xe0b070) } else { rgb(0xd0d0d0) })).truncate());
                register(ui, "label:importBackup", r.rect);
            });
            if app.services.pick_folder.is_some() {
                ui.horizontal(|ui| {
                    ui.add_space(LABEL_W + 22.0);
                    if button(ui, "importBackup", "Choose…", false).clicked()
                        && let Some(f) = app.services.pick_folder.as_mut().and_then(|f| f())
                    {
                        d.classic.second_copy_to = f;
                    }
                });
            }
        }
    });
    ui.add_space(2.0);
    // Add to Collection
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        controls::check(ui, "check:importAddToCollection", "Add to Collection", &mut d.classic.add_to_collection);
    });
    if d.classic.add_to_collection {
        let mut albums: Vec<(String, String)> = vec![("new".into(), tr("New Collection…").to_string())];
        let mut regular: Vec<(u64, String)> =
            app.session.catalog.albums().filter(|a| !a.folder && !a.is_smart()).map(|a| (a.id.0, a.name.clone())).collect();
        regular.sort_by(|a, b| lightcraft_catalog::query::cmp_name(&a.1, &b.1));
        albums.extend(regular.iter().map(|(id, n)| (format!("album:{id}"), n.clone())));
        if d.classic.collection.is_some_and(|id| !regular.iter().any(|(r, _)| *r == id)) {
            d.classic.collection = None;
        }
        let value = d.classic.collection.map_or_else(|| "new".to_string(), |id| format!("album:{id}"));
        let options: Vec<(&str, &str)> = albums.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        row(ui, t, "Collection", |ui| {
            if let Some(k) = controls::select(ui, "importCollection", "Collection", &value, &options, false) {
                d.classic.collection = k.strip_prefix("album:").and_then(|id| id.parse().ok());
            }
        });
        if d.classic.collection.is_none() {
            if d.classic.new_collection.trim().is_empty() {
                d.classic.new_collection = tr("Imported Photos").to_string();
            }
            row(ui, t, "Name", |ui| {
                controls::text(ui, "field:importAlbumName", "New collection", &mut d.classic.new_collection, "Collection name", ui.available_width());
            });
        }
    }
}

fn file_renaming(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog) {
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        controls::check(ui, "check:importRenameOn", "Rename Files", &mut d.classic.rename_on);
    });
    let on = d.classic.rename_on;
    ui.add_enabled_ui(on, |ui| {
        let (key, _, template) = rename_entry(&d.classic.rename_template);
        let options: Vec<(&str, &str)> = RENAME_TEMPLATES.iter().map(|(k, l, _)| (*k, *l)).collect();
        row(ui, t, "Template", |ui| {
            if let Some(k) = controls::select(ui, "importRenameTemplate", "Template", key, &options, true) {
                d.classic.rename_template = k;
            }
        });
        let (key, _, template) = if d.classic.rename_template == key { (key, "", template) } else { rename_entry(&d.classic.rename_template) };
        if key == "edit" {
            row(ui, t, "Template", |ui| {
                controls::text(ui, "field:importRename", "Template", &mut d.classic.rename_custom, "{name}-{seq:3}", ui.available_width());
            });
            super::tags::unknown_tags_warning(ui, &d.classic.rename_custom);
        }
        if template.contains("{text}") {
            let label = if key.starts_with("shoot") { "Shoot Name" } else { "Custom Text" };
            row(ui, t, label, |ui| {
                controls::text(ui, "field:importRenameText", label, &mut d.classic.rename_text, "Untitled", ui.available_width());
            });
        }
        if template.contains("{seq") || (key == "edit" && d.classic.rename_custom.contains("{seq")) {
            let mut start = d.classic.rename_start.max(1).to_string();
            row(ui, t, "Start Number", |ui| {
                controls::text(ui, "field:importRenameStart", "Start Number", &mut start, "1", 64.0);
            });
            let digits: String = start.chars().filter(char::is_ascii_digit).collect();
            d.classic.rename_start = digits.parse::<usize>().unwrap_or(1).clamp(1, 9_999_999);
        }
        row(ui, t, "Extensions", |ui| {
            ui.label(egui::RichText::new(tr("Leave as-is")).font(t.font(11.5)).color(rgb(0xd0d0d0)));
        });
    });
    sync(d);
    let sample = d
        .candidates
        .iter()
        .enumerate()
        .find(|(i, _)| d.checked.get(*i).copied().unwrap_or(false) && d.importable(*i))
        .and_then(|(_, c)| super::body::destination_parts(app, d, c, &d.organize_param().ok().flatten()).map(|(_, n)| n));
    row(ui, t, "Sample", |ui| {
        let text = sample.unwrap_or_else(|| tr("(no photo checked)").to_string());
        let r = ui.add(egui::Label::new(egui::RichText::new(text).font(t.font(11.0)).color(rgb(0xd8d8d8))).truncate());
        register(ui, "label:importRenameSample", r.rect);
    });
}

fn apply_during(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog) {
    row(ui, t, "Develop Settings", |ui| {
        let entries = super::body::preset_entries(app, ui);
        if let Some(pid) = crate::widgets::select(
            ui,
            "combo:importPreset",
            crate::i18n::tr("Develop Settings"),
            d.preset.clone(),
            entries.as_slice(),
            Some(crate::i18n::tr("None").to_owned()),
            None,
        ) {
            d.preset = pid;
        }
    });
    row(ui, t, "Metadata", |ui| {
        let mut options = vec![("", tr("None"))];
        options.extend(app.session.metadata_presets.iter().map(|m| (m.name.as_str(), m.name.as_str())));
        if let Some(value) = controls::select(ui, "importMetadata", "Metadata", &d.metadata_preset, &options, false) {
            d.metadata_preset = value;
        }
    });
    row(ui, t, "Keywords", |ui| {
        controls::text(ui, "field:importKeywords", "Keywords", &mut d.keywords, "comma, separated", ui.available_width());
    });
    if d.trashed.iter().any(|t| *t) {
        row(ui, t, "Recently Deleted", |ui| {
            if let Some(value) = controls::select(
                ui,
                "importOnDeleted",
                "Recently deleted files",
                &d.on_deleted,
                &[("restore", "Restore them"), ("fresh", "Import as new"), ("", "Leave them")],
                true,
            ) {
                d.set_on_deleted(&value);
            }
        });
    }
}

fn destination(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog) {
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        controls::check(ui, "check:importIntoSubfolder", "Into Subfolder", &mut d.classic.into_subfolder);
    });
    if d.classic.into_subfolder {
        row(ui, t, "Subfolder", |ui| {
            controls::text(ui, "field:importSubfolder", "Subfolder", &mut d.classic.subfolder, "Untitled Import", ui.available_width());
        });
    }
    row(ui, t, "Organize", |ui| {
        if let Some(k) = controls::select(ui, "importOrganize", "Organize", &d.classic.organize, &[("", "By date"), ("flat", "Into one folder")], true) {
            d.classic.organize = k;
        }
    });
    if d.classic.organize != "flat" {
        // each format as it comes out for today
        let now = (app.session.clock)();
        let today = lightcraft_catalog::Photo::new(lightcraft_catalog::PhotoId(0), lightcraft_catalog::Source::File { path: String::new() }, "", "", 0, 0, &now);
        let labels: Vec<(String, String)> = DATE_FORMATS
            .iter()
            .map(|(k, f)| (k.to_string(), lightcraft_engine::rename::expand_folder(f, &today, 1).join("/")))
            .collect();
        let options: Vec<(&str, &str)> = labels.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let key = if d.classic.date_format.is_empty() { DATE_FORMATS[0].0.to_string() } else { d.classic.date_format.clone() };
        row(ui, t, "Date Format", |ui| {
            if let Some(k) = controls::select(ui, "importDateFormat", "Date Format", &key, &options, false) {
                d.classic.date_format = k;
            }
        });
    }
    row(ui, t, "Folder", |ui| {
        let shown = if d.destination.trim().is_empty() { tr("Library Originals").to_string() } else { d.destination.clone() };
        let r = ui.add(egui::Label::new(egui::RichText::new(shown).font(t.font(11.0)).color(rgb(0xd8d8d8))).truncate());
        register(ui, "label:importDestination", r.rect);
    });
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        if app.services.pick_folder.is_some()
            && button(ui, "importDest", "Choose…", false).clicked()
            && let Some(f) = app.services.pick_folder.as_mut().and_then(|f| f())
        {
            d.destination = f;
        }
        if !d.destination.trim().is_empty() && button(ui, "importDestReset", "Library", false).clicked() {
            d.destination.clear();
        }
    });
    sync(d);
    match lightcraft_engine::rename::folder_template_error(&d.folder_template).filter(|_| d.organize == "custom") {
        Some(e) => note(ui, t, None, &e, t.caution),
        None => {
            if let Some(example) = super::example_destination(app, d) {
                note(ui, t, Some("label:importExample"), &example, rgb(0xb8b8b8));
            }
            if let Some(b) = super::body::example_backup(app, d) {
                note(ui, t, Some("label:importBackupExample"), &crate::i18n::tr_format!("Second copy: {b}", b = b), rgb(0xa8a8a8));
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ footer

/// What a preset's name field is for while it is shown: a new preset, or a new name for the chosen one.
#[derive(Clone, Default)]
struct Naming {
    rename: bool,
    text: String,
}

fn naming_id() -> egui::Id {
    egui::Id::unique("classic-import-preset-naming")
}

fn footer(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog, r: Rect) {
    {
        let p = ui.painter();
        vertical(p, r, rgb(0x2c2c2c), rgb(0x222222));
        p.line_segment([pos2(r.left(), r.top() + 0.5), pos2(r.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x000000)));
    }
    // N photos / X GB, right
    let (n, bytes) = totals(d);
    let total = if n == 0 { tr("No photos checked").to_string() } else { format!("{} / {}", crate::i18n::tr_format!("{n} photo{}", crate::i18n::plural_s(n), n = n), size_text(bytes)) };
    let tr_rect = shadowed(ui.painter(), pos2(r.right() - 14.0, r.center().y), Align2::RIGHT_CENTER, &total, t.font(12.0), rgb(0xd4d4d4));
    register(ui, "label:importTotal", tr_rect);
    // compact switch, Import Preset, left
    let mut bar = child(ui, Rect::from_min_max(r.min + vec2(10.0, 4.0), pos2(tr_rect.left() - 12.0, r.bottom() - 4.0)), "footer");
    bar.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let compact = app.ui.settings.classic_import.compact;
        let (cr, _) = ui.allocate_exact_size(vec2(22.0, 20.0), Sense::hover());
        let resp = spot(ui, "button:importCompact", cr, true).on_hover_text(tr(if compact { "Show the source and the photos" } else { "Show fewer options" }));
        let p = ui.painter();
        p.rect(cr, 3.0, if resp.hovered() { rgb(0x4a4a4a) } else { rgb(0x3a3a3a) }, Stroke::new(1.0, rgb(0x141414)), StrokeKind::Inside);
        let c = cr.center();
        let tri = if compact {
            vec![pos2(c.x - 4.5, c.y + 2.5), pos2(c.x + 4.5, c.y + 2.5), pos2(c.x, c.y - 3.0)]
        } else {
            vec![pos2(c.x - 4.5, c.y - 2.5), pos2(c.x + 4.5, c.y - 2.5), pos2(c.x, c.y + 3.0)]
        };
        p.add(egui::Shape::convex_polygon(tri, rgb(0xc8c8c8), Stroke::NONE));
        if resp.clicked() {
            app.ui.settings.classic_import.compact = !compact;
        }
        ui.add_space(6.0);
        ui.label(egui::RichText::new(format!("{}:", tr("Import Preset"))).font(t.font(11.5)).color(rgb(0xc8c8c8)));
        presets_menu(app, ui, t, d);
    });
}

fn presets_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, d: &mut ImportDialog) {
    let mut naming: Option<Naming> = ui.data(|m| m.get_temp(naming_id()));
    if let Some(n) = naming.as_mut() {
        controls::text(ui, "field:importPresetName", "Preset name", &mut n.text, "Preset name", 180.0);
        // a rename can't take another preset's name (two presets of one name, and the menu picks the first)
        let taken = {
            let prefs = &app.ui.settings.classic_import;
            n.rename && n.text.trim() != prefs.preset && prefs.presets.iter().any(|p| p.name == n.text.trim())
        };
        let named = !n.text.trim().is_empty() && !taken;
        let ok = ui.add_enabled_ui(named, |ui| button(ui, "importPresetName-ok", if n.rename { "Rename" } else { "Save" }, false)).inner;
        let cancel = button(ui, "importPresetName-cancel", "Cancel", false);
        if ok.clicked() {
            let name = n.text.trim().to_string();
            let settings = settings_of(app, d);
            let prefs = &mut app.ui.settings.classic_import;
            if n.rename {
                let old = prefs.preset.clone();
                if let Some(p) = prefs.presets.iter_mut().find(|p| p.name == old) {
                    p.name = name.clone();
                }
                prefs.presets.sort_by(|a, b| lightcraft_catalog::query::cmp_name(&a.name, &b.name));
            } else {
                prefs.presets.retain(|p| p.name != name);
                prefs.presets.push(NamedImport { name: name.clone(), settings });
                prefs.presets.sort_by(|a, b| lightcraft_catalog::query::cmp_name(&a.name, &b.name));
            }
            prefs.preset = name;
            naming = None;
        } else if cancel.clicked() {
            naming = None;
        }
        match naming {
            Some(n) => {
                ui.data_mut(|m| m.insert_temp(naming_id(), n));
            }
            None => ui.data_mut(|m| m.remove::<Naming>(naming_id())),
        }
        return;
    }
    let prefs = app.ui.settings.classic_import.clone();
    let current = prefs.presets.iter().find(|p| p.name == prefs.preset);
    let edited = current.is_some_and(|p| p.settings != settings_of(app, d));
    let face_text = match current {
        Some(p) if edited => format!("{} ({})", p.name, tr("edited")),
        Some(p) => p.name.clone(),
        None => tr("None").to_string(),
    };
    let face = craft::ui::buttons::Button::new(tr("Import Preset").to_owned()).painted(face_text).id_salt("importPresetMenu").show(ui);
    crate::widgets::register_response("combo:importPresetMenu", face.response.rect, &face.response);
    let mut load: Option<Option<ImportSettings>> = None;
    let mut action = "";
    Menu::new(tr("Import Preset").to_owned()).id_salt("classic-import-presets").opened_by(&face.response, Trigger::Click).show(ui, |ui, _| {
        let row = MenuItem::new(tr("None").to_owned()).id_salt(("classic-import-preset", "none")).entry_checked(current.is_none()).show(ui);
        crate::widgets::register_response("button:importPreset-none", row.response.rect, &row.response);
        if row.ran {
            load = Some(None);
        }
        for (k, p) in prefs.presets.iter().enumerate() {
            let row = MenuItem::new(p.name.clone()).id_salt(("classic-import-preset", k)).entry_checked(prefs.preset == p.name).show(ui);
            crate::widgets::register_response(format!("button:importPreset-{k}"), row.response.rect, &row.response);
            if row.ran {
                load = Some(Some(p.settings.clone()));
                action = "pick";
                ui.data_mut(|m| m.insert_temp(egui::Id::unique("classic-import-preset-picked"), p.name.clone()));
            }
        }
        craft::ui::display::Divider::horizontal().show(ui);
        let mut item = |ui: &mut egui::Ui, id: &'static str, label: String, enabled: bool| {
            let row = MenuItem::new(label).id_salt(("classic-import-preset", id)).enabled(enabled).show(ui);
            crate::widgets::register_response(format!("button:{id}"), row.response.rect, &row.response);
            if row.ran {
                action = id;
            }
        };
        item(ui, "importPresetSave", tr("Save Current Settings as New Preset…").to_string(), true);
        let named = current.map(|p| p.name.clone());
        let name = named.clone().unwrap_or_default();
        item(ui, "importPresetUpdate", crate::i18n::tr_format!("Update Preset “{name}”", name = name), named.is_some() && edited);
        item(ui, "importPresetRename", crate::i18n::tr_format!("Rename Preset “{name}”…", name = name), named.is_some());
        item(ui, "importPresetDelete", crate::i18n::tr_format!("Delete Preset “{name}”", name = name), named.is_some());
    });
    let _ = t;
    match (action, load) {
        ("pick", Some(Some(s))) => {
            let picked: Option<String> = ui.data(|m| m.get_temp(egui::Id::unique("classic-import-preset-picked")));
            apply(app, d, &s);
            app.ui.settings.classic_import.preset = picked.unwrap_or_default();
        }
        (_, Some(None)) => app.ui.settings.classic_import.preset.clear(),
        ("importPresetSave", _) => {
            ui.data_mut(|m| m.insert_temp(naming_id(), Naming { rename: false, text: String::new() }));
        }
        ("importPresetRename", _) => {
            ui.data_mut(|m| m.insert_temp(naming_id(), Naming { rename: true, text: prefs.preset.clone() }));
        }
        ("importPresetUpdate", _) => {
            let settings = settings_of(app, d);
            let prefs = &mut app.ui.settings.classic_import;
            let name = prefs.preset.clone();
            if let Some(p) = prefs.presets.iter_mut().find(|p| p.name == name) {
                p.settings = settings;
            }
        }
        ("importPresetDelete", _) => {
            let prefs = &mut app.ui.settings.classic_import;
            let name = std::mem::take(&mut prefs.preset);
            prefs.presets.retain(|p| p.name != name);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_makes_lightrooms_folders() {
        let mut c = ClassicChoices::default();
        assert_eq!(folder_template(&c).as_deref(), Some("{date:%Y}/{date:%Y-%m-%d}"), "by date, 2026/2026-12-13 first");
        c.date_format = "y_B_d".into();
        assert_eq!(folder_template(&c).as_deref(), Some("{date:%Y}/{date:%B}/{date:%d}"));
        c.into_subfolder = true;
        c.subfolder = " Trip {x}/ ".into();
        assert_eq!(folder_template(&c).as_deref(), Some("Trip x/{date:%Y}/{date:%B}/{date:%d}"), "a subfolder's name can't start tags or levels");
        c.organize = "flat".into();
        assert_eq!(folder_template(&c).as_deref(), Some("Trip x"));
        c.into_subfolder = false;
        assert_eq!(folder_template(&c), None, "into one folder: the destination itself");
        // every format is a folder template the import takes
        for (_, f) in DATE_FORMATS {
            assert!(lightcraft_engine::rename::folder_template_error(f).is_none(), "{f}");
        }
    }

    #[test]
    fn file_renaming_makes_rename_templates() {
        let mut c = ClassicChoices::default();
        assert_eq!(rename_template(&c), "", "Rename Files off: names kept");
        c.rename_on = true;
        assert_eq!(rename_template(&c), "Untitled");
        c.rename_template = "customSeq".into();
        c.rename_text = "Beach {day}".into();
        assert_eq!(rename_template(&c), "Beach day-{seq}");
        c.rename_template = "dateName".into();
        assert_eq!(rename_template(&c), "{date:%Y%m%d}-{name}");
        c.rename_template = "edit".into();
        c.rename_custom = " {camera}_{seq:4} ".into();
        assert_eq!(rename_template(&c), "{camera}_{seq:4}");
    }

    /// The window's choices land in the review's own fields, which `import::start` hands to `library.import`.
    #[test]
    fn sync_fills_the_reviews_fields() {
        let mut d = ImportDialog::new(Vec::new());
        d.set_transfer(true, false);
        d.classic.rename_on = true;
        d.classic.rename_template = "filenameSeq".into();
        d.classic.rename_start = 7;
        d.classic.second_copy = true;
        d.classic.second_copy_to = "/Volumes/Backup".into();
        d.classic.add_to_collection = true;
        d.classic.new_collection = "Shoot".into();
        sync(&mut d);
        assert_eq!((d.organize.as_str(), d.folder_template.as_str()), ("custom", "{date:%Y}/{date:%Y-%m-%d}"));
        assert_eq!(d.organize_param().unwrap().as_deref(), Some("{date:%Y}/{date:%Y-%m-%d}"));
        assert_eq!((d.rename.as_str(), d.rename_start()), ("{name}-{seq}", 7));
        assert_eq!(d.backup, "/Volumes/Backup");
        assert_eq!((d.album, d.new_album.as_deref()), (None, Some("Shoot")));
        d.classic.second_copy = false;
        d.classic.add_to_collection = false;
        sync(&mut d);
        assert!(d.backup.is_empty() && d.new_album.is_none(), "unticked: no second copy, no collection");
        // a card is copied, never added in place or moved
        d.classic.device_root = "/Volumes/EOS_DIGITAL".into();
        d.set_transfer(true, true);
        sync(&mut d);
        assert!(d.copy && !d.move_files);
        assert_eq!(mode_of(&d), "copy");
    }

    /// A window opened for a collection (photos dropped on it) adds this import to it, but the next window still opens
    /// with the last import's Add to Collection; one changed in the window is remembered.
    #[test]
    fn a_collection_the_window_was_opened_for_is_not_remembered_for_the_next_import() {
        let mut app = crate::LightcraftApp::new(lightcraft_engine::Session::new(), crate::Services { png: None, ..Default::default() });
        app.ui.settings.classic_layout = true;
        let before = ImportSettings { add_to_collection: true, collection: None, new_collection: "Shoot".into(), ..Default::default() };
        app.ui.settings.classic_import.last = Some(before.clone());
        let opened = |app: &mut crate::LightcraftApp| {
            let mut d = ImportDialog::new(Vec::new());
            d.album = Some(42);
            remember_into(app, &mut d, false);
            d
        };
        let d = opened(&mut app);
        assert_eq!((d.classic.add_to_collection, d.classic.collection), (true, Some(42)), "this import goes to the collection");
        started(&mut app, &d);
        let last = app.ui.settings.classic_import.last.clone().unwrap();
        assert_eq!((last.add_to_collection, last.collection, last.new_collection.as_str()), (true, None, "Shoot"), "the last import's stays");
        // changed in the window: that choice is the one remembered
        let mut d = opened(&mut app);
        (d.classic.collection, d.classic.new_collection) = (None, "Trip".into());
        started(&mut app, &d);
        let last = app.ui.settings.classic_import.last.clone().unwrap();
        assert_eq!((last.add_to_collection, last.collection, last.new_collection.as_str()), (true, None, "Trip"));
        // a window opened without a context remembers what it had
        let mut d = ImportDialog::new(Vec::new());
        remember_into(&mut app, &mut d, false);
        assert!(d.classic.collection_from_context.is_none());
        d.classic.add_to_collection = false;
        started(&mut app, &d);
        assert!(!app.ui.settings.classic_import.last.clone().unwrap().add_to_collection);
    }

    /// An Import Preset keeps the choices and gives them back.
    #[test]
    fn show_raw_or_jpeg_shows_and_imports_only_those() {
        use super::super::ImportCandidate;
        let c = |name: &str| ImportCandidate { path: format!("/card/DCIM/{name}"), name: name.into(), ..Default::default() };
        let mut d = ImportDialog::new(vec![c("A.CR3"), c("A.JPG"), c("B.dng"), c("B.jpeg"), c("C.HEIC")]);
        assert!((0..5).all(|i| d.importable(i)), "All Files: everything");
        d.classic.show = "raw".into();
        assert_eq!((0..5).filter(|i| d.importable(*i)).collect::<Vec<_>>(), [0, 2], "Raw: the raws, DNG among them");
        d.classic.show = "jpeg".into();
        assert_eq!((0..5).filter(|i| d.importable(*i)).collect::<Vec<_>>(), [1, 3], "JPEG: the JPEGs");
        assert!(d.checked[0], "a hidden file keeps its check mark for when it is shown again");
        d.classic.show.clear();
        assert!(d.importable(0) && d.importable(4));
    }

    #[test]
    fn settings_round_trip() {
        let mut app = crate::LightcraftApp::new(lightcraft_engine::Session::new(), crate::Services { png: None, ..Default::default() });
        let mut d = ImportDialog::new(Vec::new());
        set_mode(&mut d, "add");
        d.keywords = "beach, sun".into();
        d.classic.organize = "flat".into();
        d.classic.rename_on = true;
        d.classic.rename_text = "Trip".into();
        app.ui.settings.classic_import.previews = "standard".into();
        let s = settings_of(&app, &d);
        let json = serde_json::to_string(&s).unwrap();
        let back: ImportSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        let mut e = ImportDialog::new(Vec::new());
        app.ui.settings.classic_import.previews = "minimal".into();
        apply(&mut app, &mut e, &back);
        assert_eq!(e.keywords, "beach, sun");
        assert_eq!((e.classic.organize.as_str(), e.classic.rename_text.as_str()), ("flat", "Trip"));
        assert_eq!(app.ui.settings.classic_import.previews, "standard");
        assert_eq!(settings_of(&app, &e), s);
    }
}
