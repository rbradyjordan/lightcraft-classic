//! LightCraft Classic's Setup Assistant (`crate::classic::setup`): every page draws at the two window sizes Brady uses
//! with all of its buttons inside the window and none on top of another, Back / Next / the dots / Return / ← → / Esc
//! walk it, `app.setup` opens a page by number or name, shortcuts wait while it is open, the Cards page writes the card
//! setting, the last page's keys follow the keymap, and Connector Home opened from the walk comes back to it.

use std::time::Duration;

use serde_json::{Value, json};

use crate::classic::setup::{HOME, PAGES, page};
use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn classic(size: [f32; 2]) -> Headless {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, size, 1.0);
    for (c, p) in [("view.theme", json!({"theme": "classic"})), ("view.classicLayout", json!({"on": true}))] {
        run(&mut h, c, p);
    }
    h.settle(SETTLE);
    h
}

fn run(h: &mut Headless, c: &str, p: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
    assert_eq!(r["ok"], true, "{c}: {r}");
    r
}

fn setup_buttons(h: &Headless) -> Vec<(String, egui::Rect)> {
    h.app.widgets.iter().filter(|(w, _)| w.starts_with("button:setup.")).map(|(w, r)| (w.clone(), *r)).collect()
}

fn page_now(h: &Headless) -> Option<usize> {
    h.app.ui.classic_setup.as_ref().map(|s| s.page)
}

/// Step until the setup shows `want` (a page change fades for a moment first).
fn wait_page(h: &mut Headless, want: Option<usize>) {
    assert!(h.step_until(T, |h| page_now(h) == want), "the setup should show {want:?}, it shows {:?}", page_now(h));
    h.settle(SETTLE);
}

fn key(h: &mut Headless, k: &str) {
    let r = h.request("ui.key", json!({"key": k}), T);
    assert_eq!(r["ok"], true, "{k}: {r}");
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
}

#[test]
fn every_setup_page_fits_the_window_with_its_buttons_apart() {
    for size in [[1512.0, 982.0], [1280.0, 800.0]] {
        let mut h = classic(size);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
        for p in 0..=HOME {
            run(&mut h, "app.setup", json!({"page": p, "still": true}));
            h.settle(SETTLE);
            assert_eq!(page_now(&h), Some(p));
            let buttons = setup_buttons(&h);
            for (id, r) in &buttons {
                assert!(window.contains_rect(*r), "{size:?} page {p}: {id} at {r:?} leaves the window");
            }
            for (i, (a, ra)) in buttons.iter().enumerate() {
                for (b, rb) in &buttons[i + 1..] {
                    assert!(!ra.intersects(*rb), "{size:?} page {p}: {a} {ra:?} overlaps {b} {rb:?}");
                }
            }
            let has = |id: &str| buttons.iter().any(|(w, _)| w == &format!("button:setup.{id}"));
            assert_eq!(has("next"), (page::BYOM..page::DONE).contains(&p), "{size:?} page {p}: Next");
            assert_eq!(has("back"), (page::BYOM..=page::DONE).contains(&p), "{size:?} page {p}: Back");
            assert_eq!(has("skip"), p < page::DONE, "{size:?} page {p}: Skip");
            let dots = buttons.iter().filter(|(w, _)| w.starts_with("button:setup.dot")).count();
            assert_eq!(dots, if p < PAGES { PAGES } else { 0 }, "{size:?} page {p}: dots");
            let st = h.app.ui.classic_setup.as_ref().unwrap();
            eprintln!("setup page {p} at {size:?}: {} pt tall", st.content_height());
            let room = size[1] - if size[1] < 900.0 { 58.0 } else { 80.0 } - 96.0;
            assert!(st.content_height() > 100.0 && st.content_height() <= room, "{size:?} page {p}: {} tall in {room}", st.content_height());
        }
    }
}

#[test]
fn setup_walks_with_its_buttons_dots_and_keys_and_holds_shortcuts_back() {
    let mut h = classic([1512.0, 982.0]);
    run(&mut h, "app.setup", json!({}));
    h.settle(SETTLE);
    assert_eq!(page_now(&h), Some(page::WELCOME));
    key(&mut h, "enter");
    wait_page(&mut h, Some(page::BYOM));
    key(&mut h, "right");
    wait_page(&mut h, Some(page::FEATURES));
    key(&mut h, "left");
    wait_page(&mut h, Some(page::BYOM));
    click(&mut h, "button:setup.next");
    wait_page(&mut h, Some(page::FEATURES));
    click(&mut h, "button:setup.back");
    wait_page(&mut h, Some(page::BYOM));
    click(&mut h, &format!("button:setup.dot{}", page::CAMERAS));
    wait_page(&mut h, Some(page::CAMERAS));
    // a library key does nothing underneath
    let view = h.app.ui.view;
    let right = h.app.ui.right;
    for k in ["G", "D", "R"] {
        key(&mut h, k);
    }
    h.settle(SETTLE);
    assert_eq!((h.app.ui.view, h.app.ui.right), (view, right), "shortcuts wait while the setup is open");
    assert_eq!(page_now(&h), Some(page::CAMERAS));
    key(&mut h, "escape");
    wait_page(&mut h, None);
}

