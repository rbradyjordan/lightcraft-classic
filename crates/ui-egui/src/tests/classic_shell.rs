//! Headless tests of LightCraft Classic's Develop shell behaviours: Solo Mode and ⌥-click on panel headers, the
//! header menu, a group reset by double-click, Set Default… under ⌥, the White Balance Selector's Auto Dismiss, and
//! task progress in the identity plate (with its ✕).

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn classic_develop() -> Headless {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1512.0, 1500.0], 1.0);
    for (c, p) in [
        ("view.theme", json!({"theme": "classic"})),
        ("view.classicLayout", json!({"on": true})),
        ("view.detail", json!({"develop": true})),
    ] {
        let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
        assert_eq!(r["ok"], true, "{c}: {r}");
    }
    if !h.app.ui.left_panel {
        h.request("engine.execute", json!({"command": "view.leftPanel"}), T);
    }
    h.settle(SETTLE);
    h
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn click(h: &mut Headless, p: Value) {
    let r = h.request("ui.clickWidget", p.clone(), T);
    assert_eq!(r["ok"], true, "{p}: {r}");
    h.settle(SETTLE);
}

/// A click on a panel header, scrolled into view first.
fn header(h: &mut Headless, id: &str, extra: Value) {
    let wid = format!("section:classic.{id}");
    h.request("ui.revealWidget", json!({"id": wid}), T);
    h.settle(SETTLE);
    let mut p = json!({"id": wid});
    if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    click(h, p);
}

fn open(h: &Headless, id: &str) -> bool {
    !h.app.ui.section_folded(&format!("classic.{id}"))
}

/// ⌥-click on a closed header opens it alone in its column (the Histogram stays); the header menu's Solo Mode
/// does that for every click, and Expand All opens the column again.
#[test]
fn alt_click_and_solo_mode_open_one_panel_alone() {
    let mut h = classic_develop();
    // Basic (a long one) closed so the column fits, HSL open, Tone Curve and Detail closed
    // (set directly: every other panel of the right column closed, HSL open)
    for id in ["basic", "toneCurve", "grading", "detail", "lens", "effects", "calibration"] {
        let k = format!("classic.{id}");
        if !h.app.ui.section_folded(&k) {
            h.app.ui.folded_sections.push(k);
        }
    }
    h.app.ui.folded_sections.retain(|k| k != "classic.hsl");
    h.settle(SETTLE);
    header(&mut h, "toneCurve", json!({"alt": true}));
    assert!(open(&h, "toneCurve"), "⌥-click opens it");
    assert!(!open(&h, "hsl"), "and closes the others in its column");
    assert!(open(&h, "histogram"), "the Histogram is left alone");
    assert!(open(&h, "navigator"), "the other column is left alone");
    // the header menu: the column's panels and Solo Mode
    header(&mut h, "toneCurve", json!({"button": "right"}));
    for id in ["classicPanelMenu:basic", "classicPanelMenu:detail", "classicPanelMenu:solo", "classicPanelMenu:expandAll"] {
        assert!(has(&h, id), "{id} in the header menu");
    }
    click(&mut h, json!({"id": "classicPanelMenu:solo"}));
    // Solo Mode on: a plain click on a closed header opens it alone
    header(&mut h, "detail", json!({}));
    assert!(open(&h, "detail"));
    assert!(!open(&h, "toneCurve"), "Solo Mode closed Tone Curve");
    // Expand All opens every panel of the column again
    header(&mut h, "basic", json!({"button": "right"}));
    click(&mut h, json!({"id": "classicPanelMenu:expandAll"}));
    assert!(open(&h, "basic") && open(&h, "hsl") && open(&h, "toneCurve") && open(&h, "detail"));
    // Solo Mode off again (the flag is kept between launches)
    header(&mut h, "basic", json!({"button": "right"}));
    click(&mut h, json!({"id": "classicPanelMenu:solo"}));
    header(&mut h, "toneCurve", json!({}));
    assert!(!open(&h, "toneCurve") && open(&h, "basic") && open(&h, "detail"), "with Solo Mode off a click closes only its own panel");
}

/// Unticking a panel in the header menu takes it off the column; ticking it brings it back.
#[test]
fn a_panel_unticked_in_the_header_menu_is_not_drawn() {
    let mut h = classic_develop();
    header(&mut h, "basic", json!({"button": "right"}));
    click(&mut h, json!({"id": "classicPanelMenu:hsl"}));
    assert!(!has(&h, "section:classic.hsl"), "HSL is off the column");
    header(&mut h, "basic", json!({"button": "right"}));
    click(&mut h, json!({"id": "classicPanelMenu:hsl"}));
    assert!(has(&h, "section:classic.hsl"), "and back");
}

