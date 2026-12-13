//! LightCraft Classic's Develop shell: Machine Learning Presets worked out off the UI thread (same answer as the
//! one-call form, the per-photo statistics reused), History steps with their amounts, a group reset, and a camera's
//! default settings (Set Default…).
//!
//! These never turn the Classic flag on (`classic_defaults::CLASSIC_SHELL` is one for the process, and other tests
//! run alongside): what it changes (Reset to a camera default, no whole-view preview build in Develop) is small and
//! read in one place each.

use serde_json::json;

use crate::Session;

fn active(s: &Session) -> lightcraft_catalog::PhotoId {
    s.active().expect("the demo has an active photo")
}

fn set(s: &mut Session, control: &str, value: f64) {
    s.execute("develop.set", &json!({"control": control, "value": value})).unwrap();
}

#[test]
fn suggest_on_a_worker_matches_the_one_call_form() {
    let mut s = Session::with_demo();
    let ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    assert!(ids.len() >= 3, "the demo has a few photos");
    // edit two other photos alike, so the library has a taste to suggest from
    for &id in &ids[1..3] {
        s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
        set(&mut s, "light.exposure", 0.6);
        set(&mut s, "effects.clarity", 18.0);
    }
    s.execute("library.select", &json!({"ids": [ids[0].0]})).unwrap();
    let one_call = s.classic_suggest(ids[0]);
    let input = s.classic_suggest_input(ids[0]).expect("an active photo gives an input");
    assert_eq!(input.photo(), ids[0].0);
    let split = crate::classic_suggest::classic_suggest_run(input);
    assert_eq!(one_call, split, "the worker's answer is the one-call answer");
    // a second run reuses every photo's statistics and still answers the same
    let again = crate::classic_suggest::classic_suggest_run(s.classic_suggest_input(ids[0]).unwrap());
    assert_eq!(split, again);
    // an edit to one of the photos is seen (its statistics are worked out again)
    s.execute("library.select", &json!({"ids": [ids[1].0]})).unwrap();
    set(&mut s, "effects.clarity", 60.0);
    s.execute("library.select", &json!({"ids": [ids[0].0]})).unwrap();
    let after = crate::classic_suggest::classic_suggest_run(s.classic_suggest_input(ids[0]).unwrap());
    assert_eq!(after, s.classic_suggest(ids[0]), "after an edit too");
}

#[test]
fn history_steps_show_the_amount_moved_and_where_it_ended() {
    let mut s = Session::with_demo();
    let id = active(&s);
    set(&mut s, "light.exposure", 0.35);
    set(&mut s, "light.contrast", -12.0);
    let v = s.execute("classic.history", &json!({})).unwrap();
    let steps = v["steps"].as_array().unwrap();
    let n = steps.len();
    assert!(n >= 2);
    let exposure = &steps[n - 2];
    assert_eq!(exposure["delta"].as_str(), Some("+0.35"), "{exposure}");
    assert_eq!(exposure["value"].as_str(), Some("+0.35"), "{exposure}");
    let contrast = &steps[n - 1];
    assert_eq!(contrast["delta"].as_str(), Some("-12"), "{contrast}");
    assert_eq!(v["cursor"].as_u64(), Some(n as u64 - 1));
    // the same list again comes from the memo; a new step is seen
    let again = crate::classic_history::steps(&s, id);
    assert_eq!(again.len(), n);
    set(&mut s, "light.contrast", 8.0);
    let after = crate::classic_history::steps(&s, id);
    assert_eq!(after.len(), n + 1);
    assert_eq!(after[n]["delta"].as_str(), Some("+20"), "{}", after[n]);
}

#[test]
fn a_group_reset_puts_back_only_its_controls_as_one_step() {
    let mut s = Session::with_demo();
    let id = active(&s);
    let start = s.develop_of(id).unwrap();
    set(&mut s, "light.exposure", 1.0);
    set(&mut s, "light.contrast", 20.0);
    set(&mut s, "light.highlights", -30.0);
    set(&mut s, "effects.clarity", 10.0);
    let steps = s.catalog.photo(id).unwrap().history.len();
    let tone = ["light.exposure", "light.contrast", "light.highlights", "light.shadows", "light.whites", "light.blacks"];
    let r = s.execute("classic.resetControls", &json!({"controls": tone, "label": "Reset Tone"})).unwrap();
    assert_eq!(r["changed"], json!(true));
    let d = s.develop_of(id).unwrap();
    assert_eq!(d.light.exposure, start.light.exposure);
    assert_eq!(d.light.contrast, start.light.contrast);
    assert_eq!(d.light.highlights, start.light.highlights);
    assert_eq!(d.effects.clarity, 10.0, "Presence is left alone");
    let p = s.catalog.photo(id).unwrap();
    assert_eq!(p.history.len(), steps + 1, "one History step");
    assert_eq!(p.history.last().unwrap().label, "Reset Tone");
    // nothing left to reset: no step
    let r = s.execute("classic.resetControls", &json!({"controls": tone})).unwrap();
    assert_eq!(r["changed"], json!(false));
    assert_eq!(s.catalog.photo(id).unwrap().history.len(), steps + 1);
    // a white balance control brings the whole white balance back
    s.execute("develop.set", &json!({"control": "wb.temp", "value": 7400.0})).unwrap();
    s.execute("classic.resetControls", &json!({"controls": ["wb.temp", "wb.tint"]})).unwrap();
    let wb = s.develop_of(id).unwrap().wb.clone();
    assert_eq!((wb.mode, wb.temp, wb.tint), (start.wb.mode, start.wb.temp, start.wb.tint));
    assert!(s.execute("classic.resetControls", &json!({"controls": ["light.nope"]})).is_err(), "unknown controls are refused");
}

#[test]
fn set_default_keeps_the_settings_for_the_camera_and_restore_takes_them_away() {
    let mut s = Session::with_demo();
    let id = active(&s);
    let camera = s.catalog.photo(id).unwrap().meta.camera.trim().to_string();
    if camera.is_empty() {
        // (no camera named: the command refuses, as the dialog does)
        assert!(s.execute("classic.cameraDefault", &json!({"action": "update"})).is_err());
        return;
    }
    set(&mut s, "light.exposure", 0.7);
    set(&mut s, "effects.clarity", 15.0);
    let r = s.execute("classic.cameraDefault", &json!({"action": "update"})).unwrap();
    let pid = r["preset"].as_str().expect("a preset is named").to_string();
    assert_eq!(r["camera"].as_str(), Some(camera.as_str()));
    let pr = s.presets.iter().find(|p| p.id == pid).expect("the preset is kept");
    assert_eq!(pr.group, crate::classic_defaults::GROUP);
    assert_eq!(pr.name, format!("{camera} Default"));
    assert!(s.import_defaults.per_camera);
    assert!(s.import_defaults.cameras.iter().any(|c| c.camera == camera && c.preset.as_deref() == Some(pid.as_str())));
    // updated again: the same preset, replaced in place
    set(&mut s, "light.exposure", 0.2);
    let r2 = s.execute("classic.cameraDefault", &json!({"action": "update"})).unwrap();
    assert_eq!(r2["preset"].as_str(), Some(pid.as_str()));
    assert_eq!(s.presets.iter().filter(|p| p.group == crate::classic_defaults::GROUP).count(), 1);
    let r3 = s.execute("classic.cameraDefault", &json!({"action": "restore"})).unwrap();
    assert!(r3["preset"].is_null());
    assert!(!s.presets.iter().any(|p| p.id == pid), "the preset made for it goes");
    assert!(!s.import_defaults.cameras.iter().any(|c| c.camera == camera));
}
