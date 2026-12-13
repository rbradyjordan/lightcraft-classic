//! LightCraft Classic: the filmstrip as Lightroom Classic's (`crate::classic::film`, `classic::strip`): square cells,
//! the stack's count box on its top photo only, the scroll lane under the cells, and the header row's filter
//! switches (flags, edited, colour labels, kind) setting the library filter.

use std::time::Duration;

use lightcraft_catalog::{Op, Stack, StackId};
use serde_json::json;

use crate::headless::Headless;

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn rect(h: &Headless, id: &str) -> Option<egui::Rect> {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r)
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(SETTLE);
}

/// 24 photos (more than the strip shows at 1512 pt), the 3rd and 4th stacked and open, in Classic Develop.
fn classic_film(name: &str) -> (Headless, Vec<lightcraft_catalog::PhotoId>) {
    let library = crate::tests_fixtures::SyntheticLibrary::with_photos(name, 24);
    let mut app = library.app();
    let vis = app.session.visible_cloned();
    let stack = Stack { id: StackId(1), photos: vec![vis[2], vis[3]], collapsed: false };
    app.session.catalog.apply(Op::AddStack { stack }).unwrap();
    let mut h = Headless::new(app, [1512.0, 982.0], 1.0);
    for (c, p) in [
        ("view.theme", json!({"theme": "classic"})),
        ("view.classicLayout", json!({"on": true})),
        ("view.detail", json!({"develop": true})),
        ("library.select", json!({"ids": [vis[0].0], "mode": "replace"})),
    ] {
        let r = h.request("engine.execute", json!({"command": c, "params": p}), T);
        assert_eq!(r["ok"], true, "{c}: {r}");
    }
    assert!(h.settle(SETTLE));
    let vis = h.app.session.visible_cloned();
    (h, vis)
}

#[test]
fn classic_filmstrip_cells_are_square_with_a_stack_box_on_the_top_photo_and_a_scroll_lane() {
    let (h, vis) = classic_film("classic-film-cells");
    let cell = rect(&h, &format!("film:{}", vis[0].0)).expect("the first cell is drawn");
    // Lightroom's cells are square, 88.9 pt at the strip's default height
    assert!((cell.width() - cell.height()).abs() < 0.5, "square cell: {cell:?}");
    assert!((cell.height() - 88.9).abs() < 1.0, "Lightroom's cell height: {cell:?}");
    let next = rect(&h, &format!("film:{}", vis[1].0)).expect("the second cell");
    assert!((next.left() - cell.right()).abs() < 0.5, "cells abut: {cell:?} {next:?}");
    // the open stack: the count box on its top photo, nothing on the other one
    assert!(rect(&h, &format!("film:stack:{}", vis[2].0)).is_some(), "the stack's top photo carries the count");
    assert!(rect(&h, &format!("film:stack:{}", vis[3].0)).is_none(), "the other member carries nothing");
    // 24 cells are wider than the strip: the lane shows its thumb under the cells, short and at the start
    let lane = rect(&h, "film:lane").expect("the scroll lane's thumb");
    let strip = rect(&h, "filmstrip").expect("the strip");
    assert!(lane.top() >= cell.bottom() - 0.5 && lane.height() < 8.0, "the thumb is in the lane under the cells: {lane:?} {cell:?}");
    assert!(lane.width() < strip.width() * 0.8 && (lane.left() - strip.left()).abs() < 1.0, "at the strip's start: {lane:?} {strip:?}");
}

#[test]
fn classic_filmstrip_header_switches_set_the_filter() {
    let (mut h, _) = classic_film("classic-film-filter");
    for id in ["strip:window1", "strip:grid", "strip:back", "stripSource", "strip:filters", "strip:lock", "strip:kind:video"] {
        assert!(rect(&h, id).is_some(), "{id} drawn");
    }
    // the filter group is right-anchored, Lightroom's lock 15.2 pt from the window's right edge
    let lock = rect(&h, "strip:lock").unwrap();
    assert!((1512.0 - lock.right() - 15.2).abs() < 0.6, "{lock:?}");
    click(&mut h, "strip:flag:pick");
    click(&mut h, "strip:flag:reject");
    let flags: Vec<String> = h.app.session.filter.flags.iter().map(|f| serde_json::to_value(f).unwrap().as_str().unwrap().to_owned()).collect();
    assert_eq!(flags, ["pick", "reject"], "flags add up, as Lightroom's");
    click(&mut h, "strip:flag:pick");
    assert_eq!(h.app.session.filter.flags.len(), 1, "a second click takes one away");
    click(&mut h, "strip:edited:true");
    assert_eq!(h.app.session.filter.edited, Some(true));
    click(&mut h, "strip:label:red");
    click(&mut h, "strip:label:blue");
    assert_eq!(h.app.session.filter.labels.len(), 2);
    click(&mut h, "strip:label:none");
    assert!(h.app.session.filter.unlabeled);
    click(&mut h, "strip:kind:virtual");
    assert_eq!(h.app.session.filter.virtual_copy, Some(true));
    click(&mut h, "strip:kind:virtual");
    assert_eq!(h.app.session.filter.virtual_copy, None);
}

#[test]
fn a_click_on_the_classic_scroll_lane_moves_the_strip() {
    let (mut h, vis) = classic_film("classic-film-lane");
    let before = rect(&h, &format!("film:{}", vis[0].0)).unwrap();
    let lane = rect(&h, "film:lane").unwrap();
    let strip = rect(&h, "filmstrip").unwrap();
    // a click near the lane's right end: the strip scrolls towards its end
    let at = egui::pos2(strip.right() - 4.0, lane.center().y);
    let r = h.request("ui.click", json!({"x": at.x, "y": at.y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let last = rect(&h, &format!("film:{}", vis[vis.len() - 1].0)).expect("the last cell is drawn after the jump");
    assert!(last.right() <= strip.right() + 1.0, "the strip is at its end: {last:?} {strip:?}");
    assert!(rect(&h, &format!("film:{}", vis[0].0)).is_none_or(|r| r.left() < before.left()), "the first cell moved left");
}
