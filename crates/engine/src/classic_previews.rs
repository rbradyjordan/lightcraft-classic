//! LightCraft Classic: Lightroom's Catalog Settings ▸ File Handling for previews, and the background preparation made
//! as light as Lightroom's.
//!
//! Measured on Dec 13 2026 (30 Canon CR3s, M3 Max): a standard preview at 2048 px plus the grid thumbnail is about
//! 410 KB a photo at JPEG quality 90, 3.7 CPU-seconds to make; Lightroom's own Previews.lrdata in the owner's catalogs
//! holds 350–1100 KB a photo, its 2048 level 300–410 KB. What cost more than Lightroom was not the space but how the
//! work was done: the whole view was rendered on the same threads as the loupe and the sliders, at normal priority,
//! while the user edited; the size followed the live canvas, so a window change built everything again; a view where
//! most originals were missing was gone over at every launch and counted every one of them ("4059 of 4334"); 1:1
//! previews (about 10 MB each, Lightroom's about 3.5 MB) were never let go of.
//!
//! What a preview policy changes ([`Session::preview_policy`]: set per library, or the defaults under the Classic
//! shell; without one, upstream's behaviour is unchanged):
//! - **Standard Preview Size** ([`PreviewSettings::standard_edge`]): Auto (2048, or the next of Lightroom's sizes up
//!   when the loupe on this screen is larger) or a fixed 1024–2880.
//! - **Preview Quality**: Low / Medium / High = JPEG 70 / 80 / 90 for view previews (thumbnails stay at 90). Medium
//!   (Lightroom's default) is about 16% smaller than High.
//! - **Automatically Discard 1:1 Previews** after 1 day / 1 week / 30 days / never: a 1:1 preview not used for that long
//!   is shrunk back to the standard size, as Lightroom keeps a standard preview when it discards a 1:1.
//! - The background build is paced ([`crate::prep::Pace`]): paused while the user drags, types or exports, one photo on
//!   two low-priority threads while they are around, half the machine when idle; it renders on its own pool, not the
//!   loupe's; it sets aside the photos it would skip before it starts and shows a row only when something is left.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cmd::{CommandSpec, always, bad, cmd};
use crate::{Result, Session};

/// Lightroom's Standard Preview Size choices (Auto is 0).
pub const PREVIEW_SIZES: [u32; 6] = [1024, 1440, 1680, 2048, 2560, 2880];
/// Auto's size when the loupe is no bigger: the size most of Lightroom's previews in the owner's catalogs have.
pub const AUTO_EDGE: usize = 2048;
/// Days a 1:1 preview may go unused before it is discarded (0 = never).
pub const DISCARD_DAYS: [u32; 4] = [0, 1, 7, 30];
/// Disk budget per photo under a preview policy: a standard preview and thumbnails take about 0.4 MB, so this bounds
/// what the cache keeps of renders that are no longer asked for (edits since, a renderer update) at about twice that.
pub const DISK_CACHE_PER_PHOTO: u64 = 3 << 18;

/// Lightroom's Preview Quality.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewQuality {
    Low,
    #[default]
    Medium,
    High,
}

impl PreviewQuality {
    pub fn parse(s: &str) -> Option<PreviewQuality> {
        match s {
            "low" => Some(PreviewQuality::Low),
            "medium" => Some(PreviewQuality::Medium),
            "high" => Some(PreviewQuality::High),
            _ => None,
        }
    }

    /// The JPEG quality a view preview is written at.
    pub fn jpeg(self) -> u8 {
        match self {
            PreviewQuality::Low => 70,
            PreviewQuality::Medium => 80,
            PreviewQuality::High => 90,
        }
    }
}

/// A library's preview settings (its `prefs.json` `previewSettings`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PreviewSettings {
    /// Long edge of a standard preview (0 = Auto).
    pub standard_edge: u32,
    pub quality: PreviewQuality,
    /// Days a 1:1 preview may go unused before it is shrunk to the standard size (0 = never).
    pub discard_full_after_days: u32,
}

impl Default for PreviewSettings {
    /// Lightroom's defaults: Auto, Medium, after 30 days.
    fn default() -> Self {
        PreviewSettings { standard_edge: 0, quality: PreviewQuality::Medium, discard_full_after_days: 30 }
    }
}

impl PreviewSettings {
    /// Values from a file kept to the choices offered.
    pub fn sanitized(mut self) -> Self {
        if self.standard_edge != 0 && !PREVIEW_SIZES.contains(&self.standard_edge) {
            self.standard_edge = 0;
        }
        if !DISCARD_DAYS.contains(&self.discard_full_after_days) {
            self.discard_full_after_days = 30;
        }
        self
    }

