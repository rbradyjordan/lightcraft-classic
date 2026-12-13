//! LightCraft Classic: the wheel and trackpad over the Develop panels scroll the panels and never change a slider
//! (`crate::classic::wheel`): vertical, diagonal and sideways trackpad swipes, mouse notches, Shift-wheel, and a wheel
//! right after a press on the slider.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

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
    // Basic, Tone Curve and HSL open: the right column is taller than the window
    h.app.ui.folded_sections.retain(|k| !matches!(k.as_str(), "classic.basic" | "classic.toneCurve" | "classic.hsl"));
    h.settle(SETTLE);
    h
}

fn rect(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("{id} is shown: {:?}", h.app.widgets.iter().filter(|(w, _)| w.starts_with("slider:") || w.starts_with("section:")).map(|(w, r)| (w, r.top())).collect::<Vec<_>>()))
}

/// The active photo's develop settings, as JSON (so any change shows in the message).
fn values(h: &Headless) -> Value {
    let id = h.app.session.active().expect("a photo in Develop");
    serde_json::to_value(h.app.session.develop_of(id).expect("its settings")).expect("settings as JSON")
}

fn hover(h: &mut Headless, id: &str) {
    let at = rect(h, id).center();
    let r = h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn scroll(h: &mut Headless, p: Value) {
    let r = h.request("ui.scroll", p.clone(), T);
    assert_eq!(r["ok"], true, "{p}: {r}");
    h.settle(SETTLE);
}

#[test]
fn the_wheel_over_classic_develop_rows_scrolls_the_panel_and_never_the_value() {
    let mut h = classic_develop();
    let start = values(&h);

    // one mouse notch over Exposure moves the column one app wheel line (the same speed as everywhere else)
    hover(&mut h, "slider:light.exposure");
    let top = rect(&h, "slider:light.exposure").top();
    scroll(&mut h, json!({"dy": -1.0, "unit": "line", "source": "wheel"}));
    let line = h.view.ctx.options(|o| o.input_options.line_scroll_speed);
    let moved = top - rect(&h, "slider:light.exposure").top();
    assert!((moved - line).abs() < 12.0, "a notch scrolls one line ({line} pt): {moved}");
    assert_eq!(values(&h), start, "a notch changes no slider");

    // a vertical trackpad swipe over Exposure: the column moves up, Exposure stays
    hover(&mut h, "slider:light.exposure");
    let top = rect(&h, "slider:light.exposure").top();
    for _ in 0..3 {
        scroll(&mut h, json!({"dy": -20.0, "source": "trackpad"}));
    }
    assert_eq!(values(&h), start, "a vertical swipe changes no slider");
    let moved = top - rect(&h, "slider:light.exposure").top();
    // (60 pt; a part above it that settles late can shift the row a little)
    assert!((40.0..80.0).contains(&moved), "the panel scrolled by the swipe: {moved}");

    // a diagonal and a sideways swipe over Temp, a mouse notch and a Shift-wheel over Exposure
    hover(&mut h, "slider:wb.tempRel");
    scroll(&mut h, json!({"dx": 30.0, "dy": -4.0, "source": "trackpad"}));
    scroll(&mut h, json!({"dx": -40.0, "source": "trackpad"}));
    hover(&mut h, "slider:light.exposure");
    scroll(&mut h, json!({"dy": 1.0, "unit": "line", "source": "wheel"}));
    scroll(&mut h, json!({"dy": -2.0, "unit": "line", "source": "wheel", "shift": true}));
    scroll(&mut h, json!({"dx": 3.0, "unit": "line", "source": "wheel", "shift": true}));
    assert_eq!(values(&h), start, "no swipe or notch changes a slider");

    // a press on the slider's thumb (it arms the slider for the wheel upstream), then the wheel with the pointer
    // still on it
    let thumb = rect(&h, "sliderThumb:light.exposure").center();
    let r = h.request("ui.click", json!({"x": thumb.x, "y": thumb.y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let pressed = values(&h);
    for p in [json!({"dy": -6.0, "source": "trackpad"}), json!({"dx": 12.0, "source": "trackpad"}), json!({"dy": 1.0, "unit": "line", "source": "wheel"})] {
        scroll(&mut h, p);
    }
    let after = values(&h);
    assert!(after == pressed, "after a press the wheel still scrolls the panel only: {:?} -> {:?}", pressed["light"], after["light"]);

    // the value field in focus (it takes the wheel wherever the pointer is upstream), the wheel over another row
    let r = h.request("ui.clickWidget", json!({"id": "sliderValue:light.exposure"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(h.app.widgets.iter().any(|(w, _)| w == "sliderField:light.exposure"), "the value is being typed");
    let focused = values(&h);
    hover(&mut h, "slider:light.contrast");
    for p in [json!({"dy": -2.0, "unit": "line", "source": "wheel"}), json!({"dy": 8.0, "source": "trackpad"})] {
        scroll(&mut h, p);
    }
    assert_eq!(values(&h), focused, "a focused value field does not take the wheel over the panel");

    // nor over the photo (to pan or zoom it): the field keeps its value
    hover(&mut h, "canvas:image");
    for p in [json!({"dy": -3.0, "unit": "line", "source": "wheel"}), json!({"dy": -60.0, "source": "trackpad"})] {
        scroll(&mut h, p);
    }
    assert_eq!(values(&h)["light"], focused["light"], "a focused value field does not take the wheel over the photo");
}
