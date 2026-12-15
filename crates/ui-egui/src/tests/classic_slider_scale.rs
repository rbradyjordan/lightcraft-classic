//! LightCraft Classic: the Develop sliders move as Lightroom Classic's do. The knob follows the pointer one to one
//! along a track as long as Lightroom's in its 301-pt right panel (Shift: a tenth as far), and the arrow keys over a
//! row (its name, track or value) and `=` / `-` on the chosen Basic setting move it by Lightroom's amounts: most
//! sliders 5, Shift 20, Option 1; Exposure 0.10, 0.33 and 0.02 (`widgets::lrc_key_steps`).

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

/// Lightroom Classic 15's knob travel in its default 301-pt right panel, measured on Brady's capture (Dec 12 2026,
/// 1512 × 982 pt window): the knob's tip moves 1.18 px a unit on Basic's −100…+100 sliders at 2×, 236 px (118 pt)
/// from end to end, inside a groove 130.5 pt long.
const LRC_TRAVEL: f32 = 118.0;

fn classic_develop() -> Headless {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1512.0, 982.0], 1.0);
    for (c, p) in [
        ("view.theme", json!({"theme": "classic"})),
        ("view.classicLayout", json!({"on": true})),
        ("view.detail", json!({"develop": true})),
    ] {
        let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
        assert_eq!(r["ok"], true, "{c}: {r}");
    }
    h.app.ui.folded_sections.retain(|k| k != "classic.basic");
    h.settle(SETTLE);
    h
}

fn rect(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| {
        panic!("{id} is shown: {:?}", h.app.widgets.iter().filter(|(w, _)| w.starts_with("slider")).map(|(w, _)| w).collect::<Vec<_>>())
    })
}

fn light(h: &Headless) -> Value {
    let id = h.app.session.active().expect("a photo in Develop");
    serde_json::to_value(h.app.session.develop_of(id).expect("its settings")).expect("settings as JSON")["light"].clone()
}

fn num(h: &Headless, key: &str) -> f64 {
    light(h)[key].as_f64().unwrap_or_else(|| panic!("light.{key}"))
}

