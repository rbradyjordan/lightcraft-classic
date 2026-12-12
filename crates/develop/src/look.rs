//! LightCraft Classic: the settings an Adobe Look profile carries inside its file (`crs:PresetType="Look"`).
//!
//! Lightroom applies them under the sliders when the profile is chosen: they don't move the sliders and they scale
//! with the profile's Amount. The engine registers them per profile id; [`crate::DevelopSettings::effective`] adds
//! them to the settings a render uses.

use std::collections::HashMap;
use std::sync::RwLock;

use serde_json::Value;

use lightcraft_geom::Point;

use crate::{DevelopSettings, Light, Preset, ToneCurve};

/// What one Look profile adds under the sliders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookParams {
    /// Added to the Light sliders (Exposure in stops, the others in slider units).
    pub light: Light,
    /// Added to the white balance tint (`crs:IncrementalTint`).
    pub tint: f64,
    /// The look's point curve, used while the photo's own is linear.
    pub master: Vec<Point>,
}

static LOOKS: RwLock<Option<HashMap<String, LookParams>>> = RwLock::new(None);

/// Replace the registered looks (profile id → its settings).
pub fn set_all(looks: HashMap<String, LookParams>) {
    *LOOKS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = (!looks.is_empty()).then_some(looks);
}

/// The settings registered for a profile.
pub fn of(profile: &str) -> Option<LookParams> {
    LOOKS.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref()?.get(profile).cloned()
}

/// The tint a profile's look adds at this Amount (0 without a look).
pub fn tint(s: &DevelopSettings) -> f64 {
    of(&s.profile.id).map_or(0.0, |l| l.tint * (s.profile.amount / 100.0).clamp(0.0, 2.0))
}

impl Preset {
    /// A preset the importer made from a Look profile file: it names itself as its profile, in its own group. It
    /// belongs in the Profile Browser, not among the presets.
    pub fn is_look_profile(&self) -> bool {
        let look = &self.settings["profile"]["look"];
        self.id.starts_with("user.xmp.") && look["name"].as_str() == Some(self.name.as_str()) && look["group"].as_str() == Some(self.group.as_str())
    }

    /// The settings a Look profile preset carries besides the profile itself.
    pub fn look_params(&self) -> LookParams {
        let num = |v: &Value| v.as_f64().filter(|x| x.is_finite()).unwrap_or(0.0);
        let l = &self.settings["light"];
        let wb = &self.settings["wb"];
        LookParams {
            light: Light {
                exposure: num(&l["exposure"]),
                contrast: num(&l["contrast"]),
                highlights: num(&l["highlights"]),
                shadows: num(&l["shadows"]),
                whites: num(&l["whites"]),
                blacks: num(&l["blacks"]),
            },
            tint: num(&wb["tint"]),
            master: serde_json::from_value(self.settings["curve"]["master"].clone()).unwrap_or_default(),
        }
    }
}

/// `s` with its profile's look added under the Light sliders and the point curve (`None`: no look, or nothing to add).
pub(crate) fn baked(s: &DevelopSettings) -> Option<DevelopSettings> {
    let look = of(&s.profile.id)?;
    let k = (s.profile.amount / 100.0).clamp(0.0, 2.0);
    let own_curve = !ToneCurve::point_curve_is_identity(&s.curve.master);
    let curve = !look.master.is_empty() && !own_curve && k > 0.0;
    if (look.light == Light::default() || k == 0.0) && !curve {
        return None;
    }
    let mut d = s.clone();
    let add = |v: &mut f64, by: f64, lo: f64, hi: f64| *v = (*v + by * k).clamp(lo.min(*v), hi.max(*v));
    add(&mut d.light.exposure, look.light.exposure, -5.0, 5.0);
    add(&mut d.light.contrast, look.light.contrast, -100.0, 100.0);
    add(&mut d.light.highlights, look.light.highlights, -100.0, 100.0);
    add(&mut d.light.shadows, look.light.shadows, -100.0, 100.0);
    add(&mut d.light.whites, look.light.whites, -100.0, 100.0);
    add(&mut d.light.blacks, look.light.blacks, -100.0, 100.0);
    if curve {
        // towards the look's curve by the Amount (a curve's points move along y)
        d.curve.master = look.master.iter().map(|p| Point { x: p.x, y: (p.x + (p.y - p.x) * k).clamp(0.0, 1.0) }).collect();
    }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn look_preset() -> Preset {
        Preset {
            id: "user.xmp.ab12".into(),
            name: "Portra".into(),
            group: "Films".into(),
            settings: json!({"light": {"highlights": -60.0, "shadows": 30.0}, "wb": {"mode": "custom", "temp": 6500.0, "tint": 15.0},
                "profile": {"id": "lut:films-portra", "amount": 100.0, "look": {"name": "Portra", "group": "Films", "amount": 100.0}}}),
            favorite: false,
            builtin: false,
        }
    }

    #[test]
    fn a_look_file_preset_is_told_from_a_preset_that_uses_the_look() {
        let p = look_preset();
        assert!(p.is_look_profile());
        assert!(!Preset { group: "Films v6".into(), ..p.clone() }.is_look_profile(), "a preset of another group that applies the profile");
        assert!(!Preset { name: "Portra +1".into(), ..p.clone() }.is_look_profile());
        assert!(!Preset { id: "lc.portra".into(), ..p.clone() }.is_look_profile());
        let l = p.look_params();
        assert_eq!((l.light.highlights, l.light.shadows, l.tint), (-60.0, 30.0, 15.0));
    }

    #[test]
    fn a_look_is_added_under_the_sliders_by_the_amount() {
        set_all(HashMap::from([("lut:test-look-bake".to_string(), look_preset().look_params())]));
        let mut s = DevelopSettings::default();
        assert!(matches!(s.effective(), std::borrow::Cow::Borrowed(_)), "another profile is untouched");
        s.profile.id = "lut:test-look-bake".into();
        s.light.highlights = -50.0;
        let e = s.effective();
        assert_eq!((e.light.highlights, e.light.shadows), (-100.0, 30.0), "added and kept in the slider's range");
        assert_eq!(s.light.highlights, -50.0, "the sliders don't move");
        s.profile.amount = 50.0;
        assert_eq!((s.effective().light.shadows, tint(&s)), (15.0, 7.5));
        s.disabled_sections.push("light".into());
        assert_eq!(s.effective().light.shadows, 0.0, "the Light eye switches the look's tone off with it");
    }
}
