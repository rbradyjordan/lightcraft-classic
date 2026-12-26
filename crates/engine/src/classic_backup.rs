//! LightCraft Classic: library backups as Lightroom Classic makes them ("Back up catalog: Once a day"), but quiet.
//!
//! Lightroom asks at quit with a sheet. Here the default is a background backup once a day, made when the window has been
//! left alone for a minute; the identity plate says "Backing up library…" and then "Library backed up · 14:02" for a
//! few seconds, and nothing else is shown unless it fails. The sheet at quit is still there for those who want it
//! (`mode: askOnQuit`, or "Every time / When LightCraft Classic next quits").
//!
//! What a backup is: `<folder>/<YYYY-MM-DD HHMM>/<Library name>.zip` holding the catalog as one fresh `catalog.snap`
//! (serialised from a copy of the catalog in memory, so a backup holds every change, also those not yet compacted into
//! the library's own snapshot), the library's settings files (`presets.json`, `prefs.json`, `view.json`,
//! `locations.json`), its imported camera and LUT profiles (`Profiles/…`) and `backup.json` (what this is, when, which
//! library, how many photos). The same `backup.json` is written beside the zip so the backups can be listed without
//! opening them. The zip is written as `.zip.partial` and renamed when it is complete; with Test integrity on (the
//! default) it is then opened again, its catalog read back through the journal and its photo count and sequence number
//! compared with what was written. Thumbnails, smart previews and the photos themselves are not in it (Lightroom's
//! backups leave its previews out too).
//!
//! Rotation: after a backup that passed the test, the oldest of this library's backups in that folder beyond `keep`
//! (10) go to the Trash (deleted where the folder is on another disk than the Trash). Only folders this code wrote are
//! looked at (a dated name and a `backup.json` naming this library), and the newest backup that passed is never
//! removed. A backup that failed or did not pass removes nothing.
//!
//! Until its `backup.json` is written a backup's folder holds `backup.partial.json` naming the library; one left that
//! way by a crash or a force quit is taken away (as rotation does) by the next backup into that folder.
//!
//! The settings are kept per library in `<library>/classic-backup.json` (Lightroom keeps them in the catalog). The
//! backup job runs on a thread of its own; one at a time.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cmd::{CommandSpec, always, bad, cmd, str_param};
use crate::{Result, Session};

/// The settings file in the library's folder.
pub const SETTINGS_FILE: &str = "classic-backup.json";
/// What a backup says it is (inside the zip and beside it).
pub const MARKER: &str = "backup.json";
/// Beside the zip while a backup is still being written or tested: names the library, so a folder left by a crash or a
/// force quit can be told apart as this code's own and swept by the next backup ([`sweep_unfinished`]).
const PARTIAL_MARKER: &str = "backup.partial.json";
/// An unfinished backup folder is swept only once it has been left alone this long (seconds), so a backup another
/// process is still testing is never taken away.
const UNFINISHED_AFTER: u64 = 6 * 3600;
pub const FORMAT: &str = "lightcraft-classic-backup";
/// The default backup folder's name inside the library's folder (Lightroom's).
pub const DEFAULT_FOLDER: &str = "Backups";
/// Backups kept by default.
pub const DEFAULT_KEEP: u32 = 10;
/// The library's own files a backup carries beside the catalog.
const LIBRARY_FILES: [&str; 4] = ["presets.json", "prefs.json", "view.json", "locations.json"];
/// The most bytes the test reads back of a catalog.
const MAX_CATALOG: u64 = 16 << 30;
/// After a failed background backup, the next try waits this long (seconds).
pub const RETRY_AFTER: i64 = 30 * 60;

/// How often (Lightroom's "Back up catalog" menu).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Interval {
    Never,
    Monthly,
    Weekly,
    #[default]
    Daily,
    EveryQuit,
    NextQuit,
}

impl Interval {
    /// Every choice with its words, in Lightroom's order.
    pub const ALL: [(Interval, &'static str); 6] = [
        (Interval::Never, "Never"),
        (Interval::Monthly, "Once a month"),
        (Interval::Weekly, "Once a week"),
        (Interval::Daily, "Once a day"),
        (Interval::EveryQuit, "Every time LightCraft Classic quits"),
        (Interval::NextQuit, "When LightCraft Classic next quits"),
    ];

    /// Seconds between backups for the timed choices.
    pub fn period(self) -> Option<i64> {
        match self {
            Interval::Monthly => Some(30 * 86_400),
            Interval::Weekly => Some(7 * 86_400),
            Interval::Daily => Some(86_400),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Interval::Never => "never",
            Interval::Monthly => "monthly",
            Interval::Weekly => "weekly",
            Interval::Daily => "daily",
            Interval::EveryQuit => "everyQuit",
            Interval::NextQuit => "nextQuit",
        }
    }

    pub fn parse(s: &str) -> Option<Interval> {
        Interval::ALL.iter().map(|(i, _)| *i).find(|i| i.id() == s)
    }
}

/// When a due backup is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// In the background once the window is left alone (the default).
    #[default]
    Background,
    /// Lightroom's way: a sheet when quitting.
    AskOnQuit,
}

