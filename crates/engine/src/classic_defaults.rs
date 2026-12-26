//! LightCraft Classic: Lightroom's Develop defaults.
//!
//! - **Reset a group** (double-click "Tone", or Alt-click "Reset Tone"): only the controls of that group go back to
//!   the photo's starting point, as one History step.
//! - **Set Default…** (Alt over Reset): the current settings become the default for the photo's camera. They are kept
//!   as a preset "<camera> Default" in the group "Camera Defaults" and named as that camera's import default, so new
//!   imports get them, and Reset under the Classic shell goes back to them (Lightroom's behaviour). "Restore Adobe
//!   Default Settings" takes the camera's entry away again.
//!
//! The Classic shell sets [`CLASSIC_SHELL`] each frame; with it off (upstream's window, tests) Reset is unchanged.

use std::sync::atomic::{AtomicBool, Ordering};

use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, Preset, ProcessVersion, SettingsGroup, WbMode, controls};
use serde_json::{Value, json};

use crate::import::CameraDefault;
use crate::{Result, Session};

/// Whether the Classic shell is the window (set by the UI each frame).
pub static CLASSIC_SHELL: AtomicBool = AtomicBool::new(false);

/// The preset group camera defaults are kept in.
pub const GROUP: &str = "Camera Defaults";

pub fn classic_on() -> bool {
    CLASSIC_SHELL.load(Ordering::Relaxed)
}

/// Under the Classic shell, the photo's camera default when one is set for its camera ([`Session::import_defaults`]
/// per camera), applied over the camera's built-in defaults: what Reset goes back to. `None` otherwise.
pub fn reset_look(s: &Session, id: PhotoId) -> Option<DevelopSettings> {
    if !classic_on() || !s.import_defaults.per_camera {
        return None;
    }
    let p = s.catalog.photo(id)?;
    if !p.develops_raw() || p.meta.camera.is_empty() {
        return None;
    }
    let entry = s.import_defaults.cameras.iter().find(|c| c.camera.eq_ignore_ascii_case(&p.meta.camera))?;
    let pr = s.presets.iter().find(|x| Some(x.id.as_str()) == entry.preset.as_deref())?;
    let info = crate::media::source_info(p);
    let fits = |pid: &str| crate::presets::profile_fits(&s.lut_profiles, pid, crate::presets::photo_camera(&p.meta));
    Some(crate::presets::apply_preset_to_photo(pr, &as_shot_defaults(s, id), None, 1.0, &info, &fits).0)
}

/// The photo's built-in defaults with the white balance of its current as-shot reference (`develop.reset`'s start).
fn as_shot_defaults(s: &Session, id: PhotoId) -> DevelopSettings {
    let info = s.source_info(id);
    let defaults = s.catalog.photo(id).map(|p| p.camera_defaults()).unwrap_or_default();
    let mut fresh = DevelopSettings {
        wb: lightcraft_develop::WhiteBalance { mode: WbMode::AsShot, temp: info.as_shot_temp, tint: info.as_shot_tint, ..Default::default() },
        ..defaults
    };
    lightcraft_pipeline::local::normalize_wb(&mut fresh, &info);
    fresh
}

/// What a reset of photo `id` goes back to: the Classic camera default, else the import look, else the built-in
/// defaults at the as-shot white balance (as `develop.reset`).
pub fn baseline(s: &Session, id: PhotoId) -> DevelopSettings {
    if let Some(d) = reset_look(s, id) {
        return d;
    }
    if let Some(l) = s.catalog.photo(id).and_then(|p| p.import_look.clone()) {
        return (*l).clone();
    }
    as_shot_defaults(s, id)
}

