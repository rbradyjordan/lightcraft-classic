//! LightCraft Classic: how this library's owner edits, summed up for an assistant.
//!
//! A summary of the settings the edited photos carry: which controls are moved and by how much, per camera, the
//! profiles and presets used most, how masks and crops are used, and how the last 90 days differ from before.
//! It is computed here, kept as `classic-style.json` in the settings folder (refreshed at most once a day, with one
//! dated line a week added to `classic-style-history.jsonl` so slow drifts show), and handed out by the
//! `classic.style` command and the MCP server's `editing_style` tool. Nothing in it leaves the computer unless an
//! assistant the owner connected asks for it; it holds numbers and names, never pixels or file paths.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use lightcraft_develop::DevelopSettings;
use serde_json::{Map, Value, json};

use crate::Session;

/// One edited photo, as the summary needs it.
pub struct Sample {
    pub develop: Arc<DevelopSettings>,
    /// What the photo started from: its import look, else its camera's defaults (what Reset goes back to).
    pub base: Option<Arc<DevelopSettings>>,
    /// The white balance the camera recorded (kelvin, tint), when known.
    pub as_shot: Option<(f64, f64)>,
    pub camera: String,
    pub lens: String,
    pub iso: Option<u32>,
    pub edited: Option<String>,
    pub rating: u8,
    pub presets: Vec<String>,
}

/// Everything the summary reads, taken from the session in one cheap pass (the sums can run on another thread).
pub struct Samples {
    pub photos: usize,
    pub rated: [usize; 6],
    pub edited: Vec<Sample>,
}

pub fn samples(s: &Session) -> Samples {
    let default = DevelopSettings::default();
    let mut out = Samples { photos: 0, rated: [0; 6], edited: Vec::new() };
    for p in s.catalog.photos() {
        if p.deleted {
            continue;
        }
        out.photos += 1;
        out.rated[(p.rating as usize).min(5)] += 1;
        // what the owner changed: against the state the photo was imported with, not the app's blank settings
        // (a raw file starts with its camera's white balance, sharpening and noise reduction)
        let base = Some(p.import_look.clone().unwrap_or_else(|| Arc::new(p.camera_defaults())));
        if p.edited.is_none() || *p.develop == *base.as_deref().unwrap_or(&default) {
            continue;
        }
        let presets = p.history.iter().filter_map(|h| h.label.strip_prefix("Preset: ").map(str::to_string)).collect();
        out.edited.push(Sample {
            develop: p.develop.clone(),
            base,
            as_shot: p.as_shot_wb,
            camera: p.meta.camera.clone(),
            lens: p.meta.lens.clone(),
            iso: p.meta.iso,
            edited: p.edited.clone(),
            rating: p.rating,
            presets,
        });
    }
    out
}