/// The backup that last finished.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Last {
    /// Unix seconds.
    pub at: i64,
    /// The zip.
    pub path: String,
    pub photos: u64,
    pub seq: u64,
    pub bytes: u64,
    /// It passed the test (opened again, same photos and sequence).
    pub verified: bool,
    pub ms: u64,
}

/// A backup that failed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Failure {
    pub at: i64,
    pub message: String,
}

/// One library's backup settings (`<library>/classic-backup.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub interval: Interval,
    pub mode: Mode,
    /// The backup folder (`None`: `<library>/Backups`).
    pub folder: Option<String>,
    /// Backups kept (0: all).
    pub keep: u32,
    /// Test integrity after backing up.
    pub verify: bool,
    /// Optimize (compact) the library after backing up.
    pub optimize: bool,
    pub last: Option<Last>,
    pub last_error: Option<Failure>,
    /// "Skip until tomorrow": no backup is due before this (unix seconds).
    pub skipped_until: Option<i64>,
    /// What "When LightCraft Classic next quits" goes back to once that backup is made.
    pub after_next: Option<Interval>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            interval: Interval::Daily,
            mode: Mode::Background,
            folder: None,
            keep: DEFAULT_KEEP,
            verify: true,
            optimize: false,
            last: None,
            last_error: None,
            skipped_until: None,
            after_next: None,
        }
    }
}

/// What quitting does about a backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtQuit {
    /// Nothing: quit.
    Nothing,
    /// Lightroom's sheet (interval, folder, test, optimize; Skip / Back Up).
    Ask,
    /// A one-line progress with Skip: a background backup is long overdue and none could run this session.
    Quick,
}

impl Settings {
    /// The folder backups go to for the library at `library`.
    pub fn folder_for(&self, library: &Path) -> PathBuf {
        match self.folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
            Some(f) => PathBuf::from(f),
            None => library.join(DEFAULT_FOLDER),
        }
    }

    fn skipped(&self, now: i64) -> bool {
        self.skipped_until.is_some_and(|t| now < t)
    }

    /// Whether a background backup is due at `now` (unix seconds).
    pub fn due_in_background(&self, now: i64) -> bool {
        let Some(period) = self.interval.period() else { return false };
        if self.mode != Mode::Background || self.skipped(now) {
            return false;
        }
        // a failure waits a while before the next try
        if self.last_error.as_ref().is_some_and(|e| now - e.at < RETRY_AFTER) {
            return false;
        }
        self.last.as_ref().is_none_or(|l| now - l.at >= period)
    }

    /// What quitting at `now` does; `ran` is whether a backup was made in this session.
    pub fn at_quit(&self, now: i64, ran: bool) -> AtQuit {
        if self.skipped(now) {
            return AtQuit::Nothing;
        }
        match (self.interval, self.mode) {
            (Interval::Never, _) => AtQuit::Nothing,
            (Interval::EveryQuit | Interval::NextQuit, _) => AtQuit::Ask,
            (i, Mode::AskOnQuit) => {
                let period = i.period().unwrap_or(i64::MAX);
                if self.last.as_ref().is_none_or(|l| now - l.at >= period) { AtQuit::Ask } else { AtQuit::Nothing }
            }
            (i, Mode::Background) => {
                let period = i.period().unwrap_or(i64::MAX);
                // the window was never left alone long enough: catch up at quit, but only when well overdue
                let overdue = self.last.as_ref().is_none_or(|l| now - l.at >= period.saturating_mul(2));
                if !ran && overdue { AtQuit::Quick } else { AtQuit::Nothing }
            }
        }
    }

    /// The settings after a backup that finished at `at`.
    fn after_success(&mut self, last: Last) {
        self.last = Some(last);
        self.last_error = None;
        self.skipped_until = None;
        if self.interval == Interval::NextQuit {
            self.interval = self.after_next.take().unwrap_or(Interval::Daily);
        }
    }

    pub fn to_json(&self, library: &Path) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        let folder = self.folder_for(library);
        v["folderPath"] = json!(folder.to_string_lossy());
        v["defaultFolder"] = json!(library.join(DEFAULT_FOLDER).to_string_lossy());
        v["sameDisk"] = json!(same_disk(&folder, library));
        v["intervals"] = json!(Interval::ALL.iter().map(|(i, l)| json!({"id": i.id(), "label": l})).collect::<Vec<_>>());
        v
    }
}

/// `<library>/classic-backup.json`.
pub fn settings_path(library: &Path) -> PathBuf {
    library.join(SETTINGS_FILE)
}

/// The library's backup settings (the defaults when there is no file or it can't be read).
pub fn load(library: &Path) -> Settings {
    std::fs::read(settings_path(library)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Write the library's backup settings (whole file, replaced in one step).
pub fn save(library: &Path, s: &Settings) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    write_replacing(&settings_path(library), &bytes)
}

fn write_replacing(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Whether `a` and `b` (or the nearest folder above each that exists) are on the same disk.
pub fn same_disk(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dev = |p: &Path| p.ancestors().find_map(|q| std::fs::metadata(q).ok()).map(|m| m.dev());
        matches!((dev(a), dev(b)), (Some(x), Some(y)) if x == y)
    }
    #[cfg(not(unix))]
    {
        let root = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
        root(a) == root(b)
    }
}

pub fn now_secs() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Unix seconds `secs` as local time in the strftime pattern `fmt` ("%H:%M").
pub fn local_time(secs: i64, fmt: &str) -> String {
    jiff::Timestamp::from_second(secs).map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime(fmt).to_string()).unwrap_or_default()
}