    /// The long edge standard previews are built at for a display `display_edge` px long
    /// ([`Session::preview_display_edge`]: the screen, else the loupe; 0: not known). A fixed size is that size. Auto
    /// is [`AUTO_EDGE`], or the next of [`PREVIEW_SIZES`] up from the display when that is larger, at most the largest
    /// (2880): always one of Lightroom's sizes, and fixed for a screen, so neither a window change nor folded panels
    /// make every preview again (a loupe larger than that renders its view when shown, as Lightroom's does).
    pub fn standard_edge(&self, display_edge: usize) -> usize {
        if self.standard_edge > 0 {
            return self.standard_edge as usize;
        }
        let want = display_edge.min(8192);
        if want <= AUTO_EDGE {
            return AUTO_EDGE;
        }
        let largest = PREVIEW_SIZES[PREVIEW_SIZES.len() - 1] as usize;
        PREVIEW_SIZES.iter().map(|e| *e as usize).find(|e| *e >= want).unwrap_or(largest)
    }

    fn json(&self, display_edge: usize) -> Value {
        json!({
            "standardEdge": self.standard_edge,
            "quality": self.quality,
            "discardFullAfterDays": self.discard_full_after_days,
            "effectiveEdge": self.standard_edge(display_edge),
            "jpegQuality": self.quality.jpeg(),
        })
    }
}

/// The preview policy's state in a session.
#[derive(Debug, Default)]
pub struct PreviewPolicyState {
    /// This library's settings (`None`: none saved; the Classic shell then uses the defaults).
    pub settings: Option<PreviewSettings>,
    /// The library (generation) whose 1:1 previews were looked at for discarding.
    discarded_for: Option<u64>,
}

/// The last count of the cache ([`DiskCache::census`](lightcraft_preview::DiskCache::census)), made on a worker.
struct CensusCache {
    dir: std::path::PathBuf,
    at: web_time::Instant,
    census: lightcraft_preview::disk::Census,
}

static CENSUS: Mutex<Option<CensusCache>> = Mutex::new(None);
static COUNTING: AtomicBool = AtomicBool::new(false);
/// A discard of 1:1 previews runs (one at a time).
static DISCARDING: AtomicBool = AtomicBool::new(false);

impl Session {
    /// The display size Auto previews follow: the screen's long edge when the frontend said it, else the loupe's.
    pub fn preview_display_edge(&self) -> usize {
        if self.screen_edge > 0 { self.screen_edge } else { self.loupe_edge }
    }
}

impl Session {
    /// The preview policy in effect: the library's own settings, else Lightroom's defaults under the Classic shell, else
    /// none (upstream's behaviour: previews as large as the loupe, quality 90, no pacing).
    pub fn preview_policy(&self) -> Option<PreviewSettings> {
        self.classic_previews.settings.or_else(|| crate::classic_defaults::classic_on().then(PreviewSettings::default))
    }

    /// Keep the disk cache's JPEG quality to the policy (cheap: an atomic store; called each preparation pass and before
    /// a build, so a library opened or the Classic shell switched on is followed).
    pub(crate) fn sync_preview_quality(&self) {
        if let Some(d) = self.media.rendered.disk() {
            let q = self.preview_policy().map_or(90, |p| p.quality.jpeg());
            if d.quality() != q {
                d.set_quality(q);
            }
        }
    }

    /// Under a policy that discards 1:1 previews: once per library opened, shrink the ones not used for that long, on
    /// a worker thread.
    pub(crate) fn preview_housekeeping(&mut self) {
        let generation = self.library_generation();
        if self.classic_previews.discarded_for == Some(generation) || self.library.as_ref().is_none_or(|l| !l.on_disk) {
            return;
        }
        let Some(policy) = self.preview_policy() else { return };
        self.classic_previews.discarded_for = Some(generation);
        if policy.discard_full_after_days > 0 {
            let days = policy.discard_full_after_days;
            let _ = self.discard_full_previews(days, false);
        }
    }