/// The numeric leaves of `v` that differ from `base`, as `a.b.c` paths. Lists (curves, masks) are left out: their
/// numbers mean nothing one by one.
pub(crate) fn moved(v: &Value, base: &Value, path: &mut String, out: &mut Vec<(String, f64)>) {
    match (v, base) {
        (Value::Object(a), b) => {
            for (k, x) in a {
                let n = path.len();
                if n > 0 {
                    path.push('.');
                }
                path.push_str(k);
                moved(x, b.get(k).unwrap_or(&Value::Null), path, out);
                path.truncate(n);
            }
        }
        (Value::Number(a), b) => {
            if let Some(a) = a.as_f64()
                && b.as_f64().is_none_or(|b| (a - b).abs() > 1e-6)
            {
                out.push((path.clone(), a));
            }
        }
        _ => {}
    }
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

/// The controls moved on at least `min` of `n` photos, most used first: how often, and the typical value.
fn controls(values: &BTreeMap<String, Vec<f64>>, n: usize, min: usize, most: usize) -> Value {
    let mut rows: Vec<(&String, &Vec<f64>)> = values.iter().filter(|(_, v)| v.len() >= min).collect();
    rows.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    rows.into_iter()
        .take(most)
        .map(|(k, v)| {
            let mut v = v.clone();
            v.sort_by(f64::total_cmp);
            json!({
                "control": k,
                "usedOn": round(v.len() as f64 / n.max(1) as f64),
                "median": round(quantile(&v, 0.5)),
                "low": round(quantile(&v, 0.25)),
                "high": round(quantile(&v, 0.75)),
            })
        })
        .collect()
}

fn top(counts: &BTreeMap<String, usize>, most: usize) -> Value {
    let mut rows: Vec<(&String, &usize)> = counts.iter().filter(|(k, _)| !k.is_empty()).collect();
    rows.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    rows.into_iter().take(most).map(|(k, n)| json!({"name": k, "photos": n})).collect()
}

fn bump(m: &mut BTreeMap<String, usize>, k: &str) {
    *m.entry(k.to_string()).or_default() += 1;
}

/// The summary of `samples`; `today` is a `YYYY-MM-DD` date (what "the last 90 days" counts back from).
pub fn summarize(samples: &Samples, today: &str) -> Value {
    let base = serde_json::to_value(DevelopSettings::default()).unwrap_or_default();
    let n = samples.edited.len();
    let recent_from = days_before(today, 90);
    let mut all: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut recent: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut by_camera: BTreeMap<String, (usize, BTreeMap<String, Vec<f64>>)> = BTreeMap::new();
    let (mut profiles, mut presets, mut cameras, mut lenses, mut mask_kinds) =
        (BTreeMap::new(), BTreeMap::new(), BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let (mut masked, mut cropped, mut recent_n, mut high_iso, mut high_iso_denoised) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut months: BTreeMap<String, usize> = BTreeMap::new();
    let mut path = String::new();
    let mut leaves = Vec::new();
    for s in &samples.edited {
        let v = serde_json::to_value(&*s.develop).unwrap_or_default();
        leaves.clear();
        match &s.base {
            Some(b) => moved(&v, &serde_json::to_value(&**b).unwrap_or_default(), &mut path, &mut leaves),
            None => moved(&v, &base, &mut path, &mut leaves),
        }
        // the white balance: the camera's own numbers are not a habit; a chosen one counts as its shift from them
        leaves.retain(|(k, _)| k != "wb.temp" && k != "wb.tint");
        if v["wb"]["mode"] != base["wb"]["mode"]
            && let (Some((t0, n0)), Some(t), Some(n)) = (s.as_shot, v["wb"]["temp"].as_f64(), v["wb"]["tint"].as_f64())
        {
            leaves.push(("wb.temp_shift".into(), t - t0));
            leaves.push(("wb.tint_shift".into(), n - n0));
        }
        let is_recent = s.edited.as_deref().is_some_and(|e| e.get(..10).is_some_and(|d| d >= recent_from.as_str()));
        recent_n += is_recent as usize;
        if let Some(m) = s.edited.as_deref().and_then(|e| e.get(..7)) {
            bump(&mut months, m);
        }
        let cam = by_camera.entry(s.camera.clone()).or_default();
        cam.0 += 1;
        for (k, x) in &leaves {
            // the crop's own numbers and identifiers are not a style
            if k.starts_with("crop.") || k.starts_with("lens_blur.depth") || k.starts_with("lens_blur.subject_range") || k.ends_with(".id") || k.ends_with("version") {
                continue;
            }
            all.entry(k.clone()).or_default().push(*x);
            cam.1.entry(k.clone()).or_default().push(*x);
            if is_recent {
                recent.entry(k.clone()).or_default().push(*x);
            }
        }
        if let Some(name) = v["profile"]["look"]["name"].as_str().or_else(|| v["profile"]["name"].as_str()) {
            bump(&mut profiles, name);
        }
        for p in &s.presets {
            bump(&mut presets, p);
        }
        bump(&mut cameras, &s.camera);
        bump(&mut lenses, &s.lens);
        if let Some(masks) = v["masks"].as_array().filter(|m| !m.is_empty()) {
            masked += 1;
            for m in masks {
                for c in m["components"].as_array().into_iter().flatten() {
                    // an AI selection is named by what it selects ("sky", "subject", "architecture"…)
                    let kind = match (c["shape"]["kind"].as_str(), c["shape"]["text"].as_str()) {
                        (Some("prompt"), Some(text)) => text.to_string(),
                        (Some(k), _) => k.to_string(),
                        _ => String::new(),
                    };
                    bump(&mut mask_kinds, &kind);
                }
            }
        }
        cropped += (v["crop"] != base["crop"]) as usize;
        if s.iso.is_some_and(|i| i >= 3200) {
            high_iso += 1;
            high_iso_denoised += leaves.iter().any(|(k, _)| k.contains("noise") || k.contains("denoise")) as usize;
        }
    }
    // what changed lately: controls whose typical value in the last 90 days moved away from the whole library's
    let mut drift = Vec::new();
    if recent_n >= 8 {
        for (k, r) in &recent {
            let Some(a) = all.get(k) else { continue };
            if r.len() < 5 || a.len() < 10 {
                continue;
            }
            let (mut r, mut a) = (r.clone(), a.clone());
            r.sort_by(f64::total_cmp);
            a.sort_by(f64::total_cmp);
            let (rm, am) = (quantile(&r, 0.5), quantile(&a, 0.5));
            let spread = (quantile(&a, 0.75) - quantile(&a, 0.25)).abs().max(1e-3);
            if (rm - am).abs() > 0.5 * spread {
                drift.push((((rm - am).abs() / spread), json!({"control": k, "before": round(am), "lately": round(rm), "photos": r.len()})));
            }
        }
        drift.sort_by(|a, b| b.0.total_cmp(&a.0));
    }
    let per_camera: Vec<Value> = {
        let mut rows: Vec<_> = by_camera.iter().filter(|(k, v)| !k.is_empty() && v.0 >= 5).collect();
        rows.sort_by_key(|a| std::cmp::Reverse(a.1.0));
        rows.into_iter().take(6).map(|(k, (count, vals))| json!({"camera": k, "photos": count, "controls": controls(vals, *count, (*count / 5).max(3), 12)})).collect()
    };
    let months: Vec<Value> = months.iter().rev().take(12).map(|(m, c)| json!({"month": m, "edited": c})).collect();
    json!({
        "what": "How this library's owner edits, from the settings their edited photos carry. Values are the app's own control units; `usedOn` is the share of edited photos that move the control; median/low/high are the middle and the quartiles. Use it as a starting point for edits in their taste, not as a rule.",
        "date": today,
        "photos": samples.photos,
        "edited": n,
        "ratings": samples.rated,
        "controls": controls(&all, n, (n / 20).max(if n >= 10 { 2 } else { 1 }), 40),
        "perCamera": per_camera,
        "profiles": top(&profiles, 8),
        "presets": top(&presets, 12),
        "cameras": top(&cameras, 6),
        "lenses": top(&lenses, 6),
        "masks": {"photosWithMasks": masked, "kinds": top(&mask_kinds, 10)},
        "cropped": cropped,
        "highIso": {"photos": high_iso, "withNoiseReduction": high_iso_denoised},
        "last90Days": {"edited": recent_n, "changed": drift.into_iter().take(10).map(|d| d.1).collect::<Vec<_>>()},
        "editedPerMonth": months,
    })
}

/// `YYYY-MM-DD` `days` before `date` (the civil-days arithmetic of Howard Hinnant's algorithms).
pub(crate) fn days_before(date: &str, days: i64) -> String {
    let part = |i: usize| date.split('-').nth(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(1);
    let (y, m, d) = (part(0), part(1), part(2));
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let z = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468 - days;
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}")
}

/// Today as `YYYY-MM-DD` (UTC).
pub fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    days_before("1970-01-01", -(secs / 86400))
}

pub fn file() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("classic-style.json"))
}