#[test]
fn setup_pages_open_by_name() {
    let mut h = classic([1512.0, 982.0]);
    let r = run(&mut h, "app.setup", json!({"page": "cameras", "still": true}));
    assert_eq!(r["result"]["page"], page::CAMERAS as u64, "{r}");
    assert_eq!(page_now(&h), Some(page::CAMERAS));
    run(&mut h, "app.setup", json!({"page": "home"}));
    assert_eq!(page_now(&h), Some(HOME));
    let r = h.request("engine.execute", json!({"command": "app.setup", "params": {"page": "nowhere"}}), T);
    assert_eq!(r["ok"], false, "{r}");
    run(&mut h, "app.setup", json!({"close": true}));
    assert_eq!(page_now(&h), None);
}

#[test]
fn setup_cards_page_sets_what_a_card_does() {
    use crate::classic::cards::{CardAction, action};
    let mut h = classic([1512.0, 982.0]);
    run(&mut h, "app.setup", json!({"page": "cards", "still": true}));
    h.settle(SETTLE);
    assert_eq!(action(&h.app), CardAction::Notice, "a notice by default");
    click(&mut h, "button:setup.cardAction:open");
    h.settle(SETTLE);
    assert_eq!(h.app.ui.settings.classic_cards.action, Some(CardAction::Open));
    click(&mut h, "button:setup.cardAction:off");
    h.settle(SETTLE);
    assert_eq!(action(&h.app), CardAction::Off);
}

#[test]
fn setup_cheat_sheet_follows_the_keymap() {
    let mut h = classic([1512.0, 982.0]);
    // the Classic keys, as a first run of LightCraft Classic has them
    h.app.ui.settings.keymap.clear();
    crate::classic::seed(&mut h.app.ui, true);
    let sheet = crate::classic::setup::cheat_sheet(&h.app);
    let key_of = |sheet: &[(String, &str)], what: &str| sheet.iter().find(|(_, l)| *l == what).map(|(k, _)| k.clone());
    assert_eq!(key_of(&sheet, "Develop").as_deref(), Some("D"));
    assert_eq!(key_of(&sheet, "Loupe").as_deref(), Some("E"));
    assert_eq!(key_of(&sheet, "Export").as_deref(), Some("⇧⌘E"));
    assert_eq!(key_of(&sheet, "Hide Everything").as_deref(), Some("⇧Tab"));
    // a key moved by the user shows where it is now, and a key taken away leaves its row out
    h.app.ui.settings.keymap.insert("panel.edit".into(), "Shift+D".into());
    h.app.ui.settings.keymap.insert("view.lightsOut".into(), String::new());
    let sheet = crate::classic::setup::cheat_sheet(&h.app);
    assert_eq!(key_of(&sheet, "Develop").as_deref(), Some("⇧D"));
    assert_eq!(key_of(&sheet, "Lights Out"), None);
    run(&mut h, "app.setup", json!({"page": "done", "still": true}));
    h.settle(SETTLE);
    assert!(setup_buttons(&h).iter().any(|(w, _)| w == "button:setup.start"));
}

#[test]
fn connector_home_from_the_walk_comes_back_to_it() {
    let mut h = classic([1512.0, 982.0]);
    run(&mut h, "app.setup", json!({"page": "connector", "still": true}));
    h.settle(SETTLE);
    click(&mut h, "button:setup.connectorHome");
    wait_page(&mut h, Some(HOME));
    assert!(!setup_buttons(&h).iter().any(|(w, _)| w.starts_with("button:setup.dot")), "Connector Home is outside the walk");
    click(&mut h, "button:setup.done");
    wait_page(&mut h, Some(page::CONNECTOR));
    // opened from Help, its Done closes it
    run(&mut h, "app.connector", json!({"still": true}));
    h.settle(SETTLE);
    click(&mut h, "button:setup.done");
    h.settle(SETTLE);
    assert_eq!(page_now(&h), None);
}

