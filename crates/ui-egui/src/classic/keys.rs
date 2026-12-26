//! LightCraft Classic: Lightroom Classic's keys and Library actions where they differ from LightCraft's.
//!
//! - B adds to the Quick Collection (the target collection) in every view: the photo under the pointer in the grid or
//!   filmstrip when it is not one of the selected ones, else the selection (the active photo in the loupe and
//!   Develop), with a short toast; the grid cell's circle badge does the same for its photo.
//! - Esc with the Crop tool open puts back the crop the tool found and leaves it; Return keeps the crop.
//! - ⌘N in Develop makes a snapshot named with the date and time (a New Collection in Library).
//! - With Caps Lock on, the flag, rating and colour keys move on to the next photo.
//! - In Develop `.` / `,` choose the next / previous Basic setting and `=` / `-` move it (with Shift five times as far).
//! - Delete Rejected Photos (⌘⌫) offers Remove (to Recently Deleted) or Delete from Disk (to the system Trash).
//!
//! Nothing here acts unless the Classic layout is on; upstream files call in through one-line hooks.

use std::collections::HashSet;

use egui::{Color32, Rect, Sense, Stroke, pos2};
use lightcraft_catalog::{AlbumId, Flag, PhotoId};
use serde_json::{Value, json};

use super::layout::{self, Module};
use crate::LightcraftApp;
use crate::state::{RightPanel, ViewMode};

/// What the Classic keys keep between frames (not saved).
#[derive(Default)]
pub struct Keys {
    /// The crop as the Crop tool found it on this photo: Esc puts it back.
    crop_entry: Option<(PhotoId, lightcraft_develop::Crop)>,
    /// The Basic setting `.` / `,` chose and `=` / `-` move.
    pub(crate) setting: Option<&'static str>,
    /// A scripted key press made with Caps Lock on (`ui.key {capsLock: true}`): the next culling key advances.
    pub(crate) caps_once: bool,
    /// The photos of the target collection, as of `(commits, target)`: the grid badges read it once per cell.
    members: Option<(u64, Option<AlbumId>, HashSet<PhotoId>)>,
}

/// A toast from code with no `Context` at hand (a command, a menu item).
fn toast(app: &mut LightcraftApp, text: impl Into<String>) {
    let ctx = app.tasks.repaint.clone().unwrap_or_default();
    app.toast(&ctx, text);
}

// ------------------------------------------------------------------------------------------------ Quick Collection

/// The collection B adds to: the target the user set (a regular collection), else the Quick Collection.
fn target(app: &LightcraftApp) -> Option<AlbumId> {
    let s = &app.session;
    s.target_album.filter(|a| s.catalog.album(*a).is_some_and(|al| !al.is_smart() && !al.folder)).or_else(|| s.catalog.quick_collection())
}

/// Whether `id` is in the target collection (cached until the catalog or the target changes).
pub(crate) fn in_target(app: &mut LightcraftApp, id: PhotoId) -> bool {
    let commits = app.session.commits();
    let t = target(app);
    let stale = !matches!(&app.classic_keys.members, Some((c, tt, _)) if *c == commits && *tt == t);
    if stale {
        let set: HashSet<PhotoId> = t.and_then(|a| app.session.catalog.album(a)).map(|a| a.photos.iter().copied().collect()).unwrap_or_default();
        app.classic_keys.members = Some((commits, t, set));
    }
    app.classic_keys.members.as_ref().is_some_and(|(_, _, set)| set.contains(&id))
}

/// The grid or filmstrip photo under the pointer, from the cells drawn last frame.
fn hovered_cell(app: &LightcraftApp, ctx: &egui::Context) -> Option<PhotoId> {
    let p = ctx.pointer_hover_pos()?;
    app.widgets.iter().rev().find_map(|(id, r)| {
        let n = id.strip_prefix("thumb:").or_else(|| id.strip_prefix("film:"))?;
        r.contains(p).then(|| n.parse::<u64>().ok().map(PhotoId)).flatten()
    })
}

/// The photos B acts on: `None` = the selection (the engine's default).
fn quick_targets(app: &LightcraftApp, ctx: Option<&egui::Context>) -> Option<Vec<u64>> {
    if let Some(h) = ctx.and_then(|ctx| hovered_cell(app, ctx))
        && !app.session.selection.contains(h)
    {
        return Some(vec![h.0]);
    }
    if app.ui.view == ViewMode::Detail {
        return app.session.active().map(|a| vec![a.0]);
    }
    None
}

