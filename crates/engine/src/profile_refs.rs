//! Profiles named by imported presets (issue #1001).
//!
//! A Lightroom preset doesn't carry its profile's look: it names it (`crs:Look`: name, group,
//! UUID, amount), and many presets get most of their look from that profile. On import the
//! reference is kept in the preset's settings as `profile.look`, and resolved against the
//! profiles the user has imported (by name, the group breaking ties), so the preset applies the
//! profile like the other app does. The six basic profiles of the other app map to our own basic
//! profiles; its other built-in profiles can't be used here and the import says so.
//!
//! References are resolved again whenever profiles are imported or deleted, so a pack works in
//! either order. Only the user's own files are read; no profile content ships with LightCraft.

use serde_json::{Value, json};

use crate::Session;
use crate::cmd::lut_profiles::LutProfile;
use crate::crs::Props;

/// The profile named by a preset's `crs:Look`, as kept in its settings (`profile.look`):
/// `{name, group?, uuid?, amount}` (amount in percent, like [`lightcraft_develop::Profile`]).
pub fn look_ref(props: &Props) -> Option<Value> {
    let field = |k: &str| props.get(&format!("crs:Look/crs:{k}")).and_then(|v| v.first()).map(|s| s.trim()).filter(|s| !s.is_empty());
    let name = field("Name")?;
    // stored as a fraction (1 = 100 %), 0–2
    let amount = field("Amount").and_then(|a| a.parse::<f64>().ok()).filter(|a| a.is_finite()).map_or(100.0, |a| (a * 100.0).clamp(0.0, 200.0));
    let mut look = json!({"name": name, "amount": amount});
    if let Some(g) = field("Group") {
        look["group"] = json!(g);
    }
    if let Some(u) = field("UUID") {
        look["uuid"] = json!(u.to_ascii_lowercase());
    }
    Some(look)
}

/// What a preset's profile reference resolved to.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    /// A profile the user imported (`lut:…`).
    Imported(String),
    /// One of our built-in profiles standing in for the other app's basic profile of that name.
    BuiltIn(String),
    /// One of the other app's own creative or camera profiles: not available here.
    OtherAppBuiltIn,
    /// A third-party profile the user hasn't imported (yet).
    NotImported,
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The other app's basic profiles and ours that stand in for them.
const BASIC: &[(&str, &str)] = &[
    ("adobe color", "lc.color"),
    ("adobe neutral", "lc.neutral"),
    ("adobe vivid", "lc.vivid"),
    ("adobe landscape", "lc.landscape"),
    ("adobe portrait", "lc.portrait"),
    ("adobe monochrome", "lc.mono"),
];

/// The other app's own profiles: everything named `Adobe …` or `Camera …`, and its numbered
/// creative profiles (`Artistic 01`, `B&W 05`, `Modern 10`, `Vintage 02`).
fn other_app_builtin(name: &str) -> bool {
    let n = norm(name);
    if n.starts_with("adobe ") || n.starts_with("camera ") {
        return true;
    }
    ["artistic ", "b&w ", "modern ", "vintage "]
        .iter()
        .any(|p| n.strip_prefix(p).is_some_and(|rest| !rest.is_empty() && rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit())))
}

/// Resolve `look` (a `profile.look` value) against the imported profiles.
pub fn resolve(look: &Value, luts: &[LutProfile]) -> Resolved {
    let name = norm(look.get("name").and_then(Value::as_str).unwrap_or_default());
    let group = look.get("group").and_then(Value::as_str).map(norm);
    if !name.is_empty() {
        let same_name: Vec<&LutProfile> = luts.iter().filter(|p| norm(&p.name) == name).collect();
        let pick = same_name.iter().find(|p| group.as_deref() == Some(norm(&p.group).as_str())).or(same_name.first());
        if let Some(p) = pick {
            return Resolved::Imported(p.id.clone());
        }
    }
    // LightCraft Classic: a look that came in with a photo's or a preset's own settings ([`adopt_embedded_look`]) is
    // registered before the library lists it
    if !name.is_empty() {
        let id = adopted_id(look.get("name").and_then(Value::as_str).unwrap_or_default(), look.get("group").and_then(Value::as_str));
        if lightcraft_pipeline::lut::get(&id).is_some() {
            return Resolved::Imported(id);
        }
    }
    if let Some((_, ours)) = BASIC.iter().find(|(theirs, _)| *theirs == name) {
        return Resolved::BuiltIn((*ours).to_string());
    }
    if other_app_builtin(&name) { Resolved::OtherAppBuiltIn } else { Resolved::NotImported }
}