    /// Shrink the 1:1 previews not used for `days` (0: all of them now) to the standard size. `wait`: here, else on a
    /// worker thread with a row in the activity stack. → {shrunk, bytesFreed} (waited for), else {started}.
    fn discard_full_previews(&mut self, days: u32, wait: bool) -> Result<Value> {
        let Some(disk_cache) = self.media.rendered.disk().map(|_| self.media.rendered.clone()) else {
            return Ok(json!({"shrunk": 0, "bytesFreed": 0}));
        };
        let to = self.preview_policy().unwrap_or_default().standard_edge(self.preview_display_edge());
        // (a preview a quarter larger than the standard size is a 1:1, or a loupe render of a larger window)
        let above = to + to / 4;
        let unused_for = std::time::Duration::from_secs(u64::from(days) * 24 * 3600);
        if DISCARDING.swap(true, Ordering::AcqRel) {
            return Ok(json!({"started": false, "running": true}));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let run = move |progress: &dyn Fn(usize, usize), stop: &AtomicBool| {
            let stopped = || stop.load(Ordering::Relaxed) || disk_cache.generation() == u64::MAX;
            let r = disk_cache.disk().map(|d| d.shrink_large(above, to, unused_for, &stopped, progress)).unwrap_or_default();
            DISCARDING.store(false, Ordering::Release);
            if r.shrunk > 0 {
                log::info!("previews: {} 1:1 previews unused for {days} days shrunk to {to} px, {} bytes freed", r.shrunk, r.bytes_freed);
                *CENSUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
            r
        };
        if wait || cfg!(target_arch = "wasm32") {
            let r = run(&|_, _| {}, &stop);
            return Ok(json!({"shrunk": r.shrunk, "bytesFreed": r.bytes_freed}));
        }
        let task = self.activity.start("cache", "Discarding 1:1 previews", crate::activity::Cancel::Flag(stop.clone()));
        let spawned = std::thread::Builder::new().name("lc-discard-1to1".into()).spawn(move || {
            crate::prep::run_background_hook();
            let row = task;
            run(&|done, of| row.progress(done as u64, of as u64), &stop);
        });
        if let Err(e) = spawned {
            DISCARDING.store(false, Ordering::Release);
            return Err(bad("library.discardFullPreviews", format!("could not start: {e}")));
        }
        Ok(json!({"started": true}))
    }

    /// The cache's last count, and a new count started on a worker when it is older than `max_age` (or of another
    /// folder).
    fn preview_cache_info(&self, max_age: std::time::Duration) -> Value {
        let Some(disk) = self.media.rendered.disk() else { return Value::Null };
        let dir = disk.dir().to_path_buf();
        let edge = self.preview_policy().map_or_else(|| crate::cmd::previews::standard_edge(self), |p| p.standard_edge(self.preview_display_edge()));
        let last = CENSUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().filter(|c| c.dir == dir).map(|c| (c.census, c.at.elapsed()));
        let stale = last.is_none_or(|(_, age)| age > max_age);
        if stale && !COUNTING.swap(true, Ordering::AcqRel) {
            let cache = self.media.rendered.clone();
            let spawned = std::thread::Builder::new().name("lc-cache-census".into()).spawn(move || {
                crate::prep::run_background_hook();
                if let Some(d) = cache.disk()
                    && let Some(census) = d.census(edge + edge / 4, &|| cache.generation() == u64::MAX)
                {
                    *CENSUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(CensusCache { dir: d.dir().to_path_buf(), at: web_time::Instant::now(), census });
                }
                COUNTING.store(false, Ordering::Release);
            });
            if spawned.is_err() {
                COUNTING.store(false, Ordering::Release);
            }
        }
        let photos = self.catalog.len().max(1);
        let mut v = json!({
            "dir": dir.to_string_lossy(),
            "budget": disk.budget(),
            "bytes": disk.known_size(),
            "counting": COUNTING.load(Ordering::Relaxed),
            "standardEdge": edge,
            "quality": disk.quality(),
        });
        if let Some((c, age)) = last {
            v["bytes"] = json!(c.bytes);
            v["files"] = json!(c.files);
            v["thumbnails"] = json!({"files": c.thumbs, "bytes": c.thumb_bytes});
            v["standardPreviews"] = json!({"files": c.standard, "bytes": c.standard_bytes});
            v["fullPreviews"] = json!({"files": c.large, "bytes": c.large_bytes});
            v["bytesPerPhoto"] = json!(c.bytes / photos as u64);
            v["countedSecondsAgo"] = json!(age.as_secs());
        }
        v
    }
}

/// `prefs.json`'s `previewSettings`, read leniently: a value this build doesn't know is `None`, the rest of the file
/// kept.
pub(crate) fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<PreviewSettings>, D::Error> {
    let value = Value::deserialize(d)?;
    Ok(serde_json::from_value::<Option<PreviewSettings>>(value).ok().flatten().map(PreviewSettings::sanitized))
}

fn settings_json(s: &Session) -> Value {
    let policy = s.preview_policy();
    json!({
        "own": s.classic_previews.settings.is_some(),
        "active": policy.is_some(),
        "settings": policy.unwrap_or_default().json(s.preview_display_edge()),
        "sizes": PREVIEW_SIZES,
        "discardDays": DISCARD_DAYS,
    })
}

fn set_settings(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.setPreviewSettings";
    if s.library.is_none() {
        return Err(bad(C, "no library is open"));
    }
    let previous = s.classic_previews.settings;
    if p.get("reset").and_then(Value::as_bool) == Some(true) {
        s.classic_previews.settings = None;
    } else {
        let mut next = previous.unwrap_or_default();
        if let Some(v) = p.get("standardEdge") {
            let e = v.as_u64().ok_or_else(|| bad(C, "standardEdge must be a number"))?;
            if e != 0 && !PREVIEW_SIZES.contains(&(e as u32)) {
                return Err(bad(C, format!("standardEdge must be 0 (Auto) or one of {PREVIEW_SIZES:?}")));
            }
            next.standard_edge = e as u32;
        }
        if let Some(v) = p.get("quality") {
            next.quality = v.as_str().and_then(PreviewQuality::parse).ok_or_else(|| bad(C, "quality must be low, medium or high"))?;
        }
        if let Some(v) = p.get("discardFullAfterDays") {
            let d = v.as_u64().ok_or_else(|| bad(C, "discardFullAfterDays must be a number"))?;
            if !DISCARD_DAYS.contains(&(d as u32)) {
                return Err(bad(C, format!("discardFullAfterDays must be one of {DISCARD_DAYS:?} (0 = never)")));
            }
            next.discard_full_after_days = d as u32;
        }
        s.classic_previews.settings = Some(next);
    }
    s.save_prefs_or_undo(|s| s.classic_previews.settings = previous)?;
    s.sync_preview_quality();
    s.fit_disk_cache();
    Ok(settings_json(s))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(read "library.previewSettings", "Preview Settings", [], None, "{} → {own: bool (saved in this library), active: bool (a policy is in effect: own settings, or the Classic shell's defaults), settings: {standardEdge (0 = Auto), quality: low|medium|high, discardFullAfterDays (0 = never), effectiveEdge, jpegQuality}, sizes, discardDays} — Lightroom's Catalog Settings › File Handling for previews", always, |s, _| {
            Ok(settings_json(s))
        }),
        cmd!(
            "library.setPreviewSettings",
            "Set Preview Settings",
            [],
            None,
            "{standardEdge?: 0 (Auto) | 1024 | 1440 | 1680 | 2048 | 2560 | 2880, quality?: low|medium|high (JPEG 70/80/90 for view previews; files already written stay), discardFullAfterDays?: 0 (never) | 1 | 7 | 30, reset?: bool (back to the defaults)} — saved in this library; also turns on the paced background preparation outside the Classic shell → as library.previewSettings",
            always,
            set_settings
        ),
        cmd!(read "library.previewCacheInfo", "Preview Cache", [], None, "{maxAgeSeconds?: 30} → {dir, budget, bytes, files, thumbnails {files, bytes}, standardPreviews, fullPreviews (larger than the standard size by a quarter), bytesPerPhoto, counting, countedSecondsAgo} | null — the counts are made on a worker thread (headers only) and are as of countedSecondsAgo; a count older than maxAgeSeconds starts a new one (ask again)", always, |s, p| {
            let age = p.get("maxAgeSeconds").and_then(Value::as_u64).unwrap_or(30);
            Ok(s.preview_cache_info(std::time::Duration::from_secs(age)))
        }),
        cmd!(
            "library.discardFullPreviews",
            "Discard 1:1 Previews",
            [],
            None,
            "{olderThanDays?: days unused (default: the preview settings', 0 = all now), wait?: bool} — shrink 1:1 previews to the standard size (the photo keeps a standard preview, as in Lightroom) → {shrunk, bytesFreed} with wait, else {started} (a row in the activity stack)",
            always,
            |s, p| {
                const C: &str = "library.discardFullPreviews";
                if s.library.is_none() {
                    return Err(bad(C, "no library is open"));
                }
                let days = match p.get("olderThanDays") {
                    Some(v) => v.as_u64().ok_or_else(|| bad(C, "olderThanDays must be a number"))? as u32,
                    None => s.preview_policy().unwrap_or_default().discard_full_after_days,
                };
                let wait = p.get("wait").and_then(Value::as_bool).unwrap_or(false);
                s.discard_full_previews(days, wait)
            }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_the_loupe_in_lightrooms_steps_and_a_fixed_size_does_not() {
        let auto = PreviewSettings::default();
        assert_eq!(auto.standard_edge(0), 2048);
        assert_eq!(auto.standard_edge(1780), 2048);
        assert_eq!(auto.standard_edge(2432), 2560);
        assert_eq!(auto.standard_edge(2692), 2880);
        // (a 14-inch MacBook Pro's 3024 px screen: Lightroom's largest size, not a size of its own)
        assert_eq!(auto.standard_edge(3024), 2880);
        let fixed = PreviewSettings { standard_edge: 1440, ..Default::default() };
        assert_eq!(fixed.standard_edge(2692), 1440);
    }

    #[test]
    fn settings_from_a_file_keep_to_the_choices() {
        let s: PreviewSettings = serde_json::from_value(json!({"standardEdge": 1234, "quality": "low", "discardFullAfterDays": 3})).unwrap();
        let s = s.sanitized();
        assert_eq!((s.standard_edge, s.quality, s.discard_full_after_days), (0, PreviewQuality::Low, 30));
    }
}