/// Whether unix seconds `secs` fall on today's local date.
pub fn is_today(secs: i64) -> bool {
    local_time(secs, "%Y-%m-%d") == local_time(now_secs(), "%Y-%m-%d")
}

/// The library's name as a file name (its folder's name, with path separators taken out).
fn zip_name(library: &Path) -> String {
    let name = library.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Library".into());
    let clean: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':') { '-' } else { c }).collect();
    format!("{}.zip", clean.trim().trim_start_matches('.'))
}

/// What a backup says about itself (`backup.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Meta {
    pub format: String,
    pub version: u32,
    /// The library's folder when it was backed up.
    pub library: String,
    /// Unix seconds.
    pub created: i64,
    /// Local time, as the folder is named.
    pub created_local: String,
    pub photos: u64,
    pub seq: u64,
    pub app: String,
    /// What the zip holds besides the catalog.
    pub files: Vec<String>,
}

/// A backup to make: a copy of the catalog taken on the calling thread, and where it goes.
pub struct Job {
    pub library: PathBuf,
    pub catalog: lightcraft_catalog::Catalog,
    pub seq: u64,
    pub photos: u64,
    pub folder: PathBuf,
    pub keep: u32,
    pub verify: bool,
    /// About how many bytes the catalog takes (its files on disk), for progress.
    pub estimate: u64,
    pub when: jiff::ZonedDateTime,
}

/// What a finished backup did.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub zip: PathBuf,
    pub bytes: u64,
    pub photos: u64,
    pub seq: u64,
    pub verified: bool,
    /// Older backups moved to the Trash (or deleted).
    pub removed: Vec<PathBuf>,
    /// The backup is on the same disk as the library.
    pub same_disk: bool,
    pub ms: u64,
}

/// Progress and the stop flag of a running backup.
#[derive(Default)]
pub struct Control {
    pub cancel: AtomicBool,
    /// Per mille.
    pub done: AtomicU64,
    task: Mutex<Option<crate::activity::TaskHandle>>,
}

impl Control {
    fn step(&self, permille: u64) {
        self.done.store(permille.min(1000), Ordering::Relaxed);
        if let Some(t) = self.task.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            t.progress(permille.min(1000), 1000);
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.task.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|t| t.is_cancelled())
    }
}

/// A copy of the open library's catalog to back up into `folder` (else the settings' folder). Runs on the calling
/// thread: queued changes are written first, and nothing is taken while a slider is held (the catalog then holds a
/// value not yet committed).
pub fn prepare(s: &mut Session, settings: &Settings, folder: Option<PathBuf>) -> std::result::Result<Job, String> {
    let lib = s.library.as_ref().ok_or("no library is open")?;
    if !lib.on_disk {
        return Err("this library isn't a folder on disk".into());
    }
    if s.interaction.is_some() {
        return Err("an edit is in progress".into());
    }
    let library = lib.dir.clone();
    let _ = s.persist();
    let lib = s.library.as_ref().ok_or("no library is open")?;
    let seq = lib.journal().seq();
    let estimate = [lightcraft_catalog::journal::SNAPSHOT, lightcraft_catalog::journal::LOG]
        .iter()
        .filter_map(|n| std::fs::metadata(library.join(n)).ok())
        .map(|m| m.len())
        .sum::<u64>()
        .max(1);
    let catalog = s.catalog.clone();
    let photos = catalog.photos().count() as u64;
    let folder = folder.unwrap_or_else(|| settings.folder_for(&library));
    Ok(Job { library, catalog, seq, photos, folder, keep: settings.keep, verify: settings.verify, estimate, when: jiff::ZonedDateTime::now() })
}

/// Counts what goes through it, and stops when asked.
struct Counting<'a> {
    inner: &'a mut dyn Write,
    n: u64,
    ctl: &'a Control,
    estimate: u64,
}

impl Write for Counting<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.ctl.cancelled() {
            return Err(std::io::Error::other("cancelled"));
        }
        let k = self.inner.write(buf)?;
        self.n += k as u64;
        // the catalog is the first 80%
        self.ctl.step((self.n.saturating_mul(800) / self.estimate).min(790));
        Ok(k)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// The dated folder for a backup made at `when` in `folder`: "2026-12-13 1402", or "2026-12-13 1402 (2)" when that is
/// taken.
fn dated_folder(folder: &Path, when: &jiff::ZonedDateTime) -> PathBuf {
    let base = when.strftime("%Y-%m-%d %H%M").to_string();
    let mut dir = folder.join(&base);
    let mut k = 2;
    while dir.exists() {
        dir = folder.join(format!("{base} ({k})"));
        k += 1;
    }
    dir
}