/// Set (or clear) `profile.id` / `profile.amount` in a preset's partial settings from its
/// `profile.look`. Returns what the reference resolved to (`None`: the preset names no profile)
/// and whether `settings` changed.
pub fn apply(settings: &mut Value, luts: &[LutProfile]) -> Option<(Resolved, bool)> {
    let profile = settings.get_mut("profile")?.as_object_mut()?;
    let look = profile.get("look")?.clone();
    let r = resolve(&look, luts);
    let before = (profile.get("id").cloned(), profile.get("amount").cloned());
    match &r {
        Resolved::Imported(id) | Resolved::BuiltIn(id) => {
            profile.insert("id".into(), json!(id));
            profile.insert("amount".into(), look.get("amount").cloned().unwrap_or(json!(100.0)));
        }
        // the photo keeps its own profile
        Resolved::OtherAppBuiltIn | Resolved::NotImported => {
            profile.remove("id");
            profile.remove("amount");
        }
    }
    let changed = before != (profile.get("id").cloned(), profile.get("amount").cloned());
    Some((r, changed))
}

/// How the import reports a reference it couldn't resolve (one of the preset's `unmapped` names).
pub fn report(look: &Value, r: &Resolved) -> Option<String> {
    let name = look.get("name").and_then(Value::as_str).unwrap_or_default();
    match r {
        Resolved::Imported(_) | Resolved::BuiltIn(_) => None,
        Resolved::OtherAppBuiltIn => Some(format!("Profile “{name}” (Lightroom's own)")),
        Resolved::NotImported => Some(format!("Profile “{name}” (not imported yet)")),
    }
}