fn history_file() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("classic-style-history.jsonl"))
}

/// The summary kept on disk, when there is one.
pub fn stored() -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file()?).ok()?).ok()
}

/// Whether the kept summary is from another day (or missing).
pub fn stale() -> bool {
    stored().is_none_or(|v| v["date"].as_str() != Some(today().as_str()))
}

/// Keep `summary` on disk, and once a week one short dated line of it in the history, so drifts over months show.
pub fn store(summary: &Value) {
    let Some(path) = file() else { return };
    if let Ok(text) = serde_json::to_vec_pretty(summary) {
        let _ = std::fs::write(&path, text);
    }
    let Some(hist) = history_file() else { return };
    let today = summary["date"].as_str().unwrap_or_default().to_string();
    let last = std::fs::read_to_string(&hist).ok().and_then(|t| t.lines().last().and_then(|l| serde_json::from_str::<Value>(l).ok()));
    let due = last.as_ref().and_then(|l| l["date"].as_str()).is_none_or(|d| d <= days_before(&today, 7).as_str());
    if due {
        let mut line = Map::new();
        line.insert("date".into(), json!(today));
        line.insert("edited".into(), summary["edited"].clone());
        let mut c = Map::new();
        for row in summary["controls"].as_array().into_iter().flatten().take(20) {
            if let Some(k) = row["control"].as_str() {
                c.insert(k.to_string(), json!([row["usedOn"], row["median"]]));
            }
        }
        line.insert("controls".into(), Value::Object(c));
        line.insert("presets".into(), summary["presets"].as_array().map(|a| a.iter().take(5).cloned().collect()).unwrap_or_default());
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&hist) {
            let _ = writeln!(f, "{}", Value::Object(line));
        }
    }
}

