//! LightCraft Classic: Lightroom Classic's Copy Settings, item by item.
//!
//! Lightroom's window offers each Basic slider, each half of a panel and each mask by itself; LightCraft's own
//! copy works in whole groups ([`lightcraft_develop::SettingsGroup`]). An item here names the settings it carries
//! as paths into the develop settings' JSON, and [`extract`] builds the partial the clipboard holds from them.

use lightcraft_develop::{DevelopSettings, SettingsGroup};
use serde_json::{Map, Value};

/// Every item: its id, the settings it carries (dotted paths), and the group it belongs to.
pub const ITEMS: &[(&str, &[&str], SettingsGroup)] = &[
    ("treatmentProfile", &["treatment", "profile"], SettingsGroup::Profile),
    ("wb", &["wb"], SettingsGroup::WhiteBalance),
    ("exposure", &["light.exposure"], SettingsGroup::Light),
    ("contrast", &["light.contrast"], SettingsGroup::Light),
    ("highlights", &["light.highlights"], SettingsGroup::Light),
    ("shadows", &["light.shadows"], SettingsGroup::Light),
    ("whites", &["light.whites"], SettingsGroup::Light),
    ("blacks", &["light.blacks"], SettingsGroup::Light),
    ("texture", &["effects.texture"], SettingsGroup::Effects),
    ("clarity", &["effects.clarity"], SettingsGroup::Effects),
    ("dehaze", &["effects.dehaze"], SettingsGroup::Effects),
    ("vibrance", &["color.vibrance"], SettingsGroup::Color),
    ("saturation", &["color.saturation"], SettingsGroup::Color),
    (
        "curveParametric",
        &["curve.shadows", "curve.darks", "curve.lights", "curve.highlights", "curve.split_shadows", "curve.split_mid", "curve.split_highlights"],
        SettingsGroup::ToneCurve,
    ),
    ("curvePoint", &["curve.master", "curve.red", "curve.green", "curve.blue", "curve.refine_saturation"], SettingsGroup::ToneCurve),
    ("mixer", &["mixer", "bw_mix", "channel_mixer"], SettingsGroup::ColorMixer),
    ("pointColor", &["point_colors"], SettingsGroup::ColorMixer),
    ("grading", &["grading"], SettingsGroup::ColorGrading),
    ("enhance", &["enhance"], SettingsGroup::Detail),
    ("sharpening", &["detail.sharpen_amount", "detail.sharpen_radius", "detail.sharpen_detail", "detail.sharpen_masking"], SettingsGroup::Detail),
    ("lumaNr", &["detail.nr_luminance", "detail.nr_detail", "detail.nr_contrast"], SettingsGroup::Detail),
    ("colorNr", &["detail.nr_color", "detail.nr_color_detail", "detail.nr_color_smoothness"], SettingsGroup::Detail),
    (
        "ca",
        &[
            "optics.remove_ca",
            "optics.ca_red",
            "optics.ca_blue",
            "optics.defringe_purple_amount",
            "optics.defringe_purple_hue_lo",
            "optics.defringe_purple_hue_hi",
            "optics.defringe_green_amount",
            "optics.defringe_green_hue_lo",
            "optics.defringe_green_hue_hi",
        ],
        SettingsGroup::Optics,
    ),
    ("lensProfile", &["optics.lens_profile", "optics.profile_distortion", "optics.profile_vignetting"], SettingsGroup::Optics),
    ("distortion", &["optics.distortion"], SettingsGroup::Optics),
    ("lensVignetting", &["optics.vignetting", "optics.vignetting_midpoint"], SettingsGroup::Optics),
    ("uprightMode", &["geometry.upright"], SettingsGroup::Geometry),
    ("uprightTransforms", &["geometry.upright_transform"], SettingsGroup::Geometry),
    (
        "manualTransform",
        &[
            "geometry.vertical",
            "geometry.horizontal",
            "geometry.rotate",
            "geometry.aspect",
            "geometry.scale",
            "geometry.offset_x",
            "geometry.offset_y",
            "geometry.constrain_crop",
            "geometry.guides",
        ],
        SettingsGroup::Geometry,
    ),
    ("lensBlur", &["lens_blur"], SettingsGroup::LensBlur),
    ("vignette", &["vignette"], SettingsGroup::Vignette),
    ("grain", &["grain"], SettingsGroup::Grain),
    ("glow", &["glow"], SettingsGroup::Effects),
    ("spots", &["spots"], SettingsGroup::Spots),
    ("redEye", &["red_eye"], SettingsGroup::RedEye),
    ("cropRect", &["crop.geometry.rect", "crop.flip_h", "crop.flip_v", "orientation"], SettingsGroup::Crop),
    ("cropAngle", &["crop.geometry.angle"], SettingsGroup::Crop),
    ("cropAspect", &["crop.aspect"], SettingsGroup::Crop),
    ("process", &["process"], SettingsGroup::Profile),
    ("calibration", &["calibration"], SettingsGroup::Calibration),
    ("hdr", &["hdr"], SettingsGroup::Light),
];

fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, key| v.get(key))
}

fn put(out: &mut Map<String, Value>, path: &str, value: Value) {
    match path.split_once('.') {
        None => {
            out.insert(path.to_string(), value);
        }
        Some((head, rest)) => {
            let child = out.entry(head.to_string()).or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(child) = child {
                put(child, rest, value);
            }
        }
    }
}

/// The partial settings that `items` (ids of [`ITEMS`]; unknown ones are skipped) carry from `d`, with the masks
/// whose ids are in `masks`.
pub fn extract(d: &DevelopSettings, items: &[String], masks: &[u32]) -> Value {
    let full = d.to_json_for_merge();
    let mut out = Map::new();
    for (_, paths, _) in ITEMS.iter().filter(|(id, ..)| items.iter().any(|i| i == id)) {
        for path in *paths {
            if let Some(v) = at(&full, path) {
                put(&mut out, path, v.clone());
            }
        }
    }
    let chosen: Vec<Value> = d.masks.iter().filter(|m| masks.contains(&m.id)).filter_map(|m| serde_json::to_value(m).ok()).collect();
    if !chosen.is_empty() {
        out.insert("masks".into(), Value::Array(chosen));
    }
    Value::Object(out)
}

/// The groups `items` and `masks` reach into (what Paste Selected Settings may choose from).
pub fn groups(items: &[String], masks: &[u32]) -> Vec<SettingsGroup> {
    let mut out: Vec<SettingsGroup> = Vec::new();
    for (_, _, g) in ITEMS.iter().filter(|(id, ..)| items.iter().any(|i| i == id)) {
        if !out.contains(g) {
            out.push(*g);
        }
    }
    if !masks.is_empty() {
        out.push(SettingsGroup::Masks);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_slider_is_copied_by_itself_and_pastes_over_nothing_else() {
        let mut d = DevelopSettings::default();
        d.light.exposure = 1.0;
        d.light.contrast = 30.0;
        let clip = extract(&d, &["exposure".into()], &[]);
        assert_eq!(clip, serde_json::json!({"light": {"exposure": 1.0}}));
        let mut other = DevelopSettings::default();
        other.light.contrast = -10.0;
        let pasted = lightcraft_develop::apply_partial(&other, &clip, 1.0);
        assert_eq!((pasted.light.exposure, pasted.light.contrast), (1.0, -10.0));
    }

    #[test]
    fn only_the_chosen_masks_are_carried() {
        let d = DevelopSettings {
            masks: vec![
                lightcraft_develop::Mask { id: 1, name: "Mask 1".into(), ..Default::default() },
                lightcraft_develop::Mask { id: 2, name: "Mask 2".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let clip = extract(&d, &[], &[2]);
        let masks = clip.get("masks").and_then(Value::as_array).cloned().unwrap_or_default();
        assert_eq!(masks.len(), 1);
        assert_eq!(masks.first().and_then(|m| m.get("name")).and_then(Value::as_str), Some("Mask 2"));
        assert_eq!(groups(&[], &[2]), vec![SettingsGroup::Masks]);
    }

    #[test]
    fn every_path_exists_in_the_settings() {
        let full = DevelopSettings::default().to_json_for_merge();
        // (left out of the JSON while at their defaults)
        let optional = ["glow", "hdr", "channel_mixer"];
        for (id, paths, _) in ITEMS {
            for path in *paths {
                assert!(at(&full, path).is_some() || optional.contains(path), "{id}: no `{path}` in the settings");
            }
        }
    }
}