/// Resolve every user preset's profile reference again (after profiles were imported or deleted).
/// Only the presets that change are touched, so an unchanged list isn't saved again.
pub fn refresh(s: &mut Session) {
    let luts = s.lut_profiles.clone();
    let stale: Vec<usize> = s
        .presets
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.builtin)
        .filter(|(_, p)| {
            let mut settings = p.settings.clone();
            apply(&mut settings, &luts).is_some_and(|(_, changed)| changed)
        })
        .map(|(i, _)| i)
        .collect();
    if stale.is_empty() {
        return;
    }
    let presets = &mut *s.presets;
    for i in stale {
        if let Some(p) = presets.get_mut(i) {
            apply(&mut p.settings, &luts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lut(id: &str, name: &str, group: &str) -> LutProfile {
        LutProfile { id: id.into(), name: name.into(), group: group.into(), file: String::new() }
    }

    #[test]
    fn resolves_by_name_with_the_group_breaking_ties() {
        let luts = [lut("lut:a", "Kodak Portra 400", "Films A"), lut("lut:b", "Kodak  portra 400", "RNI Films")];
        let look = json!({"name": "Kodak Portra 400", "group": "RNI Films", "amount": 100.0});
        assert_eq!(resolve(&look, &luts), Resolved::Imported("lut:b".into()));
        let look = json!({"name": "kodak portra 400", "amount": 100.0});
        assert_eq!(resolve(&look, &luts), Resolved::Imported("lut:a".into()), "first by name without a group");
        assert_eq!(resolve(&json!({"name": "Fuji 400H"}), &luts), Resolved::NotImported);
    }

    #[test]
    fn other_app_profiles_map_to_ours_or_are_reported() {
        assert_eq!(resolve(&json!({"name": "Adobe Monochrome"}), &[]), Resolved::BuiltIn("lc.mono".into()));
        for n in ["Adobe Standard", "Camera Faithful", "Artistic 01", "B&W 12", "Vintage 3"] {
            assert_eq!(resolve(&json!({"name": n}), &[]), Resolved::OtherAppBuiltIn, "{n}");
        }
        assert_eq!(resolve(&json!({"name": "Vintage Film"}), &[]), Resolved::NotImported);
        // an imported profile wins over the mapping
        assert_eq!(resolve(&json!({"name": "Adobe Vivid"}), &[lut("lut:v", "Adobe Vivid", "Mine")]), Resolved::Imported("lut:v".into()));
    }

    #[test]
    fn apply_sets_and_clears_the_profile() {
        let mut s = json!({"profile": {"look": {"name": "mb1 profile", "amount": 80.0}}, "light": {"highlights": -6.0}});
        assert_eq!(apply(&mut s, &[]), Some((Resolved::NotImported, false)));
        let luts = [lut("lut:mb1", "mb1 profile", "Imported")];
        assert_eq!(apply(&mut s, &luts), Some((Resolved::Imported("lut:mb1".into()), true)));
        assert_eq!((s["profile"]["id"].clone(), s["profile"]["amount"].clone()), (json!("lut:mb1"), json!(80.0)));
        assert_eq!(apply(&mut s, &luts), Some((Resolved::Imported("lut:mb1".into()), false)), "already resolved");
        assert_eq!(apply(&mut s, &[]), Some((Resolved::NotImported, true)), "profile deleted");
        assert!(s["profile"].get("id").is_none());
        assert_eq!(apply(&mut json!({"light": {}}), &luts), None);
    }

    #[test]
    fn look_ref_reads_name_group_uuid_and_amount() {
        let x = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="0">
           <crs:Look><rdf:Description crs:Name="mb1 profile" crs:Amount="0.75" crs:UUID="0A1B2C">
             <crs:Group><rdf:Alt><rdf:li xml:lang="x-default">Erich McVey B&amp;W Profiles</rdf:li></rdf:Alt></crs:Group>
           </rdf:Description></crs:Look>
          </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let props = lightcraft_meta::parse_xmp(x).unwrap().properties;
        assert_eq!(look_ref(&props), Some(json!({"name": "mb1 profile", "amount": 75.0, "group": "Erich McVey B&W Profiles", "uuid": "0a1b2c"})));
        assert_eq!(look_ref(&Props::new()), None);
    }
}

/// The profile group a look's own group name gives (as `profile.import` names it).
fn adopted_group(group: Option<&str>) -> String {
    crate::preset_import::group_from_dir(group.unwrap_or_default()).unwrap_or_else(|| "Imported".into())
}

/// The profile id of the look `name` in `group`: the one `profile.import` gives the profile's own file.
fn adopted_id(name: &str, group: Option<&str>) -> String {
    format!("lut:{}", crate::presets::slug(&format!("{}-{name}", adopted_group(group))))
}

/// A look adopted from a photo's own settings, waiting to be written into the library ([`persist_adopted`]).
struct Adopted {
    id: String,
    name: String,
    group: String,
    cube: String,
}

#[cfg(not(test))]
static ADOPTED: std::sync::Mutex<Vec<Adopted>> = std::sync::Mutex::new(Vec::new());

#[cfg(not(test))]
fn with_adopted<R>(f: impl FnOnce(&mut Vec<Adopted>) -> R) -> Option<R> {
    ADOPTED.lock().ok().map(|mut w| f(&mut w))
}

// (tests run side by side in one process: each thread has its own list, so one test's look isn't written into
// another's library)
#[cfg(test)]
thread_local! {
    static ADOPTED: std::cell::RefCell<Vec<Adopted>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn with_adopted<R>(f: impl FnOnce(&mut Vec<Adopted>) -> R) -> Option<R> {
    ADOPTED.with(|w| w.try_borrow_mut().ok().map(|mut w| f(&mut w)))
}

/// LightCraft Classic: use the Look a photo's XMP carries (colour table, amount and the profile's own settings), as
/// Lightroom does where the profile isn't installed. The table is registered as a profile under the id an import of
/// the profile's file would give it, so the two are one profile; the library's copy is written by the next command
/// ([`persist_adopted`]). The profile's settings are added to the photo's Light, Presence and colour sliders (it has
/// its own under Lightroom's; here there is one set) and fill in what the photo doesn't state.
/// Returns the look's name when `partial` was changed.
pub fn adopt_embedded_look(xmp: &str, partial: &mut Value, target: crate::crs::Target) -> Option<String> {
    adopt_look(crate::adobe_table::embedded_look(xmp)?, partial, target)
}

/// LightCraft Classic: the Look a Lightroom catalog's develop settings name (`Look = {Name, Amount, Group,
/// Parameters = {RGBTable = …, …}}`). The catalog doesn't hold the table, so it is read from the Look profile
/// installed on this computer ([`crate::adobe_table::installed_look_cube`]); then it is adopted like a sidecar's
/// ([`adopt_embedded_look`]). `None` (nothing changed) for a look without a colour table (Adobe Color, Adobe
/// Monochrome…) or whose profile isn't installed.
pub fn adopt_catalog_look(settings: &crate::preset_import::Lua, partial: &mut Value, target: crate::crs::Target) -> Option<String> {
    use crate::preset_import::Lua;
    let look = settings.get("Look")?;
    let text = |v: Option<&Lua>| match v? {
        Lua::Str(s) => Some(s.trim().to_string()),
        // a localised name: `{ ["x-default"] = "…" }`
        t @ Lua::Table(..) => match t.get("x-default") {
            Some(Lua::Str(s)) => Some(s.trim().to_string()),
            _ => None,
        },
        _ => None,
    }
    .filter(|s| !s.is_empty());
    let name = text(look.get("Name"))?;
    let params = look.get("Parameters")?;
    let fingerprint = text(params.get("RGBTable"))?;
    let cube = crate::adobe_table::installed_look_cube(&fingerprint)?;
    let amount = match look.get("Amount") {
        Some(Lua::Num(a)) if a.is_finite() => (a * 100.0).clamp(0.0, 200.0),
        _ => 100.0,
    };
    let (mut props, _) = crate::preset_import::lua_settings_props(params).ok()?;
    props.retain(|k, _| !(k.starts_with("crs:Table_") || matches!(k.as_str(), "crs:RGBTable" | "crs:LookTable" | "crs:Version" | "crs:ProcessVersion" | "crs:CameraProfile")));
    let look = crate::adobe_table::EmbeddedLook { name, group: text(look.get("Group")), amount, cube, params: props };
    adopt_look(look, partial, target)
}

fn adopt_look(look: crate::adobe_table::EmbeddedLook, partial: &mut Value, target: crate::crs::Target) -> Option<String> {
    let group = adopted_group(look.group.as_deref());
    let id = adopted_id(&look.name, look.group.as_deref());
    if lightcraft_pipeline::lut::get(&id).is_none() {
        lightcraft_pipeline::lut::register(&id, lightcraft_pipeline::lut::Lut3d::parse_cube(&look.cube).ok()?);
    }
    with_adopted(|waiting| {
        if !waiting.iter().any(|a| a.id == id) {
            waiting.push(Adopted { id: id.clone(), name: look.name.clone(), group: group.clone(), cube: look.cube.clone() });
        }
    });
    // Camera Raw applies a look's own settings at the look's Amount, as it does its table (measured on five film
    // looks over four raws, Dec 19 2026: at full strength the photo came out 0.9 dE further from Camera Raw)
    let k = (look.amount / 100.0).clamp(0.0, 2.0);
    let mut params = look.params.clone();
    let shift = |params: &mut crate::crs::Props, key: &str| params.remove(key).and_then(|v| v.first().and_then(|s| crate::crs::parse_num(s))).filter(|v| *v != 0.0);
    let (d_temp, d_tint) = (shift(&mut params, "crs:IncrementalTemperature"), shift(&mut params, "crs:IncrementalTint"));
    scale_look_params(&mut params, k);
    let own = crate::crs::to_partial(&params, target);
    merge_look_settings(partial, &own, "");
    // and its white balance shift on top of the photo's (on a raw it is no white balance of its own): Portra looks
    // carry Tint +30. On As Shot the shift is a custom white balance on the relative scale, where 6500 K / 0 is the
    // photo's own as-shot white (`WbScale::Legacy`, which the pipeline reads against that white on any raw).
    let as_shot = partial.get("wb").and_then(|w| w.get("mode")).and_then(Value::as_str).is_none_or(|m| m == "asShot");
    if as_shot && (d_temp.is_some() || d_tint.is_some()) && partial.is_object() {
        partial["wb"] = json!({
            "mode": "custom",
            "temp": crate::crs::rel_to_kelvin(d_temp.unwrap_or(0.0) * k),
            "tint": (d_tint.unwrap_or(0.0) * k).clamp(-150.0, 150.0),
        });
    } else if let Some(wb) = partial.get_mut("wb").and_then(Value::as_object_mut)
        && wb.get("mode").and_then(Value::as_str) == Some("custom")
    {
        if let (Some(dt), Some(t)) = (d_tint, wb.get("tint").and_then(Value::as_f64)) {
            wb.insert("tint".into(), json!((t + dt * k).clamp(-150.0, 150.0)));
        }
        if let (Some(dt), Some(t)) = (d_temp, wb.get("temp").and_then(Value::as_f64).filter(|t| *t > 0.0)) {
            // (the relative scale's steps are 0.8 mired, [`crate::crs::rel_to_kelvin`])
            wb.insert("temp".into(), json!(1e6 / (1e6 / t - dt.clamp(-100.0, 100.0) * k * 0.8).max(1e6 / 50_000.0)));
        }
    }
    let mut reference = json!({"name": look.name, "amount": look.amount});
    if let Some(g) = &look.group {
        reference["group"] = json!(g);
    }
    if !partial.is_object() {
        *partial = json!({});
    }
    partial["profile"] = json!({"id": id, "amount": look.amount, "look": reference});
    Some(look.name)
}

/// A look's own slider settings (`params`, XMP properties) at the look's strength `k` (0..2): the sliders that
/// move away from zero are scaled, hues and the curve regions' splits are kept, and point curves move towards the
/// straight line.
fn scale_look_params(params: &mut crate::crs::Props, k: f64) {
    if (k - 1.0).abs() < 1e-9 {
        return;
    }
    const SLIDERS: [&str; 20] = [
        "crs:Exposure2012", "crs:Contrast2012", "crs:Highlights2012", "crs:Shadows2012", "crs:Whites2012", "crs:Blacks2012",
        "crs:Texture", "crs:Clarity2012", "crs:Dehaze", "crs:Vibrance", "crs:Saturation", "crs:ParametricShadows",
        "crs:ParametricDarks", "crs:ParametricLights", "crs:ParametricHighlights", "crs:ShadowTint", "crs:GrainAmount",
        "crs:PostCropVignetteAmount", "crs:SplitToningShadowSaturation", "crs:SplitToningHighlightSaturation",
    ];
    for (key, vals) in params.iter_mut() {
        let name = key.strip_prefix("crs:").unwrap_or(key);
        let scaled = SLIDERS.contains(&key.as_str())
            || ["SaturationAdjustment", "LuminanceAdjustment", "HueAdjustment"].iter().any(|p| name.starts_with(p))
            || (name.starts_with("ColorGrade") && (name.ends_with("Sat") || name.ends_with("Lum")))
            || (["Red", "Green", "Blue"].iter().any(|c| name.starts_with(c)) && (name.ends_with("Hue") || name.ends_with("Saturation")));
        if scaled {
            for v in vals.iter_mut() {
                if let Some(n) = crate::crs::parse_num(v) {
                    *v = format!("{}", n * k);
                }
            }
        } else if name.starts_with("ToneCurvePV2012") {
            for v in vals.iter_mut() {
                let mut xy = v.split(',').filter_map(|s| crate::crs::parse_num(s.trim()));
                if let (Some(x), Some(y)) = (xy.next(), xy.next()) {
                    *v = format!("{x}, {}", x + (y - x) * k);
                }
            }
        }
    }
}

/// Merge a look's own settings `own` into a photo's: the sliders that add (Light, Presence, Vibrance and
/// Saturation) are summed and held to the slider's range, a linear tone curve gives way to the look's, and
/// everything else is taken only where the photo states nothing.
fn merge_look_settings(photo: &mut Value, own: &Value, path: &str) {
    let (Some(o), Some(p)) = (own.as_object(), photo.as_object_mut()) else { return };
    for (k, v) in o {
        let here = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
        let adds = here.starts_with("light.") || here.starts_with("presence.") || matches!(here.as_str(), "color.vibrance" | "color.saturation");
        match p.get_mut(k) {
            None => {
                p.insert(k.clone(), v.clone());
            }
            Some(mine) if mine.is_object() && v.is_object() => merge_look_settings(mine, v, &here),
            Some(mine) if adds => {
                if let (Some(a), Some(b)) = (mine.as_f64(), v.as_f64()) {
                    let limit = if here == "light.exposure" { 5.0 } else { 100.0 };
                    *mine = json!((a + b).clamp(-limit, limit));
                }
            }
            // a straight line from black to white is no curve
            Some(mine) if here.starts_with("curve.") && mine.as_array().is_some_and(|a| a.len() <= 2) => *mine = v.clone(),
            Some(_) => {}
        }
    }
}

/// Write the looks adopted from photos' settings since the last call into the library: a copy of each table in
/// `Profiles/` and an entry in the profile list, so they are there when the library opens again.
pub fn persist_adopted(s: &mut Session) {
    let waiting = match with_adopted(std::mem::take) {
        Some(w) if !w.is_empty() => w,
        _ => return,
    };
    let dir = s.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.join("Profiles"));
    let mut added = false;
    for a in waiting {
        if s.lut_profiles.iter().any(|p| p.id == a.id) {
            continue;
        }
        let file = match &dir {
            Some(d) => {
                let f = d.join(format!("{}.cube", a.id.trim_start_matches("lut:")));
                let written = std::fs::create_dir_all(d).map_err(|e| e.to_string()).and_then(|()| {
                    lightcraft_catalog::safe_file::write_atomic(&f, a.cube.as_bytes()).map_err(|e| e.to_string())
                });
                if let Err(e) = written {
                    log::warn!("profile {}: {e}", a.name);
                    continue;
                }
                f.to_string_lossy().to_string()
            }
            None => String::new(),
        };
        s.lut_profiles.push(LutProfile { id: a.id, name: a.name, group: a.group, file });
        added = true;
    }
    if added {
        if let Err(e) = s.save_prefs() {
            log::warn!("profiles: {e}");
        }
        refresh(s);
    }
}

#[cfg(test)]
mod adopt_tests {
    use super::*;

    #[test]
    fn a_look_s_settings_add_to_the_sliders_and_fill_in_the_rest() {
        let mut photo = json!({"light": {"highlights": -70.0, "exposure": 4.5}, "curve": {"master": [[0, 0], [1, 1]]}, "detail": {"sharpen": 40}});
        let own = json!({"light": {"highlights": -40.0, "shadows": 30.0, "exposure": 1.0}, "curve": {"master": [[0, 0], [0.5, 0.6], [1, 1]]},
            "detail": {"sharpen": 90}, "grain": {"amount": 20}});
        merge_look_settings(&mut photo, &own, "");
        assert_eq!(photo["light"], json!({"highlights": -100.0, "exposure": 5.0, "shadows": 30.0}), "summed, held to the range");
        assert_eq!(photo["curve"]["master"].as_array().map(Vec::len), Some(3), "a straight line gives way to the look's curve");
        assert_eq!(photo["detail"]["sharpen"], json!(40), "what the photo states stays");
        assert_eq!(photo["grain"]["amount"], json!(20), "what it doesn't is the look's");
    }

    #[test]
    fn a_photo_s_own_look_becomes_a_profile_of_the_library() {
        let xmp = crate::adobe_table::test_embedded_look_xmp();
        let mut partial = json!({"light": {"highlights": -70.0, "shadows": 0.0}});
        assert_eq!(adopt_embedded_look(&xmp, &mut partial, crate::crs::Target::Any).as_deref(), Some("Film & Co"));
        let id = "lut:pack-film-co";
        assert_eq!(partial["profile"]["id"], json!(id), "the id an import of the profile's file gives");
        assert_eq!(partial["profile"]["amount"], json!(50.0));
        assert_eq!(partial["profile"]["look"]["name"], json!("Film & Co"));
        // the look's own sliders at its 50% (Highlights −40, Shadows +30), as Camera Raw applies them
        assert_eq!((partial["light"]["highlights"].as_f64(), partial["light"]["shadows"].as_f64()), (Some(-90.0), Some(15.0)));
        assert!(lightcraft_pipeline::lut::get(id).is_some(), "usable at once");
        // a preset naming it resolves before the library lists it
        assert_eq!(resolve(&json!({"name": "Film & Co", "group": "Pack"}), &[]), Resolved::Imported(id.into()));
        // the next command gives it its place in the profile list, once
        let mut s = Session::new();
        persist_adopted(&mut s);
        persist_adopted(&mut s);
        let listed: Vec<&LutProfile> = s.lut_profiles.iter().filter(|p| p.id == id).collect();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].name.as_str(), listed[0].group.as_str()), ("Film & Co", "Pack"));
        // settings without a look are left alone
        let mut plain = json!({"light": {"exposure": 1.0}});
        assert!(adopt_embedded_look("<x:xmpmeta/>", &mut plain, crate::crs::Target::Any).is_none());
        assert_eq!(plain, json!({"light": {"exposure": 1.0}}));
        lightcraft_pipeline::lut::unregister(id);
    }
}

#[cfg(test)]
mod look_strength_tests {
    use super::*;

    #[test]
    fn a_look_s_sliders_curve_and_tint_follow_its_amount() {
        let mut params = crate::crs::Props::new();
        params.insert("crs:Shadows2012".into(), vec!["40".into()]);
        params.insert("crs:HueAdjustmentRed".into(), vec!["10".into()]);
        params.insert("crs:ToneCurvePV2012".into(), vec!["0, 20".into(), "255, 235".into()]);
        params.insert("crs:SplitToningShadowHue".into(), vec!["200".into()]);
        scale_look_params(&mut params, 0.5);
        assert_eq!(params["crs:Shadows2012"], vec!["20".to_string()]);
        assert_eq!(params["crs:HueAdjustmentRed"], vec!["5".to_string()]);
        assert_eq!(params["crs:ToneCurvePV2012"], vec!["0, 10".to_string(), "255, 245".to_string()], "towards the straight line");
        assert_eq!(params["crs:SplitToningShadowHue"], vec!["200".to_string()], "a hue to tint towards stays");
    }
}