fn set(h: &mut Headless, control: &str, value: f64) {
    let r = h.request("engine.execute", json!({"command": "develop.set", "params": {"control": control, "value": value}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

/// Rest the pointer on a part of a row: `slider:` its track, `sliderValue:` its value, `name:` its name (left of the
/// track, which registers no target of its own).
fn hover(h: &mut Headless, id: &str) {
    let at = match id.strip_prefix("name:") {
        Some(control) => rect(h, &format!("slider:{control}")).left_center() - egui::vec2(20.0, 0.0),
        None => rect(h, id).center(),
    };
    let r = h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn key(h: &mut Headless, name: &str, mods: Value) {
    let mut p = json!({"key": name});
    if let (Some(p), Some(m)) = (p.as_object_mut(), mods.as_object()) {
        p.extend(m.clone());
    }
    let r = h.request("ui.key", p, T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

/// The Classic track is about as long as Lightroom's, so a point of drag moves a slider about as far as in Lightroom.
/// Brady asked for long tracks: they may be a little longer (on Dec 14 2026: 125 pt, a drag 6 % finer), not shorter.
#[test]
fn classic_tracks_are_about_as_long_as_lightrooms() {
    let h = classic_develop();
    for control in ["light.exposure", "light.contrast", "light.highlights", "light.blacks"] {
        // `slider:` names the span the knob's centre runs along
        let travel = rect(&h, &format!("slider:{control}")).width();
        eprintln!("{control}: knob travel {travel:.1} pt (Lightroom Classic {LRC_TRAVEL} pt)");
        assert!((LRC_TRAVEL - 2.0..=LRC_TRAVEL * 1.1).contains(&travel), "{control}: travel {travel} pt, Lightroom's {LRC_TRAVEL} pt");
    }
}

/// A press on the knob takes it where it is; it then follows the pointer one to one (Shift: a tenth as far).
#[test]
fn a_classic_knob_follows_the_pointer_one_to_one() {
    let mut h = classic_develop();
    set(&mut h, "light.contrast", 0.0);
    let track = rect(&h, "slider:light.contrast");
    let per_point = 200.0 / f64::from(track.width());
    let knob = rect(&h, "sliderThumb:light.contrast").center();
    // grabbed a little off its centre: no jump
    let from = knob + egui::vec2(2.0, 0.0);
    let r = h.request("ui.drag", json!({"x": from.x, "y": from.y, "toX": from.x + 30.0, "toY": from.y, "steps": 15}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let moved = num(&h, "contrast");
    assert!((moved - 30.0 * per_point).abs() <= 1.0, "30 pt of drag: {moved} (one to one is {:.1})", 30.0 * per_point);
    // the knob is under the pointer again
    let knob = rect(&h, "sliderThumb:light.contrast").center();
    assert!((knob.x - (from.x + 30.0 - 2.0)).abs() <= 1.0, "the knob followed the pointer: {} vs {}", knob.x, from.x + 28.0);

    // Shift: a tenth as far
    set(&mut h, "light.contrast", 0.0);
    let knob = rect(&h, "sliderThumb:light.contrast").center();
    let r = h.request("ui.drag", json!({"x": knob.x, "y": knob.y, "toX": knob.x + 60.0, "toY": knob.y, "steps": 30, "shift": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let fine = num(&h, "contrast");
    assert!(fine > 0.0 && fine <= 6.0 * per_point + 1.0, "60 pt of Shift drag: {fine} (a tenth is {:.1})", 6.0 * per_point);

    // a click beside the knob puts it under the pointer
    let at = track.left() + track.width() * 0.75;
    let r = h.request("ui.click", json!({"x": at, "y": track.center().y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!((num(&h, "contrast") - 50.0).abs() <= 1.0, "a click three quarters along: {}", num(&h, "contrast"));
}

/// Up and Down over any part of a row move it by Lightroom Classic's amounts; Shift more, Option less.
#[test]
fn classic_arrow_keys_move_by_lightrooms_amounts() {
    let mut h = classic_develop();
    set(&mut h, "light.contrast", 0.0);
    set(&mut h, "light.exposure", 0.0);
    for (part, mods, expected) in [
        ("slider:light.contrast", json!({}), 5.0),
        ("name:light.contrast", json!({"shift": true}), 25.0),
        ("sliderValue:light.contrast", json!({"alt": true}), 26.0),
        ("slider:light.contrast", json!({"alt": true}), 27.0),
    ] {
        hover(&mut h, part);
        key(&mut h, "up", mods.clone());
        assert_eq!(num(&h, "contrast"), expected, "Up {mods} over {part}");
    }
    hover(&mut h, "slider:light.contrast");
    key(&mut h, "down", json!({"shift": true}));
    assert_eq!(num(&h, "contrast"), 7.0, "Shift+Down");
    for (mods, expected) in [(json!({}), 0.10), (json!({"shift": true}), 0.43), (json!({"alt": true}), 0.45)] {
        hover(&mut h, "slider:light.exposure");
        key(&mut h, "up", mods.clone());
        assert!((num(&h, "exposure") - expected).abs() < 1e-6, "Exposure Up {mods}: {}", num(&h, "exposure"));
    }
}

/// `.` chooses a Basic setting and `=` / `-` move it by Lightroom's amounts (Shift more, Option less).
#[test]
fn classic_plus_and_minus_move_the_chosen_setting_by_lightrooms_amounts() {
    let mut h = classic_develop();
    set(&mut h, "light.exposure", 0.0);
    // away from the sliders, so the keys are the module's
    let canvas = rect(&h, "canvas:image").center();
    assert_eq!(h.request("ui.move", json!({"x": canvas.x, "y": canvas.y}), T)["ok"], true);
    h.settle(SETTLE);
    let r = h.request("engine.execute", json!({"command": "classic.nextSetting", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert_eq!(h.app.classic_keys.setting, Some("light.exposure"), "a rendered photo's first Basic setting");
    for (name, mods, expected) in
        [("Equals", json!({}), 0.10), ("Equals", json!({"shift": true}), 0.43), ("Equals", json!({"alt": true}), 0.45), ("Minus", json!({"alt": true}), 0.43)]
    {
        key(&mut h, name, mods.clone());
        assert!((num(&h, "exposure") - expected).abs() < 1e-6, "{name} {mods}: {}", num(&h, "exposure"));
    }
}