/// Whether `name` is a dated backup folder's name ("2026-12-13 1402", maybe with " (2)").
pub fn is_dated_name(name: &str) -> bool {
    let b = name.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    let head = b.len() >= 15 && digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10) && b[10] == b' ' && digits(11..15);
    if !head {
        return false;
    }
    // (byte 15 follows four ASCII digits: a character boundary)
    let tail = &b[15..];
    tail.is_empty() || (tail.starts_with(b" (") && tail.ends_with(b")") && tail.len() > 3 && tail[2..tail.len() - 1].iter().all(u8::is_ascii_digit))
}

/// Every file under `dir` (no links), as paths relative to it with `/`.
fn files_under(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(p);
            } else if t.is_file()
                && let Ok(rel) = p.strip_prefix(dir)
            {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        }
    }
    out.sort();
    out
}

/// Make the backup `job` describes: write, test, rotate. Runs on a worker thread.
pub fn run(job: Job, ctl: &Control, remove: &dyn Fn(&Path) -> std::io::Result<()>) -> std::result::Result<Outcome, String> {
    let t0 = std::time::Instant::now();
    std::fs::create_dir_all(&job.folder).map_err(|e| format!("can't make the backup folder {}: {e}", job.folder.display()))?;
    let dir = dated_folder(&job.folder, &job.when);
    std::fs::create_dir(&dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let made = (|| -> std::result::Result<(PathBuf, u64, Meta, Vec<u8>), String> {
        // the folder is marked as this library's unfinished backup until its backup.json is written
        let partial_marker = json!({"format": FORMAT, "library": job.library.to_string_lossy()});
        std::fs::write(dir.join(PARTIAL_MARKER), partial_marker.to_string()).map_err(|e| format!("{}: {e}", dir.display()))?;
        let zip = dir.join(zip_name(&job.library));
        let partial = zip.with_extension("zip.partial");
        let file = std::fs::File::create(&partial).map_err(|e| format!("{}: {e}", partial.display()))?;
        let mut w = craft_zip::Writer::to_writer(std::io::BufWriter::with_capacity(1 << 20, file));
        let (seq, estimate) = (job.seq, job.estimate);
        w.add_with(lightcraft_catalog::journal::SNAPSHOT, craft_zip::Compression::Deflated, |out| {
            let mut c = Counting { inner: out, n: 0, ctl, estimate };
            lightcraft_catalog::journal::write_snapshot_to(&mut c, seq, job.catalog)
        })
        .map_err(|e| e.to_string())?;
        if ctl.cancelled() {
            return Err("cancelled".into());
        }
        let mut files = Vec::new();
        for name in LIBRARY_FILES {
            if let Ok(bytes) = std::fs::read(job.library.join(name)) {
                w.add(name, &bytes, craft_zip::Compression::Deflated).map_err(|e| e.to_string())?;
                files.push(name.to_string());
            }
        }
        for (rel, path) in files_under(&job.library.join("Profiles")) {
            if ctl.cancelled() {
                return Err("cancelled".into());
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let name = format!("Profiles/{rel}");
            w.add(&name, &bytes, craft_zip::Compression::Deflated).map_err(|e| e.to_string())?;
            files.push(name);
        }
        // the pixels of generative spots: the catalog holds only their names, so a restore without
        // them would lose every fill (already compressed: stored as they are)
        let generated = lightcraft_pipeline::genfill::BLOB_DIR;
        for (rel, path) in files_under(&job.library.join(generated)) {
            if ctl.cancelled() {
                return Err("cancelled".into());
            }
            if !rel.ends_with(&format!(".{}", lightcraft_pipeline::genfill::BLOB_EXT)) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let name = format!("{generated}/{rel}");
            w.add(&name, &bytes, craft_zip::Compression::Stored).map_err(|e| e.to_string())?;
            files.push(name);
        }
        ctl.step(820);
        let meta = Meta {
            format: FORMAT.into(),
            version: 1,
            library: job.library.to_string_lossy().to_string(),
            created: job.when.timestamp().as_second(),
            created_local: job.when.strftime("%Y-%m-%d %H:%M:%S").to_string(),
            photos: job.photos,
            seq: job.seq,
            app: format!("LightCraft Classic {}", env!("CARGO_PKG_VERSION")),
            files,
        };
        let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
        w.add(MARKER, &meta_bytes, craft_zip::Compression::Deflated).map_err(|e| e.to_string())?;
        let buf = w.finish_into().map_err(|e| e.to_string())?;
        let file = buf.into_inner().map_err(|e| format!("{}: {}", partial.display(), e.error()))?;
        file.sync_all().map_err(|e| format!("{}: {e}", partial.display()))?;
        drop(file);
        std::fs::rename(&partial, &zip).map_err(|e| format!("{}: {e}", zip.display()))?;
        let bytes = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
        Ok((zip, bytes, meta, meta_bytes))
    })();
    let (zip, bytes, meta, meta_bytes) = match made {
        Ok(v) => v,
        Err(e) => {
            // nothing half-made is left behind
            let _ = std::fs::remove_dir_all(&dir);
            return Err(if ctl.cancelled() { "cancelled".into() } else { e });
        }
    };
    ctl.step(850);
    // a backup stopped, or one that fails its test, is not left behind looking like a backup
    let drop_it = |e: String| -> std::result::Result<Outcome, String> {
        let _ = std::fs::remove_dir_all(&dir);
        Err(if ctl.cancelled() { "cancelled".into() } else { e })
    };
    if ctl.cancelled() {
        return drop_it("cancelled".into());
    }
    let verified = if job.verify {
        // (the read back is not stopped part way: it is checked for a stop after)
        match verify_zip(&zip) {
            Ok(v) if v.photos == meta.photos && v.seq == meta.seq => true,
            Ok(v) => return drop_it(format!("the backup didn't pass its test: {} photos at {} in it, {} at {} written", v.photos, v.seq, meta.photos, meta.seq)),
            Err(e) => return drop_it(format!("the backup didn't pass its test: {e}")),
        }
    } else {
        false
    };
    if ctl.cancelled() {
        return drop_it("cancelled".into());
    }
    // the folder's own backup.json marks it a finished backup: written only now it is known good
    if let Err(e) = std::fs::write(dir.join(MARKER), &meta_bytes) {
        return drop_it(format!("{}: {e}", dir.display()));
    }
    // (a folder with backup.json is finished whether or not this goes: a leftover is harmless)
    let _ = std::fs::remove_file(dir.join(PARTIAL_MARKER));
    ctl.step(960);
    // only a backup that is known good makes room
    let mut removed = if verified || !job.verify { rotate_keeping(&job.folder, &job.library, job.keep, remove, zip.parent()) } else { Vec::new() };
    // a backup an earlier run left unfinished (a crash or force quit while writing or testing) is never listed or
    // rotated: it goes too, but only once this one is known good (a backup that fails removes nothing)
    if verified || !job.verify {
        removed.extend(sweep_unfinished(&job.folder, &job.library, std::time::Duration::from_secs(UNFINISHED_AFTER), remove));
    }
    ctl.step(1000);
    Ok(Outcome {
        same_disk: same_disk(&job.folder, &job.library),
        zip,
        bytes,
        photos: meta.photos,
        seq: meta.seq,
        verified,
        removed,
        ms: t0.elapsed().as_millis() as u64,
    })
}

/// What a backup zip holds when read back.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verified {
    pub photos: u64,
    pub seq: u64,
    pub meta: Meta,
}

fn open_zip(zip: &Path) -> std::result::Result<craft_zip::SeekableArchive<std::fs::File>, String> {
    let f = std::fs::File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let limits = craft_zip::SeekableLimits { max_entries: 200_000, max_metadata_bytes: 64 << 20, max_total_bytes: MAX_CATALOG + (4 << 30) };
    craft_zip::SeekableArchive::open(f, limits).map_err(|e| format!("{}: {e}", zip.display()))
}

/// Open the backup `zip` again and read its catalog back through the journal (the way a restored library opens).
pub fn verify_zip(zip: &Path) -> std::result::Result<Verified, String> {
    let mut a = open_zip(zip)?;
    let meta_bytes = a.read(MARKER, 16 << 20).map_err(|e| e.to_string())?.ok_or("no backup.json in it")?;
    let meta: Meta = serde_json::from_slice(&meta_bytes).map_err(|e| format!("backup.json: {e}"))?;
    if meta.format != FORMAT {
        return Err(format!("not a LightCraft Classic backup ({:?})", meta.format));
    }
    let snap = a.read(lightcraft_catalog::journal::SNAPSHOT, MAX_CATALOG).map_err(|e| e.to_string())?.ok_or("no catalog.snap in it")?;
    let store = lightcraft_catalog::MemStore::new();
    store.set(lightcraft_catalog::journal::SNAPSHOT, snap);
    let (journal, catalog, _) = lightcraft_catalog::Journal::open(Box::new(store)).map_err(|e| e.to_string())?;
    Ok(Verified { photos: catalog.photos().count() as u64, seq: journal.seq(), meta })
}

/// One backup on disk.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub dir: PathBuf,
    pub zip: PathBuf,
    pub created: i64,
    pub created_local: String,
    pub photos: u64,
    pub bytes: u64,
}

