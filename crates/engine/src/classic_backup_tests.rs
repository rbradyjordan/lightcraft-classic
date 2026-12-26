//! LightCraft Classic's library backups: what is due when, what a backup holds, the test, rotation and restore.

use std::path::{Path, PathBuf};

use lightcraft_catalog::{Catalog, Op, Photo, Source};

use super::*;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-classic-backup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn catalog(n: u64) -> Catalog {
    let mut c = Catalog::new();
    for k in 0..n {
        let id = c.alloc_photo_id();
        let p = Photo::new(id, Source::File { path: format!("/photos/{k}.jpg") }, &format!("{k}.jpg"), "JPEG", 60, 40, "2026-12-13");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    c
}

/// A library folder with settings files and a profile, as `prepare` would find it.
fn library(root: &Path) -> PathBuf {
    let lib = root.join("My Library");
    std::fs::create_dir_all(lib.join("Profiles/Camera")).unwrap();
    std::fs::write(lib.join("presets.json"), br#"{"user":[]}"#).unwrap();
    std::fs::write(lib.join("view.json"), b"{}").unwrap();
    std::fs::write(lib.join("Profiles/Camera/Canon EOS R5 Adobe Standard.dcp"), vec![7u8; 4000]).unwrap();
    lib
}

fn job(lib: &Path, folder: &Path, photos: u64, minute: u32, keep: u32) -> Job {
    Job {
        library: lib.to_path_buf(),
        catalog: catalog(photos),
        seq: 40 + photos,
        photos,
        folder: folder.to_path_buf(),
        keep,
        verify: true,
        estimate: 1000,
        when: jiff::civil::date(2026, 12, 13).at(14, minute as i8, 0, 0).to_zoned_datetime(jiff::tz::TimeZone::system()).unwrap(),
    }
}

fn delete(p: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(p)
}

const DAY: i64 = 86_400;

#[test]
fn a_daily_background_backup_is_due_after_a_day_and_waits_after_a_failure() {
    let mut s = Settings::default();
    assert_eq!((s.interval, s.mode, s.keep, s.verify), (Interval::Daily, Mode::Background, 10, true), "the defaults");
    let now = 1_800_000_000;
    assert!(s.due_in_background(now), "never backed up");
    s.last = Some(Last { at: now - DAY + 60, ..Default::default() });
    assert!(!s.due_in_background(now));
    assert!(s.due_in_background(now + 60));
    s.last_error = Some(Failure { at: now + 30, message: "disk full".into() });
    assert!(!s.due_in_background(now + 60), "a failure waits before the next try");
    assert!(s.due_in_background(now + 30 + RETRY_AFTER));
    s.skipped_until = Some(now + 10 * DAY);
    assert!(!s.due_in_background(now + 5 * DAY), "skipped until tomorrow");
    s.skipped_until = None;
    s.mode = Mode::AskOnQuit;
    assert!(!s.due_in_background(now + 5 * DAY), "asked at quit, never in the background");
    s.mode = Mode::Background;
    for i in [Interval::Never, Interval::EveryQuit, Interval::NextQuit] {
        s.interval = i;
        assert!(!s.due_in_background(now + 400 * DAY), "{i:?}");
    }
    s.interval = Interval::Weekly;
    s.last_error = None;
    assert!(!s.due_in_background(now + 3 * DAY) && s.due_in_background(now + 7 * DAY));
}

#[test]
fn quitting_asks_only_when_set_to_and_catches_up_a_long_overdue_background_backup() {
    let now = 1_800_000_000;
    let mut s = Settings { last: Some(Last { at: now - DAY / 2, ..Default::default() }), ..Default::default() };
    assert_eq!(s.at_quit(now, false), AtQuit::Nothing, "background, not due");
    s.last = Some(Last { at: now - DAY - 5, ..Default::default() });
    assert_eq!(s.at_quit(now, false), AtQuit::Nothing, "due, but not twice over: the next idle minute does it");
    s.last = Some(Last { at: now - 2 * DAY - 5, ..Default::default() });
    assert_eq!(s.at_quit(now, false), AtQuit::Quick, "two days without one");
    assert_eq!(s.at_quit(now, true), AtQuit::Nothing, "one ran this session");
    s.mode = Mode::AskOnQuit;
    assert_eq!(s.at_quit(now, true), AtQuit::Ask, "Lightroom's way: due, so the sheet");
    s.last = Some(Last { at: now - 60, ..Default::default() });
    assert_eq!(s.at_quit(now, false), AtQuit::Nothing);
    s.interval = Interval::EveryQuit;
    assert_eq!(s.at_quit(now, true), AtQuit::Ask);
    s.skipped_until = Some(now + 100);
    assert_eq!(s.at_quit(now, true), AtQuit::Nothing, "skipped");
    s.skipped_until = None;
    s.interval = Interval::Never;
    assert_eq!(s.at_quit(now, false), AtQuit::Nothing);
    // "When LightCraft Classic next quits" goes back to what it was once that backup is made
    s.interval = Interval::NextQuit;
    s.after_next = Some(Interval::Weekly);
    s.after_success(Last { at: now, ..Default::default() });
    assert_eq!((s.interval, s.after_next), (Interval::Weekly, None));
}

#[test]
fn settings_are_kept_in_the_library_and_survive_a_bad_file() {
    let root = scratch("settings");
    let lib = library(&root);
    assert_eq!(load(&lib), Settings::default(), "no file: the defaults");
    let s = Settings { interval: Interval::Weekly, keep: 3, folder: Some("/Volumes/Backup/LcC".into()), ..Default::default() };
    save(&lib, &s).unwrap();
    assert_eq!(load(&lib), s);
    assert_eq!(s.folder_for(&lib), PathBuf::from("/Volumes/Backup/LcC"));
    assert_eq!(Settings::default().folder_for(&lib), lib.join("Backups"));
    std::fs::write(settings_path(&lib), b"{not json").unwrap();
    assert_eq!(load(&lib), Settings::default());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_backup_is_a_tested_zip_of_the_catalog_settings_and_profiles() {
    let root = scratch("zip");
    let lib = library(&root);
    let folder = lib.join(DEFAULT_FOLDER);
    let o = run(job(&lib, &folder, 7, 2, 10), &Control::default(), &delete).unwrap();
    assert_eq!(o.zip, folder.join("2026-12-13 1402").join("My Library.zip"));
    assert!(o.verified && o.photos == 7 && o.seq == 47 && o.bytes > 0, "{o:?}");
    assert!(o.same_disk, "inside the library's own folder");
    assert!(o.removed.is_empty());
    // the zip holds the catalog, the settings files there were, the profile and what it is; nothing half-written is left
    let mut a = open_zip(&o.zip).unwrap();
    let mut names: Vec<String> = a.names().map(|n| n.to_string()).collect();
    names.sort();
    assert_eq!(names, ["Profiles/Camera/Canon EOS R5 Adobe Standard.dcp", "backup.json", "catalog.snap", "presets.json", "view.json"]);
    assert_eq!(a.read("Profiles/Camera/Canon EOS R5 Adobe Standard.dcp", 1 << 20).unwrap().unwrap(), vec![7u8; 4000]);
    let dir_files: Vec<String> = std::fs::read_dir(o.zip.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(dir_files.len(), 2, "the zip and backup.json beside it: {dir_files:?}");
    // the catalog in it opens through the journal like a library's
    let v = verify_zip(&o.zip).unwrap();
    assert_eq!((v.photos, v.seq, v.meta.format.as_str(), v.meta.library.as_str()), (7, 47, FORMAT, lib.to_str().unwrap()));
    // and it is listed
    let l = list(&folder, &lib);
    assert_eq!(l.len(), 1);
    assert_eq!((l[0].photos, l[0].created_local.as_str()), (7, "2026-12-13 14:02:00"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_damaged_backup_fails_its_test() {
    let root = scratch("damaged");
    let lib = library(&root);
    let folder = root.join("elsewhere");
    let o = run(job(&lib, &folder, 50, 5, 10), &Control::default(), &delete).unwrap();
    let mut bytes = std::fs::read(&o.zip).unwrap();
    // flip bytes in the compressed catalog (the first entry, just past its local header)
    assert!(bytes.len() > 400);
    for b in &mut bytes[120..184] {
        *b ^= 0x5a;
    }
    std::fs::write(&o.zip, &bytes).unwrap();
    assert!(verify_zip(&o.zip).is_err(), "a damaged zip doesn't pass");
    std::fs::write(&o.zip, b"PK not really").unwrap();
    assert!(verify_zip(&o.zip).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rotation_keeps_the_newest_of_this_library_and_leaves_everything_else_alone() {
    let root = scratch("rotate");
    let lib = library(&root);
    let other = root.join("Other Library");
    std::fs::create_dir_all(&other).unwrap();
    let folder = root.join("Shared Backups");
    // someone else's things in the folder
    std::fs::create_dir_all(folder.join("2026-01-01 0000")).unwrap();
    std::fs::create_dir_all(folder.join("Holiday photos")).unwrap();
    run(job(&other, &folder, 2, 0, 2), &Control::default(), &delete).unwrap();
    for minute in 1..=4 {
        run(job(&lib, &folder, minute as u64, minute, 2), &Control::default(), &delete).unwrap();
    }
    let mine: Vec<String> = list(&folder, &lib).iter().map(|e| e.dir.file_name().unwrap().to_string_lossy().to_string()).collect();
    assert_eq!(mine, ["2026-12-13 1404", "2026-12-13 1403"], "the two newest");
    assert_eq!(list(&folder, &other).len(), 1, "another library's backup stays");
    assert!(folder.join("2026-01-01 0000").is_dir() && folder.join("Holiday photos").is_dir(), "folders this didn't write stay");
    // keep 0 keeps all; a removal that fails is skipped, not fatal
    assert!(rotate(&folder, &lib, 0, &delete).is_empty());
    assert!(rotate(&folder, &lib, 1, &|_| Err(std::io::Error::other("busy"))).is_empty());
    assert_eq!(list(&folder, &lib).len(), 2);
    let gone = rotate(&folder, &lib, 1, &delete);
    assert_eq!(gone, [folder.join("2026-12-13 1403")]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stopped_backup_leaves_nothing() {
    let root = scratch("cancel");
    let lib = library(&root);
    let folder = lib.join(DEFAULT_FOLDER);
    let ctl = Control::default();
    ctl.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(run(job(&lib, &folder, 5, 9, 10), &ctl, &delete).unwrap_err(), "cancelled");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "no dated folder, no partial zip");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_backup_restores_into_a_new_library_folder() {
    let root = scratch("restore");
    let lib = library(&root);
    let o = run(job(&lib, &lib.join(DEFAULT_FOLDER), 4, 7, 10), &Control::default(), &delete).unwrap();
    let into = root.join("My Library (restored)");
    let v = restore(&o.zip, &into).unwrap();
    assert_eq!((v.photos, v.seq), (4, 44));
    assert!(into.join("presets.json").is_file() && into.join("Profiles/Camera/Canon EOS R5 Adobe Standard.dcp").is_file());
    assert!(!into.join(MARKER).exists(), "the marker is the backup's, not the library's");
    let (_, c, _) = lightcraft_catalog::Journal::open(Box::new(lightcraft_catalog::FsStore::open(&into).unwrap())).unwrap();
    assert_eq!(c.photos().count(), 4);
    assert!(restore(&o.zip, &into).is_err(), "never over a folder that is there");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dated_folder_names() {
    for ok in ["2026-12-13 1402", "2026-12-13 1402 (2)", "1999-01-01 0000 (12)"] {
        assert!(is_dated_name(ok), "{ok}");
    }
    for no in ["2026-12-13", "2026-12-13 14:02", "2026-12-13 1402 copy", "2026-12-13 1402 ()", "Backups", "2026-12-13 1402 (é)", "2026-12-13 14é"] {
        assert!(!is_dated_name(no), "{no}");
    }
}

/// A folder freed by rotation is taken again by the next backup made in the same minute ("… 1402" after "… 1402 (3)"):
/// that one is still the newest, and is kept.
#[test]
fn the_backup_just_made_is_never_the_one_rotation_removes() {
    let root = scratch("reuse");
    let lib = library(&root);
    let folder = lib.join(DEFAULT_FOLDER);
    let mut made = Vec::new();
    for _ in 0..4 {
        let o = run(job(&lib, &folder, 3, 2, 2), &Control::default(), &delete).unwrap();
        assert!(o.zip.exists(), "the backup just made is there: {}", o.zip.display());
        made.push(o.zip);
    }
    let l = list(&folder, &lib);
    let names: Vec<String> = l.iter().map(|e| e.dir.file_name().unwrap().to_string_lossy().to_string()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(l[0].zip, *made.last().unwrap(), "the newest listed first: {names:?}");
    assert_eq!(l[1].zip, made[2], "then the one before: {names:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A backup cut off between writing its zip and its backup.json (a crash or force quit during the test) is never
/// listed or rotated; the next backup takes it away, but only this library's and only folders this code wrote.
#[test]
fn an_unfinished_backup_is_swept_by_the_next_and_nothing_else_is() {
    let root = scratch("unfinished");
    let lib = library(&root);
    let other = root.join("Other Library");
    std::fs::create_dir_all(&other).unwrap();
    let folder = root.join("Backups");
    // the folder as a backup cut off before its backup.json leaves it, with or without the unfinished marker
    let unfinish = |o: &Outcome, marked: Option<&Path>| {
        let dir = o.zip.parent().unwrap().to_path_buf();
        std::fs::remove_file(dir.join(MARKER)).unwrap();
        if let Some(l) = marked {
            std::fs::write(dir.join(PARTIAL_MARKER), json!({"format": FORMAT, "library": l.to_string_lossy()}).to_string()).unwrap();
        }
        dir
    };
    // marked as this library's unfinished backup, as `run` leaves it until backup.json is written
    let a = run(job(&lib, &folder, 3, 1, 10), &Control::default(), &delete).unwrap();
    let marked = unfinish(&a, Some(&lib));
    // one an earlier build left with no marker at all: the zip's own backup.json says whose it is
    let b = run(job(&lib, &folder, 3, 2, 10), &Control::default(), &delete).unwrap();
    let legacy = unfinish(&b, None);
    // another library's unfinished backup, and a dated folder holding something this code never writes
    let c = run(job(&other, &folder, 2, 3, 10), &Control::default(), &delete).unwrap();
    let foreign = unfinish(&c, Some(&other));
    let d = run(job(&lib, &folder, 3, 4, 10), &Control::default(), &delete).unwrap();
    let extra = unfinish(&d, Some(&lib));
    std::fs::write(extra.join("notes.txt"), b"mine").unwrap();
    std::fs::create_dir_all(folder.join("2026-01-01 0000")).unwrap();
    assert_eq!(list(&folder, &lib).len(), 0, "none of them is listed");

    // a recent one is left (another process may still be testing it)
    let ten_min = std::time::Duration::from_secs(600);
    assert!(sweep_unfinished(&folder, &lib, ten_min, &delete).is_empty());
    let mut gone = sweep_unfinished(&folder, &lib, std::time::Duration::ZERO, &delete);
    gone.sort();
    assert_eq!(gone, [marked.clone(), legacy.clone()]);
    assert!(foreign.is_dir() && extra.join("notes.txt").is_file() && folder.join("2026-01-01 0000").is_dir(), "nothing else is touched");

    // `run` sweeps one left alone long enough before making its own, and the finished one has no marker left
    let e = run(job(&lib, &folder, 3, 5, 10), &Control::default(), &delete).unwrap();
    let stale = unfinish(&e, Some(&lib));
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(UNFINISHED_AFTER + 60);
    for f in std::fs::read_dir(&stale).unwrap().flatten() {
        std::fs::File::options().write(true).open(f.path()).unwrap().set_modified(old).unwrap();
    }
    let f = run(job(&lib, &folder, 3, 6, 10), &Control::default(), &delete).unwrap();
    assert!(!stale.exists(), "swept by the next backup");
    assert!(!f.zip.parent().unwrap().join(PARTIAL_MARKER).exists());
    assert_eq!(list(&folder, &lib).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}