/// Toggle `ids` (`None`: the selection) in the target collection and say so.
pub(crate) fn toggle_quick(app: &mut LightcraftApp, ids: Option<Vec<u64>>) -> Result<Value, String> {
    let p = match ids {
        Some(ids) => json!({"ids": ids}),
        None => json!({}),
    };
    let r = app.run("album.toggleTarget", p)?;
    // `added` is null when nothing was left to toggle: nothing to say
    if let Some(added) = r["added"].as_bool() {
        let n = r["toggled"].as_u64().unwrap_or(0);
        let name = r["name"].as_str().unwrap_or("Quick Collection").to_string();
        let name = if app.session.catalog.quick_collection().is_some_and(|q| r["album"].as_u64() == Some(q.0)) {
            crate::i18n::tr("Quick Collection").to_string()
        } else {
            name
        };
        let text = match (added, n) {
            (true, 0 | 1) => crate::i18n::tr_format!("Added to {name}", name = name),
            (false, 0 | 1) => crate::i18n::tr_format!("Removed from {name}", name = name),
            (true, n) => crate::i18n::tr_format!("Added {n} photos to {name}", n = n, name = name),
            (false, n) => crate::i18n::tr_format!("Removed {n} photos from {name}", n = n, name = name),
        };
        toast(app, text);
    }
    Ok(r)
}

/// B under the Classic layout; whether the key was used.
pub(crate) fn quick_key(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if !layout::on(app) {
        return false;
    }
    let ids = quick_targets(app, Some(ctx));
    if let Err(e) = toggle_quick(app, ids) {
        toast(app, e);
    }
    true
}

/// The Photo menu's Add to Quick Collection: the key's photos without the pointer.
pub(crate) fn quick_item(app: &mut LightcraftApp) -> Result<Value, String> {
    let ids = quick_targets(app, None);
    toggle_quick(app, ids)
}

/// Lightroom's circle at a grid cell's top right corner: an outline under the pointer, filled when the photo is in the
/// target collection; a click toggles the photo. Drawn after the cell's own target, so the click is the badge's.
pub(crate) fn quick_badge(app: &mut LightcraftApp, ui: &mut egui::Ui, cell: Rect, id: PhotoId, hovered: bool) {
    let held = in_target(app, id);
    let c = pos2(cell.right() - 13.0, cell.top() + 13.0);
    let hit = Rect::from_center_size(c, egui::vec2(16.0, 16.0));
    let resp = ui.interact(hit, ui.scope_id().with(("classic-qc-badge", id.0)), Sense::click());
    crate::widgets::register(ui, format!("quickBadge:{}", id.0), hit);
    let over = resp.hovered();
    if !(held || hovered || over) {
        return;
    }
    let p = ui.painter();
    let r = 4.5;
    if held {
        p.circle_filled(c, r, Color32::from_gray(0x3c));
        p.circle_stroke(c, r, Stroke::new(1.0, Color32::from_gray(if over { 0xf0 } else { 0xc8 })));
    } else {
        p.circle_stroke(c, r, Stroke::new(1.0, Color32::from_gray(if over { 0x2a } else { 0x5a })));
    }
    if resp.clicked() {
        let _ = toggle_quick(app, Some(vec![id.0]));
    }
    if over {
        let tip = if held { "Remove from Quick Collection" } else { "Add to Quick Collection" };
        resp.on_hover_text(crate::i18n::tr(tip));
    }
}

/// File ▸ Save Quick Collection…: name the new collection (the Quick Collection is emptied after, as Lightroom's
/// Clear Quick Collection After Saving, which is on by default, does).
pub(crate) fn save_quick(app: &mut LightcraftApp) -> Result<Value, String> {
    // (a Classic command: its key stays in the keymap when the Classic layout is switched off)
    if !layout::on(app) {
        return Ok(Value::Null);
    }
    let n = app.session.catalog.quick_collection().map_or(0, |q| app.session.catalog.album_count(q));
    if n == 0 {
        toast(app, crate::i18n::tr("The Quick Collection is empty"));
        return Ok(Value::Null);
    }
    crate::dialogs::prompt(
        app,
        crate::i18n::tr("Save Quick Collection"),
        crate::i18n::tr("Collection Name"),
        crate::i18n::tr("Quick Collection"),
        "album.saveQuick",
        json!({"clear": true}),
        "name",
    );
    Ok(Value::Null)
}

// ------------------------------------------------------------------------------------------------ Crop