/// This library's backups in `folder`, newest first: dated folders with a `backup.json` that names it and a zip.
pub fn list(folder: &Path, library: &Path) -> Vec<Entry> {
    let lib = library.to_string_lossy();
    let mut out: Vec<Entry> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && is_dated_name(&e.file_name().to_string_lossy()))
        .filter_map(|e| {
            let dir = e.path();
            let meta: Meta = serde_json::from_slice(&std::fs::read(dir.join(MARKER)).ok()?).ok()?;
            if meta.format != FORMAT || meta.library != lib {
                return None;
            }
            let zip = std::fs::read_dir(&dir).ok()?.flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|x| x == "zip"))?;
            let bytes = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
            Some(Entry { dir, zip, created: meta.created, created_local: meta.created_local, photos: meta.photos, bytes })
        })
        .collect();
    // (two made in the same second: the folder written last is the newer, whatever its name)
    let written = |e: &Entry| std::fs::metadata(&e.zip).and_then(|m| m.modified()).ok();
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| written(b).cmp(&written(a))).then_with(|| b.dir.cmp(&a.dir)));
    out
}

/// Remove this library's backups in `folder` beyond the `keep` newest (0 keeps all); the newest is never removed.
/// Gives what was removed.
pub fn rotate(folder: &Path, library: &Path, keep: u32, remove: &dyn Fn(&Path) -> std::io::Result<()>) -> Vec<PathBuf> {
    rotate_keeping(folder, library, keep, remove, None)
}

