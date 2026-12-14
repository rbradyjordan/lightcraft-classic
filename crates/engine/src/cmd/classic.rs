//! LightCraft Classic's own commands: what is installed, the intelligent features' downloads, the import assistant
//! and the editing-style summary. The Setup Assistant and the MCP server's Classic tools run these.

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::classic_models::{self as models, PACKS, State};
use crate::{Result, Session};

fn pack_json(s: &Session, p: &models::Pack) -> Value {
    #[cfg(feature = "sam")]
    let installed = p.installed() || (p.id == "objects" && s.segmenter.installed());
    #[cfg(not(feature = "sam"))]
    let installed = {
        let _ = s;
        p.installed()
    };
    let (state, progress, error) = match models::state(p.id) {
        State::Running { done, total } => ("downloading", Some(if total > 0 { done as f64 / total as f64 } else { 0.0 }), None),
        State::Failed(e) => ("failed", None, Some(e)),
        State::Idle if installed => ("installed", None, None),
        State::Idle => ("notInstalled", None, None),
    };
    json!({"id": p.id, "title": p.title, "gives": p.gives, "terms": p.terms, "bytes": p.bytes(), "state": state, "progress": progress, "error": error})
}

fn status(s: &mut Session, _: &Value) -> Result<Value> {
    let helper = crate::classic_vision::available();
    Ok(json!({
        "app": "LightCraft Classic",
        "version": env!("CARGO_PKG_VERSION"),
        "runsLocally": "Every model runs on this computer; no photo, mask or edit is uploaded.",
        "models": PACKS.iter().map(|p| pack_json(s, p)).collect::<Vec<_>>(),
        "masks": {
            "subjectPeopleBackground": helper,
            "skyAndLandscape": crate::classic_scene::scene_installed(),
            "landscapeClasses": crate::classic_scene::SceneKind::LANDSCAPE.iter().map(|k| k.text()).collect::<Vec<_>>(),
        },
        "lensBlurDepth": crate::classic_scene::depth_installed(),
        "disk": {
            "appBytes": models::app_bytes(),
            "modelBytes": crate::config::config_dir().map_or(0, |d| models::folder_bytes(&d.join("models"))),
        },
        "photos": s.catalog.photos().filter(|p| !p.deleted).count(),
    }))
}

fn download(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "classic.models.download";
    let which = str_param(p, "pack").ok_or_else(|| bad(C, "missing pack (objects, scene, depth, remove, generate or all)"))?;
    let mut started = Vec::new();
    for pack in PACKS.iter().filter(|k| which == "all" || k.id == which) {
        if !pack.installed() {
            models::start(pack.id).map_err(|e| bad(C, e))?;
            started.push(pack.id);
        }
    }
    if which != "all" && models::pack(which).is_none() {
        return Err(bad(C, format!("no pack `{which}` (objects, scene, depth, remove, generate or all)")));
    }
    Ok(json!({"started": started, "note": "Downloads run in the background; classic.status reports progress."}))
}

fn import_presets(s: &mut Session, p: &Value) -> Result<Value> {
    let found = crate::classic_import::look();
    let dry = p.get("dryRun").and_then(Value::as_bool) == Some(true);
    let paths: Vec<String> = found.preset_dirs.iter().map(|d| d.display().to_string()).collect();
    if paths.is_empty() {
        return Ok(json!({"presets": 0, "profiles": 0, "skipped": 0, "failed": [], "note": "No Lightroom or Camera Raw presets were found on this computer."}));
    }
    let r = s.execute("preset.import", &json!({"paths": paths, "dryRun": dry}))?;
    let count = |v: &Value, k: &str| v[k].as_array().map_or(0, Vec::len);
    let mut failed: Vec<Value> = r["failed"].as_array().cloned().unwrap_or_default();
    let mut profiles = 0;
    if found.profile_files > 0 && !dry {
        match s.execute("profile.import", &json!({"paths": paths})) {
            Ok(v) => {
                profiles = count(&v, "imported");
                // a preset file is not a profile: only the profile files' own failures are news
                failed.extend(v["failed"].as_array().into_iter().flatten().filter(|f| f[0].as_str().is_some_and(|n| n.ends_with(".dcp") || n.ends_with(".cube"))).cloned());
            }
            Err(e) => failed.push(json!(["profiles", e.to_string()])),
        }
    }
    Ok(json!({
        "presets": count(&r, "imported"),
        "effects": count(&r, "effects"),
        "profiles": profiles,
        "skipped": r["skipped"],
        "failed": failed.iter().take(40).cloned().collect::<Vec<_>>(),
        "failedCount": failed.len(),
        "dryRun": dry,
    }))
}