/// A double-click on "Tone" resets the Tone sliders only, as one History step; ⌥-click on a foot's Reset opens
/// Set Default Develop Settings.
#[test]
fn group_title_double_click_resets_and_alt_reset_opens_set_default() {
    let mut h = classic_develop();
    if !open(&h, "basic") {
        header(&mut h, "basic", json!({}));
    }
    let id = h.app.session.active().unwrap();
    let start = h.app.session.develop_of(id).unwrap();
    for (c, v) in [("light.exposure", 1.2), ("light.shadows", 30.0), ("effects.clarity", 14.0)] {
        h.app.run("develop.set", json!({"control": c, "value": v})).unwrap();
    }
    h.settle(SETTLE);
    click(&mut h, json!({"id": "groupTitle:Tone", "count": 2}));
    let d = h.app.session.develop_of(id).unwrap();
    assert_eq!(d.light.exposure, start.light.exposure);
    assert_eq!(d.light.shadows, start.light.shadows);
    assert_eq!(d.effects.clarity, 14.0, "Presence is left alone");
    assert_eq!(h.app.session.catalog.photo(id).unwrap().history.last().unwrap().label, "Reset Tone");
    // ⌥ over the right foot: Reset is Set Default…
    click(&mut h, json!({"id": "button:classic-develop.reset", "alt": true}));
    assert!(has(&h, "button:classic-setDefault-cancel"), "Set Default Develop Settings is open");
    assert_eq!(h.app.session.develop_of(id).unwrap().effects.clarity, 14.0, "nothing was reset");
    click(&mut h, json!({"id": "button:classic-setDefault-cancel"}));
    assert!(!has(&h, "button:classic-setDefault-cancel"));
}

/// With Auto Dismiss off the White Balance Selector stays in the hand after a pick; on (the default) it goes.
#[test]
fn wb_selector_auto_dismiss() {
    let mut h = classic_develop();
    let r = h.request("engine.execute", json!({"command": "tool.wbPicker"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert_eq!(h.app.ui.tool, "wbPicker");
    assert!(has(&h, "check:classic-wbAutoDismiss") && has(&h, "check:classic-wbLoupe"), "the toolbar shows the options");
    assert!(!has(&h, "check:classic-softProof"));
    click(&mut h, json!({"id": "check:classic-wbAutoDismiss"}));
    click(&mut h, json!({"id": "canvas:image"}));
    assert_eq!(h.app.ui.tool, "wbPicker", "Auto Dismiss off: still in the hand");
    click(&mut h, json!({"id": "check:classic-wbAutoDismiss"}));
    click(&mut h, json!({"id": "canvas:image"}));
    assert_eq!(h.app.ui.tool, "", "Auto Dismiss on: put back after the pick");
}

/// A task running shows in the identity plate with its bar, and its ✕ cancels it.
#[test]
fn the_identity_plate_shows_a_task_and_stops_it() {
    use lightcraft_engine::activity::Cancel;
    let mut h = classic_develop();
    let guard = h.app.session.activity.start("previews", "Building Standard Previews", Cancel::Yes);
    guard.progress(3, 10);
    std::thread::sleep(Duration::from_millis(600));
    h.settle(SETTLE);
    assert!(has(&h, "plate:task"), "the plate names the task");
    assert!(h.painted_text().iter().any(|t| t.contains("Building Standard Previews")), "{:?}", h.painted_text());
    click(&mut h, json!({"id": "plate:cancel"}));
    let row = h.app.session.activity.list().into_iter().find(|t| t.id == guard.id()).unwrap();
    assert!(row.cancelling, "the ✕ stopped it");
    drop(guard);
    h.settle(SETTLE);
    assert!(!has(&h, "plate:task"));
    assert!(h.painted_text().iter().any(|t| t == "LightCraft Classic"), "the plate is itself again");
}

// (kept out of `tests::titlebar`, whose upstream tests share the process-wide Classic switch)
// Scenario: LightCraft Classic keeps the system title bar (macOS draws it, light or dark as the system is): the top
// bar is no window handle, and the title names the library, the product and the module, as Lightroom Classic's
#[test]
fn the_classic_window_title_names_the_module_under_the_system_bar() {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1512.0, 982.0], 1.0);
    for (c, p) in [("view.theme", json!({"theme": "classic"})), ("view.classicLayout", json!({"on": true}))] {
        let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
        assert_eq!(r["ok"], true, "{c}: {r}");
    }
    h.settle(SETTLE);
    assert!(!h.app.integrated_titlebar);
    assert!(h.app.widgets.iter().all(|(w, _)| w != "region:titlebar"), "the Classic top bar is not a window handle");
    // (the demo library is not on disk, so no library name leads the title)
    let r = h.request("engine.execute", json!({"command": "view.detail", "params": {"develop": true}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert_eq!(h.app.window_title(), "LightCraft Classic - Develop");
    crate::classic::layout::switch(&mut h.app, crate::classic::layout::Module::Library);
    h.settle(SETTLE);
    assert_eq!(h.app.window_title(), "LightCraft Classic - Library");
}