/// [`rotate`], with the backup just made in `made` counted as the newest whatever its folder's name says.
fn rotate_keeping(folder: &Path, library: &Path, keep: u32, remove: &dyn Fn(&Path) -> std::io::Result<()>, made: Option<&Path>) -> Vec<PathBuf> {
    if keep == 0 {
        return Vec::new();
    }
    let mut all = list(folder, library);
    if let Some(k) = made.and_then(|m| all.iter().position(|e| e.dir == m)) {
        let e = all.remove(k);
        all.insert(0, e);
    }
    let mut removed = Vec::new();
    for e in all.iter().skip(keep.max(1) as usize) {
        match remove(&e.dir) {
            Ok(()) => removed.push(e.dir.clone()),
            Err(err) => log::warn!("backup rotation: {}: {err}", e.dir.display()),
        }
    }
    removed
}

/// Take away (with `remove`, as rotation does) this library's backups in `folder` that were never finished, which
/// [`list`] and rotation never see: a dated folder with no `backup.json` beside the zip, holding only files a backup
/// writes (the zip, its `.zip.partial`, the unfinished marker), named as this library's by the unfinished marker or,
/// for one an earlier build left without that marker, by the `backup.json` inside its zip. An empty folder or one
/// holding anything else is left alone (nothing says it is ours), and so is one changed within `min_age`. Gives what
/// was removed.
pub fn sweep_unfinished(folder: &Path, library: &Path, min_age: std::time::Duration, remove: &dyn Fn(&Path) -> std::io::Result<()>) -> Vec<PathBuf> {
    let lib = library.to_string_lossy();
    let zip = zip_name(library);
    let partial_zip = format!("{zip}.partial");
    let ours = |m: &Meta| m.format == FORMAT && m.library == lib;
    let mut removed = Vec::new();
    let Ok(rd) = std::fs::read_dir(folder) else { return removed };
    for e in rd.flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) || !is_dated_name(&e.file_name().to_string_lossy()) {
            continue;
        }
        let dir = e.path();
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut names = Vec::new();
        let mut only_files = true;
        for f in entries.flatten() {
            if !f.file_type().is_ok_and(|t| t.is_file()) {
                only_files = false;
                break;
            }
            names.push(f.file_name().to_string_lossy().to_string());
        }
        // (a finished backup has its backup.json here, which is not one of these names)
        if !only_files || names.is_empty() || names.iter().any(|n| *n != zip && *n != partial_zip && n != PARTIAL_MARKER) {
            continue;
        }
        let read_meta = |b: Vec<u8>| serde_json::from_slice::<Meta>(&b).ok();
        let marked = std::fs::read(dir.join(PARTIAL_MARKER)).ok().and_then(read_meta).is_some_and(|m| ours(&m));
        let inside = || open_zip(&dir.join(&zip)).ok().and_then(|mut a| a.read(MARKER, 1 << 20).ok().flatten()).and_then(read_meta).is_some_and(|m| ours(&m));
        if !(marked || inside()) {
            continue;
        }
        let age = names.iter().filter_map(|n| std::fs::metadata(dir.join(n)).and_then(|m| m.modified()).ok()).max().and_then(|t| t.elapsed().ok());
        if !age.is_some_and(|a| a >= min_age) {
            continue;
        }
        match remove(&dir) {
            Ok(()) => removed.push(dir),
            Err(err) => log::warn!("unfinished backup: {}: {err}", dir.display()),
        }
    }
    removed
}

/// Move `path` to the Trash: `~/.Trash` when it is on the same disk as the home folder, else delete it.
pub fn to_trash(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let trash = home.join(".Trash");
        if trash.is_dir() && same_disk(&trash, path) {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let parent = path.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let mut to = trash.join(format!("{parent} {name}"));
            let mut k = 2;
            while to.exists() {
                to = trash.join(format!("{parent} {name} {k}"));
                k += 1;
            }
            return std::fs::rename(path, to);
        }
    }
    std::fs::remove_dir_all(path)
}