/// `classic.resetControls {controls: [id], label?}`: those controls of the active photo back to [`baseline`], one
/// History step. A `wb.*` control brings the whole white balance back (its mode returns to As Shot).
pub fn reset_controls(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "classic.resetControls";
    let id = s.active().ok_or_else(|| crate::cmd::bad(C, "no active photo"))?;
    let list: Vec<String> = p
        .get("controls")
        .and_then(Value::as_array)
        .ok_or_else(|| crate::cmd::bad(C, "missing controls: [control id]"))?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let label = p.get("label").and_then(Value::as_str).unwrap_or("Reset").to_string();
    let base = baseline(s, id);
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    let before = d.clone();
    let mut unknown = Vec::new();
    for c in &list {
        if c.starts_with("wb.") {
            d.wb = base.wb;
            continue;
        }
        match controls::find(c) {
            Some(spec) => {
                controls::set(&mut d, c, controls::get(&base, c).unwrap_or(spec.default));
            }
            None => unknown.push(c.clone()),
        }
    }
    if !unknown.is_empty() {
        return Err(crate::cmd::bad(C, format!("unknown controls: {}", unknown.join(", "))));
    }
    if d == before {
        return Ok(json!({"changed": false}));
    }
    s.set_develop(id, d, &label)?;
    Ok(json!({"changed": true}))
}

/// The groups a camera default carries: everything but the photo's own geometry and local work.
fn default_groups(d: &DevelopSettings) -> Vec<SettingsGroup> {
    SettingsGroup::ALL
        .into_iter()
        .filter(|g| {
            !matches!(g, SettingsGroup::Crop | SettingsGroup::Geometry | SettingsGroup::Masks | SettingsGroup::Spots | SettingsGroup::RedEye | SettingsGroup::LensBlur)
                // an As Shot white balance is the default already; a fixed one is carried
                && !(*g == SettingsGroup::WhiteBalance && d.wb.mode == WbMode::AsShot)
        })
        .collect()
}

/// `classic.cameraDefault {id?, action: get|update|restore}` → `{camera, preset: id|null}`.
pub fn camera_default(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "classic.cameraDefault";
    let id = match p.get("id").and_then(Value::as_u64) {
        Some(n) => PhotoId(n),
        None => s.active().ok_or_else(|| crate::cmd::bad(C, "no active photo"))?,
    };
    let photo = s.catalog.photo(id).ok_or_else(|| crate::cmd::bad(C, "no such photo"))?;
    let camera = photo.meta.camera.trim().to_string();
    let action = p.get("action").and_then(Value::as_str).unwrap_or("get");
    let current = |s: &Session| {
        s.import_defaults.cameras.iter().find(|c| c.camera.eq_ignore_ascii_case(&camera)).and_then(|c| c.preset.clone())
    };
    match action {
        "get" => {}
        "update" => {
            if camera.is_empty() {
                return Err(crate::cmd::bad(C, "this photo's camera is not known"));
            }
            let d = s.develop_of(id).unwrap_or_default();
            let d = DevelopSettings { process: ProcessVersion::LATEST, ..(*d).clone() };
            let name = format!("{camera} Default");
            let groups = default_groups(&d);
            // the camera's preset is replaced in place (same id), so its entry keeps pointing at it
            let pid = match current(s).filter(|pid| s.presets.iter().any(|x| &x.id == pid && !x.builtin)) {
                Some(pid) => pid,
                None => {
                    let base = format!("user.camera-default.{}", camera.to_lowercase().replace(' ', "-"));
                    crate::presets::free_id(&base, |id| s.presets.iter().any(|q| q.id == id))
                }
            };
            let preset = Preset::from_settings(&pid, &name, GROUP, &d, &groups);
            match s.presets.iter().position(|x| x.id == pid) {
                Some(i) => s.presets[i] = preset,
                None => s.presets.push(preset),
            }
            let mut defaults = s.import_defaults.clone();
            defaults.per_camera = true;
            defaults.cameras.retain(|x| !x.camera.eq_ignore_ascii_case(&camera));
            defaults.cameras.push(CameraDefault { camera: camera.clone(), preset: Some(pid) });
            s.import_defaults = defaults;
            s.save_prefs()?;
        }
        "restore" => {
            let had = current(s);
            let mut defaults = s.import_defaults.clone();
            defaults.cameras.retain(|x| !x.camera.eq_ignore_ascii_case(&camera));
            s.import_defaults = defaults;
            // the preset made for it goes too (one the user made themselves stays)
            if let Some(pid) = had
                && let Some(i) = s.presets.iter().position(|x| x.id == pid && x.group == GROUP && !x.builtin)
            {
                s.presets.remove(i);
            }
            s.save_prefs()?;
        }
        other => return Err(crate::cmd::bad(C, format!("unknown action `{other}` (get, update or restore)"))),
    }
    Ok(json!({"camera": camera, "preset": current(s)}))
}