/// Keep the crop the Crop tool found (each frame, and as the tool opens): Esc puts it back. Another photo while the
/// tool is open starts over from that photo's crop, as Lightroom commits the crop when the photo changes.
pub(crate) fn track_crop(app: &mut LightcraftApp) {
    let open = layout::on(app) && app.ui.view == ViewMode::Detail && app.ui.right == RightPanel::Crop && !app.ui.fullscreen;
    let Some(active) = app.session.active().filter(|_| open) else {
        app.classic_keys.crop_entry = None;
        return;
    };
    if app.classic_keys.crop_entry.is_none_or(|(photo, _)| photo != active)
        && let Some(d) = app.session.develop_of(active)
    {
        app.classic_keys.crop_entry = Some((active, d.crop));
    }
}

/// Esc with the Crop tool open: put back the crop it found. Whether there was a change to undo.
pub(crate) fn cancel_crop(app: &mut LightcraftApp) -> bool {
    if !layout::on(app) {
        return false;
    }
    let Some((photo, crop)) = app.classic_keys.crop_entry.take() else { return false };
    if app.session.active() != Some(photo) || app.session.develop_of(photo).is_none_or(|d| d.crop == crop) {
        return false;
    }
    let _ = app.session.end_interaction();
    let Ok(crop) = serde_json::to_value(crop) else { return false };
    app.run("develop.merge", json!({"settings": {"crop": crop}, "label": "Cancel Crop"})).is_ok()
}

// ------------------------------------------------------------------------------------------------ ⌘N

/// Develop ▸ New Snapshot…: a name to confirm, the date and time as Lightroom gives it.
pub(crate) fn new_snapshot(app: &mut LightcraftApp) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err(crate::i18n::tr("No photo is open").to_string());
    }
    crate::dialogs::prompt(
        app,
        crate::i18n::tr("New Snapshot"),
        crate::i18n::tr("Snapshot Name"),
        &lightcraft_engine::classic_history::snapshot_name_now(),
        "version.create",
        json!({}),
        "name",
    );
    Ok(Value::Null)
}

/// Whether `id`, one of ⌘N's two commands, is not the one for this module (⌘N is New Snapshot in Develop and New
/// Collection in Library).
pub(crate) fn cmd_n_skipped(app: &LightcraftApp, id: &str) -> bool {
    let develop = layout::on(app) && layout::current(app) == Module::Develop;
    match id {
        "dialog.newAlbum" => develop,
        "classic.newSnapshot" => !develop,
        _ => false,
    }
}

// ------------------------------------------------------------------------------------------------ Caps Lock

/// Whether Caps Lock is on (Lightroom's auto advance for the flag, rating and colour keys).
pub(crate) fn caps_lock(app: &mut LightcraftApp) -> bool {
    if !layout::on(app) {
        app.classic_keys.caps_once = false;
        return false;
    }
    std::mem::take(&mut app.classic_keys.caps_once) || app.services.caps_lock.as_mut().is_some_and(|f| f())
}

// ------------------------------------------------------------------------------------------------ Develop slider keys

/// The Basic panel's settings in Lightroom's order, the ones `.` and `,` step through.
const BASIC: [&str; 13] = [
    "wb.temp",
    "wb.tint",
    "light.exposure",
    "light.contrast",
    "light.highlights",
    "light.shadows",
    "light.whites",
    "light.blacks",
    "effects.texture",
    "effects.clarity",
    "effects.dehaze",
    "color.vibrance",
    "color.saturation",
];

/// Whether the Basic panel's keys act: Develop with its edit panel showing.
pub(crate) fn basic_live(app: &LightcraftApp) -> bool {
    layout::on(app) && layout::current(app) == Module::Develop && app.ui.right == RightPanel::Edit && !app.ui.fullscreen
}

/// The settings the keys step through on the active photo: White Balance only where it is in Kelvin.
fn basic_order(app: &LightcraftApp) -> Vec<&'static str> {
    let raw = app.session.active().and_then(|id| app.session.catalog.photo(id)).is_some_and(|p| p.develops_raw() && !p.relative_wb());
    BASIC.iter().copied().filter(|c| raw || !c.starts_with("wb.")).collect()
}

/// `.` (`step` 1) / `,` (-1): choose the next / previous Basic setting, opening the Basic panel.
pub(crate) fn step_setting(app: &mut LightcraftApp, step: i32) -> Result<Value, String> {
    if !basic_live(app) {
        return Ok(Value::Null);
    }
    let order = basic_order(app);
    let at = app.classic_keys.setting.and_then(|s| order.iter().position(|c| *c == s));
    let n = order.len() as i32;
    let next = match at {
        None if step > 0 => 0,
        None => n - 1,
        Some(i) => (i as i32 + step).rem_euclid(n),
    };
    let id = order[next as usize];
    app.classic_keys.setting = Some(id);
    if app.ui.section_folded("classic.basic") {
        app.ui.toggle_folded("classic.basic");
    }
    Ok(json!({"setting": id}))
}