/// Unpack the backup `zip` into the new folder `into` (which must not exist): a library that opens like the one that
/// was backed up (its thumbnails are made again).
pub fn restore(zip: &Path, into: &Path) -> std::result::Result<Verified, String> {
    let v = verify_zip(zip)?;
    if into.exists() {
        return Err(format!("{} is there already", into.display()));
    }
    let mut a = open_zip(zip)?;
    let names: Vec<String> = a.names().map(|n| n.to_string()).collect();
    std::fs::create_dir_all(into).map_err(|e| format!("{}: {e}", into.display()))?;
    for name in names {
        if name == MARKER || name.ends_with('/') {
            continue;
        }
        let safe = Path::new(&name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !safe {
            return Err(format!("unsafe name in the backup: {name}"));
        }
        let bytes = a.read(&name, MAX_CATALOG).map_err(|e| e.to_string())?.unwrap_or_default();
        let to = into.join(&name);
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(v)
}

// ------------------------------------------------------------------------------ the running job

struct Running {
    library: PathBuf,
    ctl: Arc<Control>,
    handle: std::thread::JoinHandle<std::result::Result<Outcome, String>>,
    started: std::time::Instant,
}

static JOB: Mutex<Option<Running>> = Mutex::new(None);
/// The backup that finished last (library, result), until the frontend takes it.
static FINISHED: Mutex<Option<(PathBuf, std::result::Result<Outcome, String>)>> = Mutex::new(None);

fn job() -> std::sync::MutexGuard<'static, Option<Running>> {
    JOB.lock().unwrap_or_else(|e| e.into_inner())
}

/// Write what a finished backup did into the library's settings.
fn record(library: &Path, r: &std::result::Result<Outcome, String>) {
    let mut s = load(library);
    match r {
        Ok(o) => s.after_success(Last {
            at: now_secs(),
            path: o.zip.to_string_lossy().to_string(),
            photos: o.photos,
            seq: o.seq,
            bytes: o.bytes,
            verified: o.verified,
            ms: o.ms,
        }),
        Err(e) if e == "cancelled" => {}
        Err(e) => s.last_error = Some(Failure { at: now_secs(), message: e.clone() }),
    }
    if let Err(e) = save(library, &s) {
        log::warn!("backup settings: {e}");
    }
}

/// Start backing up the open library on a worker thread (`folder`: this once, else the settings' folder). An activity
/// row ("Backing up library") shows its progress and can stop it.
pub fn start(s: &mut Session, folder: Option<PathBuf>) -> std::result::Result<(), String> {
    poll();
    if job().is_some() {
        return Err("a backup is already running".into());
    }
    let library = s.library.as_ref().map(|l| l.dir.clone()).ok_or("no library is open")?;
    let settings = load(&library);
    let j = prepare(s, &settings, folder)?;
    let ctl = Arc::new(Control::default());
    let guard = s.activity.start("backup", "Backing up library", crate::activity::Cancel::Yes);
    guard.set_unit(crate::activity::Unit::Percent);
    *ctl.task.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard.handle());
    let c = ctl.clone();
    let lib = library.clone();
    let handle = std::thread::Builder::new()
        .name("classic-backup".into())
        .spawn(move || {
            let r = run(j, &c, &to_trash);
            record(&lib, &r);
            drop(guard);
            r
        })
        .map_err(|e| e.to_string())?;
    *job() = Some(Running { library, ctl, handle, started: std::time::Instant::now() });
    Ok(())
}

/// Collect a backup that has finished (cheap otherwise): it waits in [`take_finished`].
pub fn poll() {
    let mut j = job();
    if j.as_ref().is_some_and(|r| r.handle.is_finished())
        && let Some(r) = j.take()
    {
        let result = r.handle.join().unwrap_or_else(|_| Err("the backup stopped unexpectedly".into()));
        *FINISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some((r.library, result));
    }
}

/// Wait for the running backup, and give its result (also left for [`take_finished`]).
pub fn wait() -> Option<std::result::Result<Outcome, String>> {
    let r = job().take()?;
    let result = r.handle.join().unwrap_or_else(|_| Err("the backup stopped unexpectedly".into()));
    *FINISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some((r.library, result.clone()));
    Some(result)
}