/// The weekly lines kept so far, oldest first (at most the last `most`).
pub fn history(most: usize) -> Vec<Value> {
    let Some(text) = history_file().and_then(|p| std::fs::read_to_string(p).ok()) else { return Vec::new() };
    let lines: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    lines[lines.len().saturating_sub(most)..].to_vec()
}

impl Session {
    /// The summary of this library now, kept on disk as a side effect.
    pub fn classic_style(&self) -> Value {
        let v = summarize(&samples(self), &today());
        store(&v);
        v
    }

    /// Once a day: sum the library up on another thread and keep it, so an assistant finds it fresh.
    pub fn classic_style_refresh(&self) {
        if cfg!(test) || !stale() {
            return;
        }
        let samples = samples(self);
        let _ = std::thread::Builder::new().name("classic-style".into()).spawn(move || store(&summarize(&samples, &today())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_count_back_across_months_and_years() {
        assert_eq!(days_before("2026-12-12", 90), "2026-09-13");
        assert_eq!(days_before("2026-01-01", 1), "2025-12-31");
        assert_eq!(days_before("2024-03-01", 1), "2024-02-29");
        assert_eq!(days_before("1970-01-01", -20434), "2025-12-12");
    }

    #[test]
    fn the_summary_names_what_is_moved_and_by_how_much() {
        let mut edited = Vec::new();
        for i in 0..10 {
            let mut d = DevelopSettings::default();
            d.light.exposure = 0.3 + 0.01 * i as f64;
            edited.push(Sample {
                develop: Arc::new(d),
                base: None,
                as_shot: None,
                camera: "X100VI".into(),
                lens: String::new(),
                iso: Some(200),
                edited: Some("2026-12-01T10:00:00Z".into()),
                rating: 3,
                presets: vec!["Film".into()],
            });
        }
        let v = summarize(&Samples { photos: 12, rated: [2, 0, 0, 10, 0, 0], edited }, "2026-12-12");
        assert_eq!(v["edited"], 10);
        let row = v["controls"].as_array().unwrap().iter().find(|r| r["control"] == "light.exposure").unwrap();
        assert_eq!(row["usedOn"], 1.0);
        assert!((row["median"].as_f64().unwrap() - 0.35).abs() < 0.011, "{row}");
        assert_eq!(v["presets"][0]["name"], "Film");
        assert_eq!(v["perCamera"][0]["camera"], "X100VI");
        assert_eq!(v["last90Days"]["edited"], 10);
    }
}
