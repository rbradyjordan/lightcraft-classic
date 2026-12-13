//! LightCraft Classic's preview policy (`classic_previews`): a paced background build waits while the app says the
//! user is busy and goes on when released, counts only the photos it renders, a view with missing originals stays
//! prepared across launches, and the Standard Preview Size is fixed.

use std::sync::atomic::Ordering;

use serde_json::json;

use super::preview_prep::{library, reopen, wait_finished};
use crate::prep::{Pace, set_pace};

/// The pace is process-wide: the tests that set it run one at a time, and leave it at Normal.
static PACE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct PaceBack;

impl Drop for PaceBack {
    fn drop(&mut self) {
        set_pace(Pace::Normal);
    }
}

fn policy(s: &mut crate::Session) {
    let v = s.execute("library.setPreviewSettings", &json!({"standardEdge": 1024, "quality": "high"})).unwrap();
    assert_eq!(v["active"], true, "{v}");
    assert_eq!(v["own"], true, "{v}");
}

#[test]
fn a_paced_build_waits_while_the_user_is_busy_and_goes_on_when_released() {
    let _one = PACE_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _back = PaceBack;
    let (mut s, root, ids) = library("classic-pace", 4);
    policy(&mut s);
    set_pace(Pace::Pause);
    let v = s.execute("library.buildPreviews", &json!({"background": true})).unwrap();
    assert_eq!(v["paced"], true, "{v}");
    let b = s.preview_build.clone().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(b.running(), "paused: still running");
    assert_eq!(b.rendered.load(Ordering::Relaxed), 0, "nothing rendered while paused");
    let j = b.json();
    assert_eq!(j["paused"], true, "{j}");
    assert_eq!(j["toRender"], ids.len(), "the photos were sorted out before the wait: {j}");
    set_pace(Pace::Light);
    assert!(wait_finished(&b), "released: it finishes");
    assert_eq!(b.done.load(Ordering::Relaxed), ids.len());
    assert_eq!(b.rendered.load(Ordering::Relaxed), ids.len());
    assert_eq!(b.failed.load(Ordering::Relaxed), 0);
    drop(s);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_paced_build_counts_only_the_photos_it_renders() {
    let _one = PACE_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _back = PaceBack;
    set_pace(Pace::Normal);
    let (mut s, root, ids) = library("classic-count", 5);
    policy(&mut s);
    // two photos built first
    let first = s.execute("library.buildPreviews", &json!({"ids": [ids[0].0, ids[1].0], "wait": true})).unwrap();
    assert_eq!(first["done"], 2, "{first}");
    let all = s.execute("library.buildPreviews", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "background": true, "wait": true})).unwrap();
    assert_eq!(all["toRender"], 3, "the two built are not counted: {all}");
    assert_eq!(all["rendered"], 3, "{all}");
    assert_eq!(all["skipped"], 2, "{all}");
    assert_eq!(all["done"], 5, "done still counts every photo, as upstream's: {all}");
    // nothing left: nothing to render, and the build makes no row
    let again = s.execute("library.buildPreviews", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "background": true})).unwrap();
    let b = s.preview_build.clone().unwrap();
    assert!(wait_finished(&b), "{again}");
    let j = b.json();
    assert_eq!(j["toRender"], 0, "{j}");
    assert_eq!(j["rendered"], 0, "{j}");
    assert!(!s.activity.list().iter().any(|t| t.kind == "previews"), "no row for a build with nothing to render");
    drop(s);
    let _ = std::fs::remove_dir_all(root);
}

/// With most originals of a library on a drive that isn't connected, the spot check on reopen looked at photos the
/// build leaves alone, found no previews and built the view again at every launch.
#[test]
fn a_view_with_missing_originals_stays_prepared_across_launches() {
    let _one = PACE_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _back = PaceBack;
    set_pace(Pace::Normal);
    let (mut s, root, ids) = library("classic-missing", 6);
    policy(&mut s);
    // the first photo's original goes (it is in every spread of the spot check)
    let gone = match &s.catalog.photo(ids[0]).unwrap().source {
        lightcraft_catalog::Source::File { path } => std::path::PathBuf::from(path),
        other => panic!("{other:?}"),
    };
    std::fs::remove_file(&gone).unwrap();
    let b = super::preview_prep::prepare_view(&mut s, &ids);
    assert_eq!(b.failed.load(Ordering::Relaxed), 0);
    assert!(!s.prep.prepared.is_empty(), "remembered as prepared");
    drop(s);

    let mut s = reopen(&root);
    let v = s.execute("library.previewSettings", &json!({})).unwrap();
    assert_eq!(v["own"], true, "the settings are kept in the library: {v}");
    assert_eq!(v["settings"]["standardEdge"], 1024, "{v}");
    assert_eq!(v["settings"]["quality"], "high", "{v}");
    for id in &ids[..3] {
        s.prep_tick(crate::prep::Mode::Library, Some(*id), false);
    }
    assert!(s.preview_build.is_none(), "a prepared view with a missing original starts no build");
    drop(s);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_standard_preview_size_is_the_settings_not_the_window() {
    let (mut s, root, _) = library("classic-edge", 1);
    s.loupe_edge = 3000;
    assert_eq!(crate::cmd::previews::standard_edge(&s), 3000, "without a policy: as big as the loupe");
    policy(&mut s);
    assert_eq!(crate::cmd::previews::standard_edge(&s), 1024, "a fixed size");
    s.execute("library.setPreviewSettings", &json!({"standardEdge": 0})).unwrap();
    s.loupe_edge = 2500;
    assert_eq!(crate::cmd::previews::standard_edge(&s), 2560, "Auto: Lightroom's next size up from the loupe");
    assert!(s.execute("library.setPreviewSettings", &json!({"standardEdge": 1234})).is_err());
    assert!(s.execute("library.setPreviewSettings", &json!({"quality": "best"})).is_err());
    assert!(s.execute("library.setPreviewSettings", &json!({"discardFullAfterDays": 3})).is_err());
    let v = s.execute("library.setPreviewSettings", &json!({"reset": true})).unwrap();
    assert_eq!(v["own"], false, "{v}");
    drop(s);
    let _ = std::fs::remove_dir_all(root);
}