/// The finished backup's result, once.
pub fn take_finished() -> Option<(PathBuf, std::result::Result<Outcome, String>)> {
    poll();
    FINISHED.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The running backup: (library, per mille done, seconds running).
pub fn running() -> Option<(PathBuf, u64, f64)> {
    job().as_ref().map(|r| (r.library.clone(), r.ctl.done.load(Ordering::Relaxed), r.started.elapsed().as_secs_f64()))
}

/// Stop the running backup (what it wrote is removed).
pub fn cancel() {
    if let Some(r) = job().as_ref() {
        r.ctl.cancel.store(true, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------------------------ commands

fn library_dir(s: &Session, c: &str) -> Result<PathBuf> {
    let lib = s.library.as_ref().ok_or_else(|| bad(c, "no library is open"))?;
    if !lib.on_disk {
        return Err(bad(c, "this library isn't a folder on disk"));
    }
    Ok(lib.dir.clone())
}

fn settings_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "classic.catalog.backupSettings";
    let library = library_dir(s, C)?;
    let mut set = load(&library);
    let before = set.clone();
    if let Some(i) = str_param(p, "interval") {
        let i = Interval::parse(i).ok_or_else(|| bad(C, format!("no interval `{i}` (never, monthly, weekly, daily, everyQuit, nextQuit)")))?;
        if i == Interval::NextQuit && set.interval != Interval::NextQuit {
            set.after_next = Some(set.interval);
        }
        set.interval = i;
    }
    match str_param(p, "mode") {
        Some("background") => set.mode = Mode::Background,
        Some("askOnQuit") => set.mode = Mode::AskOnQuit,
        Some(m) => return Err(bad(C, format!("no mode `{m}` (background or askOnQuit)"))),
        None => {}
    }
    if let Some(f) = p.get("folder") {
        set.folder = f.as_str().map(str::trim).filter(|f| !f.is_empty()).map(String::from);
    }
    if let Some(k) = p.get("keep").and_then(Value::as_u64) {
        set.keep = k.min(1000) as u32;
    }
    if let Some(v) = p.get("verify").and_then(Value::as_bool) {
        set.verify = v;
    }
    if let Some(v) = p.get("optimize").and_then(Value::as_bool) {
        set.optimize = v;
    }
    match str_param(p, "skip") {
        // "Skip until tomorrow": the next local midnight
        Some("tomorrow") => {
            let tomorrow = jiff::ZonedDateTime::now().tomorrow().and_then(|d| d.start_of_day());
            set.skipped_until = tomorrow.ok().map(|t| t.timestamp().as_second());
        }
        Some("none") => set.skipped_until = None,
        Some(k) => return Err(bad(C, format!("no skip `{k}` (tomorrow or none)"))),
        None => {}
    }
    if set != before {
        save(&library, &set).map_err(|e| bad(C, e.to_string()))?;
    }
    let mut v = set.to_json(&library);
    v["running"] = json!(running().is_some_and(|(l, _, _)| l == library));
    Ok(v)
}

fn backup_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "classic.catalog.backup";
    let library = library_dir(s, C)?;
    let folder = str_param(p, "folder").map(PathBuf::from);
    start(s, folder).map_err(|e| bad(C, e))?;
    if p.get("wait").and_then(Value::as_bool) != Some(true) {
        return Ok(json!({"started": true, "library": library.to_string_lossy()}));
    }
    match wait() {
        Some(Ok(o)) => {
            // (the frontend still hears of it: the result stays for `take_finished`)
            if load(&library).optimize {
                s.compact_soon();
            }
            Ok(serde_json::to_value(&o).unwrap_or(Value::Null))
        }
        Some(Err(e)) => Err(bad(C, e)),
        None => Err(bad(C, "the backup was taken over by another caller")),
    }
}

fn backups_cmd(s: &mut Session, _: &Value) -> Result<Value> {
    let library = library_dir(s, "classic.catalog.backups")?;
    let set = load(&library);
    let folder = set.folder_for(&library);
    Ok(json!({"folder": folder.to_string_lossy(), "backups": list(&folder, &library), "last": set.last, "lastError": set.last_error}))
}

fn restore_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "classic.catalog.restore";
    let zip = PathBuf::from(str_param(p, "path").ok_or_else(|| bad(C, "missing path (a backup zip)"))?);
    let into = match str_param(p, "into") {
        Some(i) => PathBuf::from(i),
        None => {
            let library = library_dir(s, C)?;
            let name = library.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Library".into());
            let day = jiff::ZonedDateTime::now().strftime("%Y-%m-%d").to_string();
            library.parent().unwrap_or(&library).join(format!("{name} (restored {day})"))
        }
    };
    let v = restore(&zip, &into).map_err(|e| bad(C, e))?;
    Ok(json!({"library": into.to_string_lossy(), "photos": v.photos, "seq": v.seq, "backedUp": v.meta.created_local}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "classic.catalog.backupSettings", "Catalog Backup Settings", [], None,
            "{interval?: never|monthly|weekly|daily|everyQuit|nextQuit, mode?: background|askOnQuit, folder?: path|null (null: <library>/Backups), keep?: n (0 keeps all), verify?: bool, optimize?: bool, skip?: tomorrow|none} → the open library's backup settings {interval, mode, folder, folderPath, keep, verify, optimize, last, lastError, skippedUntil, sameDisk, running}",
            always, settings_cmd),
        cmd!(query "classic.catalog.backup", "Back Up Library", [], None,
            "{folder?, wait?: bool}: back the open library up now (a zip of its catalog, settings and profiles in a dated folder, tested and rotated as set) → {started} or, with wait, {zip, bytes, photos, seq, verified, removed, sameDisk, ms}",
            always, backup_cmd),
        cmd!(read "classic.catalog.backups", "Library Backups", [], None,
            "{} → {folder, backups: [{dir, zip, created, createdLocal, photos, bytes}] newest first, last, lastError}",
            always, backups_cmd),
        cmd!(query "classic.catalog.verify", "Test Library Backup", [], None,
            "{path}: open a backup zip again and read its catalog back → {photos, seq, meta}",
            always, |_, p| {
                let zip = str_param(p, "path").ok_or_else(|| bad("classic.catalog.verify", "missing path"))?;
                let v = verify_zip(Path::new(zip)).map_err(|e| bad("classic.catalog.verify", e))?;
                Ok(serde_json::to_value(v).unwrap_or(Value::Null))
            }),
        cmd!(query "classic.catalog.restore", "Restore Library Backup", [], None,
            "{path, into?}: unpack a backup zip into a new library folder (default: beside the open library, \"<name> (restored <date>)\"); the open library is left as it is → {library, photos, seq, backedUp}",
            always, restore_cmd),
    ]
}

#[cfg(test)]
#[path = "classic_backup_tests.rs"]
mod tests;