/// The suggestion `key` for the active photo.
fn suggestion(s: &Session, p: &Value, c: &str) -> Result<(lightcraft_catalog::PhotoId, Value)> {
    let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
    let key = str_param(p, "key").ok_or_else(|| bad(c, "missing key (similar, usual, lately or craft)"))?;
    let all = s.classic_suggest(id);
    let found = all["suggestions"].as_array().into_iter().flatten().find(|x| x["key"] == key).cloned();
    found.map(|f| (id, f)).ok_or_else(|| bad(c, format!("no suggestion `{key}` for this photo")))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "classic.suggest", "Machine Learning Presets", [], None,
            "{id?} → {photo, context: [word], edited, suggestions: [{key: similar|usual|lately|craft, kind, name, why, photos, settings: partial DevelopSettings}]}: presets worked out on this computer from how the owner edited photos taken in the same situation, most photos, and lately, plus a general starting point",
            always, |s, p| {
                let id = p.get("id").and_then(Value::as_u64).map(lightcraft_catalog::PhotoId).or_else(|| s.active()).ok_or_else(|| bad("classic.suggest", "no active photo"))?;
                Ok(s.classic_suggest(id))
            }),
        cmd!("classic.suggest.apply", "Apply Machine Learning Preset", [], None, "{key: similar|usual|lately|craft}: apply that suggestion to the active photo (one undo step)", super::has_active, |s, p| {
            let (_, sug) = suggestion(s, p, "classic.suggest.apply")?;
            let label = format!("ML Preset: {}", sug["name"].as_str().unwrap_or_default());
            s.execute("develop.merge", &json!({"settings": sug["settings"], "label": label}))?;
            Ok(json!({"applied": sug["name"]}))
        }),
        cmd!("classic.suggest.save", "Save Machine Learning Preset", [], None, "{key, name?}: keep that suggestion as a preset in the group Machine Learning Presets → {id, name}", super::has_active, |s, p| {
            let (_, sug) = suggestion(s, p, "classic.suggest.save")?;
            let name = str_param(p, "name").or(sug["name"].as_str()).unwrap_or("Machine Learning Preset").to_string();
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let preset = lightcraft_develop::Preset {
                id: format!("ml-{stamp:x}"),
                name: name.clone(),
                group: crate::classic_suggest::GROUP.into(),
                settings: sug["settings"].clone(),
                favorite: false,
                builtin: false,
            };
            let ids = s.add_presets_each(vec![preset]);
            Ok(json!({"id": ids.into_iter().next().flatten(), "name": name}))
        }),
        cmd!("classic.resetControls", "Reset Group", [], None,
            "{controls: [control id], label?}: those controls of the active photo back to where Reset would take them (the camera default under the Classic shell, else the import look or the built-in defaults), as one History step labelled `label` (\"Reset Tone\"); a wb.* control brings the whole white balance back → {changed}",
            super::has_active, crate::classic_defaults::reset_controls),
        cmd!("classic.cameraDefault", "Set Default Develop Settings", [], None,
            "{id?, action: get|update|restore}: update makes the photo's current settings the default for its camera (a preset \"<camera> Default\" in Camera Defaults, used for new imports and, under the Classic shell, by Reset); restore takes the camera's default away → {camera, preset: id|null}",
            super::has_active, crate::classic_defaults::camera_default),
        cmd!(read "classic.history", "History With Amounts", [], None,
            "{id?} → {steps: [{label, delta?, value?}], cursor}: the photo's History oldest first; a step that moved one slider says by how much and where it ended (\"Exposure\", \"+0.35\", \"0.35\")",
            super::has_active, crate::classic_history::command),
        cmd!(query "classic.status", "LightCraft Classic Status", [], None,
            "{} → {models: [{id, title, bytes, state: installed|notInstalled|downloading|failed, progress?}], masks: {subjectPeopleBackground, skyAndLandscape, landscapeClasses}, lensBlurDepth, disk: {appBytes, modelBytes}, photos}: which intelligent features work here; everything runs on this computer",
            always, status),
        cmd!(query "classic.models.download", "Download Intelligent Features", [], None,
            "{pack: objects|scene|depth|remove|generate|all}: fetch a model pack in the background (objects: SAM 2.1 for Select Objects, 323 MB; scene: Sky and Landscape masks, 110 MB; depth: Lens Blur depth, 50 MB; remove: LaMa for generative Remove, 216 MB; generate: RORem for generative Remove, 3.8 GB; NOTICE.txt in its folder lists the licences) → {started}",
            always, download),
        cmd!(query "classic.models.cancel", "Cancel Download", [], None, "{pack}", always, |_, p| {
            let id = str_param(p, "pack").ok_or_else(|| bad("classic.models.cancel", "missing pack"))?;
            let pack = models::pack(id).ok_or_else(|| bad("classic.models.cancel", format!("no pack `{id}`")))?;
            models::cancel(pack.id);
            Ok(Value::Null)
        }),
        cmd!(query "classic.lightroom.find", "Find Lightroom Files", [], None,
            "{} → {catalogs: [path], presetFolders: [path], presetFiles, profileFiles, adobeLensProfiles}: what Lightroom Classic and Camera Raw left on this computer (only read)",
            always, |_, _| Ok(crate::classic_import::look().to_json())),
        cmd!("classic.lightroom.importPresets", "Import Lightroom Presets and Profiles", [], None,
            "{dryRun?}: import every Develop preset, preset pack, camera profile and creative profile found in Adobe's folders → {presets, effects, profiles, skipped, failed, failedCount}",
            always, import_presets),
        cmd!(query "classic.style", "Editing Style", [], None,
            "{history?: true} → how this library's owner edits: {edited, controls: [{control, usedOn, median, low, high}], perCamera, profiles, presets, masks, last90Days: {changed}, editedPerMonth} and, with history, the weekly lines kept so far. Read it before editing for them, and start from their typical values",
            always, |s, p| {
                let mut v = s.classic_style();
                if p.get("history").and_then(Value::as_bool) == Some(true) {
                    v["history"] = json!(crate::classic_style::history(52));
                }
                Ok(v)
            }),
    ]
}