/// `=` / `-` in Develop: move the chosen Basic setting (Exposure when none is chosen yet) by Lightroom Classic's
/// amount, Shift (`big`) its larger one and Option (`fine`) its smaller one (`widgets::lrc_key_steps`: Contrast 5,
/// 20 and 1; Exposure 0.10, 0.33 and 0.02; Temp 50, 200 and 5 K). Whether the key was used.
pub(crate) fn nudge_setting(app: &mut LightcraftApp, up: bool, big: bool, fine: bool) -> bool {
    if !basic_live(app) {
        return false;
    }
    let order = basic_order(app);
    let id = match app.classic_keys.setting.filter(|s| order.contains(s)) {
        Some(id) => id,
        None => {
            app.classic_keys.setting = Some("light.exposure");
            "light.exposure"
        }
    };
    let (Some(active), Some(spec)) = (app.session.active(), lightcraft_develop::controls::find(id)) else { return true };
    let Some(now) = app.session.develop_of(active).and_then(|d| lightcraft_develop::controls::get(&d, id)) else { return true };
    let amount = crate::widgets::key_steps(spec, true, big, fine).unwrap_or(1);
    let steps = f64::from(amount) * if up { 1.0 } else { -1.0 };
    let delta = crate::widgets::nudged_by(spec, now, steps, true) - now;
    if delta.abs() > 1e-9 {
        let _ = app.run("develop.adjust", json!({"control": id, "delta": delta}));
    }
    true
}

/// A Basic panel row, lit while `.` / `,` have it chosen.
pub(crate) fn basic_row<R>(app: &mut LightcraftApp, ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut LightcraftApp, &mut egui::Ui) -> R) -> R {
    let lit = app.classic_keys.setting == Some(id) && basic_live(app);
    let bg = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().top();
    let out = add(app, ui);
    if lit {
        let r = Rect::from_min_max(pos2(ui.max_rect().left() - 2.0, top - 1.0), pos2(ui.max_rect().right() + 2.0, ui.min_rect().bottom() + 1.0));
        ui.painter().set(bg, egui::Shape::rect_filled(r, 0.0, Color32::from_white_alpha(22)));
        crate::widgets::register(ui, format!("classicSetting:{id}"), r);
    }
    out
}

// ------------------------------------------------------------------------------------------------ Delete Rejected

/// The rejected photos of the view (not those in Recently Deleted).
fn rejected_in_view(app: &mut LightcraftApp) -> Vec<u64> {
    let visible = app.session.visible_cloned();
    let s = &app.session;
    visible.into_iter().filter(|id| s.catalog.photo(*id).is_some_and(|p| p.flag == Flag::Reject && !p.deleted)).map(|id| id.0).collect()
}

/// Photo ▸ Delete Rejected Photos…: ask Remove or Delete from Disk.
pub(crate) fn delete_rejected(app: &mut LightcraftApp) -> Result<Value, String> {
    // (a Classic command: ⌘⌫ stays in the keymap when the Classic layout is switched off)
    if !layout::on(app) {
        return Ok(Value::Null);
    }
    let ids = rejected_in_view(app);
    if ids.is_empty() {
        toast(app, crate::i18n::tr("No rejected photos"));
        return Ok(Value::Null);
    }
    let n = ids.len();
    app.ui.dialog = Some(crate::state::Dialog::DeleteRejected { ids });
    Ok(json!({"count": n}))
}

/// The question in the Delete Rejected Photos dialog, with its Delete from Disk button. Whether the dialog is done.
pub(crate) fn delete_rejected_body(app: &mut LightcraftApp, ui: &mut egui::Ui, ids: &[u64]) -> bool {
    let t = crate::theme::Tokens::get(ui.ctx());
    let n = ids.len();
    ui.label(if n == 1 {
        crate::i18n::tr("Delete the rejected photo from disk, or just remove it from LightCraft Classic?").to_string()
    } else {
        crate::i18n::tr_format!("Delete the {n} rejected photos from disk, or just remove them from LightCraft Classic?", n = n)
    });
    ui.label(
        egui::RichText::new(crate::i18n::tr(
            "Delete from Disk moves the files to the Trash. Remove puts the photos in Recently Deleted, where they can be restored.",
        ))
        .color(t.text_dim),
    );
    if app.services.trash.is_none() {
        return false;
    }
    ui.add_space(6.0);
    let b = ui.button(crate::i18n::tr("Delete from Disk"));
    crate::widgets::register(ui, "button:deleteFromDisk", b.rect);
    if b.clicked() {
        delete_from_disk(app, ids);
        return true;
    }
    false
}

/// Delete from Disk: each photo's file (and an `.xmp` sidecar no other photo uses) goes to the system Trash, never
/// deleted outright; the photos whose file reached the Trash leave the catalog. A file another photo still uses
/// (a virtual copy left behind) stays. The files are moved on a worker, with a row in the activity stack (hundreds of
/// rejects take a while, as Lightroom shows); the catalog changes when it is done.
pub(crate) fn delete_from_disk(app: &mut LightcraftApp, ids: &[u64]) {
    use std::collections::HashMap;
    let gone: HashSet<u64> = ids.iter().copied().collect();
    // one pass over the catalog: how many photos outside this batch use each file, and each file name stem
    let mut outside: HashSet<String> = HashSet::new();
    let mut outside_stems: HashSet<std::path::PathBuf> = HashSet::new();
    for o in app.session.catalog.photos().filter(|o| !gone.contains(&o.id.0)) {
        if let Some(f) = o.library_file() {
            outside.insert(f.to_string());
            outside_stems.insert(std::path::Path::new(f).with_extension(""));
        }
    }
    let mut paths: Vec<String> = Vec::new();
    // the batch's photos by file (a file and its virtual copies)
    let mut by_path: HashMap<String, Vec<u64>> = HashMap::new();
    let mut kept = 0usize;
    for id in ids {
        let Some(p) = app.session.catalog.photo(PhotoId(*id)) else { continue };
        let Some(path) = p.library_file().map(str::to_string) else {
            kept += 1;
            continue;
        };
        if outside.contains(&path) {
            kept += 1;
            continue;
        }
        let entry = by_path.entry(path.clone()).or_default();
        if entry.is_empty() {
            paths.push(path);
        }
        entry.push(*id);
    }
    let Some(trash) = app.services.trash.clone() else { return };
    let work = move || {
        let results = trash(&paths);
        let moved: Vec<bool> = results.iter().map(Result::is_ok).collect();
        for (path, r) in paths.iter().zip(&results) {
            if let Err(e) = r {
                log::warn!("delete from disk: {path}: {e}");
            }
        }
        // a sidecar of the same name, when no photo left in the catalog uses that name
        let left: HashSet<std::path::PathBuf> =
            paths.iter().zip(&moved).filter(|(_, ok)| !**ok).map(|(p, _)| std::path::Path::new(p).with_extension("")).collect();
        let sidecars: Vec<String> = paths
            .iter()
            .zip(&moved)
            .filter(|(_, ok)| **ok)
            .filter_map(|(path, _)| {
                let stem = std::path::Path::new(path).with_extension("");
                let xmp = std::path::Path::new(path).with_extension("xmp");
                (!outside_stems.contains(&stem) && !left.contains(&stem) && xmp.is_file()).then(|| xmp.to_string_lossy().into_owned())
            })
            .collect();
        if !sidecars.is_empty() {
            let _ = trash(&sidecars);
        }
        paths.into_iter().zip(moved).collect::<Vec<(String, bool)>>()
    };
    let done = move |app: &mut LightcraftApp, _ctx: &egui::Context, moved: Vec<(String, bool)>| {
        let failed = moved.iter().filter(|(_, ok)| !ok).count();
        // the virtual copies of a trashed file go with it
        let mut trashed: Vec<u64> = moved.iter().filter(|(_, ok)| *ok).flat_map(|(p, _)| by_path.get(p).cloned().unwrap_or_default()).collect();
        trashed.sort_unstable();
        trashed.dedup();
        if !trashed.is_empty()
            && let Err(e) = app.run("photo.deletePermanently", json!({"ids": trashed}))
        {
            toast(app, e);
            return;
        }
        let n = trashed.len();
        let mut text = crate::i18n::tr_format!("Moved {n} photo{s} to the Trash", n = n, s = if n == 1 { "" } else { "s" });
        if failed > 0 {
            text.push_str(&crate::i18n::tr_format!(" · {failed} could not be moved", failed = failed));
        }
        if kept > 0 {
            text.push_str(&crate::i18n::tr_format!(" · {kept} kept (the file is shared or not in the library)", kept = kept));
        }
        toast(app, text);
    };
    if let Err(e) = crate::tasks::spawn(app, "Moving photos to the Trash", Some("delete"), work, done) {
        toast(app, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_order_is_lightrooms() {
        assert_eq!(BASIC.first(), Some(&"wb.temp"));
        assert_eq!(BASIC.last(), Some(&"color.saturation"));
        for id in BASIC {
            assert!(lightcraft_develop::controls::find(id).is_some(), "{id} is a control");
        }
    }
}
